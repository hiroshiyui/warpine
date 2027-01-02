// SPDX-License-Identifier: GPL-3.0-or-later

//! Interactive behaviour of the built-in text controls: painting with caret,
//! selection highlight and scrolling; mouse and keyboard input; keyboard
//! focus; and the WM_CONTROL notifications sent to the owner.
//!
//! The editing arithmetic lives in [`super::pm_edit`]; this module applies it
//! to `OS2Window` state and draws the result. Messages reach these handlers
//! through `Loader::dispatch_builtin_control`.
//!
//! Coordinates: a control's rectangle `(x, y, cx, cy)` is in its frame's
//! client space with the origin at the bottom-left; mouse messages carry the
//! pointer position relative to the control's own bottom-left corner.

use super::pm_clipboard::Paste;
use super::constants::*;
use super::pm_edit::{self, EditBuffer, EditKey, CARET_W};
use super::pm_list::{ListMode, ListSelection};
use super::pm_types::{OS2Message, WindowManager};
use super::{control_text, ApiResult, Loader, MutexExt, Painter,
            CONTROL_EMPHASIS_COLOR, CONTROL_FIELD_COLOR, CONTROL_LINE_H,
            CONTROL_TEXT_INSET};
use crate::gui::font::{self, CjkRegion, FontSpec};
use crate::gui::surface::DrawOp;

pub(super) const CLASS_ENTRYFIELD: &str = "WC_ENTRYFIELD";
pub(super) const CLASS_MLE: &str = "WC_MLE";
pub(super) const CLASS_LISTBOX: &str = "WC_LISTBOX";

/// Most items a list box holds (`LM_INSERTITEM` answers `LIT_MEMERROR`
/// beyond; PM's indices are SHORTs).
pub(super) const MAX_LIST_ITEMS: usize = 32767;

/// Colour of the caret bar.
const CONTROL_CARET_COLOR: u32 = 0x0000_0000;
/// Background and text of a selected row or text by default
/// (`Painter::hilite_bg` / `hilite_fg`: the `PP_HILITE*` colours).
#[cfg(test)]
const CONTROL_SELECT_COLOR: u32 = super::CONTROL_HILITE_COLOR;
#[cfg(test)]
const CONTROL_SELECT_TEXT_COLOR: u32 = super::CONTROL_HILITE_TEXT_COLOR;
/// Gap between a control's top border and its first text row.
pub(super) const CONTROL_ROWS_TOP_INSET: i32 = 2;
/// Gap between a button's border and the focus mark drawn inside it.
const BUTTON_FOCUS_INSET: i32 = 3;
/// How far a held-down button's label moves right and down.
const BUTTON_PRESSED_SHIFT: i32 = 1;

/// WM_CHAR flags that give a key message a meaning beyond "a key moved":
/// a character, a virtual key, or a Ctrl/Alt chord.
const KEY_EVENT_KINDS: u32 = KC_CHAR | KC_VIRTUALKEY | KC_CTRL | KC_ALT;

/// The clipboard commands of the text controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ClipboardCmd {
    Cut,
    Copy,
    Paste,
    Clear,
}

/// The CUA clipboard key a WM_CHAR of an entry field / MLE stands for:
/// Ctrl+Insert copies, Shift+Delete cuts, Shift+Insert pastes.
fn clipboard_key(class: &str, mp1: u32, mp2: u32) -> Option<ClipboardCmd> {
    if class == CLASS_LISTBOX || mp1 & KC_VIRTUALKEY == 0 {
        return None;
    }
    let mods = mp1 & (KC_SHIFT | KC_CTRL | KC_ALT);
    match (mp2 >> WM_CHAR_VKEY_SHIFT, mods) {
        (VK_INSERT, KC_CTRL) => Some(ClipboardCmd::Copy),
        (VK_DELETE, KC_SHIFT) => Some(ClipboardCmd::Cut),
        (VK_INSERT, KC_SHIFT) => Some(ClipboardCmd::Paste),
        _ => None,
    }
}

/// Controls that take keyboard focus and handle mouse and keyboard input here.
pub(super) fn is_input_control(class: &str) -> bool {
    matches!(class, CLASS_ENTRYFIELD | CLASS_MLE | CLASS_LISTBOX)
}

/// The text-editing controls: entry field and MLE.
pub(super) fn is_edit_control(class: &str) -> bool {
    matches!(class, CLASS_ENTRYFIELD | CLASS_MLE)
}

/// The system font with the CJK face of `codepage`: what control text of a
/// window whose queue uses `codepage` is drawn in (see `Painter::font`).
pub(super) fn system_font(codepage: u32) -> FontSpec {
    FontSpec { cjk: CjkRegion::from_codepage(codepage), ..FontSpec::system() }
}

/// Width in pixels of text drawn in `face`: caret positions, clicks, scroll
/// offsets and word wrap are measured with the face the text is drawn in.
pub(super) fn measure_in(face: FontSpec) -> impl Fn(&str) -> i32 + Copy + 'static {
    measure_tabbed(face, 0)
}

/// [`measure_in`] with tab characters moving to the next multiple of
/// `stop` pels (an MLE's `MLM_SETTABSTOP`); 0 measures tabs as text.
pub(super) fn measure_tabbed(face: FontSpec, stop: i32) -> impl Fn(&str) -> i32 + Copy + 'static {
    move |s| if stop > 0 && s.contains('\t') {
        pm_edit::tabbed_width(s, stop, &|t| font::text_width(t, face))
    } else {
        font::text_width(s, face)
    }
}

/// How an edit control measures its text: an MLE with its tab stops.
pub(super) fn edit_measure(win: &super::pm_types::OS2Window, multiline: bool, face: FontSpec)
                -> impl Fn(&str) -> i32 + Copy + 'static {
    measure_tabbed(face, if multiline { super::pm_mle::tab_stop(win) } else { 0 })
}

/// The height of an MLE's rows in `face`: the system font's row, or a
/// larger font's line with the same leading (Warpine's own; smaller fonts
/// keep the system row).
pub(super) fn mle_row_h(face: FontSpec) -> i32 {
    CONTROL_LINE_H.max(face.px as i32 + CONTROL_LINE_H - font::SYSTEM_FONT_PX as i32)
}

/// The height of `rows` rows of an MLE, at most what an `i32` holds.
pub(super) fn mle_rows_h(rows: usize, face: FontSpec) -> i32 {
    i32::try_from(rows).unwrap_or(i32::MAX).saturating_mul(mle_row_h(face))
}

/// Number of whole text rows that fit in a control `cy` pixels high: rows run
/// from the top down and a row must end above the bottom border.
pub(super) fn control_visible_rows(cy: i32) -> usize {
    rows_of(cy, CONTROL_LINE_H)
}

/// Number of whole rows `h` pixels high that fit in a control `cy` high.
pub(super) fn rows_of(cy: i32, h: i32) -> usize {
    ((cy - CONTROL_ROWS_TOP_INSET - 1).max(0) / h.max(1)) as usize
}

/// Bottom of visible row `row` (0 = top row), relative to the control's bottom.
#[cfg(test)]
pub(super) fn control_row_y(cy: i32, row: usize) -> i32 {
    row_y_of(cy, row, CONTROL_LINE_H)
}

/// Bottom of visible row `row` of rows `h` pixels high.
pub(super) fn row_y_of(cy: i32, row: usize, h: i32) -> i32 {
    cy - CONTROL_ROWS_TOP_INSET - h * (row as i32 + 1)
}

/// The visible row under `local_y` (pixels above the control's bottom edge),
/// or `None` in the margins above the first and below the last row.
#[cfg(test)]
pub(super) fn control_row_at(cy: i32, local_y: i32) -> Option<usize> {
    row_at_of(cy, local_y, CONTROL_LINE_H)
}

/// [`control_row_at`] for rows `h` pixels high.
pub(super) fn row_at_of(cy: i32, local_y: i32, h: i32) -> Option<usize> {
    let top = cy - CONTROL_ROWS_TOP_INSET;
    if local_y < 0 || local_y >= top {
        return None;
    }
    let row = ((top - 1 - local_y) / h.max(1)) as usize;
    (row < rows_of(cy, h)).then_some(row)
}

/// The item of list box `w` shown at `local_y`, `None` where there is none.
pub(super) fn list_item_at(wm: &super::pm_types::WindowManager, w: &super::pm_types::OS2Window, local_y: i32) -> Option<usize> {
    let (count, h) = (w.listbox_items.len(), list_row_h(wm, w));
    let top = listbox_top(w.top_row, count, wm.list_rows(w));
    let from_top = w.cy - CONTROL_ROWS_TOP_INSET - 1 - local_y;
    if local_y < 0 || from_top < 0 { return None; }
    let row = (from_top / h.max(1)) as usize;
    (row < wm.list_rows_drawn(w) && top + row < count).then_some(top + row)
}

/// `LM_SEARCHSTRING`: the first item of `items` after `start` (`None` =
/// from the first item), wrapping round, that matches `needle` the way
/// `flags` (`LSS_*`) asks.
pub(super) fn search_items(items: &[String], needle: &str, flags: u32, start: Option<usize>) -> Option<usize> {
    let fold = |s: &str| if flags & LSS_CASESENSITIVE != 0 { s.to_string() } else { s.to_lowercase() };
    let needle = fold(needle);
    let matches = |item: &str| {
        let item = fold(item);
        if flags & LSS_SUBSTRING != 0 {
            item.contains(&needle)
        } else if flags & LSS_PREFIX != 0 {
            item.starts_with(&needle)
        } else {
            item == needle
        }
    };
    let n = items.len();
    let first = start.map_or(0, |s| s + 1);
    (0..n).map(|k| (first + k) % n).find(|&i| matches(&items[i]))
}

/// Height of one item row of list box `win`: the owner's
/// (`WM_MEASUREITEM`, `LM_SETITEMHEIGHT`), else its font's line — the
/// `PP_FONTNAMESIZE` face (inherited), or the system font.
pub(super) fn list_row_h(wm: &WindowManager, win: &super::pm_types::OS2Window) -> i32 {
    if win.item_height > 0 { return win.item_height; }
    wm.pres_font(win.handle).map_or(CONTROL_LINE_H, |f| (f.px as i32).max(1))
}

/// First visible item of a list box: the stored scroll position, pulled back
/// so the view is never scrolled past the end of the list.
pub(super) fn listbox_top(top_row: usize, count: usize, visible: usize) -> usize {
    top_row.min(count.saturating_sub(visible))
}

/// Signed x / y of a mouse message's mp1 (POINTS: two SHORTs).
pub(super) fn mouse_pos(mp1: u32) -> (i32, i32) {
    ((mp1 & 0xFFFF) as i16 as i32, (mp1 >> 16) as i16 as i32)
}

/// How the caret of a text control looks now.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CaretLook {
    /// Not at all: out of its blink, or while its frame is moved.
    Hidden,
    /// A bar before the character.
    Bar,
    /// A line under the character that typing replaces (`pm_fieldtext.rs`).
    Under,
}

impl CaretLook {
    fn of(shown: bool, overtypes: bool) -> CaretLook {
        match (shown, overtypes) { (false, _) => CaretLook::Hidden, (_, true) => CaretLook::Under, _ => CaretLook::Bar }
    }
}

/// The height of the line [`CaretLook::Under`] is.
const CARET_UNDER_H: i32 = 2;

/// Draw one line of an edit control: `chars` clipped to `view_w` pixels with
/// its line box bottom-left at `(x, y)`, the characters `selected` (indices
/// into `chars`) highlighted, and the caret at `chars[caret]` when `caret`
/// is given, as `look` (the blink phase) has it. Highlight and caret are
/// clipped vertically to `(clip_lo, clip_hi)`. Returns the x of the caret
/// (whether or not it is drawn) when `caret` is given.
#[allow(clippy::too_many_arguments)]
fn draw_edit_line(p: &Painter, (x, y): (i32, i32), view_w: i32, chars: &[char],
                  selected: std::ops::Range<usize>, caret: Option<usize>, look: CaretLook,
                  (clip_lo, clip_hi): (i32, i32), (stop, row_h): (i32, i32)) -> Option<i32> {
    let width = measure_tabbed(p.font(), stop);
    let prefix_w = |n: usize| width(&chars[..n.min(chars.len())].iter().collect::<String>());
    let (y1, y2) = (y.max(clip_lo), (y + row_h - 1).min(clip_hi));
    let shown_n = if stop > 0 && chars.contains(&'\t') {
        // Runs between tabs, each at its stop; the clip cuts the line.
        let (runs, _) = pm_edit::tab_runs(chars, stop, &measure_in(p.font()));
        for (off, run) in &runs {
            control_text(p, x + off, y, &chars[run.clone()].iter().collect::<String>());
        }
        chars.len()
    } else {
        let line: String = chars.iter().collect();
        let shown = font::fit_text(&line, view_w, p.font());
        if !shown.is_empty() {
            control_text(p, x, y, shown);
        }
        shown.chars().count()
    };
    let (s, e) = (selected.start.min(shown_n), selected.end.min(shown_n));
    if s < e && y1 <= y2 {
        let (x1, x2) = (x + prefix_w(s), x + prefix_w(e));
        p.fill((x1, y1, x2 - 1, y2), p.hilite_bg);
        // The selected characters, run by run (a tab is only room).
        let runs = if stop > 0 { pm_edit::tab_runs(chars, stop, &measure_in(p.font())).0 } else { vec![(0, 0..chars.len())] };
        for (_, run) in runs {
            let (a, b) = (run.start.max(s), run.end.min(e));
            if a < b {
                p.text(x + prefix_w(a), y, &chars[a..b].iter().collect::<String>(), p.hilite_fg);
            }
        }
    }
    let caret = caret?;
    let caret_x = x + prefix_w(caret);
    match look {
        _ if y1 > y2 => {}
        CaretLook::Hidden => {}
        CaretLook::Under if caret < chars.len() => {
            let end = (x + prefix_w(caret + 1)).max(caret_x + CARET_W);
            p.fill((caret_x, y1, end - 1, (y1 + CARET_UNDER_H - 1).min(y2)), CONTROL_CARET_COLOR);
        }
        // At the end of the line there is nothing to replace.
        CaretLook::Bar | CaretLook::Under => p.fill((caret_x, y1, caret_x + CARET_W - 1, y2), CONTROL_CARET_COLOR),
    }
    Some(caret_x)
}

/// The width an MLE's lines may not pass: its format rectangle's with
/// `MLFFMTRECT_LIMITHORZ` and no word wrap (with word wrap the lines break
/// at it instead; the PM Reference).
fn horizontal_limit(win: &super::pm_types::OS2Window) -> Option<i32> {
    match win.mle.format_rect {
        Some((fcx, _, flags)) if flags & MLFFMTRECT_LIMITHORZ != 0 && win.style & MLS_WORDWRAP == 0 => Some(fcx),
        _ => None,
    }
}

/// How the text of `buf` (just typed into MLE `win`, which had
/// `rows_before` rows and its widest line `widest_before` pels) overflows
/// the format rectangle: `(MLN_PIXVERTOVERFLOW, pels below it)` past a
/// vertical limit, `(MLN_PIXHORZOVERFLOW, pels past it)` past a horizontal
/// one; only when the text grew that way.
fn typing_overflow(win: &super::pm_types::OS2Window, buf: &EditBuffer, face: FontSpec, rows_before: usize,
                   widest_before: i32) -> Option<(u32, u32)> {
    let (_, fcy, flags) = win.mle.format_rect?;
    if flags & MLFFMTRECT_LIMITVERT != 0 {
        let rows = buf.lines().len();
        let h = mle_rows_h(rows, face);
        if rows > rows_before && h > fcy { return Some((MLN_PIXVERTOVERFLOW, (h - fcy) as u32)); }
    }
    let limit = horizontal_limit(win)?;
    // The text's widest line, without the caret's room after it.
    let widest = mle_widest(buf, face, super::pm_mle::tab_stop(win)) - CARET_W;
    (widest > widest_before && widest > limit).then(|| (MLN_PIXHORZOVERFLOW, (widest - limit) as u32))
}

/// How much of its text limit control `win` uses with the text of `buf`,
/// and with the text it has: bytes, and what `pm_fieldtext.rs` adds. The
/// second is counted only where the first is past the limit, 0 else.
fn limit_used(win: &super::pm_types::OS2Window, multiline: bool, buf: &EditBuffer, cp: u32) -> (usize, usize) {
    if win.text_limit == 0 { return (0, 0); }
    let style = if multiline { 0 } else { win.style };
    let used = super::pm_fieldtext::size(style, &buf.text(), cp);
    (used, if used > win.text_limit { super::pm_fieldtext::size(style, &win.text, cp) } else { 0 })
}

/// Whether a `WM_CHAR` is the Tab key alone (not Shift+Tab, no Ctrl or Alt).
fn is_plain_tab(mp1: u32, mp2: u32) -> bool {
    mp1 & KC_VIRTUALKEY != 0 && mp1 & (KC_SHIFT | KC_CTRL | KC_ALT) == 0
        && mp2 >> WM_CHAR_VKEY_SHIFT == VK_TAB
}

/// `range` shifted to start at `origin` and cut to what lies after it; empty
/// when it lies wholly before.
fn relative(range: std::ops::Range<usize>, origin: usize) -> std::ops::Range<usize> {
    range.start.saturating_sub(origin)..range.end.saturating_sub(origin)
}

/// The edit buffer of an entry field / MLE window, with its selection;
/// PageUp / PageDown move by the rows the window shows, and an MLE with
/// `MLS_WORDWRAP` wraps its lines to the width of its text area (less the
/// caret, so a caret after the last character of a full row stays inside),
/// measured in `face`, the face the window's text is drawn in.
/// An MLE measures its text area: left of a vertical scroll bar, above a
/// horizontal one.
pub(super) fn edit_buffer(win: &super::pm_types::OS2Window, multiline: bool, face: FontSpec) -> EditBuffer {
    let mut buf = EditBuffer::with_selection(&win.text, win.edit_anchor, win.edit_caret, multiline);
    let (cx, cy) = if multiline {
        let [(_, _, cx, cy), ..] = super::pm_mle::mle_layout(win.style, win.cx, win.cy);
        (cx, cy)
    } else {
        (win.cx, win.cy)
    };
    buf.set_page_rows(if multiline { rows_of(cy, mle_row_h(face)) } else { control_visible_rows(cy) });
    if multiline && win.style & MLS_WORDWRAP != 0 {
        // MLM_SETFORMATRECT's width, with MLFFMTRECT_LIMITHORZ, in place of
        // the window's.
        let width = match win.mle.format_rect {
            Some((fcx, _, flags)) if flags & MLFFMTRECT_LIMITHORZ != 0 => fcx,
            _ => cx - 2 * CONTROL_TEXT_INSET,
        };
        // The rows of each line are kept by the font and tab stop that
        // measure them (pm_edit.rs WRAP_CACHE).
        let key = measure_key(face, super::pm_mle::tab_stop(win));
        buf.set_wrap_cached(width - CARET_W, key, edit_measure(win, true, face));
    }
    buf
}

/// The width of an MLE's widest line in `face`, with room for the caret
/// after it: how far its view can scroll right.
pub(super) fn mle_widest(buf: &EditBuffer, face: FontSpec, stop: i32) -> i32 {
    let width = measure_tabbed(face, stop);
    let key = measure_key(face, stop);
    // Each line's width is kept by its text (pm_edit.rs WIDTH_CACHE).
    buf.lines().into_iter().map(|l| super::pm_edit::cached_width(buf.line_chars(l), key, &width))
        .max().unwrap_or(0) + CARET_W
}

/// What an MLE's text measuring depends on besides the text: its font
/// (with its CJK region) and tab stop, the key of the line caches of
/// `pm_edit.rs`.
fn measure_key(face: FontSpec, stop: i32) -> pm_edit::MeasureKey {
    pm_edit::MeasureKey::new(face, stop)
}

/// Whether an entry field (`ES_READONLY`) / MLE (`MLS_READONLY`) is
/// read-only: its text can be selected and copied but not changed.
fn is_read_only(win: &super::pm_types::OS2Window) -> bool {
    let flag = if win.class_name == CLASS_MLE { MLS_READONLY } else { ES_READONLY };
    win.style & flag != 0
}

/// The read-only style bit of an edit control class.
pub(super) fn read_only_style(class: &str) -> u32 {
    if class == CLASS_MLE { MLS_READONLY } else { ES_READONLY }
}

/// Store the caret and selection of `buf` in its window.
pub(super) fn store_selection(win: &mut super::pm_types::OS2Window, buf: &EditBuffer) {
    win.edit_caret = buf.caret();
    win.edit_anchor = buf.anchor();
}

/// The row index (counted from the first visible row `top`) under the
/// pointer at `local_y` of a control `cy` high with rows `h` pixels high:
/// the margins inside the control belong to the first / last visible row,
/// and a pointer above or below the control (while dragging) to the row
/// just outside the view, so that the view scrolls by a row per pointer
/// move. `None` above the first row of the content.
fn row_under_pointer_of(top: usize, cy: i32, local_y: i32, h: i32) -> Option<usize> {
    let rows = rows_of(cy, h);
    let row = match row_at_of(cy, local_y, h) {
        Some(row) => row as i64,
        None if local_y >= cy => -1,
        None if local_y < 0 => rows as i64,
        None if local_y >= row_y_of(cy, 0, h) => 0,
        None => rows as i64 - 1,
    };
    usize::try_from(top as i64 + row).ok()
}

/// How far right the text of entry field `win` starts in its view `view_w`
/// wide: `ES_CENTER` and `ES_RIGHT` place text that fits (with the caret)
/// in the middle or at the right; text that does not fit scrolls from the
/// left as with `ES_LEFT`.
fn align_offset(win: &super::pm_types::OS2Window, face: FontSpec, view_w: i32) -> i32 {
    let align = win.style & (ES_CENTER | ES_RIGHT);
    if align == 0 || win.class_name != CLASS_ENTRYFIELD {
        return 0;
    }
    let shown: String = shown_chars(win, &win.text.chars().collect::<Vec<_>>()).iter().collect();
    let room = view_w - CARET_W - font::text_width(&shown, face);
    if room <= 0 {
        return 0;
    }
    if align & ES_RIGHT != 0 { room } else { room / 2 }
}

/// What entry field `win` shows of its characters `chars`: an asterisk for
/// each with `ES_UNREADABLE` (a password), so they are drawn, scrolled and
/// hit by the pointer as asterisks; the characters themselves otherwise.
pub(super) fn shown_chars(win: &super::pm_types::OS2Window, chars: &[char]) -> Vec<char> {
    if unreadable(win) { vec![UNREADABLE_CHAR; chars.len()] } else { chars.to_vec() }
}

/// An `ES_UNREADABLE` entry field (a password).
pub(super) fn unreadable(win: &super::pm_types::OS2Window) -> bool {
    win.class_name == CLASS_ENTRYFIELD && win.style & ES_UNREADABLE != 0
}

/// What an `ES_UNREADABLE` field shows for each character.
const UNREADABLE_CHAR: char = '*';

/// Inset of a notebook button's picture from its edges.
pub(super) const BUTTON_IMAGE_INSET: i32 = 4;

/// The character index of an edit control under the pointer at
/// `(local_x, local_y)` (relative to the control, `cy` high): the row under
/// the pointer (see [`row_under_pointer`]; clamped to the text), then the
/// nearest caret position in it, allowing for the horizontal scroll of the
/// caret's line. Text is measured in `face`.
pub(super) fn edit_pos_at(win: &super::pm_types::OS2Window, multiline: bool, face: FontSpec, cy: i32,
               (local_x, local_y): (i32, i32)) -> usize {
    let buf = edit_buffer(win, multiline, face);
    let lines = buf.lines();
    if multiline {
        // Rows of the text area, the whole view scrolled sideways.
        let [(_, ty, _, tcy), ..] = super::pm_mle::mle_layout(win.style, win.cx, cy);
        let top = win.top_row.min(lines.len() - 1);
        let line = row_under_pointer_of(top, tcy, local_y - ty, mle_row_h(face)).unwrap_or(0).min(lines.len() - 1);
        let chars = &buf.chars()[lines[line].clone()];
        let x = local_x - CONTROL_TEXT_INSET + win.mle.h_offset;
        return buf.pos_in_line(line, pm_edit::caret_from_x(chars, x, &edit_measure(win, true, face)));
    }
    let chars = &shown_chars(win, &buf.chars()[lines[0].clone()]);
    let first = win.edit_scroll.min(chars.len());
    let shift = align_offset(win, face, win.cx - 2 * CONTROL_TEXT_INSET);
    let col = first + pm_edit::caret_from_x(&chars[first..], local_x - CONTROL_TEXT_INSET - shift, &measure_in(face));
    buf.pos_in_line(0, col)
}

impl Loader {
    /// The face the text of control `hwnd` is drawn in (the CJK face of its
    /// queue's codepage, else the process codepage's), for callers that
    /// already hold the window manager lock.
    pub(super) fn control_face(&self, wm: &super::pm_types::WindowManager, hwnd: u32) -> FontSpec {
        let system = system_font(wm.queue_codepage(hwnd).unwrap_or_else(|| self.process_codepage()));
        // A PP_FONTNAMESIZE face, as `Painter::font` draws it.
        wm.pres_font(hwnd).map_or(system, |f| FontSpec { cjk: system.cjk, ..f })
    }

    /// Queue `msg` for `hwnd` on its message queue.
    pub(super) fn post_control_message(&self, hwnd: u32, msg: u32, mp1: u32, mp2: u32) {
        let wm = self.shared.window_mgr.lock_or_recover();
        if let Some(mq_arc) = wm.find_hmq_for_hwnd(hwnd).and_then(|hmq| wm.get_mq(hmq)) {
            let mut mq = mq_arc.lock_or_recover();
            let _ = mq.post(OS2Message { hwnd, msg, mp1, mp2, time: 0, x: 0, y: 0, wide: None });
        }
    }

    /// Post `WM_CONTROL` to the owner of control `hwnd`:
    /// mp1 = MPFROM2SHORT(control id, notify code), mp2 = `data`.
    pub(super) fn notify_owner(&self, hwnd: u32, code: u32, data: u32) {
        self.shared.window_mgr.lock_or_recover().notify_owner(hwnd, code, data);
    }

    /// Repaint built-in control `hwnd`: a subclassed one is sent `WM_PAINT`
    /// through its queue, so its subclass procedure paints it (passing the
    /// message on to `WrpBuiltinWindowProc` for the built-in look, round
    /// eight P3); any other is painted on the spot
    /// ([`Self::paint_builtin_control`]). Returns `false` (doing nothing)
    /// when `hwnd` is not a built-in `WC_*` control.
    /// What painting built-in control `hwnd` draws in its frame.
    #[cfg(test)]
    pub(super) fn painted(&self, hwnd: u32) -> Vec<DrawOp> {
        let surface = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let frame = wm.find_frame_for_hwnd(hwnd);
            wm.frame_surface(frame).unwrap()
        };
        surface.lock_or_recover().record = Some(Vec::new());
        self.dispatch_builtin_control(hwnd, WM_PAINT, 0, 0);
        surface.lock_or_recover().record.take().unwrap()
    }

    /// The texts among what painting `hwnd` draws: where, what and in which
    /// colour.
    #[cfg(test)]
    pub(super) fn painted_texts(&self, hwnd: u32) -> Vec<(i32, i32, String, u32)> {
        self.painted(hwnd).into_iter().filter_map(|o| match o {
            DrawOp::Text { x, y, text, color, .. } | DrawOp::TextFont { x, y, text, color, .. } => Some((x, y, text, color)),
            _ => None,
        }).collect()
    }

    pub(crate) fn repaint_control(&self, hwnd: u32) -> bool {
        {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            match wm.get_window(hwnd) {
                Some(w) if w.class_name.starts_with("WC_") && w.pfn_wp != 0 => {
                    wm.invalidate_window_only(hwnd);
                    return true;
                }
                Some(w) if w.class_name.starts_with("WC_") => {}
                _ => return false,
            }
        }
        self.paint_builtin_control(hwnd)
    }

    /// Paint built-in control `hwnd` into its frame's buffer and present
    /// it, as its built-in procedure does, whether or not it is
    /// subclassed. Returns `false` (doing nothing) when `hwnd` is not a
    /// built-in `WC_*` control.
    pub(crate) fn paint_builtin_control(&self, hwnd: u32) -> bool {
        let frame = {
            let wm = self.shared.window_mgr.lock_or_recover();
            match wm.get_window(hwnd) {
                Some(w) if w.class_name.starts_with("WC_") => {
                    wm.find_frame_for_hwnd(hwnd)
                }
                _ => return false,
            }
        };
        self.dispatch_builtin_control(hwnd, WM_PAINT, 0, 0);
        self.shared.window_mgr.lock_or_recover().mark_dirty(frame);
        true
    }

    // ── Painting ─────────────────────────────────────────────────────────────

    /// Background behind a control: the dialog face inside a dialog, else
    /// the white of a client window.
    /// A `PP_BACKGROUNDCOLOR` the control inherits comes first
    /// (`pm_presparam.rs`).
    pub(super) fn control_background(&self, hwnd: u32) -> u32 {
        let wm = self.shared.window_mgr.lock_or_recover();
        if let Some(rgb) = wm.pres_color(hwnd, super::pm_presparam::PP_BACKGROUNDCOLOR, false) {
            return rgb;
        }
        let clr = if wm.on_dialog_surface(hwnd) { SYSCLR_DIALOGBACKGROUND } else { SYSCLR_WINDOW };
        wm.sys_colors.get(clr).unwrap_or(CONTROL_FIELD_COLOR)
    }

    /// The face of push button `hwnd` set by presentation parameters:
    /// `PP_BUTTONBACKGROUNDCOLOR` (inherited), else its own
    /// `PP_BACKGROUNDCOLOR`. Unverified: which attributes PM's buttons use.
    fn button_face(&self, hwnd: u32) -> Option<u32> {
        use super::pm_presparam::{PP_BACKGROUNDCOLOR, PP_BUTTONBACKGROUNDCOLOR};
        let wm = self.shared.window_mgr.lock_or_recover();
        wm.pres_color(hwnd, PP_BUTTONBACKGROUNDCOLOR, false)
            .or_else(|| wm.pres_color(hwnd, PP_BACKGROUNDCOLOR, true))
    }

    /// WC_BUTTON: grey face with a border and a centred label. A push button
    /// is darker with its label shifted while held down or highlighted
    /// (`BM_SETHILITE`), has a black outline
    /// when it is the default button (`BS_DEFAULT`) and a focus mark inside
    /// while it has the focus.
    /// The picture of notebook button `hwnd` (`NOTEBOOKBUTTON.hImage`);
    /// 0 for other buttons.
    fn notebook_button_image(&self, hwnd: u32) -> u32 {
        let wm = self.shared.window_mgr.lock_or_recover();
        let Some(parent) = wm.get_window(hwnd).map(|w| w.parent) else { return 0 };
        wm.get_window(parent).and_then(|n| n.notebook.as_ref())
            .and_then(|n| n.buttons.iter().find(|b| b.hwnd == hwnd)).map_or(0, |b| b.image)
    }

    /// The picture of a picture push button: an icon at the system icon
    /// size (`BS_ICON`), at half of it (`BS_MINIICON`) or a bit map at its
    /// own size (`BS_BITMAP`), centred and clipped to the button's inside;
    /// with `with_text` (`BS_TEXT`) the picture above and the label on the
    /// line below. Held down, both move as a label does; disabled, both are
    /// stippled. Unverified: PM's exact placement.
    #[allow(clippy::too_many_arguments)]
    fn paint_button_picture(&self, p: &Painter, (x, y, cx, cy): (i32, i32, i32, i32), kind: u32, image: u32,
                            with_text: bool, shift: i32, text: &str) {
        let inner = (cx - 2 * BUTTON_IMAGE_INSET).max(0);
        let text_h = if with_text { CONTROL_LINE_H } else { 0 };
        let room_h = (cy - 2 * BUTTON_IMAGE_INSET - text_h).max(0);
        let side = match kind {
            BS_MINIICON => crate::gui::assets::MINI_ICON_SIZE as i32,
            BS_ICON => super::pm_msgbox::MSGBOX_ICON_SIZE,
            _ => i32::MAX,
        };
        let (w, h) = (side.min(inner), side.min(room_h));
        // Centred in the room above the label (the whole inside without one).
        let px = x + (cx - w) / 2 + shift;
        let py = y + BUTTON_IMAGE_INSET + text_h + (room_h - h) / 2 - shift;
        let rect = (px, py, w, h);
        let drawn = if kind == BS_BITMAP {
            let room = (x + BUTTON_IMAGE_INSET + shift, y + BUTTON_IMAGE_INSET + text_h - shift, inner, room_h);
            self.paint_bitmap_handle(p, room, image, false)
        } else {
            self.paint_icon_handle(p, rect, image, true)
        };
        if drawn && p.stipple {
            super::stipple(p, (px, py, px + w - 1, py + h - 1), p.face_color());
        }
        if with_text {
            let max_w = cx - 2 * CONTROL_TEXT_INSET;
            let (shown, _) = super::pm_dialog::mnemonic_label(text);
            let tw = font::text_width(font::fit_text(&shown, max_w, p.font()), p.font());
            super::control_label(p, x + (cx - tw) / 2 + shift, y + BUTTON_IMAGE_INSET - shift, text, max_w);
        }
    }

    pub(super) fn paint_button(&self, p: &Painter, hwnd: u32,
                               (x, y, cx, cy): (i32, i32, i32, i32), text: &str) {
        let (push, pressed, default, focused, style, picture) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let (style, picture) = wm.get_window(hwnd).map_or((0, 0), |w| (w.style, w.picture));
            (wm.is_push_button(hwnd), wm.button_highlighted(hwnd),
             style & BS_DEFAULT != 0, wm.focus_hwnd() == hwnd, style, picture)
        };
        let push = |flag: bool| push && flag;
        let face = self.button_face(hwnd).unwrap_or_else(|| p.face_color());
        if push(style & BS_NOBORDER != 0) {
            // BS_NOBORDER: the face alone (darker while held down).
            let fill = if pressed { super::CONTROL_PRESSED_COLOR } else { face };
            p.op(DrawOp::Box { x1: x, y1: y, x2: x + cx, y2: y + cy, color: fill, fill: true,
                               mix: crate::gui::surface::Mix::Overpaint });
        } else {
            super::warp3_push_button(p, (x, y, cx, cy), face, push(default), push(pressed), self.control_background(hwnd));
        }
        let shift = if push(pressed) { BUTTON_PRESSED_SHIFT } else { 0 };
        // A picture push button (BS_ICON / BS_MINIICON / BS_BITMAP): the
        // picture in place of the text, or above it with BS_TEXT.
        if let Some((kind, picture, text)) = self.button_picture(hwnd, style, picture, text) {
            self.paint_button_picture(p, (x, y, cx, cy), kind, picture, style & BS_TEXT != 0, shift, text);
            if push(focused) {
                let i = BUTTON_FOCUS_INSET;
                p.op(DrawOp::Box { x1: x + i, y1: y + i, x2: x + cx - i, y2: y + cy - i,
                                   color: CONTROL_EMPHASIS_COLOR, fill: false,
                                   mix: crate::gui::surface::Mix::Overpaint });
            }
            return;
        }
        // A notebook button's picture (NOTEBOOKBUTTON.hImage, pm_notebook.rs):
        // a square at its left, the text in the rest.
        let image = self.notebook_button_image(hwnd);
        let side = if image != 0 { (cy - 2 * BUTTON_IMAGE_INSET).max(0) } else { 0 };
        if side > 0 {
            self.paint_bitmap_handle(p, (x + BUTTON_IMAGE_INSET + shift, y + BUTTON_IMAGE_INSET - shift, side, side),
                                     image, true);
        }
        let (tx, tw) = if side > 0 { (x + side + BUTTON_IMAGE_INSET, cx - side - BUTTON_IMAGE_INSET) } else { (x, cx) };
        let max_w = tw - 2 * CONTROL_TEXT_INSET;
        let (shown, _) = super::pm_dialog::mnemonic_label(text);
        let w = font::text_width(font::fit_text(&shown, max_w, p.font()), p.font());
        super::control_label(p, tx + (tw - w) / 2 + shift, y + (cy - CONTROL_LINE_H) / 2 - shift, text, max_w);
        if push(focused) {
            let i = BUTTON_FOCUS_INSET;
            p.op(DrawOp::Box { x1: x + i, y1: y + i, x2: x + cx - i, y2: y + cy - i,
                               color: CONTROL_EMPHASIS_COLOR, fill: false,
                               mix: crate::gui::surface::Mix::Overpaint });
        }
    }

    /// WC_ENTRYFIELD: white field with one vertically centred line of text,
    /// scrolled horizontally so the caret is visible; caret bar when focused.
    pub(super) fn paint_entry_field(&self, p: &Painter, hwnd: u32,
                                    (x, y, cx, cy): (i32, i32, i32, i32)) {
        let view_w = cx - 2 * CONTROL_TEXT_INSET;
        let (buf, shown, first, focused, caret_on, hilite, shift) = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let focused = wm.focus_hwnd() == hwnd;
            // CBM_HILITE shows a combination box's field highlighted.
            let hilite = wm.combo_of(hwnd).and_then(|c| wm.get_window(c)?.combo).is_some_and(|c| c.hilite);
            let Some(win) = wm.get_window_mut(hwnd) else { return };
            let buf = edit_buffer(win, false, p.font());
            let shown = shown_chars(win, buf.chars());
            let first = super::pm_entry::follow_caret(win, &buf, view_w - CARET_W, p.font());
            store_selection(win, &buf);
            let shift = align_offset(win, p.font(), view_w);
            let caret_on = focused && !win.caret_off;
            let caret_on = CaretLook::of(caret_on && !wm.in_tracked_frame(hwnd), wm.overtypes());
            (buf, shown, first, focused, caret_on, hilite, shift)
        };
        // The selection shows while the field has the focus.
        let selected = if hilite {
            0..buf.chars().len()
        } else if focused { relative(buf.selection(), first) } else { 0..0 };
        self.sunken_field(p, hwnd, (x, y, cx, cy), p.own_bg.unwrap_or_else(|| p.field_color()));
        let line_y = y + (cy - CONTROL_LINE_H) / 2;
        // Out of the view an EM_SETFIRSTCHAR gave, the caret is not seen.
        let caret = buf.caret().checked_sub(first).filter(|&n| focused
            && measure_in(p.font())(&shown[first..first + n].iter().collect::<String>()) <= view_w - CARET_W);
        let caret_x = draw_edit_line(p, (x + CONTROL_TEXT_INSET + shift, line_y),
                                     view_w, &shown[first..], selected,
                                     caret, caret_on, (y + 1, y + cy - 1),
                                     (0, CONTROL_LINE_H));
        self.note_text_caret(p, hwnd, (x, line_y, cx, CONTROL_LINE_H), caret_x);
    }

    /// Remember where the caret of focused text control `hwnd` was painted
    /// (`caret_x`; `None` when it has no caret in view): its text line runs
    /// from `x` for `cx` pixels with its bottom at `line_y`. The renderer
    /// places the host input method's window there.
    fn note_text_caret(&self, p: &Painter, hwnd: u32, (x, line_y, cx, row_h): (i32, i32, i32, i32),
                       caret_x: Option<i32>) {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        match caret_x {
            Some(caret_x) if wm.focus_hwnd() == hwnd => {
                wm.text_caret = Some(super::pm_types::TextCaret {
                    hwnd, frame: p.frame, line: (x, line_y, cx, row_h), cursor: caret_x - x,
                    face: p.font(), fg: p.fg, bg: p.own_bg.unwrap_or_else(|| p.field_color()),
                });
            }
            _ if wm.text_caret.is_some_and(|c| c.hwnd == hwnd) => wm.text_caret = None,
            _ => {}
        }
    }

    /// WC_MLE: white field, one row per line from the top (per wrapped row
    /// with `MLS_WORDWRAP`), in the text area beside its scroll bars. The
    /// view follows the caret when the selection or text changed since the
    /// last paint (see `MleState::followed`); otherwise it stays where the
    /// scroll bars, the wheel or `MLM_SETFIRSTCHAR` put it. The whole view
    /// scrolls sideways by pixels. The scroll bars are brought to the view.
    pub(super) fn paint_mle(&self, p: &Painter, hwnd: u32,
                            (x, y, cx, cy): (i32, i32, i32, i32)) {
        let face = p.font();
        let row_h = mle_row_h(face);
        let (style, buf, top, h, focused, caret_on, bars, stop) = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let focused = wm.focus_hwnd() == hwnd;
            let (in_track, overtypes) = (wm.in_tracked_frame(hwnd), wm.overtypes());
            let Some(win) = wm.get_window_mut(hwnd) else { return };
            let style = win.style;
            let [(_, _, tcx, tcy), ..] = super::pm_mle::mle_layout(style, cx, cy);
            let (view_w, rows) = (super::pm_mle::mle_view_w(tcx), rows_of(tcy, row_h));
            let buf = edit_buffer(win, true, face);
            let stop = super::pm_mle::tab_stop(win);
            let width = measure_tabbed(face, stop);
            let lines = buf.lines();
            let max = super::pm_mle::max_top(style, lines.len(), rows);
            let (mut top, mut h) = (win.top_row, win.mle.h_offset);
            let key = super::pm_mle::view_key(&buf);
            if win.mle.followed != Some(key) {
                let (caret_line, col) = buf.caret_line();
                top = pm_edit::scroll_to_row(caret_line, top, rows, lines.len());
                let caret_x = width(&buf.chars()[lines[caret_line].start..lines[caret_line].start + col]
                    .iter().collect::<String>());
                h = super::pm_mle::scroll_x_to(caret_x, h, view_w - CARET_W);
                win.mle.followed = Some(key);
            }
            // Measured only when it can matter: a scrolled view or a bar.
            let widest = if h > 0 || win.mle.hbar != 0 { mle_widest(&buf, face, stop) } else { 0 };
            top = top.min(max);
            h = h.clamp(0, (widest - view_w).max(0));
            (win.top_row, win.mle.h_offset) = (top, h);
            store_selection(win, &buf);
            let bars = (win.mle.vbar, win.mle.hbar, max, widest);
            let caret_on = CaretLook::of(focused && !win.caret_off && !in_track, overtypes);
            (style, buf, top, h, focused, caret_on, bars, stop)
        };
        let [(_, ty, tcx, tcy), vrect, hrect] = super::pm_mle::mle_layout(style, cx, cy);
        let (view_w, rows) = (super::pm_mle::mle_view_w(tcx), rows_of(tcy, row_h));
        // The scroll bars paint themselves: the field leaves them alone.
        let field = p.excluding(&[vrect, hrect].map(|(bx, by, bcx, bcy)| (x + bx, y + by, bcx, bcy)));
        self.sunken_field(&field, hwnd, (x, y, cx, cy), p.own_bg.unwrap_or_else(|| p.field_color()));
        // Where the two bars meet: the face, as beside a frame's.
        if vrect.2 > 0 && hrect.3 > 0 {
            let (bx, by) = (x + vrect.0, y + hrect.1);
            field.fill((bx, by, bx + vrect.2 - 1, by + hrect.3 - 1), p.face_color());
        }
        let text = p.clone_clipped(super::pm_mle::mle_text_clip((x, y + ty, tcx, tcy)));
        let (caret_line, col) = buf.caret_line();
        let sel = if focused { buf.selection() } else { 0..0 };
        let mut caret_at = None;
        for (i, line) in buf.lines().into_iter().enumerate().skip(top).take(rows) {
            // The part of the selection in this line, relative to its start.
            let in_line = relative(sel.start.max(line.start)..sel.end.min(line.end), line.start);
            let in_line = if in_line.start < in_line.end { in_line } else { 0..0 };
            let caret = (i == caret_line && focused).then_some(col);
            let line_y = y + ty + row_y_of(tcy, i - top, row_h);
            if let Some(caret_x) = draw_edit_line(&text, (x + CONTROL_TEXT_INSET - h, line_y),
                                                  view_w + h, &buf.chars()[line], in_line, caret, caret_on,
                                                  (y + ty + 1, y + ty + tcy - 1), (stop, row_h)) {
                caret_at = Some((line_y, caret_x));
            }
        }
        self.note_text_caret(p, hwnd, (x, caret_at.map_or(y, |c| c.0), cx, row_h), caret_at.map(|c| c.1));
        let (vbar, hbar, max, widest) = bars;
        let mut wm = self.shared.window_mgr.lock_or_recover();
        if vbar != 0 {
            wm.sync_mle_bar(vbar, top as i32, max as i32, (rows as i32, (max + rows) as i32));
        }
        if hbar != 0 {
            wm.sync_mle_bar(hbar, h, (widest - view_w).max(0), (view_w, widest.max(view_w)));
        }
    }

    /// WC_LISTBOX: white field, one row per item from the first visible item;
    /// selected items are drawn highlighted and the cursor item has a dashed
    /// focus mark (the one of check boxes) while the list has the focus.
    /// The items of an `LS_OWNERDRAW` list are left to its owner: each
    /// visible item gets a `WM_DRAWITEM` (`pm_owner.rs`).
    pub(super) fn paint_listbox(&self, p: &Painter, hwnd: u32,
                                (x, y, cx, cy): (i32, i32, i32, i32)) {
        let (count, top_row, rows, drawn, owner_draw) = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            wm.sync_list_bar(hwnd);
            let Some(win) = wm.get_window(hwnd) else { return };
            (win.listbox_items.len(), win.top_row, wm.list_rows(win), wm.list_rows_drawn(win), win.style & LS_OWNERDRAW != 0)
        };
        let top = listbox_top(top_row, count, rows);
        self.sunken_field(p, hwnd, (x, y, cx, cy), p.own_bg.unwrap_or_else(|| p.field_color()));
        let visible = top..(top + drawn).min(count);
        if owner_draw {
            self.queue_list_item_draws(hwnd, visible);
            return;
        }
        for i in visible {
            self.paint_list_item(p, hwnd, i, (x, y, cx, cy));
        }
    }

    /// Draw item `index` of list box `hwnd` (at `(x, y, cx, cy)` in its
    /// frame's surface) the default way: its row background, the selection
    /// highlight, the focus mark of the cursor item and the item's text,
    /// centred in rows taller than the font. Nothing for an item out of view.
    pub(super) fn paint_list_item(&self, p: &Painter, hwnd: u32, index: usize,
                                  (x, y, cx, cy): (i32, i32, i32, i32)) {
        let (item, selected, cursor, focused, row_h, top, area, sideways, rows) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let Some(win) = wm.get_window(hwnd) else { return };
            let Some(item) = win.listbox_items.get(index) else { return };
            let row_h = list_row_h(&wm, win);
            let top = listbox_top(win.top_row, win.listbox_items.len(), wm.list_rows(win));
            (item.clone(), win.listbox_sel.is_selected(index), win.listbox_sel.cursor() == Some(index),
             wm.focus_hwnd() == hwnd, row_h, top, wm.list_area(win), win.list_view.offset, wm.list_rows_drawn(win))
        };
        let Some(row) = index.checked_sub(top).filter(|&r| r < rows) else { return };
        // A part of a row, or of an item, ends at the border.
        let p = &p.clone_clipped((x + area.0, y + area.1, area.2, area.3));
        let row_y = y + row_y_of(cy, row, row_h);
        // Inside the sunken border's two rings (ADR-0140 addendum).
        let rect = (x + 2, row_y, x + cx - 2, row_y + row_h - 1);
        if selected {
            p.fill(rect, p.hilite_bg);
        } else {
            self.fill_background(p, hwnd, rect, p.own_bg.unwrap_or_else(|| p.field_color()), true);
        }
        // The focused list marks its cursor item, in white on a selected row.
        if focused && cursor {
            let color = if selected { p.hilite_fg } else { CONTROL_EMPHASIS_COLOR };
            super::pm_button::focus_mark(p, (x + 2, row_y, x + cx - 3, row_y + row_h - 1), color);
        }
        let label = font::fit_text(&item, cx - 2 * CONTROL_TEXT_INSET + sideways, p.font());
        if !label.is_empty() {
            p.text(x + CONTROL_TEXT_INSET - sideways, row_y + (row_h - CONTROL_LINE_H).max(0) / 2, label,
                   if selected { p.hilite_fg } else { p.fg });
        }
    }

    /// The rectangle of visible item `index` of list box `hwnd`, relative to
    /// the list box, as `RECTL` (left, bottom, right, top; right and top
    /// exclusive). `None` when the item is not in view.
    pub(super) fn list_item_rect(&self, hwnd: u32, index: usize) -> Option<(i32, i32, i32, i32)> {
        let wm = self.shared.window_mgr.lock_or_recover();
        let win = wm.get_window(hwnd)?;
        let row_h = list_row_h(&wm, win);
        let top = listbox_top(win.top_row, win.listbox_items.len(), wm.list_rows(win));
        let row = index.checked_sub(top).filter(|&r| r < wm.list_rows_drawn(win) && index < win.listbox_items.len())?;
        let y = row_y_of(win.cy, row, row_h);
        // A list that scrolls sideways: the whole item, seen or not.
        let left = 1 - win.list_view.offset;
        Some((left, y, (win.cx - 1).max(left.saturating_add(win.list_view.item_width)), y + row_h))
    }

    /// What of [`Self::list_item_rect`] is seen: inside the border, and
    /// above a scroll bar.
    pub(super) fn list_item_shown(&self, hwnd: u32, index: usize) -> Option<(i32, i32, i32, i32)> {
        let (l, b, r, t) = self.list_item_rect(hwnd, index)?;
        let wm = self.shared.window_mgr.lock_or_recover();
        let w = wm.get_window(hwnd)?;
        let seen = (l.max(1), b.max(wm.list_area(w).1), r.min(w.cx - 1), t.min(w.cy - 1));
        (seen.0 < seen.2 && seen.1 < seen.3).then_some(seen)
    }

    // ── Input ────────────────────────────────────────────────────────────────

    /// WM_BUTTON1DOWN on an entry field, MLE or list box: take the keyboard
    /// focus, then place the caret at / select the item under the pointer.
    /// `mp1` holds the pointer position relative to the control; with Shift
    /// held (`KC_SHIFT` in `fsInp`, the high word of `mp2`) an edit
    /// control's selection is extended to the pointer instead.
    pub(super) fn control_button_down(&self, hwnd: u32, class: &str, cy: i32, mp1: u32, mp2: u32) -> ApiResult {
        let (local_x, local_y) = mouse_pos(mp1);
        if class == CLASS_MLE && self.mle_discards_input(hwnd, true) { return ApiResult::Normal(1); }
        self.show_caret(hwnd);
        let extend = (mp2 >> 16) & KC_SHIFT != 0;
        let old_focus = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            match wm.get_window(hwnd) {
                Some(w) if w.style & WS_DISABLED == 0 => {}
                _ => return ApiResult::Normal(0),
            }
            wm.set_focus(hwnd)
        };
        if old_focus != hwnd {
            self.repaint_control(old_focus);
        }

        match class {
            CLASS_LISTBOX => {
                let item = {
                    let wm = self.shared.window_mgr.lock_or_recover();
                    wm.get_window(hwnd).and_then(|w| list_item_at(&wm, w, local_y))
                };
                if let Some(item) = item {
                    let ctrl = (mp2 >> 16) & KC_CTRL != 0;
                    self.listbox_update(hwnd, Some(item), |s, mode| s.click(item, mode, extend, ctrl));
                }
            }
            _ => {
                let multiline = class == CLASS_MLE;
                let mut wm = self.shared.window_mgr.lock_or_recover();
                let face = self.control_face(&wm, hwnd);
                if let Some(win) = wm.get_window_mut(hwnd) {
                    let (line_before, _) = edit_buffer(win, multiline, face).caret_line();
                    let pos = edit_pos_at(win, multiline, face, cy, (local_x, local_y));
                    let mut buf = edit_buffer(win, multiline, face);
                    if extend { buf.extend_to(pos) } else { buf.set_caret(pos) }
                    store_selection(win, &buf);
                    if buf.caret_line().0 != line_before {
                        win.edit_scroll = 0;
                    }
                }
                drop(wm);
                self.field_moved(hwnd);
            }
        }
        // Held until released: dragging extends the selection.
        {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            wm.pressed_control = hwnd;
            wm.drag_pointer = (local_x, local_y);
        }
        self.repaint_control(hwnd);
        // The field of a CBS_DROPDOWNLIST drops its list (pm_combo.rs).
        self.combo_part_pressed(hwnd);
        ApiResult::Normal(1)
    }

    /// WM_BUTTON1DBLCLK on a list box: the second press of a double click
    /// selects like a press, then tells the owner `LN_ENTER` when an item is
    /// under the pointer.
    pub(super) fn listbox_double_click(&self, hwnd: u32, cy: i32, mp1: u32, mp2: u32) -> ApiResult {
        let result = self.control_button_down(hwnd, CLASS_LISTBOX, cy, mp1, mp2);
        let on_item = {
            let wm = self.shared.window_mgr.lock_or_recover();
            wm.get_window(hwnd).is_some_and(|w| list_item_at(&wm, w, mouse_pos(mp1).1).is_some())
        };
        if matches!(result, ApiResult::Normal(1)) && on_item {
            self.notify_owner(hwnd, LN_ENTER, hwnd);
        }
        result
    }

    /// WM_MOUSEMOVE on an entry field, MLE or list box held with button 1:
    /// extend the selection to the pointer / select the item under it.
    pub(super) fn control_mouse_move(&self, hwnd: u32, class: &str, cy: i32, mp1: u32) -> ApiResult {
        let (local_x, local_y) = mouse_pos(mp1);
        {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            if wm.pressed_control != hwnd {
                return ApiResult::Normal(0);
            }
            wm.drag_pointer = (local_x, local_y);
        }
        if class == CLASS_LISTBOX {
            // Dragging above or below the list scrolls it an item at a time.
            let item = {
                let wm = self.shared.window_mgr.lock_or_recover();
                wm.get_window(hwnd).and_then(|w| {
                    let count = w.listbox_items.len();
                    let h = list_row_h(&wm, w);
                    let top = listbox_top(w.top_row, count, wm.list_rows(w));
                    let last = count.checked_sub(1)?;
                    Some(row_under_pointer_of(top, cy, local_y, h).unwrap_or(0).min(last))
                })
            };
            if let Some(item) = item {
                self.listbox_update(hwnd, Some(item), |s, mode| s.drag_to(item, mode));
            }
            return ApiResult::Normal(1);
        }
        let multiline = class == CLASS_MLE;
        if multiline && self.mle_discards_input(hwnd, false) { return ApiResult::Normal(1); }
        let changed = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let face = self.control_face(&wm, hwnd);
            let Some(win) = wm.get_window_mut(hwnd) else { return ApiResult::Normal(0) };
            let pos = edit_pos_at(win, multiline, face, cy, (local_x, local_y));
            let mut buf = edit_buffer(win, multiline, face);
            let before = buf.caret();
            buf.extend_to(pos);
            store_selection(win, &buf);
            buf.caret() != before
        };
        if changed {
            self.field_moved(hwnd);
            self.repaint_control(hwnd);
        }
        ApiResult::Normal(1)
    }

    /// WM_TIMER(TID_SCROLL) on an entry field, MLE or list box: while it is
    /// held with button 1 and the pointer rests outside it, scroll on as if
    /// the pointer had moved to where it last was (a row per tick).
    pub(super) fn control_drag_scroll(&self, hwnd: u32, class: &str, cy: i32) -> ApiResult {
        let ((x, y), cx) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            match wm.get_window(hwnd) {
                Some(w) if wm.pressed_control == hwnd => (wm.drag_pointer, w.cx),
                _ => return ApiResult::Normal(0),
            }
        };
        if (0..cx).contains(&x) && (0..cy).contains(&y) {
            return ApiResult::Normal(0);
        }
        self.control_mouse_move(hwnd, class, cy, (x as u32 & 0xFFFF) | ((y as u32 & 0xFFFF) << 16))
    }

    /// WM_BUTTON1UP on an entry field, MLE or list box: let go of it.
    pub(super) fn control_button_up(&self, hwnd: u32) -> ApiResult {
        {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            if wm.pressed_control != hwnd {
                return ApiResult::Normal(1);
            }
            wm.pressed_control = 0;
        }
        // An item picked in a dropped combination box list closes it.
        self.combo_part_released(hwnd);
        ApiResult::Normal(1)
    }

    /// WM_BUTTON1DOWN on a button: hold it down and take the focus (unless
    /// `BS_NOPOINTERFOCUS`). The release comes back to it even when the
    /// pointer has left it. `twice`: the second press of a double click.
    pub(super) fn button_down(&self, hwnd: u32, twice: bool) -> ApiResult {
        let take_focus = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let Some(style) = wm.get_window(hwnd).map(|w| w.style) else { return ApiResult::Normal(0) };
            if style & WS_DISABLED != 0 {
                return ApiResult::Normal(0);
            }
            wm.pressed_control = hwnd;
            if let Some(w) = wm.get_window_mut(hwnd) {
                w.control_state.remove(&super::pm_button::PRESSED_TWICE_KEY);
                if twice && super::pm_button::hears_double_clicks(style) {
                    w.control_state.insert(super::pm_button::PRESSED_TWICE_KEY, 1);
                }
            }
            style & BS_NOPOINTERFOCUS == 0
        };
        if take_focus {
            self.set_focus_window(hwnd);
        }
        self.repaint_control(hwnd);
        ApiResult::Normal(1)
    }

    /// WM_BUTTON1UP on a button: pop it up; released over the button (`mp1`
    /// = pointer position relative to it) it is clicked.
    pub(super) fn button_up(&self, hwnd: u32, cx: i32, cy: i32, mp1: u32) -> ApiResult {
        {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            // Another control held down stays so.
            if wm.pressed_control != hwnd { return ApiResult::Normal(0); }
            wm.pressed_control = 0;
        }
        self.repaint_control(hwnd);
        let (lx, ly) = mouse_pos(mp1);
        if (0..cx).contains(&lx) && (0..cy).contains(&ly) {
            return self.click_button_result(hwnd, true, 1);
        }
        if let Some(w) = self.shared.window_mgr.lock_or_recover().get_window_mut(hwnd) {
            w.control_state.remove(&super::pm_button::PRESSED_TWICE_KEY);
        }
        ApiResult::Normal(1)
    }

    /// WM_CHAR on a button: Space clicks it; other keys go to its owner.
    pub(super) fn button_char(&self, hwnd: u32, mp1: u32, mp2: u32) -> ApiResult {
        let fs = mp1 & 0xFFFF;
        let plain = fs & (KC_CTRL | KC_ALT) == 0;
        let space_key = fs & KC_VIRTUALKEY != 0 && mp2 >> WM_CHAR_VKEY_SHIFT == VK_SPACE;
        // The typed space arrives again as a character-only message.
        let space_char = fs & KEY_EVENT_KINDS == KC_CHAR && mp2 & 0xFFFF == b' ' as u32;
        if plain && (space_key || space_char) {
            if space_key && fs & KC_KEYUP == 0 {
                return self.click_button_result(hwnd, false, 1);
            }
            return ApiResult::Normal(1);
        }
        let owner = self.shared.window_mgr.lock_or_recover().notify_target(hwnd);
        if owner != 0 && owner != hwnd {
            self.post_control_message(owner, WM_CHAR, mp1, mp2);
        }
        ApiResult::Normal(0)
    }

    /// WM_TIMER(TID_CURSOR) on an entry field or MLE: the next phase of the
    /// caret blink. Only the focus window blinks; any other has its caret
    /// on for when it gets the focus.
    pub(super) fn edit_caret_blink(&self, hwnd: u32) -> ApiResult {
        {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let focused = wm.focus_hwnd() == hwnd;
            let Some(win) = wm.get_window_mut(hwnd) else { return ApiResult::Normal(0) };
            win.caret_off = focused && !win.caret_off;
        }
        self.repaint_control(hwnd);
        ApiResult::Normal(0)
    }

    /// Keyboard or mouse input on a text control: its caret shows at once.
    fn show_caret(&self, hwnd: u32) {
        if let Some(w) = self.shared.window_mgr.lock_or_recover().get_window_mut(hwnd) {
            w.caret_off = false;
        }
    }

    /// WM_CHAR on an entry field, MLE or list box. Keys the control does not
    /// use are passed on to its owner, as PM controls do.
    pub(super) fn control_char(&self, hwnd: u32, class: &str, mp1: u32, mp2: u32) -> ApiResult {
        // Paste by its key: a text a window of this program promised is
        // asked for first, then the key comes again.
        let pastes = clipboard_key(class, mp1, mp2) == Some(ClipboardCmd::Paste) && mp1 & KC_KEYUP == 0;
        let paste = match pastes.then(|| self.clip_paste()) {
            Some(Paste::Text(text)) => text,
            Some(Paste::Ask { owner }) => return self.clip_ask(owner, (hwnd, WM_CHAR, mp1, mp2)),
            None => String::new(),
        };
        let handled = self.control_char_once(hwnd, class, (mp1, mp2), &paste);
        match self.take_overflow(hwnd) {
            Some(over) => self.overflow_notice(hwnd, over, WM_CHAR, (mp1, mp2)),
            None => ApiResult::Normal(handled as u32),
        }
    }

    /// The overflow the last key or paste into field `hwnd` was refused for.
    pub(super) fn take_overflow(&self, hwnd: u32) -> Option<(u32, u32)> {
        self.shared.window_mgr.lock_or_recover().get_window_mut(hwnd).and_then(|w| w.mle.overflow.take())
    }

    /// Tell the owner of MLE or entry field `hwnd` that the message `msg`
    /// (a key, `EM_PASTE`) was refused for overflowing its format rectangle
    /// or text limit (`code`, and mp2 `pels`): sent to its procedure, and
    /// when it answers TRUE (having made room, the PM Reference) the
    /// message is done again (`overflow_answered`). An owner without a
    /// procedure, a call from no guest thread, or a message that is a step
    /// of a chain already has it told without that.
    pub(super) fn overflow_notice(&self, hwnd: u32, (code, pels): (u32, u32), msg: u32, (mp1, mp2): (u32, u32)) -> ApiResult {
        use super::pm_hook::{CallChain, CallStep, ChainThen};
        let (target, typed) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let owner = wm.notify_target(hwnd);
            let (id, typed) = wm.get_window(hwnd).map_or((0, None), |w| (w.id, w.mle.typed));
            (wm.get_window(owner).filter(|_| owner != hwnd).map(|o| (owner, o.pfn_wp, id)), typed.filter(|_| msg == WM_CHAR))
        };
        match (target, super::interrupt::current_vcpu()) {
            (Some((owner, pfn, id)), Some(tid)) if pfn != 0 && !super::pm_dialog::in_builtin_step() => {
                let step = CallStep::send(pfn, owner, WM_CONTROL, (code << 16) | (id & 0xFFFF), pels);
                self.start_chain(CallChain::new(tid, vec![step], false, ChainThen::EditOverflow { hwnd, msg, mp1, mp2, typed }))
            }
            _ => {
                self.notify_owner(hwnd, code, pels);
                ApiResult::Normal(u32::from(msg == WM_CHAR))
            }
        }
    }

    /// The owner of field `hwnd` answered an overflow notification (`last`):
    /// TRUE does the refused message again; should it overflow once
    /// more, it is refused without another notification. `typed`: the
    /// character of a key whose bytes came one by one.
    pub(crate) fn overflow_answered(&self, hwnd: u32, msg: u32, (mp1, mp2): (u32, u32), typed: Option<char>, last: u32)
                                    -> super::pm_hook::ChainEnd {
        let mut result = u32::from(msg == WM_CHAR);
        let class = self.shared.window_mgr.lock_or_recover().get_window(hwnd).map(|w| w.class_name.clone())
            .filter(|c| is_edit_control(c));
        if let Some(class) = class.filter(|_| last != 0) {
            let pastes = msg != WM_CHAR || clipboard_key(&class, mp1, mp2) == Some(ClipboardCmd::Paste);
            let paste = match pastes.then(|| self.clip_paste()) {
                Some(Paste::Text(text)) => text,
                _ => String::new(),
            };
            if let Some(ch) = typed {
                self.edit_key(hwnd, class == CLASS_MLE, EditKey::Char(ch), false, false);
            } else if msg == WM_CHAR {
                self.control_char_once(hwnd, &class, (mp1, mp2), &paste);
            } else {
                result = self.edit_clipboard(hwnd, class == CLASS_MLE, ClipboardCmd::Paste, false, &paste).is_some() as u32;
            }
            self.take_overflow(hwnd);
        }
        super::pm_hook::ChainEnd::Return(result)
    }

    /// [`Self::control_char`] without the overflow notification: whether
    /// the control took the key.
    fn control_char_once(&self, hwnd: u32, class: &str, (mp1, mp2): (u32, u32), paste: &str) -> bool {
        if class == CLASS_MLE && self.mle_discards_input(hwnd, mp1 & KC_KEYUP == 0) { return true; }
        self.show_caret(hwnd);
        // Characters arrive in the codepage of the control's message queue.
        let codepage = self.window_codepage(hwnd);
        let enabled = self.shared.window_mgr.lock_or_recover()
            .get_window(hwnd).is_some_and(|w| w.style & WS_DISABLED == 0);
        let handled = enabled && if let Some(cmd) = clipboard_key(class, mp1, mp2) {
            // CUA clipboard keys; the release of the chord is swallowed too.
            if mp1 & KC_KEYUP == 0 {
                self.edit_clipboard(hwnd, class == CLASS_MLE, cmd, true, &self.spin_takes(hwnd, paste));
            }
            true
        } else if class != CLASS_LISTBOX && super::pm_fieldtext::is_insert_key(mp1, mp2) {
            if mp1 & KC_KEYUP == 0 { self.insert_key(hwnd, class == CLASS_MLE); }
            true
        } else if let Some(page) = super::pm_mle::side_page_key(class, mp1, mp2) {
            if mp1 & KC_KEYUP == 0 { self.mle_scroll(hwnd, WM_HSCROLL, page << 16); }
            true
        } else if class == CLASS_MLE && is_plain_tab(mp1, mp2) && !self.mle_ignores_tab(hwnd) {
            // Tab goes into the text of an MLE without MLS_IGNORETAB; with
            // it the key goes on to the owner (PM Reference).
            self.edit_key(hwnd, true, EditKey::Tab, false, mp1 & KC_KEYUP != 0)
        } else if class == CLASS_LISTBOX && mp1 & KC_VIRTUALKEY != 0
            && mp2 >> WM_CHAR_VKEY_SHIFT == VK_SPACE {
            self.listbox_space(hwnd, mp1 & KC_KEYUP != 0)
        } else if let Some(typed) = self.typed_utf8(hwnd, codepage, mp1, mp2) {
            // A byte of a UTF-8 character (codepage 1208): taken; the
            // character goes in once its last byte came.
            match typed {
                Some(ch) if class == CLASS_LISTBOX => self.listbox_key(hwnd, EditKey::Char(ch), false, false),
                Some(ch) => self.edit_key(hwnd, class == CLASS_MLE, EditKey::Char(ch), false, false),
                None => true,
            }
        } else { match pm_edit::key_from_wm_char(mp1, mp2, codepage) {
            Some((key, key_up)) if class == CLASS_LISTBOX => {
                self.listbox_key(hwnd, key, mp1 & KC_SHIFT != 0, key_up)
            }
            // Shift with a movement key extends the selection.
            Some((key, key_up)) => self.edit_key(hwnd, class == CLASS_MLE, key, mp1 & KC_SHIFT != 0, key_up),
            // The bare press/release of a printable key (its character
            // arrives separately as a character-only WM_CHAR) belongs to the
            // edit control too; it must not leak to the owner as a keystroke.
            None => class != CLASS_LISTBOX && mp1 & KEY_EVENT_KINDS == 0,
        } };
        if !handled {
            let owner = self.shared.window_mgr.lock_or_recover().notify_target(hwnd);
            if owner != 0 && owner != hwnd {
                self.post_control_message(owner, WM_CHAR, mp1, mp2);
            }
        }
        handled
    }

    /// A `WM_CHAR` carrying a byte of a UTF-8 character above ASCII, in
    /// codepage 1208 (ADR-0184 step 5): `Some(Some(ch))` when it completes
    /// character `ch`, `Some(None)` when more are to come (or it was no
    /// character), `None` for any other message — which drops a character
    /// left unfinished.
    fn typed_utf8(&self, hwnd: u32, codepage: u32, mp1: u32, mp2: u32) -> Option<Option<char>> {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let win = wm.get_window_mut(hwnd)?;
        let byte = (mp2 & 0xFFFF) as u8;
        let char_byte = codepage == super::codepage::CP_UTF8 && mp1 & KC_CHAR != 0
            && mp1 & (KC_KEYUP | KC_CTRL | KC_ALT | KC_VIRTUALKEY) == 0 && mp2 & 0xFF00 == 0 && byte >= 0x80;
        if !char_byte {
            win.typed_utf8.flush();
            win.mle.typed = None;
            return None;
        }
        let ch = win.typed_utf8.feed(byte).ch;
        win.mle.typed = ch.filter(|&c| c != char::REPLACEMENT_CHARACTER);
        Some(win.mle.typed)
    }

    /// Whether MLE `hwnd` has `MLS_IGNORETAB`.
    fn mle_ignores_tab(&self, hwnd: u32) -> bool {
        self.shared.window_mgr.lock_or_recover().get_window(hwnd).is_none_or(|w| w.style & MLS_IGNORETAB != 0)
    }

    /// Cut, copy, paste or clear in an entry field / MLE. Copied text goes to
    /// the PM clipboard (`CF_TEXT`) and the host clipboard; pasted text comes
    /// from it (`paste`). The owner is notified when the text changed. Returns
    /// the text copied, deleted or put in; `None` when nothing was done. A
    /// read-only control refuses its user (`by_key`), not the program (the
    /// PM Reference: "the insertion interface is still functional").
    pub(super) fn edit_clipboard(&self, hwnd: u32, multiline: bool, cmd: ClipboardCmd, by_key: bool, paste: &str) -> Option<String> {
        let cp = self.window_codepage(hwnd);
        let style = self.shared.window_mgr.lock_or_recover().get_window(hwnd)?.style;
        let paste = &if multiline { super::pm_mle::joined(paste) } else { super::pm_fieldtext::taken(style, paste, cp) };
        // An empty clipboard, or one with nothing for the field, replaces
        // nothing.
        if cmd == ClipboardCmd::Paste && paste.is_empty() { return None; }
        // What is copied goes out first: a Cut that fails takes nothing.
        let copied = match self.text_to_copy(hwnd, multiline, cmd, by_key) {
            Some(text) => match self.clip_copy(&if multiline { super::pm_mle::broken(&text) } else { text.clone() }) {
                Ok(()) => Some(text),
                Err(why) => {
                    if multiline { self.notify_owner(hwnd, MLN_CLPBDFAIL, why); }
                    return None;
                }
            },
            None => None,
        };
        let (saved, before) = if multiline { self.mle_before_change(hwnd) } else { (None, (0, 0)) };
        let (mut over_limit, mut too_long) = (0, false);
        let moved;
        let changed = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let face = self.control_face(&wm, hwnd);
            let win = wm.get_window_mut(hwnd)?;
            if by_key && is_read_only(win) && cmd != ClipboardCmd::Copy { return None; }
            let mut buf = edit_buffer(win, multiline, face);
            let selected = buf.selected_text();
            let before = super::pm_mle::Snapshot::of(win);
            let mut changed = match cmd {
                ClipboardCmd::Cut | ClipboardCmd::Clear => buf.delete_selection(),
                ClipboardCmd::Paste => buf.replace_selection(paste),
                ClipboardCmd::Copy => false,
            };
            // The text limit holds for pasting too: an MLE's owner hears
            // by how much (MLN_TEXTOVERFLOW for Shift+Ins, MLN_OVERFLOW for
            // MLM_PASTE), an entry field's EN_OVERFLOW.
            let (len, old) = limit_used(win, multiline, &buf, cp);
            if changed && win.text_limit > 0 && len > win.text_limit && len > old {
                over_limit = len - win.text_limit;
                changed = false;
                buf = edit_buffer(win, multiline, face);
            }
            if changed && multiline && buf.chars().len() > super::pm_mle::MAX_MLE_CHARS {
                (changed, too_long) = (false, true);
                buf = edit_buffer(win, multiline, face);
            }
            if changed {
                win.text = buf.text();
                let op = match cmd { ClipboardCmd::Cut => MLM_CUT, ClipboardCmd::Paste => MLM_PASTE, _ => MLM_CLEAR };
                win.mle.changed(before, op, false);
            }
            store_selection(win, &buf);
            moved = match cmd {
                ClipboardCmd::Copy => copied,
                ClipboardCmd::Cut => changed.then_some(selected),
                // Nothing selected is nothing left of it.
                ClipboardCmd::Clear => Some(selected),
                ClipboardCmd::Paste => (over_limit == 0 && !too_long).then(|| paste.to_string()),
            };
            changed
        };
        if too_long { self.notify_owner(hwnd, MLN_MEMERROR, 0); }
        if over_limit > 0 {
            if by_key || !multiline {
                if let Some(w) = self.shared.window_mgr.lock_or_recover().get_window_mut(hwnd) {
                    w.mle.overflow = Some(if multiline { (MLN_TEXTOVERFLOW, over_limit as u32) } else { (EN_OVERFLOW, hwnd) });
                }
            } else {
                self.mle_overflow_message(hwnd, MLFETL_TEXTBYTES, over_limit as u32, (0, 0));
            }
        }
        // A cut or paste taking the text past the format rectangle's
        // limits is refused: a key's like typing (MLN_PIX*OVERFLOW), a
        // message's with MLN_OVERFLOW (MLFEFR_TEXT).
        if changed && let Some(saved) = saved {
            if by_key {
                let after = self.mle_overflow_now(hwnd);
                if after.0 > before.0 || after.1 > before.1 {
                    let over = if after.1 > before.1 { (MLN_PIXVERTOVERFLOW, after.1) } else { (MLN_PIXHORZOVERFLOW, after.0) };
                    if let Some(w) = self.shared.window_mgr.lock_or_recover().get_window_mut(hwnd) {
                        saved.restore(w);
                        w.mle.overflow = Some((over.0, over.1 as u32));
                    }
                    return moved;
                }
            } else if !self.mle_change_fits(hwnd, saved, before, MLFEFR_TEXT) {
                return None;
            }
        }
        if changed {
            self.field_moved(hwnd);
            if multiline { self.mle_changed(hwnd); } else {
                self.repaint_control(hwnd);
                self.notify_owner(hwnd, EN_CHANGE, hwnd);
            }
        }
        moved
    }

    /// The text `cmd` puts on the clipboard from field `hwnd`: its
    /// selection, unless there is none. A password's characters do not leave
    /// it (Warpine's choice): Cut deletes them, Copy does nothing. `by_key`:
    /// the user's Cut, which a read-only field refuses.
    fn text_to_copy(&self, hwnd: u32, multiline: bool, cmd: ClipboardCmd, by_key: bool) -> Option<String> {
        if !matches!(cmd, ClipboardCmd::Cut | ClipboardCmd::Copy) { return None; }
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let face = self.control_face(&wm, hwnd);
        let win = wm.get_window_mut(hwnd)?;
        if unreadable(win) || (by_key && is_read_only(win) && cmd == ClipboardCmd::Cut) { return None; }
        Some(edit_buffer(win, multiline, face).selected_text()).filter(|t| !t.is_empty())
    }

    /// EM_SETSEL (mp1 = MPFROM2SHORT(first, last)) / MLM_SETSEL (mp1 =
    /// anchor, mp2 = cursor): set the selection of an entry field / MLE;
    /// positions are characters, clamped to the text. Returns TRUE.
    pub(super) fn edit_set_selection(&self, hwnd: u32, multiline: bool, anchor: usize, caret: usize) -> ApiResult {
        {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let face = self.control_face(&wm, hwnd);
            let Some(win) = wm.get_window_mut(hwnd) else { return ApiResult::Normal(0) };
            let mut buf = edit_buffer(win, multiline, face);
            buf.set_selection(anchor, caret);
            store_selection(win, &buf);
        }
        self.field_moved(hwnd);
        self.repaint_control(hwnd);
        ApiResult::Normal(1)
    }

    /// The selection of an entry field / MLE as `(anchor, caret)`, clamped.
    pub(super) fn edit_selection(&self, hwnd: u32, multiline: bool) -> (usize, usize) {
        let wm = self.shared.window_mgr.lock_or_recover();
        let face = self.control_face(&wm, hwnd);
        wm.get_window(hwnd).map_or((0, 0), |w| {
            let buf = edit_buffer(w, multiline, face);
            (buf.anchor(), buf.caret())
        })
    }

    /// Apply an editing key to an entry field / MLE. Returns whether the key
    /// belongs to the control (its key-up is then swallowed too).
    fn edit_key(&self, hwnd: u32, multiline: bool, key: EditKey, extend: bool, key_up: bool) -> bool {
        let typed = matches!(key, EditKey::Char(_)) && !multiline;
        let cp = self.window_codepage(hwnd);
        // ES_SBCS, ES_DBCS: "the alarm sounds and the last character entered
        // is ignored".
        if let EditKey::Char(ch) = key && !multiline
            && self.shared.window_mgr.lock_or_recover().get_window(hwnd).is_some_and(|w| !super::pm_fieldtext::takes(w.style, ch, cp)) {
            if !key_up { self.sound_alarm(WA_WARNING); }
            return true;
        }
        let (changed, filled) = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let face = self.control_face(&wm, hwnd);
            let overtypes = wm.overtypes();
            let Some(win) = wm.get_window_mut(hwnd) else { return false };
            let mut buf = edit_buffer(win, multiline, face);
            if overtypes && matches!(key, EditKey::Char(_) | EditKey::Tab) { super::pm_fieldtext::overtype(&mut buf); }
            let (line_before, _) = buf.caret_line();
            let rows_before = buf.lines().len();
            let widest_before = if multiline && horizontal_limit(win).is_some() {
                mle_widest(&buf, face, super::pm_mle::tab_stop(win)) - CARET_W
            } else { 0 };
            let Some(changed) = buf.apply(key, extend, &edit_measure(win, multiline, face)) else { return false };
            if key_up {
                return true;
            }
            // A read-only control takes the key but keeps its text and
            // selection when the key would change the text.
            if changed && is_read_only(win) {
                return true;
            }
            // The format rectangle's limits: typing that would take the
            // text below it (MLFFMTRECT_LIMITVERT) or a line past its
            // width without word wrap (MLFFMTRECT_LIMITHORZ) is refused,
            // and the owner hears by how many pels (control_char).
            if let Some(over) = typing_overflow(win, &buf, face, rows_before, widest_before).filter(|_| multiline && changed) {
                win.mle.overflow = Some(over);
                return true;
            }
            // EM_SETTEXTLIMIT: typing stops at the limit, and the owner
            // hears it, an MLE's by how much (control_char).
            let (len, old) = limit_used(win, multiline, &buf, cp);
            if changed && win.text_limit > 0 && len > win.text_limit && len > old {
                win.mle.overflow = Some(if multiline {
                    (MLN_TEXTOVERFLOW, (len - win.text_limit) as u32)
                } else { (EN_OVERFLOW, hwnd) });
                return true;
            }
            let filled = !multiline && changed && super::pm_entry::fills_the_field(win, &buf, key, cp);
            if changed {
                let before = super::pm_mle::Snapshot::of(win);
                win.text = buf.text();
                win.mle.changed(before, WM_CHAR, matches!(key, EditKey::Char(_)));
            }
            store_selection(win, &buf);
            let (line_after, _) = buf.caret_line();
            if line_after != line_before {
                win.edit_scroll = 0;
            }
            // A page key scrolls the view by as many lines as the caret moved.
            if matches!(key, EditKey::PageUp | EditKey::PageDown) {
                win.top_row = if line_after > line_before {
                    win.top_row + (line_after - line_before)
                } else {
                    win.top_row.saturating_sub(line_before - line_after)
                };
            }
            (changed, filled)
        };
        // The field of a combination box: the closest item (pm_combo.rs).
        if typed && changed { self.combo_complete(hwnd); }
        self.field_moved(hwnd);
        if changed && multiline { self.mle_changed(hwnd); } else {
            self.repaint_control(hwnd);
            if changed { self.notify_owner(hwnd, EN_CHANGE, hwnd); }
        }
        if filled { self.tab_on(hwnd); }
        true
    }

    /// Up/Down/PageUp/PageDown/Home/End move the cursor of a list box (and
    /// with it the selection, see [`ListSelection::move_cursor`]; Shift
    /// extends an extended selection); a page is the visible rows, and turns
    /// the view as well (the PM Reference).
    /// Space (see [`Self::listbox_space`]) toggles the cursor item of a list
    /// that selects several items. Enter tells the owner `LN_ENTER` and is then passed on to it, so that
    /// in a dialog it still presses the default button
    /// (TODO(unverified): whether PM's list box keeps the key instead).
    fn listbox_key(&self, hwnd: u32, key: EditKey, shift: bool, key_up: bool) -> bool {
        let mode = {
            let wm = self.shared.window_mgr.lock_or_recover();
            wm.get_window(hwnd).map_or(ListMode::Single, |w| ListMode::from_style(w.style))
        };
        let space = key == EditKey::Char(' ') && mode != ListMode::Single;
        if !space && !matches!(key, EditKey::Up | EditKey::Down | EditKey::PageUp | EditKey::PageDown
                                    | EditKey::Home | EditKey::End | EditKey::Enter) {
            return false;
        }
        if key == EditKey::Enter {
            if !key_up {
                self.notify_owner(hwnd, LN_ENTER, hwnd);
            }
            return false;
        }
        if key_up {
            return true;
        }
        if space {
            // The character of a Space key whose VK_SPACE already toggled.
            return true;
        }
        let target = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let Some(win) = wm.get_window(hwnd) else { return false };
            let Some(last) = win.listbox_items.len().checked_sub(1) else { return true };
            let page = wm.list_rows(win).max(1);
            let turned = match key { EditKey::PageUp => -(page as isize), EditKey::PageDown => page as isize, _ => 0 };
            let to = match (key, win.listbox_sel.cursor()) {
                (EditKey::End, _) => last,
                (EditKey::Up, Some(sel)) => sel.saturating_sub(1),
                (EditKey::Down, Some(sel)) => (sel + 1).min(last),
                (EditKey::PageUp, Some(sel)) => sel.saturating_sub(page),
                (EditKey::PageDown, Some(sel)) => (sel + page).min(last),
                // Home, or the first Up/Down in a list without a cursor.
                _ => 0,
            };
            // A page key turns the view by a page as well.
            if turned != 0 && let Some(win) = wm.get_window_mut(hwnd) {
                let before = listbox_top(win.top_row, last + 1, page);
                win.top_row = listbox_top(win.top_row, last + 1, page).saturating_add_signed(turned).min((last + 1).saturating_sub(page));
                wm.list_turned(hwnd, before);
            }
            to
        };
        self.listbox_update(hwnd, Some(target), |s, mode| s.move_cursor(target, mode, shift));
        true
    }

    /// The Space key (`VK_SPACE`) on a list box: toggles the cursor item of a
    /// list that selects several items (its release and its character are
    /// swallowed too); a single-selection list leaves it to its owner.
    fn listbox_space(&self, hwnd: u32, key_up: bool) -> bool {
        let mode = {
            let wm = self.shared.window_mgr.lock_or_recover();
            wm.get_window(hwnd).map_or(ListMode::Single, |w| ListMode::from_style(w.style))
        };
        if mode == ListMode::Single {
            return false;
        }
        if !key_up {
            self.listbox_update(hwnd, None, |s, mode| s.toggle_cursor(mode));
        }
        true
    }

    /// Change the selection of a list box with `change` (given its mode;
    /// returns whether the selection changed), scroll item `show` into view,
    /// repaint, and notify the owner with `LN_SELECT` if the selection
    /// changed. Returns `false` when `show` is out of range (nothing is
    /// changed then) or the window is gone.
    pub(super) fn listbox_update(&self, hwnd: u32, show: Option<usize>,
                                 change: impl FnOnce(&mut ListSelection, ListMode) -> bool) -> bool {
        let changed = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let Some(rows) = wm.get_window(hwnd).map(|w| wm.list_rows(w)) else { return false };
            let Some(win) = wm.get_window_mut(hwnd) else { return false };
            let count = win.listbox_items.len();
            let before = listbox_top(win.top_row, count, rows);
            if show.is_some_and(|i| i >= count) {
                return false;
            }
            if let Some(i) = show {
                win.top_row = pm_edit::scroll_to_row(i, win.top_row, rows, count);
            }
            let changed = change(&mut win.listbox_sel, ListMode::from_style(win.style));
            wm.list_turned(hwnd, before);
            changed
        };
        // The cursor outline may have moved even when the selection did not.
        self.repaint_control(hwnd);
        if changed {
            self.notify_owner(hwnd, LN_SELECT, hwnd);
        }
        true
    }

    /// LM_SELECTITEM: mp1 = item index (`LIT_NONE` deselects all), mp2 = TRUE
    /// to select / FALSE to deselect. In a list that selects one item,
    /// selecting replaces the selection; otherwise the other items keep
    /// theirs. Returns TRUE on success.
    pub(super) fn listbox_select_item(&self, hwnd: u32, mp1: u32, mp2: u32) -> ApiResult {
        // The index is a SHORT; MPFROMSHORT(-1) and MPFROMLONG(-1) both
        // sign-extend from the low word.
        let index = mp1 as u16 as i16 as i32;
        let ok = if index == LIT_NONE {
            self.listbox_update(hwnd, None, |s, mode| s.clear(mode))
        } else if index < 0 {
            false
        } else {
            // The flag is a USHORT; "an item that is not selected is
            // deselected" is an error.
            let (item, on) = (index as usize, mp2 & 0xFFFF != 0);
            // Selecting scrolls the item into view; deselecting does not.
            let can = self.shared.window_mgr.lock_or_recover()
                .get_window(hwnd).is_some_and(|w| item < w.listbox_items.len() && (on || w.listbox_sel.is_selected(item)));
            can && self.listbox_update(hwnd, on.then_some(item), |s, mode| s.select(item, on, mode))
        };
        ApiResult::Normal(ok as u32)
    }

    /// LM_DELETEITEM: mp1 = index of the item to remove. The selection
    /// follows the items after it; a removed selected item leaves none.
    /// Returns the number of items left (the count unchanged for an index
    /// out of range).
    pub(super) fn listbox_delete_item(&self, hwnd: u32, mp1: u32) -> ApiResult {
        let index = mp1 as u16 as i16;
        let left = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let Some(win) = wm.get_window_mut(hwnd) else { return ApiResult::Normal(0) };
            let Ok(index) = usize::try_from(index) else { return ApiResult::Normal(win.listbox_items.len() as u32) };
            if index >= win.listbox_items.len() {
                return ApiResult::Normal(win.listbox_items.len() as u32);
            }
            win.listbox_items.remove(index);
            // The items' handles move with them (code review 2026-12-03:
            // a later item answered with the deleted one's handle).
            if index < win.item_handles.len() { win.item_handles.remove(index); }
            win.listbox_sel.removed(index);
            win.list_view.widest = None;
            win.listbox_items.len()
        };
        self.repaint_control(hwnd);
        ApiResult::Normal(left as u32)
    }

    /// LM_DELETEALL: remove every item. Returns TRUE.
    pub(super) fn listbox_delete_all(&self, hwnd: u32) -> ApiResult {
        {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let Some(win) = wm.get_window_mut(hwnd) else { return ApiResult::Normal(0) };
            win.listbox_items.clear();
            win.item_handles.clear();
            win.list_view.widest = None;
            win.listbox_sel = ListSelection::default();
            win.top_row = 0;
        }
        self.repaint_control(hwnd);
        ApiResult::Normal(1)
    }

    /// EM_SETREADONLY / MLM_SETREADONLY: mp1 = TRUE makes the control
    /// read-only. Returns the previous state.
    /// MLM_SETWRAP: switch word wrap on or off and repaint. Returns TRUE;
    /// FALSE when the text, wrapped the new way, would pass the format
    /// rectangle's limits (the owner is told `MLN_OVERFLOW`,
    /// `MLFEFR_WORDWRAP`).
    pub(super) fn mle_set_wrap(&self, hwnd: u32, wrap: bool) -> ApiResult {
        let (Some(saved), before) = self.mle_before_change(hwnd) else { return ApiResult::Normal(0) };
        {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let Some(win) = wm.get_window_mut(hwnd) else { return ApiResult::Normal(0) };
            if wrap { win.style |= MLS_WORDWRAP } else { win.style &= !MLS_WORDWRAP }
            win.edit_scroll = 0;
        }
        if !self.mle_change_fits(hwnd, saved, before, MLFEFR_WORDWRAP) {
            return ApiResult::Normal(0);
        }
        self.repaint_control(hwnd);
        ApiResult::Normal(1)
    }

    pub(super) fn edit_set_read_only(&self, hwnd: u32, read_only: bool) -> ApiResult {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let Some(win) = wm.get_window_mut(hwnd) else { return ApiResult::Normal(0) };
        let flag = read_only_style(&win.class_name);
        let was = win.style & flag != 0;
        if read_only { win.style |= flag } else { win.style &= !flag }
        ApiResult::Normal(was as u32)
    }

    /// The other `LM_*` messages of a list box: item text, handles,
    /// searching, the top index and the item height.
    ///
    /// * `LM_QUERYITEMTEXT`: mp1 = MPFROM2SHORT(index, cchMax), mp2 = buffer;
    ///   copies at most cchMax − 1 bytes and a NUL, returns the bytes copied.
    /// * `LM_QUERYITEMTEXTLENGTH`: mp1 = index; the text's length in bytes.
    /// * `LM_SETITEMTEXT`: mp1 = index, mp2 = text. `LM_SETITEMHANDLE`:
    ///   mp1 = index, mp2 = handle. `LM_QUERYITEMHANDLE`: mp1 = index.
    /// * `LM_SEARCHSTRING`: mp1 = MPFROM2SHORT(`LSS_*`, index to start
    ///   after or `LIT_FIRST`), mp2 = text; the first matching item after
    ///   the start, wrapping round, or `LIT_NONE`. Without `LSS_PREFIX` or
    ///   `LSS_SUBSTRING` the whole text must match; without
    ///   `LSS_CASESENSITIVE` case is ignored.
    /// * `LM_SETTOPINDEX` / `LM_QUERYTOPINDEX`: the first visible item.
    /// * `LM_SETITEMHEIGHT`: mp1 = height in pels (`LM_SETITEMWIDTH`: `pm_listscroll.rs`).
    ///
    /// An index out of range, `LSS_PREFIX` with `LSS_SUBSTRING`, and a text
    /// that cannot be read answer `LIT_ERROR` (the queries) or FALSE.
    pub(super) fn listbox_message(&self, hwnd: u32, msg: u32, mp1: u32, mp2: u32) -> ApiResult {
        let cp = self.window_codepage(hwnd);
        let index = (mp1 & 0xFFFF) as u16 as i16;
        let item = |w: &super::pm_types::OS2Window| usize::try_from(index).ok().filter(|&i| i < w.listbox_items.len());
        let err = ApiResult::Normal(LIT_ERROR as u32);
        match msg {
            LM_QUERYITEMTEXT | LM_QUERYITEMTEXTLENGTH => {
                let text = {
                    let wm = self.shared.window_mgr.lock_or_recover();
                    let Some(w) = wm.get_window(hwnd) else { return err };
                    let Some(i) = item(w) else { return err };
                    super::codepage::cp_encode(&w.listbox_items[i], cp)
                };
                if msg == LM_QUERYITEMTEXTLENGTH {
                    return ApiResult::Normal(text.len() as u32);
                }
                let max = (mp1 >> 16) as usize;
                if max == 0 || mp2 == 0 {
                    return ApiResult::Normal(0);
                }
                ApiResult::Normal(self.write_text_out(super::we_exec::message_pointer(2, mp2), max, &text, cp).unwrap_or(0))
            }
            LM_SETITEMTEXT => {
                let Some(text) = self.given_text(super::we_exec::message_pointer(2, mp2), cp) else { return ApiResult::Normal(0) };
                let ok = {
                    let mut wm = self.shared.window_mgr.lock_or_recover();
                    let Some(w) = wm.get_window_mut(hwnd) else { return ApiResult::Normal(0) };
                    match item(w) {
                        Some(i) => { (w.listbox_items[i], w.list_view.widest) = (text, None); true }
                        None => false,
                    }
                };
                if ok { self.repaint_control(hwnd); }
                ApiResult::Normal(ok as u32)
            }
            LM_SETITEMHANDLE | LM_QUERYITEMHANDLE => {
                let mut wm = self.shared.window_mgr.lock_or_recover();
                let Some(w) = wm.get_window_mut(hwnd) else { return ApiResult::Normal(0) };
                let Some(i) = item(w) else { return ApiResult::Normal(0) };
                if msg == LM_QUERYITEMHANDLE {
                    // Whole for a WE program (ADR-0214).
                    let handle = w.item_handles.get(i).copied().unwrap_or(0);
                    super::we_exec::note_whole_result(handle);
                    return ApiResult::Normal(handle as u32);
                }
                if w.item_handles.len() < w.listbox_items.len() {
                    w.item_handles.resize(w.listbox_items.len(), 0);
                }
                // The program's value as given: not a pointer Warpine
                // follows.
                w.item_handles[i] = super::we_exec::message_value(2, mp2);
                ApiResult::Normal(1)
            }
            LM_SEARCHSTRING => {
                let Some(needle) = self.given_text(super::we_exec::message_pointer(2, mp2), cp) else { return err };
                let flags = mp1 & 0xFFFF;
                // The one or the other, not both.
                if flags & (LSS_PREFIX | LSS_SUBSTRING) == LSS_PREFIX | LSS_SUBSTRING { return err; }
                let start = (mp1 >> 16) as u16 as i16;
                let wm = self.shared.window_mgr.lock_or_recover();
                let Some(w) = wm.get_window(hwnd) else { return err };
                let n = w.listbox_items.len();
                if n > 0 && i32::from(start) != LIT_FIRST && usize::try_from(start).map_or(true, |s| s >= n) { return err; }
                let found = search_items(&w.listbox_items, &needle, flags, usize::try_from(start).ok());
                ApiResult::Normal(found.map_or(LIT_NONE as u32, |i| i as u32))
            }
            LM_SETTOPINDEX => {
                let ok = {
                    let mut wm = self.shared.window_mgr.lock_or_recover();
                    let Some(rows) = wm.get_window(hwnd).map(|w| wm.list_rows(w)) else { return ApiResult::Normal(0) };
                    let Some(w) = wm.get_window_mut(hwnd) else { return ApiResult::Normal(0) };
                    let before = listbox_top(w.top_row, w.listbox_items.len(), rows);
                    let to = item(w);
                    if let Some(i) = to { w.top_row = i; }
                    wm.list_turned(hwnd, before);
                    to.is_some()
                };
                if ok { self.repaint_control(hwnd); }
                ApiResult::Normal(ok as u32)
            }
            // The wheel and fingers (it draws no scroll bar for that way).
            WM_VSCROLL => {
                let moved = {
                    let mut wm = self.shared.window_mgr.lock_or_recover();
                    let Some((hidden, page)) = wm.get_window(hwnd).map(|w| (wm.list_rows_hidden(w), wm.list_rows(w))) else {
                        return ApiResult::Normal(0)
                    };
                    let Some(w) = wm.get_window_mut(hwnd) else { return ApiResult::Normal(0) };
                    let top = w.top_row.min(hidden);
                    let next = match mp2 >> 16 {
                        SB_LINEUP => top.saturating_sub(1),
                        SB_LINEDOWN => top + 1,
                        SB_PAGEUP => top.saturating_sub(page.max(1)),
                        SB_PAGEDOWN => top + page.max(1),
                        _ => top,
                    }.min(hidden);
                    w.top_row = next;
                    wm.list_turned(hwnd, top);
                    top != next
                };
                if moved { self.repaint_control(hwnd); }
                ApiResult::Normal(0)
            }
            LM_QUERYTOPINDEX => {
                let wm = self.shared.window_mgr.lock_or_recover();
                let Some(w) = wm.get_window(hwnd) else { return ApiResult::Normal(LIT_NONE as u32) };
                if w.listbox_items.is_empty() {
                    return ApiResult::Normal(LIT_NONE as u32);
                }
                ApiResult::Normal(listbox_top(w.top_row, w.listbox_items.len(), wm.list_rows(w)) as u32)
            }
            LM_SETITEMHEIGHT => {
                let h = (mp1 as i32).clamp(0, super::pm_owner::MAX_ITEM_HEIGHT);
                if h == 0 { return ApiResult::Normal(0); }
                if let Some(w) = self.shared.window_mgr.lock_or_recover().get_window_mut(hwnd) {
                    w.item_height = h;
                }
                self.repaint_control(hwnd);
                ApiResult::Normal(1)
            }
            _ => ApiResult::Normal(0),
        }
    }

    /// LM_QUERYSELECTION: mp1 = index to search after (`LIT_FIRST` = from the
    /// top; `LIT_CURSOR` asks for the cursor item instead). Returns the
    /// index of the next selected item, or `LIT_NONE`. "If the list box only
    /// allows a single selection, this parameter is ignored."
    pub(super) fn listbox_query_selection(&self, hwnd: u32, mp1: u32) -> ApiResult {
        let after = mp1 as u16 as i16 as i32;
        let wm = self.shared.window_mgr.lock_or_recover();
        let Some((sel, mode)) = wm.get_window(hwnd).map(|w| (&w.listbox_sel, ListMode::from_style(w.style))) else {
            return ApiResult::Normal(LIT_NONE as u32);
        };
        let found = match after {
            _ if mode == ListMode::Single => sel.next_after(None),
            LIT_CURSOR => sel.cursor(),
            a if a < 0 => sel.next_after(None),
            a => sel.next_after(Some(a as usize)),
        };
        ApiResult::Normal(found.map_or(LIT_NONE as u32, |i| i as u32))
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    const FRAME_CX: i32 = 640;
    const FRAME_CY: i32 = 480;
    /// Codepage of the fixture's message queue.
    const FIXTURE_CP: u32 = 850;

    /// Width of text in the face the fixture's controls draw in.
    fn system_width(s: &str) -> i32 {
        measure_in(system_font(FIXTURE_CP))(s)
    }

    pub(in crate::loader) struct Fixture {
        pub(in crate::loader) loader: Loader,
        pub(in crate::loader) client: u32,
        hmq: u32,
        frame: u32,
    }

    /// Round eight P3: a subclassed control is repainted through its queue
    /// (a WM_PAINT its subclass gets), a plain one on the spot; the
    /// built-in procedure's paint leaves nothing to paint.
    #[test]
    fn a_subclassed_control_is_repainted_through_its_subclass() {
        let f = fixture();
        let label = f.add("WC_STATIC", 7, (10, 10, 60, 20), "Label");
        let queued = |h: u32| {
            let mq = f.loader.shared.window_mgr.lock_or_recover().get_mq(f.hmq).unwrap();
            mq.lock_or_recover().messages.iter().filter(|m| m.hwnd == h && m.msg == WM_PAINT).count()
        };
        assert!(f.loader.repaint_control(label));
        assert_eq!(queued(label), 0, "plain: painted on the spot");
        f.with(label, |w| w.pfn_wp = 0x5500);
        assert!(f.loader.repaint_control(label));
        assert_eq!(queued(label), 1, "subclassed: a WM_PAINT for its subclass");
        assert!(!f.loader.shared.window_mgr.lock_or_recover().update_region(label).is_empty());
        // The subclass passes it on to WrpBuiltinWindowProc.
        let _ = f.loader.wrp_builtin_window_proc(label, WM_PAINT, 0, 0);
        assert!(f.loader.shared.window_mgr.lock_or_recover().update_region(label).is_empty(), "validated");
        assert!(!f.loader.repaint_control(f.client), "no built-in control");
    }

    /// A std window (frame + client with a guest window procedure) whose
    /// surface records what the controls draw.
    pub(in crate::loader) fn fixture() -> Fixture {
        let loader = Loader::new_mock();
        let (client, hmq, frame) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(FIXTURE_CP);
            wm.tid_to_hmq.insert(0, hmq);
            wm.register_class("App".into(), 0x1234, 0);
            let frame = wm.create_window("App".into(), 0, hmq);
            let client = wm.create_window("App".into(), frame, hmq);
            wm.frame_to_client.insert(frame, client);
            for h in [frame, client] {
                let w = wm.get_window_mut(h).unwrap();
                (w.cx, w.cy, w.visible) = (FRAME_CX, FRAME_CY, true);
            }
            wm.z_push_top(frame);
            wm.start_active(frame);
            (client, hmq, frame)
        };
        Fixture { loader, client, hmq, frame }
    }

    impl Fixture {
        pub(in crate::loader) fn add(&self, class: &str, id: u32, rect: (i32, i32, i32, i32), text: &str) -> u32 {
            let mut wm = self.loader.shared.window_mgr.lock_or_recover();
            let h = wm.create_window(class.into(), self.client, self.hmq);
            let w = wm.get_window_mut(h).unwrap();
            (w.x, w.y, w.cx, w.cy) = rect;
            (w.id, w.visible, w.text) = (id, true, text.to_string());
            h
        }

        pub(in crate::loader) fn with<R>(&self, hwnd: u32, f: impl FnOnce(&mut super::super::pm_types::OS2Window) -> R) -> R {
            f(self.loader.shared.window_mgr.lock_or_recover().get_window_mut(hwnd).unwrap())
        }

        pub(in crate::loader) fn text(&self, hwnd: u32) -> String { self.with(hwnd, |w| w.text.clone()) }
        pub(in crate::loader) fn caret(&self, hwnd: u32) -> usize { self.with(hwnd, |w| w.edit_caret) }
        pub(in crate::loader) fn focus(&self) -> u32 { self.loader.shared.window_mgr.lock_or_recover().focus_hwnd() }

        pub(in crate::loader) fn send(&self, hwnd: u32, msg: u32, mp1: u32, mp2: u32) -> u32 {
            match self.loader.dispatch_builtin_control(hwnd, msg, mp1, mp2) {
                ApiResult::Normal(v) => v,
                _ => panic!("built-in controls answer synchronously"),
            }
        }

        pub(in crate::loader) fn click(&self, hwnd: u32, x: i32, y: i32) -> u32 {
            self.send(hwnd, WM_BUTTON1DOWN, (x as u32 & 0xFFFF) | ((y as u32 & 0xFFFF) << 16), 0)
        }

        pub(in crate::loader) fn vkey(&self, hwnd: u32, vk: u32) -> u32 {
            self.send(hwnd, WM_CHAR, KC_VIRTUALKEY | KC_SCANCODE, vk << WM_CHAR_VKEY_SHIFT)
        }

        /// Type `text` as WM_CHAR messages in the codepage of the queue.
        pub(in crate::loader) fn type_text(&self, hwnd: u32, text: &str) {
            let cp = self.loader.window_codepage(hwnd);
            for ch in text.chars() {
                let bytes = super::super::codepage::cp_encode(&ch.to_string(), cp);
                let chr = bytes.iter().rev().fold(0u32, |acc, &b| (acc << 8) | b as u32);
                assert_eq!(self.send(hwnd, WM_CHAR, KC_CHAR | KC_SCANCODE, chr), 1, "typing {ch:?}");
            }
        }

        /// Drain the message queue, returning `(hwnd, msg, mp1, mp2)` tuples.
        pub(in crate::loader) fn posted(&self) -> Vec<(u32, u32, u32, u32)> {
            let mq = self.loader.shared.window_mgr.lock_or_recover().get_mq(self.hmq).unwrap();
            mq.lock_or_recover().messages.drain(..).map(|m| (m.hwnd, m.msg, m.mp1, m.mp2)).collect()
        }

        /// Repaint `hwnd` and return the operations drawn into its frame's
        /// surface.
        pub(in crate::loader) fn paint(&self, hwnd: u32) -> Vec<DrawOp> {
            let surface = self.loader.shared.window_mgr.lock_or_recover()
                .frame_surface(self.frame).unwrap();
            surface.lock_or_recover().record = Some(Vec::new());
            self.send(hwnd, WM_PAINT, 0, 0);
            surface.lock_or_recover().record.take().unwrap()
        }

        pub(in crate::loader) fn drawn_texts(&self, hwnd: u32) -> Vec<(i32, i32, String, u32)> {
            self.paint(hwnd).into_iter().filter_map(|m| match m {
                DrawOp::Text { x, y, text, color, .. } => Some((x, y, text, color)),
                _ => None,
            }).collect()
        }

        /// Filled boxes of `color`: `(x1, y1, x2, y2)`.
        pub(in crate::loader) fn drawn_fills(&self, hwnd: u32, color: u32) -> Vec<(i32, i32, i32, i32)> {
            self.paint(hwnd).into_iter().filter_map(|m| match m {
                DrawOp::Box { x1, y1, x2, y2, color: c, fill: true, .. } if c == color => {
                    Some((x1, y1, x2, y2))
                }
                _ => None,
            }).collect()
        }

        /// The caret bar of an edit control: fills of the caret colour that
        /// are exactly `CARET_W` wide.
        pub(in crate::loader) fn caret_bars(&self, hwnd: u32) -> Vec<(i32, i32, i32, i32)> {
            self.drawn_fills(hwnd, CONTROL_CARET_COLOR).into_iter()
                .filter(|&(x1, _, x2, _)| x2 - x1 == CARET_W - 1).collect()
        }
    }

    fn control_msg(id: u32, code: u32) -> u32 { (code << 16) | id }

    const ENTRY_RECT: (i32, i32, i32, i32) = (10, 200, 200, 25);
    const ID_ENTRY: u32 = 103;
    const ID_LIST: u32 = 105;
    const ID_MLE: u32 = 106;

    /// ADR-0191 rule 2 (round three): the focus is not given to a window
    /// that went after the caller's check; the error is recorded.
    #[test]
    fn the_focus_goes_to_no_window_that_is_gone() {
        let l = crate::loader::Loader::new_mock();
        assert!(matches!(l.win_focus_change(0, 0xDEAD_0001, 0), crate::loader::ApiResult::Normal(0)));
        assert_ne!(l.shared.pm_errors.take(0), 0);
        assert_eq!(l.shared.window_mgr.lock_or_recover().focus_hwnd(), 0, "no focus given");
    }

    /// Fields are bordered as OS/2 Warp 3 draws them (ADR-0149 addendum):
    /// a one-pel dark-grey ring and, outside it at the bottom and right, a
    /// white line; no darker inner ring.
    #[test]
    fn fields_have_warp_3_borders() {
        let fx = fixture();
        let entry = fx.add(CLASS_ENTRYFIELD, ID_ENTRY, ENTRY_RECT, "");
        fx.with(entry, |w| w.style |= ES_MARGIN);
        let ops = fx.paint(entry);
        let lines = |c: u32| ops.iter().filter(|o| matches!(o, DrawOp::Line { color, .. } if *color == c)).count();
        assert_eq!(lines(0x0080_8080), 4, "the dark ring: {ops:?}");
        assert_eq!(lines(0x00FF_FFFF), 2, "the light line at the bottom and right");
        assert_eq!(lines(0x0040_4040), 0, "no darker inner ring");
    }

    /// Control text takes its CJK face from the codepage of its window's
    /// queue (WinSetCp), not from the process codepage.
    #[test]
    fn control_text_uses_the_cjk_face_of_the_queue_codepage() {
        use crate::gui::font::CjkRegion;
        let fx = fixture();
        let entry = fx.add(CLASS_ENTRYFIELD, ID_ENTRY, ENTRY_RECT, "漢字");
        let list = fx.add(CLASS_LISTBOX, ID_LIST, (10, 100, 200, 80), "");
        fx.with(list, |w| w.listbox_items = vec!["한국어".into()]);
        let faces = |hwnd| -> Vec<CjkRegion> {
            fx.paint(hwnd).into_iter().filter_map(|op| match op {
                DrawOp::Text { cjk, .. } => Some(cjk),
                _ => None,
            }).collect()
        };
        for (cp, region) in [(949, CjkRegion::Korean), (950, CjkRegion::TraditionalChinese),
                             (936, CjkRegion::SimplifiedChinese), (932, CjkRegion::Japanese)] {
            let mq = fx.loader.shared.window_mgr.lock_or_recover().get_mq(fx.hmq).unwrap();
            mq.lock_or_recover().codepage = cp;
            for hwnd in [entry, list] {
                let f = faces(hwnd);
                assert!(!f.is_empty() && f.iter().all(|&r| r == region), "cp {cp}: {f:?}");
            }
        }
    }

    /// Clicks, the caret and word wrap are measured in the face the text is
    /// drawn in — the queue codepage's — not the process codepage's. U+2167
    /// (Roman numeral eight) is much wider in Plex Sans KR than in JP.
    #[test]
    fn caret_and_wrap_are_measured_in_the_face_of_the_queue_codepage() {
        const EIGHT: &str = "\u{2167}";
        let kr = measure_in(system_font(949));
        let jp = measure_in(system_font(932));
        assert!(kr(EIGHT) > jp(EIGHT) + 4, "the faces must differ for this test");
        let fx = fixture();
        let mq = fx.loader.shared.window_mgr.lock_or_recover().get_mq(fx.hmq).unwrap();
        mq.lock_or_recover().codepage = 949;
        fx.loader.shared.active_codepage.store(932, std::sync::atomic::Ordering::Relaxed);

        // A click just past the first character in the KR face puts the
        // caret after it (in the JP face it would be after the second).
        let entry = fx.add(CLASS_ENTRYFIELD, ID_ENTRY, ENTRY_RECT, &EIGHT.repeat(2));
        fx.click(entry, CONTROL_TEXT_INSET + kr(EIGHT) + 1, 12);
        assert_eq!(fx.caret(entry), 1);
        let bars = fx.caret_bars(entry);
        assert_eq!(bars.len(), 1);
        assert_eq!(bars[0].0, ENTRY_RECT.0 + CONTROL_TEXT_INSET + kr(EIGHT));

        // Rows wrap where the KR face runs out of room.
        let text = format!("{EIGHT} {EIGHT}");
        let room = kr(&text) - 2;
        assert!(jp(&text) <= room);
        let cx = room + 2 * CONTROL_TEXT_INSET + CARET_W;
        let mle = fx.add(CLASS_MLE, ID_MLE, (10, 50, cx, 80), &text);
        fx.with(mle, |w| w.style |= MLS_WORDWRAP);
        let rows: Vec<String> = fx.drawn_texts(mle).into_iter().map(|t| t.2).collect();
        assert_eq!(rows, [format!("{EIGHT} "), EIGHT.to_string()]);
    }

    // ── Geometry ─────────────────────────────────────────────────────────────

    #[test]
    fn rows_run_top_down_and_only_whole_rows_are_visible() {
        // 100-px control, 16-px rows, 2-px top inset, 1-px bottom border → 6 rows.
        assert_eq!(control_visible_rows(100), 6);
        assert_eq!(control_row_y(100, 0), 100 - 2 - CONTROL_LINE_H);
        assert_eq!(control_row_y(100, 0) - control_row_y(100, 1), CONTROL_LINE_H);
        assert!(control_row_y(100, 5) > 0, "last row ends above the bottom border");
        // A control too short for a single row shows nothing.
        assert_eq!(control_visible_rows(10), 0);
        assert_eq!(control_visible_rows(0), 0);
        assert_eq!(control_visible_rows(-5), 0);
        assert_eq!(control_visible_rows(CONTROL_LINE_H + 3), 1);
        assert_eq!(control_visible_rows(CONTROL_LINE_H + 2), 0);
    }

    #[test]
    fn row_at_maps_pointer_y_to_rows() {
        assert_eq!(control_row_at(100, 97), Some(0), "top pixel of the first row");
        assert_eq!(control_row_at(100, 82), Some(0), "bottom pixel of the first row");
        assert_eq!(control_row_at(100, 81), Some(1));
        assert_eq!(control_row_at(100, 2), Some(5), "bottom pixel of the last row");
        assert_eq!(control_row_at(100, 1), None, "below the last whole row");
        assert_eq!(control_row_at(100, 98), None, "top margin");
        assert_eq!(control_row_at(100, 500), None);
        assert_eq!(control_row_at(100, -1), None);
        assert_eq!(control_row_at(10, 5), None, "no rows at all");
        // Every pixel of a row maps back to that row.
        for row in 0..control_visible_rows(100) {
            let y = control_row_y(100, row);
            assert_eq!(control_row_at(100, y), Some(row));
            assert_eq!(control_row_at(100, y + CONTROL_LINE_H - 1), Some(row));
        }
    }

    // ── Entry field ──────────────────────────────────────────────────────────

    #[test]
    fn entry_click_takes_focus_and_places_the_caret() {
        let fx = fixture();
        let entry = fx.add(CLASS_ENTRYFIELD, ID_ENTRY, ENTRY_RECT, "hello");
        assert!(fx.caret_bars(entry).is_empty(), "no caret without focus");

        // Click far right of the text: caret at the end.
        assert_eq!(fx.click(entry, 190, 12), 1);
        assert_eq!(fx.focus(), entry);
        assert_eq!(fx.caret(entry), 5);

        // Click on the boundary between "he" and "llo".
        let x = CONTROL_TEXT_INSET + system_width("he");
        fx.click(entry, x, 12);
        assert_eq!(fx.caret(entry), 2);
        // Click in the left inset / left of the control's text: caret at 0.
        fx.click(entry, 0, 12);
        assert_eq!(fx.caret(entry), 0);

        // The caret is drawn where text_width says the prefix ends.
        fx.click(entry, x, 12);
        let (ex, ey, _, ecy) = ENTRY_RECT;
        let bars = fx.caret_bars(entry);
        assert_eq!(bars.len(), 1);
        let (x1, y1, x2, y2) = bars[0];
        assert_eq!(x1, ex + CONTROL_TEXT_INSET + system_width("he"));
        assert_eq!(x2 - x1 + 1, CARET_W);
        assert!(y1 > ey && y2 < ey + ecy, "caret stays inside the field");
    }

    #[test]
    fn entry_typing_and_editing_keys_update_the_window_text() {
        let fx = fixture();
        let entry = fx.add(CLASS_ENTRYFIELD, ID_ENTRY, ENTRY_RECT, "");
        fx.click(entry, 5, 12);
        fx.type_text(entry, "helo");
        assert_eq!((fx.text(entry).as_str(), fx.caret(entry)), ("helo", 4));

        assert_eq!(fx.vkey(entry, VK_LEFT), 1);
        fx.type_text(entry, "l");
        assert_eq!((fx.text(entry).as_str(), fx.caret(entry)), ("hello", 4));

        fx.vkey(entry, VK_HOME);
        assert_eq!(fx.caret(entry), 0);
        fx.vkey(entry, VK_BACKSPACE);
        assert_eq!(fx.text(entry), "hello", "Backspace at the start does nothing");
        fx.vkey(entry, VK_DELETE);
        assert_eq!((fx.text(entry).as_str(), fx.caret(entry)), ("ello", 0));
        fx.vkey(entry, VK_END);
        assert_eq!(fx.caret(entry), 4);
        fx.vkey(entry, VK_DELETE);
        assert_eq!(fx.text(entry), "ello", "Delete at the end does nothing");
        fx.vkey(entry, VK_BACKSPACE);
        fx.vkey(entry, VK_RIGHT);
        assert_eq!((fx.text(entry).as_str(), fx.caret(entry)), ("ell", 3));

        // The edited text is what gets painted.
        let texts = fx.drawn_texts(entry);
        assert_eq!(texts.len(), 1);
        assert_eq!(texts[0].2, "ell");
    }

    #[test]
    fn entry_notifies_owner_with_en_change_only_when_text_changes() {
        let fx = fixture();
        let entry = fx.add(CLASS_ENTRYFIELD, ID_ENTRY, ENTRY_RECT, "ab");
        fx.click(entry, 190, 12);
        fx.posted();

        fx.type_text(entry, "c");
        assert_eq!(fx.posted(), vec![(fx.client, WM_CONTROL, control_msg(ID_ENTRY, EN_CHANGE), entry)]);
        fx.vkey(entry, VK_BACKSPACE);
        assert_eq!(fx.posted(), vec![(fx.client, WM_CONTROL, control_msg(ID_ENTRY, EN_CHANGE), entry)]);

        // Caret movement and no-op edits do not notify.
        fx.vkey(entry, VK_LEFT);
        fx.vkey(entry, VK_HOME);
        fx.vkey(entry, VK_BACKSPACE);
        fx.vkey(entry, VK_END);
        fx.vkey(entry, VK_DELETE);
        assert_eq!(fx.posted(), vec![]);

        // An explicit owner is notified instead of the parent.
        let owner = fx.loader.shared.window_mgr.lock_or_recover()
            .create_window("App".into(), 0, fx.hmq);
        fx.with(entry, |w| w.owner = owner);
        fx.type_text(entry, "!");
        assert_eq!(fx.posted(), vec![(owner, WM_CONTROL, control_msg(ID_ENTRY, EN_CHANGE), entry)]);
    }

    #[test]
    fn entry_passes_unused_keys_to_the_owner_and_swallows_its_own_key_ups() {
        let fx = fixture();
        let entry = fx.add(CLASS_ENTRYFIELD, ID_ENTRY, ENTRY_RECT, "ab");
        fx.click(entry, 190, 12);
        fx.posted();

        // Enter, Up, F1 and Ctrl chords are not entry-field keys.
        let enter = (KC_VIRTUALKEY | KC_CHAR, 13 | (VK_NEWLINE << WM_CHAR_VKEY_SHIFT));
        let f1 = (KC_VIRTUALKEY, VK_F1 << WM_CHAR_VKEY_SHIFT);
        let up = (KC_VIRTUALKEY, VK_UP << WM_CHAR_VKEY_SHIFT);
        let ctrl_c = (KC_CHAR | KC_CTRL, b'c' as u32);
        for (mp1, mp2) in [enter, f1, up, ctrl_c] {
            assert_eq!(fx.send(entry, WM_CHAR, mp1, mp2), 0);
            assert_eq!(fx.posted(), vec![(fx.client, WM_CHAR, mp1, mp2)]);
        }
        assert_eq!((fx.text(entry).as_str(), fx.caret(entry)), ("ab", 2));

        // The bare press / release of a printable key (no character): consumed.
        assert_eq!(fx.send(entry, WM_CHAR, KC_SCANCODE | KC_SHIFT, 0), 1);
        assert_eq!(fx.send(entry, WM_CHAR, KC_SCANCODE | KC_KEYUP, 0), 1);
        // Key-up of a character or editing key: consumed, nothing happens.
        assert_eq!(fx.send(entry, WM_CHAR, KC_CHAR | KC_KEYUP, b'x' as u32), 1);
        assert_eq!(fx.send(entry, WM_CHAR, KC_VIRTUALKEY | KC_KEYUP,
                           VK_BACKSPACE << WM_CHAR_VKEY_SHIFT), 1);
        assert_eq!((fx.text(entry).as_str(), fx.caret(entry)), ("ab", 2));
        assert_eq!(fx.posted(), vec![]);
    }

    #[test]
    fn entry_scrolls_horizontally_to_keep_the_caret_visible() {
        let fx = fixture();
        let (ex, _, ecx, _) = ENTRY_RECT;
        let entry = fx.add(CLASS_ENTRYFIELD, ID_ENTRY, ENTRY_RECT, "");
        fx.click(entry, 5, 12);
        let long = "The quick brown fox jumps over the lazy dog, twice over.";
        assert!(system_width(long) > ecx);
        fx.type_text(entry, long);

        let right_edge = ex + ecx - CONTROL_TEXT_INSET;
        let check_visible = |what: &str| {
            let bars = fx.caret_bars(entry);
            assert_eq!(bars.len(), 1, "{what}");
            let (x1, _, x2, _) = bars[0];
            assert!(x1 >= ex + CONTROL_TEXT_INSET && x2 < right_edge,
                    "{what}: caret {x1}..{x2} outside {}..{right_edge}", ex + CONTROL_TEXT_INSET);
        };
        check_visible("after typing past the right edge");
        let scroll = fx.with(entry, |w| w.edit_scroll);
        assert!(scroll > 0, "view scrolled right");
        // The drawn text is the tail of the string, clipped to the field.
        let texts = fx.drawn_texts(entry);
        let tail: String = long.chars().skip(scroll).collect();
        assert_eq!(texts[0].2, tail);
        assert!(system_width(&texts[0].2) <= ecx - 2 * CONTROL_TEXT_INSET);

        // Walk back to the start one key at a time.
        for i in 0..long.chars().count() {
            fx.vkey(entry, VK_LEFT);
            check_visible(&format!("after {} x Left", i + 1));
        }
        assert_eq!(fx.with(entry, |w| w.edit_scroll), 0);
        let texts = fx.drawn_texts(entry);
        assert!(long.starts_with(&texts[0].2) && texts[0].2.len() < long.len());

        // A click in a scrolled field accounts for the scroll offset.
        fx.vkey(entry, VK_END);
        let first = fx.with(entry, |w| w.edit_scroll);
        fx.click(entry, CONTROL_TEXT_INSET, 12);
        assert_eq!(fx.caret(entry), first, "click on the first visible character");
    }

    /// CP932 message queue (`WinSetCp`): typed double-byte characters arrive
    /// as lead|trail<<8, are stored as Unicode and edited per character.
    #[test]
    fn entry_edits_dbcs_text_per_character() {
        let fx = fixture();
        fx.loader.shared.window_mgr.lock_or_recover().get_mq(fx.hmq).unwrap().lock_or_recover().codepage = 932;
        let entry = fx.add(CLASS_ENTRYFIELD, ID_ENTRY, ENTRY_RECT, "");
        fx.click(entry, 5, 12);
        fx.type_text(entry, "日本語abc");
        assert_eq!((fx.text(entry).as_str(), fx.caret(entry)), ("日本語abc", 6));
        fx.vkey(entry, VK_HOME);
        fx.vkey(entry, VK_RIGHT);
        fx.vkey(entry, VK_DELETE);
        assert_eq!((fx.text(entry).as_str(), fx.caret(entry)), ("日語abc", 1));
        fx.vkey(entry, VK_BACKSPACE);
        assert_eq!(fx.text(entry), "語abc");
        // Clicking in the middle of a wide glyph lands on a character boundary.
        fx.click(entry, CONTROL_TEXT_INSET + system_width("語") / 2 + 1, 12);
        assert_eq!(fx.caret(entry), 1);
        assert_eq!(fx.caret_bars(entry).len(), 1);
    }

    /// The guest replaces the text (WinSetWindowText) while the caret and
    /// scroll offset still describe the old, longer text.
    #[test]
    fn entry_survives_text_replaced_behind_its_back() {
        let fx = fixture();
        let entry = fx.add(CLASS_ENTRYFIELD, ID_ENTRY, ENTRY_RECT, "");
        fx.click(entry, 5, 12);
        fx.type_text(entry, &"wide text ".repeat(10));
        assert!(fx.with(entry, |w| w.edit_scroll) > 0);

        fx.with(entry, |w| w.text = "日本".to_string());
        assert_eq!(fx.drawn_texts(entry)[0].2, "日本");
        assert_eq!(fx.caret(entry), 2, "caret clamped to the new text");
        fx.type_text(entry, "!");
        assert_eq!(fx.text(entry), "日本!");

        fx.with(entry, |w| { w.text.clear(); w.edit_caret = 99; w.edit_scroll = 99; });
        fx.click(entry, 100, 12);
        assert_eq!(fx.caret(entry), 0);
        fx.vkey(entry, VK_BACKSPACE);
        fx.vkey(entry, VK_DELETE);
        assert!(fx.drawn_texts(entry).is_empty());
        assert_eq!(fx.caret_bars(entry).len(), 1, "empty focused field still shows a caret");
    }

    #[test]
    fn disabled_controls_ignore_input() {
        let fx = fixture();
        let entry = fx.add(CLASS_ENTRYFIELD, ID_ENTRY, ENTRY_RECT, "ab");
        fx.with(entry, |w| w.style |= WS_DISABLED);
        assert_eq!(fx.click(entry, 5, 12), 0);
        assert_eq!(fx.focus(), 0);
        assert_eq!(fx.send(entry, WM_CHAR, KC_CHAR, b'x' as u32), 0);
        assert_eq!(fx.text(entry), "ab");
    }

    #[test]
    fn focus_moves_the_caret_between_controls() {
        let fx = fixture();
        let a = fx.add(CLASS_ENTRYFIELD, 1, ENTRY_RECT, "a");
        let b = fx.add(CLASS_ENTRYFIELD, 2, (10, 100, 200, 25), "b");
        fx.click(a, 5, 12);
        assert_eq!(fx.caret_bars(a).len(), 1);
        fx.click(b, 5, 12);
        assert_eq!(fx.focus(), b);
        assert!(fx.caret_bars(a).is_empty(), "the old focus loses its caret");
        assert_eq!(fx.caret_bars(b).len(), 1);

        assert_eq!(fx.loader.set_focus_window(0), b);
        assert!(fx.caret_bars(b).is_empty());
    }

    // ── MLE ──────────────────────────────────────────────────────────────────

    const MLE_RECT: (i32, i32, i32, i32) = (10, 5, 200, 54); // 3 rows

    #[test]
    fn mle_enter_and_vertical_movement() {
        let fx = fixture();
        let mle = fx.add(CLASS_MLE, ID_MLE, MLE_RECT, "");
        fx.click(mle, 5, 40);
        fx.type_text(mle, "first");
        assert_eq!(fx.vkey(mle, VK_NEWLINE), 1);
        fx.type_text(mle, "second line");
        assert_eq!(fx.text(mle), "first\nsecond line");
        assert_eq!(fx.posted().iter().filter(|m| m.2 == control_msg(ID_MLE, MLN_CHANGE)).count(),
                   "first".len() + 1 + "second line".len());

        // Up from the end of the long line lands at the end of the short one.
        assert_eq!(fx.vkey(mle, VK_UP), 1);
        assert_eq!(fx.caret(mle), 5);
        assert_eq!(fx.vkey(mle, VK_UP), 1, "Up on the first line is consumed");
        assert_eq!(fx.caret(mle), 5);
        fx.vkey(mle, VK_HOME);
        fx.vkey(mle, VK_DOWN);
        assert_eq!(fx.caret(mle), 6, "start of the second line");
        fx.vkey(mle, VK_END);
        assert_eq!(fx.caret(mle), 17);
        // Backspace at the start of a line joins it with the previous one.
        fx.vkey(mle, VK_HOME);
        fx.vkey(mle, VK_BACKSPACE);
        assert_eq!((fx.text(mle).as_str(), fx.caret(mle)), ("firstsecond line", 5));
        assert_eq!(fx.posted().len(), 1, "one MLN_CHANGE, no stray messages");
    }

    /// Tab characters are drawn at the tab stops (64 pels by default,
    /// `MLM_SETTABSTOP`), and clicks and the caret measure them so.
    #[test]
    fn mle_draws_tabs_at_the_stops() {
        let fx = fixture();
        let (mx, _, _, mcy) = MLE_RECT;
        let mle = fx.add(CLASS_MLE, ID_MLE, MLE_RECT, "ab\tc");
        let texts = fx.drawn_texts(mle);
        assert_eq!(texts.iter().map(|t| (t.0 - mx, t.2.as_str())).collect::<Vec<_>>(),
                   [(CONTROL_TEXT_INSET, "ab"), (CONTROL_TEXT_INSET + 64, "c")]);
        fx.click(mle, CONTROL_TEXT_INSET + 64 + system_width("c") + 2, control_row_y(mcy, 0) + 3);
        assert_eq!(fx.caret(mle), 4, "after the c past the stop");
        assert_eq!(fx.caret_bars(mle)[0].0, mx + CONTROL_TEXT_INSET + 64 + system_width("c"));
        assert_eq!(fx.send(mle, MLM_SETTABSTOP, 100, 0), 100);
        let texts = fx.drawn_texts(mle);
        assert_eq!(texts[1].0 - mx, CONTROL_TEXT_INSET + 100);
    }

    /// The Tab key types a tab into an MLE; with MLS_IGNORETAB it goes on to
    /// the owner, as does Shift+Tab always.
    #[test]
    fn mle_tab_key_types_a_tab_unless_it_ignores_tabs() {
        let fx = fixture();
        let mle = fx.add(CLASS_MLE, ID_MLE, MLE_RECT, "");
        fx.click(mle, 5, 40);
        fx.posted();
        assert_eq!(fx.vkey(mle, VK_TAB), 1);
        assert_eq!(fx.text(mle), "\t");
        assert!(fx.posted().iter().all(|m| m.1 != WM_CHAR));
        let back = fx.send(mle, WM_CHAR, KC_VIRTUALKEY | KC_SHIFT | KC_SCANCODE, VK_TAB << WM_CHAR_VKEY_SHIFT);
        assert_eq!((back, fx.text(mle).as_str()), (0, "\t"), "Shift+Tab is not taken");
        fx.with(mle, |w| w.style |= MLS_IGNORETAB);
        fx.posted();
        assert_eq!(fx.vkey(mle, VK_TAB), 0);
        assert_eq!(fx.text(mle), "\t");
        assert!(fx.posted().iter().any(|m| m.1 == WM_CHAR), "passed on to the owner");
    }

    /// MLFFMTRECT_LIMITVERT: typing that would take the text below the
    /// format rectangle is refused, and the owner hears MLN_PIXVERTOVERFLOW
    /// with the pels it would overflow by.
    #[test]
    fn mle_vertical_limit_refuses_text_below_the_format_rectangle() {
        let fx = fixture();
        let mle = fx.add(CLASS_MLE, ID_MLE, MLE_RECT, "");
        fx.with(mle, |w| w.mle.format_rect = Some((180, 40, MLFFMTRECT_LIMITVERT)));
        fx.click(mle, 5, 40);
        fx.posted();
        assert_eq!(fx.vkey(mle, VK_NEWLINE), 1);
        assert_eq!(fx.text(mle), "\n", "two rows fit in 40 pels");
        fx.posted();
        assert_eq!(fx.vkey(mle, VK_NEWLINE), 1, "the key is taken");
        assert_eq!(fx.text(mle), "\n", "a third row does not fit");
        let posted = fx.posted();
        assert!(posted.contains(&(fx.client, WM_CONTROL, control_msg(ID_MLE, MLN_PIXVERTOVERFLOW),
                                  (3 * CONTROL_LINE_H - 40) as u32)), "{posted:?}");
        fx.type_text(mle, "x");
        assert_eq!(fx.text(mle), "\nx", "text on a row that fits is typed");
    }

    /// MLFFMTRECT_LIMITHORZ without word wrap: typing past the width is
    /// refused (MLN_PIXHORZOVERFLOW to the owner); the owner's TRUE, after
    /// it made room, types the key again; a rectangle the text already
    /// passes is refused with the overflow.
    #[test]
    fn mle_horizontal_limit_and_the_owners_retry() {
        let fx = fixture();
        let mle = fx.add(CLASS_MLE, ID_MLE, MLE_RECT, "");
        let w = system_width("ab");
        fx.with(mle, |win| win.mle.format_rect = Some((w, 0, MLFFMTRECT_LIMITHORZ)));
        fx.click(mle, 5, 40);
        fx.type_text(mle, "ab");
        fx.posted();
        assert_eq!(fx.send(mle, WM_CHAR, KC_CHAR | KC_SCANCODE, b'c' as u32), 1, "the key is taken");
        assert_eq!(fx.text(mle), "ab", "past the width");
        let over = (system_width("abc") - w) as u32;
        assert!(fx.posted().contains(&(fx.client, WM_CONTROL, control_msg(ID_MLE, MLN_PIXHORZOVERFLOW), over)));
        // The owner widened the rectangle and answered TRUE.
        fx.with(mle, |win| win.mle.format_rect = Some((w + 100, 0, MLFFMTRECT_LIMITHORZ)));
        fx.loader.overflow_answered(mle, WM_CHAR, (KC_CHAR | KC_SCANCODE, b'c' as u32), None, 1);
        assert_eq!(fx.text(mle), "abc", "typed again");
        // FALSE: the key stays refused.
        fx.with(mle, |win| win.mle.format_rect = Some((w, 0, MLFFMTRECT_LIMITHORZ)));
        fx.loader.overflow_answered(mle, WM_CHAR, (KC_CHAR | KC_SCANCODE, b'd' as u32), None, 0);
        assert_eq!(fx.text(mle), "abc");
        // MLM_SETFORMATRECT with a height the two rows pass: FALSE, the
        // height replaced by the overflow, the old rectangle kept.
        fx.with(mle, |win| { win.text = "x\ny".into(); win.mle.format_rect = None; });
        let rcl = fx.loader.shared.mem_mgr.lock_or_recover().alloc(16).unwrap();
        // A POINTL; what lies after it is the program's.
        let put = |cx: i32, cy: i32| {
            let size: Vec<u8> = [cx, cy, 77, i32::MIN].iter().flat_map(|v| v.to_le_bytes()).collect();
            fx.loader.guest_write_bytes(rcl, &size).unwrap();
        };
        let back = || -> Vec<i32> {
            fx.loader.guest_read_bytes(rcl, 16).unwrap().chunks(4).map(|b| i32::from_le_bytes(b.try_into().unwrap())).collect()
        };
        put(100, 20);
        assert_eq!(fx.send(mle, MLM_SETFORMATRECT, rcl, MLFFMTRECT_LIMITVERT), 0);
        assert_eq!(back(), [0, 2 * CONTROL_LINE_H - 20, 77, i32::MIN]);
        assert_eq!(fx.with(mle, |win| win.mle.format_rect), None, "not applied");
        // Extreme numbers: the window's size for a negative one.
        put(i32::MIN, i32::MAX);
        assert_eq!(fx.send(mle, MLM_SETFORMATRECT, rcl, 0), 1);
        put(1, 2);
        assert_eq!(fx.send(mle, MLM_QUERYFORMATRECT, rcl, 0), 1);
        let set = back();
        assert!(set[0] > 0 && set[1..] == [i32::MAX, 77, i32::MIN], "{set:?}");
        assert_eq!(fx.send(mle, MLM_SETFORMATRECT, 0, 0), 1, "NULL: the window's size");
        assert_eq!(fx.with(mle, |win| win.mle.format_rect.map(|r| r.0)), Some(set[0]));
    }

    /// The MLN_OVERFLOW notifications MLE `mle`'s owner has waiting, as
    /// their `MLEOVERFLOW`s.
    fn mle_overflows(fx: &Fixture, mle: u32) -> Vec<[u32; 4]> {
        fx.loader.shared.window_mgr.lock_or_recover().owner_calls.drain(..).filter(|c| c.control == mle)
            .filter_map(|c| match c.kind {
                super::super::pm_owner::OwnerCallKind::MleOverflow { block } => Some(block),
                _ => None,
            }).collect()
    }

    /// The text limit: a typed key past it is refused and the owner hears
    /// MLN_TEXTOVERFLOW with the characters over (its TRUE types the key
    /// again); Shift+Ins too; MLM_PASTE, MLM_IMPORT and MLM_UNDO past it
    /// are refused with MLN_OVERFLOW (MLFETL_TEXTBYTES).
    #[test]
    fn mle_text_limit_overflows_tell_the_owner() {
        let fx = fixture();
        let mle = fx.add(CLASS_MLE, ID_MLE, MLE_RECT, "");
        fx.click(mle, 5, 40);
        fx.send(mle, MLM_SETTEXTLIMIT, 3, 0);
        fx.type_text(mle, "abc");
        fx.posted();
        assert_eq!(fx.send(mle, WM_CHAR, KC_CHAR | KC_SCANCODE, b'd' as u32), 1, "the key is taken");
        assert_eq!(fx.text(mle), "abc");
        assert!(fx.posted().contains(&(fx.client, WM_CONTROL, control_msg(ID_MLE, MLN_TEXTOVERFLOW), 1)));
        // The owner raised the limit and answered TRUE.
        fx.send(mle, MLM_SETTEXTLIMIT, 4, 0);
        fx.loader.overflow_answered(mle, WM_CHAR, (KC_CHAR | KC_SCANCODE, b'd' as u32), None, 1);
        assert_eq!(fx.text(mle), "abcd");
        // Shift+Ins pasting three characters past the limit.
        fx.loader.shared.window_mgr.lock_or_recover().local_clip_text("xyz");
        fx.posted();
        assert_eq!(fx.send(mle, WM_CHAR, KC_VIRTUALKEY | KC_SHIFT, VK_INSERT << WM_CHAR_VKEY_SHIFT), 1);
        assert_eq!(fx.text(mle), "abcd");
        assert!(fx.posted().contains(&(fx.client, WM_CONTROL, control_msg(ID_MLE, MLN_TEXTOVERFLOW), 3)));
        // MLM_PASTE: refused, MLN_OVERFLOW with the bytes over.
        mle_overflows(&fx, mle);
        assert_eq!(fx.send(mle, MLM_PASTE, 0, 0), 0);
        assert_eq!(fx.text(mle), "abcd");
        fx.loader.shared.window_mgr.lock_or_recover().get_window_mut(fx.client).unwrap().pfn_wp = 0x5000;
        let told = fx.loader.shared.window_mgr.lock_or_recover().owner_calls.iter().find(|c| c.control == mle).cloned().unwrap();
        let super::super::pm_owner::OwnerSetup::Call { msg, mp1, .. } = fx.loader.owner_call_setup(&told) else { panic!("the owner is told") };
        assert_eq!((msg, mp1), (WM_CONTROL, control_msg(ID_MLE, MLN_OVERFLOW)));
        assert_eq!(mle_overflows(&fx, mle), [[MLFETL_TEXTBYTES, 3, 0, 0]]);
        // MLM_UNDO bringing back more than a lowered limit allows.
        assert_eq!(fx.send(mle, MLM_DELETE, 0, 4), 4);
        fx.send(mle, MLM_SETTEXTLIMIT, 2, 0);
        mle_overflows(&fx, mle);
        assert_eq!(fx.send(mle, MLM_UNDO, 0, 0), 0);
        assert_eq!(fx.text(mle), "");
        assert_eq!(mle_overflows(&fx, mle), [[MLFETL_TEXTBYTES, 2, 0, 0]]);
        assert_eq!(fx.send(mle, MLM_QUERYUNDO, 0, 0), MLM_CLEAR | 1 << 16, "the undo step is kept");
        // An entry field refuses a paste past its limit too.
        let ef = fx.add(CLASS_ENTRYFIELD, 77, (10, 100, 100, 20), "ab");
        fx.with(ef, |w| w.text_limit = 3);
        assert_eq!(fx.send(ef, EM_PASTE, 0, 0), 0);
        assert_eq!(fx.text(ef), "ab");
    }

    /// Messages taking an MLE's text past its format rectangle's limits
    /// are refused and its owner told MLN_OVERFLOW with the cause and the
    /// pels over: MLM_DELETE joining two lines (MLFEFR_TEXT), MLM_SETTABSTOP
    /// (MLFEFR_TABSTOP), MLM_SETWRAP (MLFEFR_WORDWRAP), MLM_SETFONT
    /// (MLFEFR_FONT), MLM_CUT (MLFEFR_TEXT).
    #[test]
    fn mle_messages_past_the_format_rectangle_are_refused() {
        use super::super::pm_fontdlg::{fattrs_for, FontChoice, FATTRS_SIZE};
        let fx = fixture();
        let w = system_width("aaaa");
        let mle = fx.add(CLASS_MLE, ID_MLE, MLE_RECT, "aaaa
bbbb");
        fx.with(mle, |win| win.mle.format_rect = Some((w, 0, MLFFMTRECT_LIMITHORZ)));
        assert_eq!(fx.send(mle, MLM_DELETE, 4, 1), 0, "joining the lines is too wide");
        assert_eq!(fx.text(mle), "aaaa
bbbb");
        assert_eq!(mle_overflows(&fx, mle), [[MLFEFR_TEXT, 0, (system_width("aaaabbbb") - w) as u32, 0]]);
        assert_eq!(fx.send(mle, MLM_DELETE, 0, 1), 1, "a change that fits is made");
        assert!(mle_overflows(&fx, mle).is_empty());
        // A tab stop the tabbed line no longer fits at.
        fx.with(mle, |win| { win.text = "a\tb".into(); win.mle.format_rect = Some((80, 0, MLFFMTRECT_LIMITHORZ)); });
        assert_eq!(fx.send(mle, MLM_SETTABSTOP, 150, 0) as i32, -1, "refused");
        assert_eq!(fx.send(mle, MLM_QUERYTABSTOP, 0, 0), 64, "the old interval");
        assert_eq!(mle_overflows(&fx, mle)[0][0], MLFEFR_TABSTOP);
        // Word wrap that would take the text below a one-row rectangle.
        fx.with(mle, |win| {
            win.text = "aaaa bbbb cccc".into();
            win.mle.format_rect = Some((w + 4, CONTROL_LINE_H, MLFFMTRECT_LIMITHORZ | MLFFMTRECT_LIMITVERT));
        });
        assert_eq!(fx.send(mle, MLM_SETWRAP, 1, 0), 0);
        assert_eq!(fx.with(mle, |win| win.style & MLS_WORDWRAP), 0, "word wrap stays off");
        let [o] = mle_overflows(&fx, mle)[..] else { panic!("one notification") };
        assert_eq!((o[0], o[3]), (MLFEFR_WORDWRAP, 2 * CONTROL_LINE_H as u32));
        // A font whose rows no longer fit the rectangle's height.
        fx.with(mle, |win| { win.text = "x\ny".into(); win.mle.format_rect = Some((180, 2 * CONTROL_LINE_H, MLFFMTRECT_LIMITVERT)); });
        let choice = FontChoice { family: crate::gui::font::FontFamily::Serif, bold: false, italic: false,
                                  emphasis: 0, points: 24 };
        let buf = fx.loader.shared.mem_mgr.lock_or_recover().alloc(FATTRS_SIZE as u32).unwrap();
        fx.loader.guest_write_bytes(buf, &fattrs_for(&choice, 437)).unwrap();
        assert_eq!(fx.send(mle, MLM_SETFONT, buf, 0), 0);
        assert!(fx.with(mle, |win| win.pres_params.get(super::super::pm_presparam::PP_FONTNAMESIZE).is_none()),
                "the font is not set");
        let [o] = mle_overflows(&fx, mle)[..] else { panic!("one notification") };
        assert_eq!((o[0], o[2]), (MLFEFR_FONT, 0));
        assert!(o[3] > 0, "{o:?}");
        // MLM_CUT of a line end joining two lines past the width.
        fx.with(mle, |win| { win.text = "aaaa
bbbb".into(); win.mle.format_rect = Some((w, 0, MLFFMTRECT_LIMITHORZ)); });
        fx.send(mle, MLM_SETSEL, 4, 5);
        assert_eq!(fx.send(mle, MLM_CUT, 0, 0), 0);
        assert_eq!(fx.text(mle), "aaaa
bbbb");
        assert_eq!(mle_overflows(&fx, mle)[0][0], MLFEFR_TEXT);
    }

    /// An MLE whose font is larger than the system font has rows as high
    /// as its line.
    #[test]
    fn mle_rows_follow_a_larger_font() {
        let fx = fixture();
        let (_, my, _, mcy) = MLE_RECT;
        let mle = fx.add(CLASS_MLE, ID_MLE, (10, 5, 200, 120), "one\ntwo");
        fx.with(mle, |w| { w.pres_params.set(super::super::pm_presparam::PP_FONTNAMESIZE, b"20.Helv\0"); });
        let face = fx.loader.control_face(&fx.loader.shared.window_mgr.lock_or_recover(), mle);
        let row_h = mle_row_h(face);
        assert!(row_h > CONTROL_LINE_H, "{row_h}");
        let ys: Vec<i32> = fx.paint(mle).into_iter().filter_map(|op| match op {
            DrawOp::TextFont { y, .. } => Some(y),
            _ => None,
        }).collect();
        assert_eq!(ys.len(), 2);
        assert_eq!(ys[0] - ys[1], row_h, "rows one line of the font apart");
        assert_eq!(mle_row_h(system_font(FIXTURE_CP)), CONTROL_LINE_H, "the system font's rows stay");
        let _ = (my, mcy);
    }

    /// MLM_SETTEXTCOLOR / MLM_SETBACKCOLOR keep the colour as the MLE's
    /// presentation parameter and return the previous one in the mode
    /// asked; the queries answer as RGB or as a colour index.
    #[test]
    fn mle_colour_messages_set_its_presentation_parameters() {
        let fx = fixture();
        let mle = fx.add(CLASS_MLE, ID_MLE, MLE_RECT, "x");
        assert_eq!(fx.send(mle, MLM_QUERYTEXTCOLOR, MLE_INDEX, 0), CLR_BLACK as u32);
        assert_eq!(fx.send(mle, MLM_SETTEXTCOLOR, 2 /* CLR_RED */, MLE_INDEX), CLR_BLACK as u32);
        assert_eq!(fx.send(mle, MLM_QUERYTEXTCOLOR, MLE_RGB, 0), 0x00FF_0000);
        let wm = || fx.loader.shared.window_mgr.lock_or_recover();
        assert_eq!(wm().pres_color(mle, super::super::pm_presparam::PP_FOREGROUNDCOLOR, true), Some(0x00FF_0000));
        assert_eq!(fx.send(mle, MLM_SETBACKCOLOR, 0x00FF_FF00, MLE_RGB), 0x00FF_FFFF);
        assert_eq!(fx.send(mle, MLM_QUERYBACKCOLOR, MLE_INDEX, 0), 6 /* CLR_YELLOW */);
        assert_eq!(fx.send(mle, MLM_SETBACKCOLOR, 0x0012_3456, MLE_RGB), 0x00FF_FF00);
        assert_eq!(fx.send(mle, MLM_QUERYBACKCOLOR, MLE_INDEX, 0), CLR_DEFAULT as u32, "no index has it");
        let texts = fx.drawn_texts(mle);
        // Red on dark blue is 3.3:1: outlined first, then drawn in red
        // (ADR-0208).
        assert_eq!(texts.last().map(|t| t.3), Some(0x00FF_0000), "drawn in red");
        assert!(texts.len() > 1, "with an outline");
        assert!(!fx.drawn_fills(mle, 0x0012_3456).is_empty(), "on the new background");
    }

    /// MLM_SETFONT reads a FATTRS into the MLE's own PP_FONTNAMESIZE, and
    /// MLM_QUERYFONT writes it back (FALSE: not the system font); NULL
    /// gives the system font again (TRUE).
    #[test]
    fn mle_font_messages_round_trip_a_fattrs() {
        use super::super::pm_fontdlg::{fattrs_for, FontChoice, FATTRS_SIZE, FATTR_SEL_BOLD};
        let fx = fixture();
        let mle = fx.add(CLASS_MLE, ID_MLE, MLE_RECT, "x");
        let choice = FontChoice { family: crate::gui::font::FontFamily::Serif, bold: true, italic: false,
                                  emphasis: 0, points: 18 };
        let buf = fx.loader.shared.mem_mgr.lock_or_recover().alloc(2 * FATTRS_SIZE as u32).unwrap();
        fx.loader.guest_write_bytes(buf, &fattrs_for(&choice, 437)).unwrap();
        assert_eq!(fx.send(mle, MLM_SETFONT, buf, 0), 1);
        assert_eq!(fx.with(mle, |w| w.pres_params.get(super::super::pm_presparam::PP_FONTNAMESIZE).map(<[u8]>::to_vec)),
                   Some(choice.pres_param()));
        let out = buf + FATTRS_SIZE as u32;
        assert_eq!(fx.send(mle, MLM_QUERYFONT, out, 0), 0, "not the system font");
        let back = fx.loader.guest_read_bytes(out, FATTRS_SIZE).unwrap();
        assert_eq!(super::super::pm_fontdlg::choice_from_fattrs(&back), choice);
        assert_ne!(u16::from_le_bytes([back[2], back[3]]) & FATTR_SEL_BOLD, 0);
        assert_eq!(fx.send(mle, MLM_SETFONT, 0, 0), 1);
        assert_eq!(fx.send(mle, MLM_QUERYFONT, out, 0), 1, "the system font");
    }

    #[test]
    fn mle_paints_one_row_per_line_with_caret_on_its_line() {
        let fx = fixture();
        let (mx, my, _, mcy) = MLE_RECT;
        let mle = fx.add(CLASS_MLE, ID_MLE, MLE_RECT, "Line one\r\nLine two");
        let texts = fx.drawn_texts(mle);
        assert_eq!(texts.iter().map(|t| t.2.as_str()).collect::<Vec<_>>(), ["Line one", "Line two"]);
        assert_eq!(texts[0].1, my + control_row_y(mcy, 0));
        assert_eq!(texts[1].1, my + control_row_y(mcy, 1));

        // Click on the second row, between "Line" and " two".
        let x = CONTROL_TEXT_INSET + system_width("Line");
        fx.click(mle, x, control_row_y(mcy, 1) + 3);
        assert_eq!(fx.focus(), mle);
        assert_eq!(fx.caret(mle), "Line one\r\n".len() + 4);
        let bars = fx.caret_bars(mle);
        assert_eq!(bars.len(), 1);
        assert_eq!(bars[0].0, mx + x);
        assert_eq!(bars[0].1, my + control_row_y(mcy, 1));

        // Clicks above the first row / below the last line clamp to them.
        fx.click(mle, 190, mcy - 1);
        assert_eq!(fx.caret(mle), 8, "end of the first line, before the CR");
        fx.click(mle, 0, 0);
        assert_eq!(fx.caret(mle), 10, "start of the last line");
    }

    #[test]
    fn mle_scrolls_vertically_to_the_caret_line() {
        let fx = fixture();
        let mle = fx.add(CLASS_MLE, ID_MLE, MLE_RECT, "");
        assert_eq!(control_visible_rows(MLE_RECT.3), 3);
        fx.click(mle, 5, 40);
        for i in 0..6 {
            fx.type_text(mle, &format!("line {i}"));
            if i < 5 { fx.vkey(mle, VK_NEWLINE); }
        }
        let shown = |fx: &Fixture| fx.drawn_texts(mle).into_iter().map(|t| t.2).collect::<Vec<_>>();
        assert_eq!(shown(&fx), ["line 3", "line 4", "line 5"]);
        assert_eq!(fx.caret_bars(mle).len(), 1);
        for _ in 0..4 { fx.vkey(mle, VK_UP); }
        assert_eq!(shown(&fx), ["line 1", "line 2", "line 3"]);
        fx.vkey(mle, VK_UP);
        assert_eq!(shown(&fx), ["line 0", "line 1", "line 2"]);
        // A click maps through the vertical scroll offset.
        for _ in 0..5 { fx.vkey(mle, VK_DOWN); }
        fx.click(mle, 0, control_row_y(MLE_RECT.3, 0) + 1);
        assert_eq!(EditBuffer::new(&fx.text(mle), fx.caret(mle), true).caret_line(), (3, 0));
    }

    #[test]
    fn mle_scrolls_its_whole_view_sideways_with_the_caret() {
        let fx = fixture();
        let (mx, _, mcx, _) = MLE_RECT;
        let mle = fx.add(CLASS_MLE, ID_MLE, MLE_RECT, "short\n");
        fx.click(mle, 0, 0);
        let long = "a line that is much wider than the multi-line entry field";
        fx.type_text(mle, long);
        let h = fx.with(mle, |w| w.mle.h_offset);
        assert!(h > 0, "the view scrolled right");
        let texts = fx.drawn_texts(mle);
        assert_eq!(texts[0].2, "short");
        assert!(long.starts_with(&texts[1].2));
        assert_eq!(texts[0].0, texts[1].0, "every line moves together");
        assert_eq!(texts[0].0, mx + CONTROL_TEXT_INSET - h);
        let (x1, _, x2, _) = fx.caret_bars(mle)[0];
        assert!(x1 >= mx + CONTROL_TEXT_INSET && x2 < mx + mcx - CONTROL_TEXT_INSET);
        // A click maps through the scroll.
        fx.click(mle, CONTROL_TEXT_INSET, control_row_y(MLE_RECT.3, 1) + 1);
        assert!(fx.caret(mle) > 6, "a character scrolled out at the left is not hit");
        // Home brings the start back into view.
        fx.vkey(mle, VK_HOME);
        assert_eq!(fx.with(mle, |w| w.mle.h_offset), 0);
    }

    /// An MLE of `style` (scroll bars built as `WinCreateWindow` builds them).
    fn add_mle(fx: &Fixture, style: u32, text: &str) -> u32 {
        let mle = fx.add(CLASS_MLE, ID_MLE, MLE_RECT, text);
        fx.with(mle, |w| w.style |= style);
        fx.loader.shared.window_mgr.lock_or_recover().build_mle_bars(mle);
        mle
    }

    #[test]
    fn mle_scroll_bars_are_children_beside_the_text() {
        let fx = fixture();
        let (_, _, mcx, mcy) = MLE_RECT;
        let mle = add_mle(&fx, MLS_VSCROLL | MLS_HSCROLL, "");
        let (v, h) = fx.with(mle, |w| (w.mle.vbar, w.mle.hbar));
        assert!(v != 0 && h != 0);
        let w = super::super::pm_mle::MLE_SCROLLBAR_W;
        let wm = fx.loader.shared.window_mgr.lock_or_recover();
        let (vw, hw) = (wm.get_window(v).unwrap(), wm.get_window(h).unwrap());
        assert_eq!((vw.parent, vw.owner, vw.id, vw.style & SBS_VERT), (mle, mle, FID_VERTSCROLL, SBS_VERT));
        assert_eq!((hw.parent, hw.owner, hw.id, hw.style & SBS_VERT), (mle, mle, FID_HORZSCROLL, 0));
        assert_eq!((vw.x + vw.cx, vw.y + vw.cy), (mcx - 2, mcy - 2), "inside the border, top right");
        assert_eq!((hw.x, hw.y, hw.cy), (2, 2, w));
        assert_eq!(hw.x + hw.cx, vw.x, "the bars meet at the corner");
        drop(wm);
        // A plain MLE has none.
        let plain = add_mle(&fx, 0, "");
        assert_eq!(fx.with(plain, |w| (w.mle.vbar, w.mle.hbar)), (0, 0));
    }

    #[test]
    fn mle_scroll_bars_scroll_the_view_and_follow_it() {
        let fx = fixture();
        let text = (0..10).map(|i| format!("L{i}")).collect::<Vec<_>>().join("\r\n");
        let mle = add_mle(&fx, MLS_VSCROLL, &text);
        let shown = |fx: &Fixture| fx.drawn_texts(mle).into_iter().map(|t| t.2).collect::<Vec<_>>();
        assert_eq!(shown(&fx), ["L0", "L1", "L2"]);
        let vbar = fx.with(mle, |w| w.mle.vbar);
        let bar = |fx: &Fixture| fx.with(vbar, |w| (w.scrollbar.pos, w.scrollbar.first, w.scrollbar.last));
        assert_eq!(bar(&fx), (0, 0, 9), "the last line can scroll to the top");
        fx.posted();
        fx.send(mle, WM_VSCROLL, FID_VERTSCROLL, SB_LINEDOWN << 16);
        assert_eq!(shown(&fx), ["L1", "L2", "L3"], "one line down, the caret left where it was");
        assert_eq!(fx.caret(mle), 0);
        assert_eq!(bar(&fx).0, 1);
        let notes: Vec<u32> = fx.posted().into_iter().filter(|m| m.1 == WM_CONTROL).map(|m| m.2 >> 16).collect();
        assert_eq!(notes, [MLN_VSCROLL]);
        fx.send(mle, WM_VSCROLL, FID_VERTSCROLL, SB_PAGEDOWN << 16);
        assert_eq!(shown(&fx)[0], "L4");
        fx.send(mle, WM_VSCROLL, FID_VERTSCROLL, (SB_SLIDERPOSITION << 16) | 7);
        assert_eq!(shown(&fx), ["L7", "L8", "L9"]);
        fx.send(mle, WM_VSCROLL, FID_VERTSCROLL, SB_PAGEUP << 16);
        fx.send(mle, WM_VSCROLL, FID_VERTSCROLL, SB_PAGEUP << 16);
        fx.send(mle, WM_VSCROLL, FID_VERTSCROLL, SB_PAGEUP << 16);
        assert_eq!(shown(&fx)[0], "L0", "not above the first line");
        // With MLS_LIMITVSCROLL the last line stops at the bottom.
        fx.with(mle, |w| w.style |= MLS_LIMITVSCROLL);
        fx.send(mle, WM_VSCROLL, FID_VERTSCROLL, (SB_SLIDERPOSITION << 16) | 9);
        assert_eq!(shown(&fx), ["L7", "L8", "L9"]);
        // Typing brings the caret's line back into view.
        fx.type_text(mle, "x");
        assert_eq!(shown(&fx)[0], "xL0");
    }

    #[test]
    fn mle_horizontal_bar_scrolls_by_pixels_up_to_the_widest_line() {
        let fx = fixture();
        let long = "a line that is much wider than the multi-line entry field";
        let mle = add_mle(&fx, MLS_HSCROLL, &format!("short\r\n{long}"));
        fx.paint(mle);
        let hbar = fx.with(mle, |w| w.mle.hbar);
        let last = fx.with(hbar, |w| w.scrollbar.last);
        assert!(last > 0);
        fx.send(mle, WM_HSCROLL, FID_HORZSCROLL, SB_LINERIGHT << 16);
        assert_eq!(fx.with(mle, |w| w.mle.h_offset), super::super::pm_mle::MLE_HSCROLL_STEP);
        fx.send(mle, WM_HSCROLL, FID_HORZSCROLL, SB_PAGERIGHT << 16);
        fx.send(mle, WM_HSCROLL, FID_HORZSCROLL, SB_PAGERIGHT << 16);
        fx.send(mle, WM_HSCROLL, FID_HORZSCROLL, SB_PAGERIGHT << 16);
        assert_eq!(fx.with(mle, |w| w.mle.h_offset), last as i32, "no further than the widest line");
        fx.paint(mle);
        assert_eq!(fx.with(hbar, |w| w.scrollbar.pos), last);
        fx.send(mle, WM_HSCROLL, FID_HORZSCROLL, SB_SLIDERTRACK << 16);
        assert_eq!(fx.with(mle, |w| w.mle.h_offset), 0);
    }

    #[test]
    fn mle_line_messages_count_rows_as_shown() {
        let fx = fixture();
        let mle = add_mle(&fx, 0, "ab\r\ncdef\r\n\r\ng");
        assert_eq!(fx.send(mle, MLM_QUERYLINECOUNT, 0, 0), 4);
        assert_eq!(fx.send(mle, MLM_CHARFROMLINE, 1, 0), 4);
        assert_eq!(fx.send(mle, MLM_CHARFROMLINE, 3, 0), 12);
        assert_eq!(fx.send(mle, MLM_CHARFROMLINE, 99, 0), 12, "past the last line: the last");
        assert_eq!(fx.send(mle, MLM_LINEFROMCHAR, 5, 0), 1);
        assert_eq!(fx.send(mle, MLM_LINEFROMCHAR, 13, 0), 3);
        assert_eq!(fx.send(mle, MLM_QUERYLINELENGTH, 5, 0), 5, "def and its CR LF");
        assert_eq!(fx.send(mle, MLM_QUERYLINELENGTH, 12, 0), 1, "the last line has no break");
        fx.send(mle, MLM_SETSEL, 7, 7);
        assert_eq!(fx.send(mle, MLM_LINEFROMCHAR, u32::MAX, 0), 1, "-1: the cursor");
        assert_eq!(fx.send(mle, MLM_CHARFROMLINE, u32::MAX, 0), 4);
        assert_eq!(fx.send(mle, MLM_QUERYFIRSTCHAR, 0, 0), 0);
        assert_eq!(fx.send(mle, MLM_SETFIRSTCHAR, 5, 0), 1);
        assert_eq!(fx.send(mle, MLM_QUERYFIRSTCHAR, 0, 0), 4, "the start of its line");
        assert_eq!(fx.drawn_texts(mle)[0].2, "cdef", "and the paint keeps it");
        // Word wrap makes one long paragraph several lines.
        let wrapped = add_mle(&fx, MLS_WORDWRAP, "aaaa bbbb cccc dddd eeee ffff gggg hhhh iiii jjjj");
        let n = fx.send(wrapped, MLM_QUERYLINECOUNT, 0, 0);
        assert!(n > 1);
        let second = fx.send(wrapped, MLM_CHARFROMLINE, 1, 0);
        assert!(second > 0 && fx.send(wrapped, MLM_LINEFROMCHAR, second, 0) == 1);
    }

    // ── List box ─────────────────────────────────────────────────────────────

    const LIST_RECT: (i32, i32, i32, i32) = (10, 60, 200, 54); // 3 rows

    fn list_with(fx: &Fixture, n: usize) -> u32 {
        let list = fx.add(CLASS_LISTBOX, ID_LIST, LIST_RECT, "");
        fx.with(list, |w| w.listbox_items = (0..n).map(|i| format!("Item {i}")).collect());
        list
    }

    fn selection(fx: &Fixture, list: u32) -> i32 {
        fx.send(list, LM_QUERYSELECTION, LIT_FIRST as u32, 0) as i32
    }

    #[test]
    fn listbox_select_item_and_query_selection() {
        let fx = fixture();
        let list = list_with(&fx, 3);
        assert_eq!(selection(&fx, list), LIT_NONE);

        assert_eq!(fx.send(list, LM_SELECTITEM, 1, 1), 1);
        assert_eq!(selection(&fx, list), 1);
        assert_eq!(fx.posted(), vec![(fx.client, WM_CONTROL, control_msg(ID_LIST, LN_SELECT), list)]);
        // Selecting the selected item again changes nothing: no notification.
        assert_eq!(fx.send(list, LM_SELECTITEM, 1, 1), 1);
        assert_eq!(fx.posted(), vec![]);

        // A list of one selection ignores where to start (pm_listbox.rs).
        assert_eq!(fx.send(list, LM_QUERYSELECTION, 1, 0), 1);
        assert_eq!(fx.send(list, LM_QUERYSELECTION, 0xFFFF, 0), 1, "MPFROMSHORT(LIT_FIRST)");

        // Deselecting another item fails and leaves the selection alone.
        assert_eq!(fx.send(list, LM_SELECTITEM, 2, 0), 0);
        assert_eq!(selection(&fx, list), 1);
        assert_eq!(fx.send(list, LM_SELECTITEM, 1, 0), 1);
        assert_eq!(selection(&fx, list), LIT_NONE);
        assert_eq!(fx.posted().len(), 1);

        // LIT_NONE deselects everything, as a SHORT or a LONG.
        fx.send(list, LM_SELECTITEM, 2, 1);
        assert_eq!(fx.send(list, LM_SELECTITEM, 0xFFFF, 0), 1);
        assert_eq!(selection(&fx, list), LIT_NONE);
        fx.send(list, LM_SELECTITEM, 2, 1);
        assert_eq!(fx.send(list, LM_SELECTITEM, LIT_NONE as u32, 1), 1);
        assert_eq!(selection(&fx, list), LIT_NONE);
    }

    #[test]
    fn listbox_rejects_out_of_range_indices() {
        let fx = fixture();
        let list = list_with(&fx, 3);
        fx.send(list, LM_SELECTITEM, 0, 1);
        fx.posted();
        for bad in [3u32, 100, 0x7FFF, 0xFFFE, 0x8000] {
            assert_eq!(fx.send(list, LM_SELECTITEM, bad, 1), 0, "index {bad:#x}");
            assert_eq!(fx.send(list, LM_SELECTITEM, bad, 0), 0, "index {bad:#x}");
        }
        assert_eq!(selection(&fx, list), 0, "selection untouched");
        assert_eq!(fx.posted(), vec![]);
        // Not a list box at all / unknown window.
        let empty = list_with(&fx, 0);
        assert_eq!(fx.send(empty, LM_SELECTITEM, 0, 1), 0);
        assert_eq!(selection(&fx, empty), LIT_NONE);
        assert_eq!(fx.send(0xDEAD, LM_SELECTITEM, 0, 1), 0);
    }

    #[test]
    fn listbox_click_selects_the_item_under_the_pointer() {
        let fx = fixture();
        let (lx, ly, lcx, lcy) = LIST_RECT;
        let list = list_with(&fx, 2);
        assert_eq!(fx.click(list, 50, control_row_y(lcy, 1) + 5), 1);
        assert_eq!(fx.focus(), list);
        assert_eq!(selection(&fx, list), 1);
        let mut told = fx.posted();
        told.retain(|m| m.1 == WM_CONTROL);
        assert_eq!(told, vec![(fx.client, WM_CONTROL, control_msg(ID_LIST, LN_SETFOCUS), list),
                              (fx.client, WM_CONTROL, control_msg(ID_LIST, LN_SELECT), list)]);

        // The selected row is highlighted and its text drawn in the highlight colour.
        let fills = fx.drawn_fills(list, CONTROL_SELECT_COLOR);
        let row_y = ly + control_row_y(lcy, 1);
        assert_eq!(fills, vec![(lx + 2, row_y, lx + lcx - 2, row_y + CONTROL_LINE_H - 1)], "inside the sunken border");
        let texts = fx.drawn_texts(list);
        assert_eq!(texts[0].3, super::super::CONTROL_TEXT_COLOR);
        assert_eq!((texts[1].2.as_str(), texts[1].3), ("Item 1", CONTROL_SELECT_TEXT_COLOR));

        // A click on the empty third row or in the margins keeps the selection.
        fx.click(list, 50, control_row_y(lcy, 2) + 5);
        fx.click(list, 50, lcy - 1);
        fx.click(list, 50, 0);
        assert_eq!(selection(&fx, list), 1);
        assert_eq!(fx.posted(), vec![]);
    }

    /// PP_HILITEBACKGROUNDCOLOR / PP_HILITEFOREGROUNDCOLOR colour the
    /// selected row.
    #[test]
    fn the_selection_takes_the_highlight_colours() {
        use super::super::pm_presparam::{PP_HILITEBACKGROUNDCOLOR, PP_HILITEFOREGROUNDCOLOR};
        let fx = fixture();
        let list = list_with(&fx, 2);
        fx.with(list, |w| {
            w.pres_params.set(PP_HILITEBACKGROUNDCOLOR, &0x0000_8000u32.to_le_bytes());
            w.pres_params.set(PP_HILITEFOREGROUNDCOLOR, &0x00FF_FF00u32.to_le_bytes());
        });
        fx.click(list, 50, control_row_y(LIST_RECT.3, 1) + 5);
        assert_eq!(fx.drawn_fills(list, 0x0000_8000).len(), 1, "the row in the highlight background");
        assert!(fx.drawn_fills(list, CONTROL_SELECT_COLOR).is_empty());
        assert!(fx.drawn_texts(list).iter().any(|t| t.2 == "Item 1" && t.3 == 0x00FF_FF00), "its text in the highlight colour");
    }

    /// Rows follow the list's PP_FONTNAMESIZE (an owner's item height still
    /// wins); clicks map to the taller rows.
    #[test]
    fn list_rows_follow_the_font() {
        use super::super::pm_presparam::PP_FONTNAMESIZE;
        let fx = fixture();
        let list = list_with(&fx, 3);
        let row = || { let wm = fx.loader.shared.window_mgr.lock_or_recover(); list_row_h(&wm, wm.get_window(list).unwrap()) };
        assert_eq!(row(), CONTROL_LINE_H, "the system font's line");
        fx.with(list, |w| { w.pres_params.set(PP_FONTNAMESIZE, b"14.Helv\0"); });
        let px = fx.loader.shared.window_mgr.lock_or_recover().pres_font(list).unwrap().px as i32;
        assert!(px > CONTROL_LINE_H);
        assert_eq!(row(), px, "the face's line");
        fx.click(list, 50, row_y_of(LIST_RECT.3, 1, px) + 2);
        assert_eq!(selection(&fx, list), 1, "a click on the second big row picks the second item");
        assert_eq!(rows_of(LIST_RECT.3, px), 2, "two of the bigger rows fit where three did");
        fx.with(list, |w| w.item_height = 20);
        assert_eq!(row(), 20, "the owner's item height wins");
    }

    #[test]
    fn listbox_enter_and_double_click_notify_ln_enter() {
        let fx = fixture();
        let lcy = LIST_RECT.3;
        let list = list_with(&fx, 2);
        let at = |row: usize| (50u32) | (((control_row_y(lcy, row) + 5) as u32) << 16);
        fx.click(list, 50, control_row_y(lcy, 0) + 5);
        fx.posted();
        fx.vkey(list, VK_ENTER);
        let posted = fx.posted();
        assert_eq!(posted[0], (fx.client, WM_CONTROL, control_msg(ID_LIST, LN_ENTER), list));
        assert_eq!((posted.len(), posted[1].1), (2, WM_CHAR), "then Enter goes on to the owner");

        // The second press of a double click selects, then reports LN_ENTER.
        assert_eq!(fx.send(list, WM_BUTTON1DBLCLK, at(1), 0), 1);
        assert_eq!(selection(&fx, list), 1);
        assert_eq!(fx.posted(), vec![(fx.client, WM_CONTROL, control_msg(ID_LIST, LN_SELECT), list),
                                     (fx.client, WM_CONTROL, control_msg(ID_LIST, LN_ENTER), list)]);
        fx.send(list, WM_BUTTON1UP, at(1), 0);
        // Not on an item: no LN_ENTER.
        fx.send(list, WM_BUTTON1DBLCLK, at(2), 0);
        assert_eq!(fx.posted(), vec![]);
        // A disabled list box ignores it.
        fx.with(list, |w| w.style |= WS_DISABLED);
        assert_eq!(fx.send(list, WM_BUTTON1DBLCLK, at(0), 0), 0);
        assert_eq!(fx.posted(), vec![]);
    }

    #[test]
    fn double_clicks_on_other_controls_act_as_presses() {
        let fx = fixture();
        let entry = fx.add(CLASS_ENTRYFIELD, ID_ENTRY, ENTRY_RECT, "hello");
        let x = CONTROL_TEXT_INSET + system_width("he");
        fx.send(entry, WM_BUTTON1DBLCLK, x as u32 | (5 << 16), 0);
        assert_eq!(fx.focus(), entry);
        assert_eq!(fx.caret(entry), 2);
    }

    /// All selected items, walked with LM_QUERYSELECTION as an application does.
    fn all_selected(fx: &Fixture, list: u32) -> Vec<i32> {
        let mut out = Vec::new();
        let mut after = LIT_FIRST;
        loop {
            let i = fx.send(list, LM_QUERYSELECTION, after as u32 & 0xFFFF, 0) as i32;
            if i == LIT_NONE { return out; }
            out.push(i);
            after = i;
        }
    }

    fn press_row(fx: &Fixture, list: u32, row: usize, kc: u32) {
        let mp1 = 50 | (((control_row_y(LIST_RECT.3, row) + 5) as u32) << 16);
        fx.send(list, WM_BUTTON1DOWN, mp1, kc << 16);
        fx.send(list, WM_BUTTON1UP, mp1, kc << 16);
    }

    /// The lines of dashed focus marks in `color` among `ops`.
    fn focus_mark_lines(ops: &[DrawOp], color: u32) -> usize {
        ops.iter().filter(|op| matches!(op, DrawOp::Line { style, color: c, .. }
            if *style == super::super::pm_button::FOCUS_MARK_STYLE && *c == color)).count()
    }

    #[test]
    fn a_focused_list_marks_its_cursor_item() {
        let fx = fixture();
        let list = list_with(&fx, 3);
        // Not focused, nothing selected: no mark.
        assert_eq!(focus_mark_lines(&fx.paint(list), CONTROL_EMPHASIS_COLOR), 0);
        // A click focuses a single-selection list and puts the cursor on the
        // selected row: the mark is drawn in white over the highlight.
        press_row(&fx, list, 1, 0);
        let ops = fx.paint(list);
        assert_eq!(focus_mark_lines(&ops, CONTROL_SELECT_TEXT_COLOR), 4, "{ops:?}");
        assert_eq!(focus_mark_lines(&ops, CONTROL_EMPHASIS_COLOR), 0);
        // The mark goes around the cursor row, inside the border.
        let ys: Vec<i32> = ops.iter().filter_map(|op| match op {
            DrawOp::Line { style, y1, y2, .. } if *style == super::super::pm_button::FOCUS_MARK_STYLE
                => Some([*y1, *y2]), _ => None }).flatten().collect();
        let fills = fx.drawn_fills(list, CONTROL_SELECT_COLOR);
        assert_eq!(fills.len(), 1);
        let (_, row_bottom, _, row_top) = fills[0];
        assert_eq!((*ys.iter().min().unwrap(), *ys.iter().max().unwrap()), (row_bottom, row_top));
        // Losing the focus removes it.
        fx.loader.shared.window_mgr.lock_or_recover().start_focus(0);
        let ops = fx.paint(list);
        assert_eq!(focus_mark_lines(&ops, CONTROL_SELECT_TEXT_COLOR) + focus_mark_lines(&ops, CONTROL_EMPHASIS_COLOR), 0);
    }

    #[test]
    fn multiple_selection_list_toggles_items_by_click_and_space() {
        let fx = fixture();
        let list = list_with(&fx, 3);
        fx.with(list, |w| w.style |= LS_MULTIPLESEL);
        press_row(&fx, list, 0, 0);
        press_row(&fx, list, 2, 0);
        assert_eq!(all_selected(&fx, list), [0, 2]);
        press_row(&fx, list, 0, 0);
        assert_eq!(all_selected(&fx, list), [2]);
        let selects = fx.posted().iter().filter(|m| m.2 == control_msg(ID_LIST, LN_SELECT)).count();
        assert_eq!(selects, 3, "one LN_SELECT per toggle");

        // Arrow keys move only the cursor; Space toggles the cursor item.
        assert_eq!(fx.vkey(list, VK_UP), 1);
        // LIT_CURSOR asks for the cursor item, as a SHORT or a LONG.
        assert_eq!(fx.send(list, LM_QUERYSELECTION, LIT_CURSOR as u32 & 0xFFFF, 0), 0);
        assert_eq!(fx.send(list, LM_QUERYSELECTION, LIT_CURSOR as u32, 0), 0);
        assert_eq!(all_selected(&fx, list), [2]);
        assert_eq!(fx.vkey(list, VK_SPACE), 1);
        assert_eq!(all_selected(&fx, list), [0, 2]);
        // The typed character of the same key is swallowed, not toggled again.
        fx.type_text(list, " ");
        assert_eq!(all_selected(&fx, list), [0, 2]);
        assert!(fx.posted().iter().all(|m| m.1 != WM_CHAR), "Space is the list's own key");

        // LM_SELECTITEM adds and removes items without touching the others.
        assert_eq!(fx.send(list, LM_SELECTITEM, 1, 1), 1);
        assert_eq!(all_selected(&fx, list), [0, 1, 2]);
        assert_eq!(fx.send(list, LM_SELECTITEM, 0, 0), 1);
        assert_eq!(all_selected(&fx, list), [1, 2]);

        // Both selected rows are highlighted, and the cursor row (0, not
        // selected) has the dashed focus mark.
        assert_eq!(fx.drawn_fills(list, CONTROL_SELECT_COLOR).len(), 2);
        assert_eq!(focus_mark_lines(&fx.paint(list), CONTROL_EMPHASIS_COLOR), 4);
        assert_eq!(fx.send(list, LM_SELECTITEM, LIT_NONE as u32, 0), 1);
        assert_eq!(all_selected(&fx, list), Vec::<i32>::new());
    }

    #[test]
    fn extended_selection_list_selects_ranges_with_shift_and_toggles_with_ctrl() {
        let fx = fixture();
        let list = list_with(&fx, 6);
        fx.with(list, |w| w.style |= LS_EXTENDEDSEL);
        press_row(&fx, list, 0, 0);
        press_row(&fx, list, 2, KC_SHIFT);
        assert_eq!(all_selected(&fx, list), [0, 1, 2]);
        press_row(&fx, list, 1, KC_CTRL);
        assert_eq!(all_selected(&fx, list), [0, 2]);
        press_row(&fx, list, 1, 0);
        assert_eq!(all_selected(&fx, list), [1]);
        // Shift+Down extends from the anchor and scrolls along.
        for _ in 0..4 {
            shift_vkey(&fx, list, VK_DOWN);
        }
        assert_eq!(all_selected(&fx, list), [1, 2, 3, 4, 5]);
        assert_eq!(fx.with(list, |w| w.top_row), 3);
        fx.vkey(list, VK_HOME);
        assert_eq!(all_selected(&fx, list), [0], "a plain move selects one item");
        // Dragging extends the range from the press.
        let at = |row: usize| 50 | (((control_row_y(LIST_RECT.3, row) + 5) as u32) << 16);
        fx.send(list, WM_BUTTON1DOWN, at(0), 0);
        fx.send(list, WM_MOUSEMOVE, at(2), 0);
        fx.send(list, WM_BUTTON1UP, at(2), 0);
        assert_eq!(all_selected(&fx, list), [0, 1, 2]);
    }

    #[test]
    fn listbox_arrow_keys_move_the_selection_and_scroll() {
        let fx = fixture();
        let list = list_with(&fx, 6);
        fx.click(list, 50, 0); // focus only: bottom margin
        assert_eq!(selection(&fx, list), LIT_NONE);
        let shown = |fx: &Fixture| fx.drawn_texts(list).into_iter().map(|t| t.2).collect::<Vec<_>>();

        assert_eq!(fx.vkey(list, VK_DOWN), 1);
        assert_eq!(selection(&fx, list), 0, "first Down selects the first item");
        fx.vkey(list, VK_UP);
        assert_eq!(selection(&fx, list), 0, "Up stops at the top");
        assert_eq!(fx.posted().iter().filter(|m| m.2 == control_msg(ID_LIST, LN_SELECT)).count(), 1);

        for _ in 0..3 { fx.vkey(list, VK_DOWN); }
        assert_eq!(selection(&fx, list), 3);
        assert_eq!(shown(&fx), ["Item 1", "Item 2", "Item 3"], "scrolled to keep it visible");
        assert_eq!(fx.drawn_fills(list, CONTROL_SELECT_COLOR).len(), 1);
        for _ in 0..9 { fx.vkey(list, VK_DOWN); }
        assert_eq!(selection(&fx, list), 5, "Down stops at the bottom");
        assert_eq!(shown(&fx), ["Item 3", "Item 4", "Item 5"]);
        fx.vkey(list, VK_HOME);
        assert_eq!(selection(&fx, list), 0);
        assert_eq!(shown(&fx), ["Item 0", "Item 1", "Item 2"]);
        fx.vkey(list, VK_END);
        assert_eq!(selection(&fx, list), 5);

        // A click maps through the scroll offset: top row is now item 3.
        fx.click(list, 50, control_row_y(LIST_RECT.3, 0) + 1);
        assert_eq!(selection(&fx, list), 3);

        // Other keys go to the owner; an empty list consumes arrows quietly.
        fx.posted();
        assert_eq!(fx.send(list, WM_CHAR, KC_CHAR, b'x' as u32), 0);
        assert_eq!(fx.posted(), vec![(fx.client, WM_CHAR, KC_CHAR, b'x' as u32)]);
        let empty = list_with(&fx, 0);
        assert_eq!(fx.vkey(empty, VK_DOWN), 1);
        assert_eq!(selection(&fx, empty), LIT_NONE);
        assert_eq!(fx.posted(), vec![]);
    }

    #[test]
    fn listbox_selection_follows_items_inserted_before_it() {
        let fx = fixture();
        let list = list_with(&fx, 3);
        fx.send(list, LM_SELECTITEM, 1, 1);
        // mp2 = 0: empty item text, no guest memory needed.
        assert_eq!(fx.send(list, LM_INSERTITEM, 0, 0), 0);
        assert_eq!(selection(&fx, list), 2, "same item, shifted down by the insert");
        assert_eq!(fx.send(list, LM_INSERTITEM, LIT_END, 0), 4);
        assert_eq!(selection(&fx, list), 2, "appending does not move it");
    }

    // ── selection and clipboard ──────────────────────────────────────────

    fn shift_vkey(fx: &Fixture, hwnd: u32, vk: u32) -> u32 {
        fx.send(hwnd, WM_CHAR, KC_VIRTUALKEY | KC_SCANCODE | KC_SHIFT, vk << WM_CHAR_VKEY_SHIFT)
    }

    fn sel(fx: &Fixture, hwnd: u32) -> (usize, usize) {
        fx.with(hwnd, |w| (w.edit_anchor, w.edit_caret))
    }

    /// x offset (relative to the control) of the caret position before `n`
    /// characters of `text`.
    fn x_of(text: &str, n: usize) -> i32 {
        CONTROL_TEXT_INSET + system_width(&text.chars().take(n).collect::<String>())
    }

    #[test]
    fn dragging_selects_and_the_release_lets_go() {
        let fx = fixture();
        let text = "drag over me";
        let entry = fx.add(CLASS_ENTRYFIELD, ID_ENTRY, ENTRY_RECT, text);
        fx.click(entry, x_of(text, 5), 12);
        assert_eq!(sel(&fx, entry), (5, 5));
        assert_eq!(fx.loader.shared.window_mgr.lock_or_recover().pressed_control, entry);
        let at = |x: i32| (x as u32 & 0xFFFF) | (12 << 16);
        fx.send(entry, WM_MOUSEMOVE, at(x_of(text, 9)), 0);
        assert_eq!(sel(&fx, entry), (5, 9));
        fx.send(entry, WM_MOUSEMOVE, at(x_of(text, 2)), 0);
        assert_eq!(sel(&fx, entry), (5, 2), "back past the anchor");
        fx.send(entry, WM_BUTTON1UP, at(x_of(text, 2)), 0);
        assert_eq!(fx.loader.shared.window_mgr.lock_or_recover().pressed_control, 0);
        // Moves after the release do nothing.
        fx.send(entry, WM_MOUSEMOVE, at(x_of(text, 11)), 0);
        assert_eq!(sel(&fx, entry), (5, 2));
        // A new click starts over.
        fx.click(entry, x_of(text, 7), 12);
        assert_eq!(sel(&fx, entry), (7, 7));
    }

    #[test]
    fn shift_arrows_select_and_typing_replaces_the_selection() {
        let fx = fixture();
        let entry = fx.add(CLASS_ENTRYFIELD, ID_ENTRY, ENTRY_RECT, "abcdef");
        fx.click(entry, 5, 12);
        fx.vkey(entry, VK_HOME);
        for _ in 0..3 {
            shift_vkey(&fx, entry, VK_RIGHT);
        }
        assert_eq!(sel(&fx, entry), (0, 3));
        fx.type_text(entry, "Z");
        assert_eq!((fx.text(entry).as_str(), sel(&fx, entry)), ("Zdef", (1, 1)));
        assert!(fx.posted().iter().any(|&(h, m, mp1, _)| h == fx.client && m == WM_CONTROL
                                       && mp1 == (EN_CHANGE << 16) | ID_ENTRY));
    }

    #[test]
    fn the_selection_is_highlighted_while_focused() {
        let fx = fixture();
        let entry = fx.add(CLASS_ENTRYFIELD, ID_ENTRY, ENTRY_RECT, "abcdef");
        fx.with(entry, |w| (w.edit_anchor, w.edit_caret) = (1, 4));
        assert!(fx.drawn_fills(entry, CONTROL_SELECT_COLOR).is_empty(), "not without the focus");
        fx.loader.set_focus_window(entry);
        let fills = fx.drawn_fills(entry, CONTROL_SELECT_COLOR);
        assert_eq!(fills.len(), 1);
        let (x, _, _, _) = ENTRY_RECT;
        let (x1, _, x2, _) = fills[0];
        assert_eq!((x1, x2 + 1), (x + x_of("abcdef", 1), x + x_of("abcdef", 4)));
        let texts = fx.drawn_texts(entry);
        assert!(texts.iter().any(|(_, _, t, c)| t == "bcd" && *c == CONTROL_SELECT_TEXT_COLOR));
    }

    #[test]
    fn mle_selection_spans_lines() {
        let fx = fixture();
        let mle = fx.add(CLASS_MLE, ID_MLE, MLE_RECT, "one\r\ntwo\r\nsix");
        fx.loader.set_focus_window(mle);
        fx.with(mle, |w| (w.edit_anchor, w.edit_caret) = (1, 7));
        // "ne" on the first line, "tw" on the second.
        assert_eq!(fx.drawn_fills(mle, CONTROL_SELECT_COLOR).len(), 2);
        let texts: Vec<String> = fx.drawn_texts(mle).into_iter()
            .filter(|(_, _, _, c)| *c == CONTROL_SELECT_TEXT_COLOR).map(|t| t.2).collect();
        assert_eq!(texts, ["ne", "tw"]);
    }

    /// ADR-0197 addendum 2026-12-16: an `ES_UNREADABLE` field draws an
    /// asterisk per character, keeps its characters, puts none of them on
    /// the clipboard (Cut deletes them), and tells the input method it
    /// takes a password while it has the focus.
    #[test]
    fn an_unreadable_field_shows_asterisks_and_keeps_its_characters() {
        use crate::desktop::proto::TextKind;
        let fx = fixture();
        let entry = fx.add(CLASS_ENTRYFIELD, ID_ENTRY, ENTRY_RECT, "secret");
        let plain = fx.add(CLASS_ENTRYFIELD, ID_ENTRY + 1, (ENTRY_RECT.0, ENTRY_RECT.1 + 40, ENTRY_RECT.2, ENTRY_RECT.3), "open");
        fx.with(entry, |w| w.style |= ES_UNREADABLE);
        let kind = || fx.loader.shared.window_mgr.lock_or_recover().text_input_kind();
        fx.loader.set_focus_window(plain);
        assert_eq!(kind(), TextKind::Text);
        fx.loader.set_focus_window(entry);
        assert_eq!(kind(), TextKind::Password, "the focus on the password");
        let texts: Vec<String> = fx.drawn_texts(entry).into_iter().map(|t| t.2).collect();
        assert!(texts.iter().any(|t| t == "******") && !texts.iter().any(|t| t.contains("secret")), "{texts:?}");
        assert_eq!(fx.text(entry), "secret", "the characters are kept");
        let clip = || fx.loader.shared.window_mgr.lock_or_recover().clip.text.clone();
        fx.loader.shared.window_mgr.lock_or_recover().local_clip_text("before");
        assert_eq!(fx.send(entry, EM_SETSEL, 6 << 16, 0), 1);
        fx.send(entry, EM_COPY, 0, 0);
        assert_eq!(clip(), "before", "Copy leaves the clipboard");
        fx.send(entry, EM_CUT, 0, 0);
        assert_eq!((clip().as_str(), fx.text(entry).as_str()), ("before", ""), "Cut deletes, copying nothing");
    }

    #[test]
    fn clipboard_keys_and_messages_cut_copy_and_paste() {
        let fx = fixture();
        let entry = fx.add(CLASS_ENTRYFIELD, ID_ENTRY, ENTRY_RECT, "copy me");
        fx.loader.set_focus_window(entry);
        let key = |mods: u32, vk: u32| fx.send(entry, WM_CHAR, KC_VIRTUALKEY | KC_SCANCODE | mods, vk << WM_CHAR_VKEY_SHIFT);
        let clip = || fx.loader.shared.window_mgr.lock_or_recover().clip.text.clone();

        fx.with(entry, |w| (w.edit_anchor, w.edit_caret) = (0, 4));
        assert_eq!(key(KC_CTRL, VK_INSERT), 1, "Ctrl+Insert copies");
        assert_eq!((clip().as_str(), fx.text(entry).as_str()), ("copy", "copy me"));
        assert_eq!(key(KC_SHIFT, VK_DELETE), 1, "Shift+Delete cuts");
        assert_eq!((clip().as_str(), fx.text(entry).as_str()), ("copy", " me"));
        fx.vkey(entry, VK_END);
        assert_eq!(key(KC_SHIFT, VK_INSERT), 1, "Shift+Insert pastes");
        assert_eq!(fx.text(entry), " mecopy");
        // The release of a chord is swallowed, not pasted again.
        assert_eq!(fx.send(entry, WM_CHAR, KC_VIRTUALKEY | KC_SHIFT | KC_KEYUP, VK_INSERT << WM_CHAR_VKEY_SHIFT), 1);
        assert_eq!(fx.text(entry), " mecopy");
        // Copying nothing leaves the clipboard alone.
        key(KC_CTRL, VK_INSERT);
        assert_eq!(clip(), "copy");

        // The same through messages; EM_SETSEL / EM_QUERYSEL.
        assert_eq!(fx.send(entry, EM_SETSEL, 1 | (3 << 16), 0), 1);
        assert_eq!(fx.send(entry, EM_QUERYSEL, 0, 0), 1 | (3 << 16));
        assert_eq!(fx.send(entry, EM_COPY, 0, 0), 1, "copied");
        assert_eq!(clip(), "me");
        assert_eq!(fx.send(entry, EM_CLEAR, 0, 0), 1);
        assert_eq!(fx.text(entry), " copy");
        assert_eq!(fx.send(entry, EM_PASTE, 0, 0), 1);
        assert_eq!(fx.text(entry), " mecopy");
        assert_eq!(fx.send(entry, EM_SETSEL, 99, 0), 1);
        assert_eq!(fx.send(entry, EM_QUERYSEL, 0, 0), (7 << 16), "clamped, reported first..last");
    }

    #[test]
    fn mle_selection_messages_report_anchor_and_cursor() {
        let fx = fixture();
        let mle = fx.add(CLASS_MLE, ID_MLE, MLE_RECT, "one\r\ntwo");
        assert_eq!(fx.send(mle, MLM_SETSEL, 6, 1), 1);
        assert_eq!(fx.send(mle, MLM_QUERYSEL, MLFQS_ANCHORSEL, 0), 6);
        assert_eq!(fx.send(mle, MLM_QUERYSEL, MLFQS_CURSORSEL, 0), 1);
        assert_eq!(fx.send(mle, MLM_QUERYSEL, MLFQS_MINSEL, 0), 1);
        assert_eq!(fx.send(mle, MLM_QUERYSEL, MLFQS_MAXSEL, 0), 6);
        assert_eq!(fx.send(mle, MLM_QUERYSEL, MLFQS_MINMAXSEL, 0), 1 | (6 << 16));
        assert_eq!(fx.send(mle, MLM_CUT, 0, 0), 5, "bytes");
        assert_eq!(fx.text(mle), "owo");
        assert_eq!(fx.loader.shared.window_mgr.lock_or_recover().clip.text, "ne\r\nt");
        assert!(fx.posted().iter().any(|&(_, m, mp1, _)| m == WM_CONTROL && mp1 >> 16 == MLN_CHANGE));
    }

    #[test]
    fn shift_click_extends_the_selection() {
        let fx = fixture();
        let text = "Hello world";
        let entry = fx.add(CLASS_ENTRYFIELD, ID_ENTRY, ENTRY_RECT, text);
        let y = ENTRY_RECT.3 / 2;
        fx.click(entry, x_of(text, 2), y);
        let at = |n: usize| (x_of(text, n) as u32 & 0xFFFF) | ((y as u32) << 16);
        fx.send(entry, WM_BUTTON1DOWN, at(7), KC_SHIFT << 16);
        fx.send(entry, WM_BUTTON1UP, at(7), KC_SHIFT << 16);
        assert_eq!(sel(&fx, entry), (2, 7), "anchor kept, caret at the pointer");
        // A plain click drops the selection.
        fx.send(entry, WM_BUTTON1DOWN, at(4), 0);
        assert_eq!(sel(&fx, entry), (4, 4));
    }

    // ── focus notifications ──────────────────────────────────────────────

    #[test]
    fn focus_changes_notify_the_owners() {
        let fx = fixture();
        let entry = fx.add(CLASS_ENTRYFIELD, ID_ENTRY, ENTRY_RECT, "");
        let mle = fx.add(CLASS_MLE, ID_MLE, MLE_RECT, "");
        let list = fx.add(CLASS_LISTBOX, ID_LIST, LIST_RECT, "");
        let notes = |fx: &Fixture| fx.posted().into_iter()
            .filter(|m| m.1 == WM_CONTROL).map(|m| (m.0, m.2, m.3)).collect::<Vec<_>>();
        let c = fx.client;

        fx.click(entry, 5, 5);
        assert_eq!(notes(&fx), [(c, control_msg(ID_ENTRY, EN_SETFOCUS), entry)]);
        fx.click(entry, 5, 5);
        assert_eq!(notes(&fx), [], "no notification while the focus stays");
        fx.click(mle, 5, 5);
        assert_eq!(notes(&fx), [(c, control_msg(ID_ENTRY, EN_KILLFOCUS), entry),
                                (c, control_msg(ID_MLE, MLN_SETFOCUS), mle)]);
        fx.loader.set_focus_window(list);
        assert_eq!(notes(&fx), [(c, control_msg(ID_MLE, MLN_KILLFOCUS), mle),
                                (c, control_msg(ID_LIST, LN_SETFOCUS), list)]);
        fx.loader.set_focus_window(0);
        assert_eq!(notes(&fx), [(c, control_msg(ID_LIST, LN_KILLFOCUS), list)]);

        // So do a container and a value set (WM_CONTROL is sent to them by
        // the queue's thread, as to the others).
        use super::super::pm_container::{CN_KILLFOCUS, CN_SETFOCUS};
        for (class, id, gets, loses) in [("WC_CONTAINER", 8, CN_SETFOCUS, CN_KILLFOCUS), ("WC_VALUESET", 9, VN_SETFOCUS, VN_KILLFOCUS)] {
            let h = fx.add(class, id, (10, 200, 80, 60), "");
            fx.loader.set_focus_window(h);
            fx.loader.set_focus_window(0);
            assert_eq!(notes(&fx), [(c, control_msg(id, gets), h), (c, control_msg(id, loses), h)], "{class}");
        }

        // Windows other than these controls have no focus notifications.
        let button = fx.add("WC_BUTTON", 7, (300, 10, 80, 30), "OK");
        fx.loader.set_focus_window(button);
        fx.loader.set_focus_window(fx.client);
        assert_eq!(notes(&fx), []);
    }

    // ── list box deletion ────────────────────────────────────────────────

    #[test]
    fn listbox_delete_item_keeps_the_selection_on_its_item() {
        let fx = fixture();
        let list = list_with(&fx, 5);
        fx.send(list, LM_SELECTITEM, 3, 1);
        fx.posted();
        assert_eq!(fx.send(list, LM_DELETEITEM, 1, 0), 4, "items left");
        assert_eq!(selection(&fx, list), 2, "the selected item moved up");
        assert_eq!(fx.with(list, |w| w.listbox_items.clone()), ["Item 0", "Item 2", "Item 3", "Item 4"]);
        assert_eq!(fx.send(list, LM_DELETEITEM, 3, 0), 3, "after the selection");
        assert_eq!(selection(&fx, list), 2);
        assert_eq!(fx.send(list, LM_DELETEITEM, 2, 0), 2, "the selected item");
        assert_eq!(selection(&fx, list), LIT_NONE);
        // Out of range: nothing removed.
        for bad in [2, 0xFFFF, 0x7FFF] {
            assert_eq!(fx.send(list, LM_DELETEITEM, bad, 0), 2, "index {bad:#x}");
        }
        assert_eq!(fx.posted(), [], "deleting sends no LN_SELECT");
        assert_eq!(fx.send(list, LM_QUERYITEMCOUNT, 0, 0), 2);
    }

    #[test]
    fn listbox_delete_all_empties_it() {
        let fx = fixture();
        let list = list_with(&fx, 6);
        fx.vkey(list, VK_END); // select and scroll
        assert_eq!(fx.send(list, LM_DELETEALL, 0, 0), 1);
        assert_eq!(fx.send(list, LM_QUERYITEMCOUNT, 0, 0), 0);
        assert_eq!(selection(&fx, list), LIT_NONE);
        assert_eq!(fx.with(list, |w| w.top_row), 0);
        assert!(fx.drawn_texts(list).is_empty());
        // Items added afterwards show from the top.
        fx.with(list, |w| w.listbox_items.push("New".into()));
        assert_eq!(fx.drawn_texts(list).into_iter().map(|t| t.2).collect::<Vec<_>>(), ["New"]);
    }

    // ── page keys ────────────────────────────────────────────────────────

    #[test]
    fn page_keys_move_a_list_selection_by_the_visible_rows() {
        let fx = fixture();
        let list = list_with(&fx, 8); // 3 rows visible: a page is 3 items
        fx.send(list, LM_SELECTITEM, 0, 1);
        assert_eq!(fx.vkey(list, VK_PAGEDOWN), 1);
        assert_eq!(selection(&fx, list), 3);
        fx.vkey(list, VK_PAGEDOWN);
        fx.vkey(list, VK_PAGEDOWN);
        assert_eq!(selection(&fx, list), 7, "stops at the last item");
        fx.vkey(list, VK_PAGEUP);
        assert_eq!(selection(&fx, list), 4);
        for _ in 0..4 { fx.vkey(list, VK_PAGEUP); }
        assert_eq!(selection(&fx, list), 0);
    }

    #[test]
    fn page_keys_move_the_mle_caret_and_scroll_by_a_page() {
        let fx = fixture();
        let text = (0..10).map(|i| format!("Line {i}")).collect::<Vec<_>>().join("\r\n");
        let mle = fx.add(CLASS_MLE, ID_MLE, MLE_RECT, &text); // 3 rows: a page is 2 lines
        let line_of = |fx: &Fixture| fx.with(mle, |w| edit_buffer(w, true, system_font(FIXTURE_CP)).caret_line().0);
        fx.paint(mle);
        assert_eq!(fx.vkey(mle, VK_PAGEDOWN), 1);
        assert_eq!(line_of(&fx), 2);
        assert_eq!(fx.with(mle, |w| w.top_row), 2, "the view scrolls with the caret");
        let shown = |fx: &Fixture| fx.drawn_texts(mle).into_iter().map(|t| t.2).collect::<Vec<_>>();
        assert_eq!(shown(&fx), ["Line 2", "Line 3", "Line 4"]);
        for _ in 0..6 { fx.vkey(mle, VK_PAGEDOWN); }
        assert_eq!(line_of(&fx), 9, "stops at the last line");
        assert_eq!(shown(&fx), ["Line 7", "Line 8", "Line 9"]);
        // Shift+PageUp selects back a page.
        shift_vkey(&fx, mle, VK_PAGEUP);
        assert_eq!(line_of(&fx), 7);
        assert!(fx.with(mle, |w| w.edit_anchor != w.edit_caret));
        // An entry field has no pages: the key goes to the owner.
        let entry = fx.add(CLASS_ENTRYFIELD, ID_ENTRY, ENTRY_RECT, "x");
        fx.posted();
        assert_eq!(fx.vkey(entry, VK_PAGEDOWN), 0);
        assert!(fx.posted().iter().any(|m| m.0 == fx.client && m.1 == WM_CHAR));
    }

    // ── read-only ────────────────────────────────────────────────────────

    #[test]
    fn read_only_fields_select_and_copy_but_keep_their_text() {
        let fx = fixture();
        let entry = fx.add(CLASS_ENTRYFIELD, ID_ENTRY, ENTRY_RECT, "Fixed");
        fx.with(entry, |w| w.style |= ES_READONLY);
        fx.click(entry, 1, 5);
        fx.posted();
        fx.type_text(entry, "xy");
        fx.vkey(entry, VK_DELETE);
        assert_eq!(fx.text(entry), "Fixed");
        assert_eq!(fx.caret(entry), 0, "typing does not move the caret");
        for _ in 0..3 { shift_vkey(&fx, entry, VK_RIGHT); }
        assert_eq!(sel(&fx, entry), (0, 3), "selection still works");
        fx.vkey(entry, VK_BACKSPACE);
        assert_eq!((fx.text(entry), sel(&fx, entry)), ("Fixed".to_string(), (0, 3)));
        assert_eq!(fx.send(entry, EM_COPY, 0, 0), 1);
        assert_eq!(fx.loader.shared.window_mgr.lock_or_recover().clip.text, "Fix");
        for vk in [VK_INSERT, VK_DELETE] { shift_vkey(&fx, entry, vk); }
        assert_eq!(fx.text(entry), "Fixed", "nor do the clipboard's keys");
        assert!(fx.posted().iter().all(|m| m.1 != WM_CONTROL), "no EN_CHANGE");

        // EM_SETREADONLY returns the previous state; EM_QUERYREADONLY reports it.
        assert_eq!(fx.send(entry, EM_QUERYREADONLY, 0, 0), 1);
        assert_eq!(fx.send(entry, EM_SETREADONLY, 0, 0), 1);
        assert_eq!(fx.send(entry, EM_QUERYREADONLY, 0, 0), 0);
        assert_eq!(fx.send(entry, EM_SETREADONLY, 0, 0), 0);
        fx.type_text(entry, "!");
        assert_eq!(fx.text(entry), "!ed", "typing replaces the selected \"Fix\"");
    }

    #[test]
    fn read_only_mle_through_mlm_setreadonly() {
        let fx = fixture();
        let mle = fx.add(CLASS_MLE, ID_MLE, MLE_RECT, "ab\r\ncd");
        assert_eq!(fx.send(mle, MLM_QUERYREADONLY, 0, 0), 0);
        assert_eq!(fx.send(mle, MLM_SETREADONLY, 1, 0), 0);
        assert_eq!(fx.with(mle, |w| w.style & MLS_READONLY), MLS_READONLY);
        assert_eq!(fx.send(mle, MLM_QUERYREADONLY, 0, 0), 1);
        fx.click(mle, 1, MLE_RECT.3 - 5);
        fx.vkey(mle, VK_ENTER);
        fx.type_text(mle, "z");
        fx.vkey(mle, VK_DOWN);
        assert_eq!(fx.text(mle), "ab\r\ncd");
        assert_eq!(fx.caret(mle), 4, "movement still works");
        // At its limits too nothing is typed, so nothing is too much.
        fx.with(mle, |w| w.text_limit = 1);
        fx.type_text(mle, "z");
        assert!(fx.with(mle, |w| w.mle.overflow.is_none()));
        // The entry-field message does not apply to an MLE.
        assert_eq!(fx.send(mle, EM_SETREADONLY, 0, 0), 0);
        assert_eq!(fx.send(mle, MLM_QUERYREADONLY, 0, 0), 1);
    }

    // ── caret blink ──────────────────────────────────────────────────────

    /// While the GUI thread moves or sizes the frame, its text controls
    /// draw no caret; afterwards they do again.
    #[test]
    fn a_tracked_frame_hides_the_caret() {
        let fx = fixture();
        let entry = fx.add(CLASS_ENTRYFIELD, ID_ENTRY, ENTRY_RECT, "abc");
        fx.click(entry, 2, 5);
        assert_eq!(fx.caret_bars(entry).len(), 1);
        let frame = fx.loader.shared.window_mgr.lock_or_recover().find_frame_for_hwnd(entry);
        fx.loader.shared.window_mgr.lock_or_recover().set_tracked_frame(Some(frame));
        assert!(fx.caret_bars(entry).is_empty(), "hidden while tracked");
        fx.loader.shared.window_mgr.lock_or_recover().set_tracked_frame(Some(frame + 1));
        assert_eq!(fx.caret_bars(entry).len(), 1, "another frame's tracking leaves it");
        fx.loader.shared.window_mgr.lock_or_recover().set_tracked_frame(None);
        assert_eq!(fx.caret_bars(entry).len(), 1);
    }

    #[test]
    fn tid_cursor_timers_blink_the_caret_and_input_shows_it() {
        let fx = fixture();
        let entry = fx.add(CLASS_ENTRYFIELD, ID_ENTRY, ENTRY_RECT, "abc");
        let other = fx.add(CLASS_ENTRYFIELD, ID_ENTRY + 1, (10, 150, 200, 25), "x");
        fx.click(entry, 2, 5);
        let blink = |h: u32| fx.send(h, WM_TIMER, TID_CURSOR, 0);
        assert_eq!(fx.caret_bars(entry).len(), 1);
        blink(entry);
        assert!(fx.caret_bars(entry).is_empty(), "off phase");
        blink(entry);
        assert_eq!(fx.caret_bars(entry).len(), 1, "on again");
        blink(entry);
        fx.type_text(entry, "d");
        assert_eq!(fx.caret_bars(entry).len(), 1, "typing shows the caret at once");
        blink(entry);
        fx.vkey(entry, VK_LEFT);
        assert_eq!(fx.caret_bars(entry).len(), 1, "so does a movement key");
        // Only the focus window blinks; another keeps its caret on for later.
        blink(other);
        assert!(!fx.with(other, |w| w.caret_off));
        blink(entry);
        fx.click(other, 2, 5);
        blink(other);
        fx.click(entry, 2, 5);
        assert_eq!(fx.caret_bars(entry).len(), 1, "regaining the focus shows the caret");
        // Other timers are the owner's business, not the caret's.
        fx.send(entry, WM_TIMER, 1, 0);
        assert_eq!(fx.caret_bars(entry).len(), 1);
    }

    #[test]
    fn caret_blink_timers_go_to_a_focused_text_control_and_do_not_pile_up() {
        let fx = fixture();
        let entry = fx.add(CLASS_ENTRYFIELD, ID_ENTRY, ENTRY_RECT, "abc");
        let list = list_with(&fx, 2);
        let post = || fx.loader.shared.window_mgr.lock_or_recover().post_caret_blink();
        assert_eq!(post(), None, "no focus window");
        fx.click(list, 50, 0);
        fx.posted();
        assert_eq!(post(), None, "a list box has no caret");
        fx.click(entry, 2, 5);
        fx.posted();
        assert_eq!(post(), Some(entry));
        assert_eq!(post(), Some(entry));
        assert_eq!(fx.posted(), vec![(entry, WM_TIMER, TID_CURSOR, 0)], "one pending at a time");
        fx.with(entry, |w| w.style |= WS_DISABLED);
        assert_eq!(post(), None, "a disabled field does not blink");
    }

    // ── word wrap ────────────────────────────────────────────────────────

    #[test]
    fn mle_word_wrap_paints_rows_that_fit_and_can_be_switched_off() {
        let fx = fixture();
        let (mx, _, mcx, mcy) = MLE_RECT;
        let text = "The quick brown fox jumps over the lazy dog";
        let mle = fx.add(CLASS_MLE, ID_MLE, MLE_RECT, text);
        let rows = |fx: &Fixture| fx.drawn_texts(mle).into_iter().map(|t| t.2).collect::<Vec<_>>();
        let one_clipped_row = |rows: Vec<String>| rows.len() == 1 && text.starts_with(rows[0].as_str());
        assert!(one_clipped_row(rows(&fx)), "no wrap by default");
        assert_eq!(fx.send(mle, MLM_QUERYWRAP, 0, 0), 0);

        assert_eq!(fx.send(mle, MLM_SETWRAP, 1, 0), 1);
        assert_eq!(fx.send(mle, MLM_QUERYWRAP, 0, 0), 1);
        let wrapped = rows(&fx);
        assert!(wrapped.len() > 1, "{wrapped:?}");
        assert_eq!(wrapped.concat(), text, "rows split the text without losing any of it");
        let room = mcx - 2 * CONTROL_TEXT_INSET - CARET_W;
        for row in &wrapped {
            assert!(system_width(row.trim_end()) <= room, "{row:?} is wider than {room}");
            assert!(row.ends_with(' ') || row.ends_with("dog"), "{row:?} breaks after a space");
        }
        let texts = fx.drawn_texts(mle);
        assert_eq!(texts[1].0, mx + CONTROL_TEXT_INSET, "every row starts at the left edge");
        assert_eq!(texts[1].1, MLE_RECT.1 + control_row_y(mcy, 1));

        // Down moves by rows; the caret is reported on its row.
        fx.click(mle, 1, control_row_y(mcy, 0) + 3);
        assert_eq!(fx.caret(mle), 0);
        fx.vkey(mle, VK_DOWN);
        assert_eq!(fx.caret(mle), wrapped[0].chars().count());
        assert_eq!(fx.with(mle, |w| edit_buffer(w, true, system_font(FIXTURE_CP)).caret_line()), (1, 0));

        fx.send(mle, MLM_SETWRAP, 0, 0);
        assert!(one_clipped_row(rows(&fx)));
        // The entry-field and list-box classes ignore the MLE message.
        let entry = fx.add(CLASS_ENTRYFIELD, ID_ENTRY, ENTRY_RECT, "x");
        assert_eq!(fx.send(entry, MLM_SETWRAP, 1, 0), 0);
        assert_eq!(fx.with(entry, |w| w.style & MLS_WORDWRAP), 0);
    }

    #[test]
    fn mle_word_wrap_style_rewraps_as_text_is_typed() {
        let fx = fixture();
        let mle = fx.add(CLASS_MLE, ID_MLE, MLE_RECT, "");
        fx.with(mle, |w| w.style |= MLS_WORDWRAP);
        fx.click(mle, 1, control_row_y(MLE_RECT.3, 0) + 3);
        fx.type_text(mle, "aaaa bbbb cccc dddd eeee ffff gggg hhhh");
        let lines = fx.with(mle, |w| edit_buffer(w, true, system_font(FIXTURE_CP)).lines().len());
        assert!(lines > 1, "typing past the edge starts a new row");
        assert_eq!(fx.with(mle, |w| w.mle.h_offset), 0, "no horizontal scroll while wrapping");
        assert_eq!(fx.text(mle), "aaaa bbbb cccc dddd eeee ffff gggg hhhh", "no line breaks are inserted");
    }

    // ── dragging past the edge ───────────────────────────────────────────

    #[test]
    fn row_under_pointer_reaches_one_row_past_the_view() {
        let cy = MLE_RECT.3; // 3 rows
        assert_eq!(row_under_pointer_of(4, cy, control_row_y(cy, 0) + 1, CONTROL_LINE_H), Some(4));
        assert_eq!(row_under_pointer_of(4, cy, control_row_y(cy, 2) + 1, CONTROL_LINE_H), Some(6));
        assert_eq!(row_under_pointer_of(4, cy, cy - 1, CONTROL_LINE_H), Some(4), "top margin: first row");
        assert_eq!(row_under_pointer_of(4, cy, 0, CONTROL_LINE_H), Some(6), "bottom margin: last row");
        assert_eq!(row_under_pointer_of(4, cy, cy, CONTROL_LINE_H), Some(3), "above the control");
        assert_eq!(row_under_pointer_of(4, cy, -1, CONTROL_LINE_H), Some(7), "below the control");
        assert_eq!(row_under_pointer_of(0, cy, cy + 50, CONTROL_LINE_H), None, "nothing above the first row");
    }

    #[test]
    fn dragging_below_an_mle_scrolls_it_a_line_per_move() {
        let fx = fixture();
        let text = (0..8).map(|i| format!("L{i}")).collect::<Vec<_>>().join("\r\n");
        let mle = fx.add(CLASS_MLE, ID_MLE, MLE_RECT, &text);
        let line_of = |fx: &Fixture| fx.with(mle, |w| edit_buffer(w, true, system_font(FIXTURE_CP)).caret_line().0);
        fx.click(mle, 2, control_row_y(MLE_RECT.3, 0) + 2);
        let below = (2u32 & 0xFFFF) | ((-5i32 as u32 & 0xFFFF) << 16);
        for want in 3..=7 {
            fx.send(mle, WM_MOUSEMOVE, below, 0);
            fx.paint(mle); // painting scrolls the view to the caret
            assert_eq!(line_of(&fx), want);
            assert_eq!(fx.with(mle, |w| w.top_row), want - 2);
        }
        fx.send(mle, WM_MOUSEMOVE, below, 0);
        assert_eq!(line_of(&fx), 7, "stops at the last line");
        // And back up above the control.
        let above = (2u32 & 0xFFFF) | ((MLE_RECT.3 as u32 + 3) << 16);
        fx.send(mle, WM_MOUSEMOVE, above, 0);
        fx.paint(mle);
        assert_eq!(line_of(&fx), 4);
        assert_eq!(fx.with(mle, |w| w.edit_anchor), 0, "the selection still starts at the click");
    }

    #[test]
    fn dragging_below_a_list_box_scrolls_it_an_item_per_move() {
        let fx = fixture();
        let list = list_with(&fx, 6);
        fx.click(list, 50, control_row_y(LIST_RECT.3, 0) + 2);
        assert_eq!(selection(&fx, list), 0);
        let below = 50 | ((-5i32 as u32 & 0xFFFF) << 16);
        for want in 3..=5 {
            fx.send(list, WM_MOUSEMOVE, below, 0);
            assert_eq!(selection(&fx, list), want);
        }
        fx.send(list, WM_MOUSEMOVE, below, 0);
        assert_eq!(selection(&fx, list), 5, "stops at the last item");
        fx.send(list, WM_BUTTON1UP, below, 0);
        let empty = fx.add(CLASS_LISTBOX, 9, (300, 60, 100, 54), "");
        fx.click(empty, 5, 5);
        assert_eq!(fx.send(empty, WM_MOUSEMOVE, below, 0), 1);
        assert_eq!(selection(&fx, empty), LIT_NONE, "an empty list has nothing to select");
    }

    #[test]
    fn drag_scroll_timer_keeps_scrolling_while_the_pointer_rests_outside() {
        let fx = fixture();
        let list = list_with(&fx, 6);
        let post = || fx.loader.shared.window_mgr.lock_or_recover().post_drag_scroll();
        assert_eq!(post(), None, "nothing held");
        fx.click(list, 50, control_row_y(LIST_RECT.3, 0) + 2);
        fx.posted();
        assert_eq!(post(), None, "the pointer is inside the list");
        let below = 50 | ((-5i32 as u32 & 0xFFFF) << 16);
        fx.send(list, WM_MOUSEMOVE, below, 0);
        assert_eq!(selection(&fx, list), 3);
        fx.posted();
        // The pointer rests below: each tick scrolls an item further.
        assert_eq!(post(), Some(list));
        assert_eq!(post(), Some(list));
        assert_eq!(fx.posted(), vec![(list, WM_TIMER, TID_SCROLL, 0)], "one pending at a time");
        fx.send(list, WM_TIMER, TID_SCROLL, 0);
        assert_eq!(selection(&fx, list), 4);
        fx.send(list, WM_TIMER, TID_SCROLL, 0);
        assert_eq!(selection(&fx, list), 5);
        // Back inside, a tick does nothing; released, nothing is posted.
        fx.send(list, WM_MOUSEMOVE, 50 | ((control_row_y(LIST_RECT.3, 0) as u32 + 2) << 16), 0);
        let sel = selection(&fx, list);
        assert_eq!(fx.send(list, WM_TIMER, TID_SCROLL, 0), 0);
        assert_eq!(selection(&fx, list), sel);
        fx.send(list, WM_MOUSEMOVE, below, 0);
        fx.send(list, WM_BUTTON1UP, below, 0);
        assert_eq!(post(), None, "released");
        assert_eq!(fx.send(list, WM_TIMER, TID_SCROLL, 0), 0, "a stale tick is ignored");
    }

    #[test]
    fn drag_scroll_timer_scrolls_an_mle_a_line_per_tick() {
        let fx = fixture();
        let text = (0..8).map(|i| format!("L{i}")).collect::<Vec<_>>().join("\r\n");
        let mle = fx.add(CLASS_MLE, ID_MLE, MLE_RECT, &text);
        let line_of = |fx: &Fixture| fx.with(mle, |w| edit_buffer(w, true, system_font(FIXTURE_CP)).caret_line().0);
        fx.click(mle, 2, control_row_y(MLE_RECT.3, 0) + 2);
        fx.send(mle, WM_MOUSEMOVE, 2 | ((-5i32 as u32 & 0xFFFF) << 16), 0);
        assert_eq!(line_of(&fx), 3);
        for want in 4..=7 {
            fx.send(mle, WM_TIMER, TID_SCROLL, 0);
            assert_eq!(line_of(&fx), want);
            assert_eq!(fx.with(mle, |w| w.top_row), want - 2, "the view follows");
        }
        // An entry field takes the timer too (the pointer left of it).
        let entry = fx.add(CLASS_ENTRYFIELD, ID_ENTRY, ENTRY_RECT, "hello");
        fx.click(entry, 190, 12);
        fx.send(entry, WM_MOUSEMOVE, (-5i32 as u32 & 0xFFFF) | (12 << 16), 0);
        assert_eq!(fx.with(entry, |w| (w.edit_anchor, w.edit_caret)), (5, 0));
        assert_eq!(fx.send(entry, WM_TIMER, TID_SCROLL, 0), 1);
        assert_eq!(fx.with(entry, |w| (w.edit_anchor, w.edit_caret)), (5, 0));
    }

    #[test]
    fn the_caret_of_the_focused_text_control_places_the_input_method() {
        let fx = fixture();
        let (ex, ey, ecx, ecy) = ENTRY_RECT;
        let entry = fx.add(CLASS_ENTRYFIELD, ID_ENTRY, ENTRY_RECT, "hello");
        let area = |fx: &Fixture| fx.loader.shared.window_mgr.lock_or_recover().text_caret;
        fx.paint(entry);
        assert_eq!(area(&fx), None, "no focus, no caret");
        fx.click(entry, CONTROL_TEXT_INSET + system_width("he"), 12);
        let caret = area(&fx).expect("caret noted when painted with the focus");
        let line_y = ey + (ecy - CONTROL_LINE_H) / 2;
        assert_eq!((caret.hwnd, caret.frame, caret.line, caret.cursor),
                   (entry, fx.frame, (ex, line_y, ecx, CONTROL_LINE_H), CONTROL_TEXT_INSET + system_width("he")));
        // Round six: with the face and colours the field draws its text in.
        assert_eq!(caret.face.family, crate::gui::font::FontSpec::system().family);
        assert_eq!(caret.fg, 0, "black text");
        let field = fx.loader.shared.window_mgr.lock_or_recover().sys_colors.get(SYSCLR_ENTRYFIELD).unwrap();
        assert_eq!(caret.bg, field, "on the entry field's colour");
        assert_eq!(fx.loader.shared.window_mgr.lock_or_recover().text_input_style(), Some((caret.face, caret.fg, caret.bg)),
                   "the focused control's style");
        // The blink's off phase keeps the area.
        fx.send(entry, WM_TIMER, TID_CURSOR, 0);
        assert!(fx.caret_bars(entry).is_empty());
        assert_eq!(area(&fx), Some(caret));

        // In screen coordinates (origin top-left) on a 768-px desktop, with
        // the frame at (100, 50) and no border.
        fx.with(fx.frame, |w| (w.x, w.y) = (100, 50));
        let screen = fx.loader.shared.window_mgr.lock_or_recover().text_input_area(768);
        assert_eq!(screen, Some(((100 + ex, 768 - 50 - line_y - CONTROL_LINE_H, ecx, CONTROL_LINE_H),
                                 caret.cursor)));
        // A bordered frame shifts the client right by the border.
        fx.with(fx.frame, |w| w.frame_flags = FCF_SIZEBORDER);
        let screen = fx.loader.shared.window_mgr.lock_or_recover().text_input_area(768);
        assert_eq!(screen.unwrap().0.0, 100 + CHROME_BORDER_W + ex);

        // An MLE notes the caret's row.
        let mle = fx.add(CLASS_MLE, ID_MLE, MLE_RECT, "ab\r\ncd");
        fx.click(mle, CONTROL_TEXT_INSET + 1, control_row_y(MLE_RECT.3, 1) + 2);
        let caret = area(&fx).unwrap();
        assert_eq!(caret.hwnd, mle);
        assert_eq!(caret.line.1, MLE_RECT.1 + control_row_y(MLE_RECT.3, 1));
        assert_eq!(fx.loader.shared.window_mgr.lock_or_recover().text_input_area(768).unwrap().1,
                   caret.cursor);

        // What each takes, for Warpine's input methods (ADR-0215).
        let takes = |hwnd| {
            let mut wm = fx.loader.shared.window_mgr.lock_or_recover();
            wm.start_focus(hwnd);
            wm.input_type()
        };
        use crate::desktop::proto::InputType;
        assert_eq!([entry, mle, fx.frame].map(takes), [Some(InputType::Text), Some(InputType::Text), None]);
        fx.with(entry, |w| w.style |= ES_UNREADABLE);
        fx.with(mle, |w| w.style |= MLS_READONLY);
        assert_eq!([entry, mle].map(takes), [Some(InputType::Password), None]);
        fx.with(entry, |w| w.style ^= ES_UNREADABLE | ES_READONLY);
        assert_eq!(takes(entry), None);

        // Focus elsewhere: no area until a text control has it again.
        fx.loader.set_focus_window(0);
        assert_eq!(fx.loader.shared.window_mgr.lock_or_recover().text_input_area(768), None);
    }

    fn put_str(fx: &Fixture, at: u32, t: &str) -> u32 {
        fx.loader.guest_write_bytes(at, format!("{t}\0").as_bytes()).unwrap();
        at
    }

    /// The wheel's and a finger's scrolling (ADR-0240): within the list, the
    /// selection left as it is.
    #[test]
    fn a_list_box_scrolls_by_lines_and_pages() {
        let fx = fixture();
        let list = list_with(&fx, 30);
        let page = fx.with(list, |w| { w.cy = 5 * CONTROL_LINE_H + 4; rows_of(w.cy, CONTROL_LINE_H) as u32 });
        let scrolled = |command: u32| { fx.send(list, WM_VSCROLL, 0, command << 16); fx.send(list, LM_QUERYTOPINDEX, 0, 0) };
        assert_eq!([SB_LINEUP, SB_LINEDOWN, SB_LINEDOWN, SB_LINEUP].map(scrolled), [0, 1, 2, 1]);
        assert_eq!([SB_PAGEDOWN, SB_ENDSCROLL, SB_PAGEUP, SB_PAGEUP].map(scrolled), [1 + page, 1 + page, 1, 0]);
        for _ in 0..40 { scrolled(SB_LINEDOWN); }
        assert_eq!(scrolled(SB_LINEDOWN), 30 - page, "the last page");
        assert_eq!(fx.send(list, LM_QUERYSELECTION, LIT_FIRST as u32, 0), LIT_NONE as u32);
    }

    #[test]
    fn list_item_text_handles_and_top_index_messages() {
        let fx = fixture();
        let list = list_with(&fx, 5);
        let buf = 0x0008_0000;
        assert_eq!(fx.send(list, LM_QUERYITEMTEXT, 2 | (16 << 16), buf), 6);
        assert_eq!(fx.loader.guest_read_bytes(buf, 7).unwrap(), b"Item 2\0");
        assert_eq!(fx.send(list, LM_QUERYITEMTEXT, 2 | (4 << 16), buf), 3, "cut to cchMax - 1");
        assert_eq!(fx.loader.guest_read_bytes(buf, 4).unwrap(), b"Ite\0");
        assert_eq!(fx.send(list, LM_QUERYITEMTEXTLENGTH, 4, 0), 6);
        assert_eq!(fx.send(list, LM_QUERYITEMTEXTLENGTH, 9, 0) as i32, LIT_ERROR);
        let t = put_str(&fx, 0x0008_0100, "Changed");
        assert_eq!(fx.send(list, LM_SETITEMTEXT, 1, t), 1);
        assert_eq!(fx.with(list, |w| w.listbox_items[1].clone()), "Changed");
        assert_eq!(fx.send(list, LM_SETITEMHANDLE, 3, 0xCAFE), 1);
        assert_eq!(fx.send(list, LM_QUERYITEMHANDLE, 3, 0), 0xCAFE);
        assert_eq!(fx.send(list, LM_QUERYITEMHANDLE, 2, 0), 0);
        // Handles follow their items when one is inserted before them.
        fx.send(list, LM_INSERTITEM, 0, t);
        assert_eq!(fx.send(list, LM_QUERYITEMHANDLE, 4, 0), 0xCAFE);
        assert_eq!(fx.send(list, LM_SETTOPINDEX, 2, 0), 1);
        assert_eq!(fx.send(list, LM_QUERYTOPINDEX, 0, 0), 2);
        assert_eq!(fx.send(list, LM_SETTOPINDEX, 99, 0), 0);
        assert_eq!(fx.send(list, LM_SETITEMHEIGHT, 30, 0), 1);
        assert_eq!(fx.with(list, |w| w.item_height), 30);
    }

    /// ADR-0214: a WE program's item handle is pointer-sized. A pointer
    /// into the pool's window, one into the reservation area and a value
    /// that is no address are each kept as given and come back whole;
    /// a 32-bit value is as before, and another message's parameter past
    /// 32 bits that is no pointer is still refused.
    #[test]
    fn a_we_programs_item_handle_is_kept_whole() {
        use crate::loader::we_exec::take_whole_result;
        let fx = fixture();
        let l = &fx.loader;
        l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let list = fx.add(CLASS_LISTBOX, ID_LIST, LIST_RECT, "");
        for i in 0..2u32 {
            let t = put_str(&fx, 0x0008_0000 + 32 * i, "item");
            fx.send(list, LM_INSERTITEM, LIT_END & 0xFFFF, t);
        }
        let ask = |i: u64| {
            let low = l.with_builtin_message(list, LM_QUERYITEMHANDLE, i, 0, |a, b| fx.send(list, LM_QUERYITEMHANDLE, a, b)).unwrap();
            take_whole_result(low)
        };
        for (i, handle) in [(0u64, WE_HIGH_BASE + 0x1000), (1, 0x80_0000_1000), (0, 0xFEDC_BA98_7654_3210), (1, 0xCAFE)] {
            assert_eq!(l.with_builtin_message(list, LM_SETITEMHANDLE, i, handle, |a, b| fx.send(list, LM_SETITEMHANDLE, a, b)), Some(1), "{handle:#x}");
            assert_eq!(ask(i), handle, "whole, neither lowered nor a stand-in");
        }
        assert_eq!(ask(0), 0xFEDC_BA98_7654_3210, "the other item's is its own");
        assert_eq!(fx.with(list, |w| w.item_handles.clone()), vec![0xFEDC_BA98_7654_3210, 0xCAFE]);
        // Only the handle is a value: an index past 32 bits is none.
        assert_eq!(l.with_builtin_message(list, LM_SELECTITEM, 0xFEDC_BA98_7654_3210, 1, |_, _| ()), None);
        assert_eq!(l.value_mparams(list, LM_SETITEMHANDLE, 0, 0xCAFE), 0, "a 32-bit value asks nothing");
        // A handler reached outside such a message takes its 32 bits.
        assert_eq!(crate::loader::we_exec::message_value(2, 0x7654_3210), 0x7654_3210);
    }

    #[test]
    fn list_search_and_sorted_insertion() {
        let items: Vec<String> = ["apple", "Banana", "cherry", "banana split"].iter().map(|s| s.to_string()).collect();
        assert_eq!(search_items(&items, "banana", 0, None), Some(1), "whole text, any case");
        assert_eq!(search_items(&items, "banana", LSS_CASESENSITIVE, None), None);
        assert_eq!(search_items(&items, "ban", LSS_PREFIX, Some(1)), Some(3), "after the start");
        assert_eq!(search_items(&items, "an", LSS_SUBSTRING, Some(3)), Some(1), "wraps round");
        let fx = fixture();
        let list = fx.add(CLASS_LISTBOX, ID_LIST, LIST_RECT, "");
        for (i, t) in ["pear", "apple", "fig"].iter().enumerate() {
            let at = put_str(&fx, 0x0008_0000 + 32 * i as u32, t);
            fx.send(list, LM_INSERTITEM, LIT_SORTASCENDING as u32 & 0xFFFF, at);
        }
        assert_eq!(fx.with(list, |w| w.listbox_items.clone()), vec!["apple", "fig", "pear"]);
        let needle = put_str(&fx, 0x0008_0200, "FI");
        assert_eq!(fx.send(list, LM_SEARCHSTRING, LSS_PREFIX | ((LIT_FIRST as u32 & 0xFFFF) << 16), needle), 1);
    }

    #[test]
    fn owner_drawn_rows_take_the_measured_height() {
        let fx = fixture();
        let list = list_with(&fx, 5);
        fx.with(list, |w| w.item_height = 18);
        // LIST_RECT is 54 high: two 18-pel rows fit (the top inset).
        let texts = fx.drawn_texts(list);
        assert_eq!(texts.len(), 2);
        assert_eq!(fx.loader.list_item_rect(list, 1), Some((1, 54 - CONTROL_ROWS_TOP_INSET - 36, 199, 54 - CONTROL_ROWS_TOP_INSET - 18)));
        assert_eq!(fx.loader.list_item_rect(list, 2), None);
    }

    #[test]
    fn centred_and_right_aligned_entry_fields_and_the_text_limit() {
        let fx = fixture();
        let entry = fx.add(CLASS_ENTRYFIELD, ID_ENTRY, ENTRY_RECT, "ab");
        let left = fx.drawn_texts(entry)[0].0;
        fx.with(entry, |w| w.style |= ES_LEFT);
        assert_eq!(fx.drawn_texts(entry)[0].0, left, "as without a style");
        fx.with(entry, |w| w.style |= ES_RIGHT);
        let right = fx.drawn_texts(entry)[0].0;
        fx.with(entry, |w| w.style = (w.style & !ES_RIGHT) | ES_CENTER);
        let centre = fx.drawn_texts(entry)[0].0;
        assert!(left < centre && centre < right, "{left} {centre} {right}");
        assert_eq!(fx.send(entry, EM_SETTEXTLIMIT, 3, 0), 1);
        fx.loader.set_focus_window(entry);
        fx.with(entry, |w| (w.edit_anchor, w.edit_caret) = (2, 2));
        fx.type_text(entry, "cd");
        assert_eq!(fx.text(entry), "abc", "typing stops at the limit");
    }
}
