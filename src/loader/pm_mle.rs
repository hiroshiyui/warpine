// SPDX-License-Identifier: GPL-3.0-or-later

//! The multi-line entry field's text messages (`WC_MLE`, ADR-0148), after
//! the PM Reference's `MLM_*` pages:
//!
//! * `MLM_QUERYCHANGED` / `MLM_SETCHANGED`: the changed flag, set by every
//!   change the user or a message makes; `MLM_SETCHANGED` returns the flag
//!   it replaces.
//! * `MLM_QUERYUNDO` / `MLM_UNDO` / `MLM_RESETUNDO`: one level of undo.
//!   `MLM_UNDO` puts back the text and selection from before the last
//!   change; undoing again redoes it. Characters typed one after another are
//!   one change.
//! * Warpine's own (ADR-0174, `<os2/warpine.h>`): `MLM_WRPSETUNDOLEVELS`
//!   (mp1 the levels, 1 to `MAX_UNDO_LEVELS`; returns the previous) keeps a
//!   history of that many changes: `MLM_UNDO` then steps back one change at
//!   a time (it no longer redoes), `MLM_WRPREDO` steps forward again,
//!   `MLM_WRPQUERYREDO` tells whether it can, and a new change ends what
//!   could be redone. `MLM_WRPQUERYUNDOLEVELS` gives the levels. The history
//!   keeps at most `MAX_UNDO_BYTES` of text; the oldest changes go first. One
//!   level, the default, is OS/2's undo above.
//! * `MLM_QUERYTEXTLENGTH`: the text's length in bytes of the window's
//!   codepage, line ends as stored.
//! * `MLM_SETTEXTLIMIT` / `MLM_QUERYTEXTLIMIT`: the most characters the
//!   text may hold (0: no limit, Warpine's default). Typing stops at it.
//! * `MLM_INSERT`: the NUL-terminated text at mp1 replaces the selection;
//!   the result is the number of bytes inserted.
//! * `MLM_DELETE`: mp2 characters from insertion point mp1 go; the result
//!   is the number deleted.
//! * `MLM_SEARCH`: mp1 the `MLFSEARCH_*` flags, mp2 a `MLE_SEARCHDATA`. The
//!   text `pchFind` (`cchFind` bytes, or NUL-terminated when -1) is looked
//!   for from `iptStart` up to `iptStop` (-1: the end), case ignored unless
//!   `MLFSEARCH_CASESENSITIVE`. Found: `iptStart` is moved to it, `cchFound`
//!   set, and with `MLFSEARCH_SELECTMATCH` it is selected; the result is
//!   TRUE. `MLFSEARCH_CHANGEALL` replaces every match in the range with
//!   `pchReplace` (`cchReplace` bytes, or NUL-terminated).
//!
//! * `MLM_SETIMPORTEXPORT` / `MLM_QUERYIMPORTEXPORT`: the transfer buffer
//!   (mp1 its address, mp2 its size, at most 64 KB) that `MLM_IMPORT` and
//!   `MLM_EXPORT` use.
//! * `MLM_FORMAT`: the line ends of the text that crosses it, mp1
//!   `MLFIE_CFTEXT` (CR LF, the default), `MLFIE_NOTRANS` (LF) or
//!   `MLFIE_WINFMT` (CR LF, and CR CR LF where word wrap breaks a line);
//!   `MLFIE_RTF` is refused.
//! * `MLM_IMPORT`: mp1 a `PIPT`, mp2 a byte count: that many bytes of the
//!   buffer are inserted at `*mp1` (a soft break CR CR LF dropped in
//!   `MLFIE_WINFMT`), and `*mp1` moves past them; the result is the bytes
//!   imported.
//! * `MLM_EXPORT`: mp1 a `PIPT`, mp2 a `PULONG` byte count: text from
//!   `*mp1` is written to the buffer in the format, whole characters and
//!   line ends, until the count or the buffer is used up; `*mp1` moves past
//!   it and `*mp2` goes down by the bytes written, which are the result.
//! * `MLM_QUERYFORMATTEXTLENGTH`: mp1 an insertion point, mp2 a number of
//!   characters: the bytes they take exported. `MLM_QUERYFORMATLINELENGTH`:
//!   mp1 an insertion point: the bytes from it to the end of its line, the
//!   line end included.
//! * `MLM_QUERYSELTEXT`: the selection written at mp1 in the format, with
//!   a NUL; the result is its bytes.
//! * `MLM_SETTABSTOP` / `MLM_QUERYTABSTOP`: the tab interval in pels.
//! * `MLM_DISABLEREFRESH` / `MLM_ENABLEREFRESH`: drawing stops (the MLE
//!   stays as it is on the screen) and starts again with a repaint.
//! * `MLM_SETFORMATRECT` / `MLM_QUERYFORMATRECT`: mp1 a `POINTL`, the width
//!   and height of the format rectangle, mp2 the `MLFFMTRECT_*` flags:
//!   with `MLFFMTRECT_LIMITHORZ` word wrap breaks lines at its width;
//!   with `MLFFMTRECT_LIMITVERT` typing that would take the text below its
//!   height is refused and the owner sent `MLN_PIXVERTOVERFLOW` (mp2 the
//!   pels it overflows by), `MLN_PIXHORZOVERFLOW` for a line past the
//!   width with `MLFFMTRECT_LIMITHORZ` and no word wrap; an owner that
//!   answers TRUE (having made room) has the key typed again. A rectangle
//!   whose limits the text already passes is refused (FALSE, its size
//!   replaced by the overflow). `MLFFMTRECT_MATCHWINDOW` makes it follow
//!   the window again.
//! * Messages taking the text past the format rectangle's limits are
//!   refused and the owner sent `MLN_OVERFLOW` with an `MLEOVERFLOW`
//!   (`mle_change_fits`): `MLM_SETFONT` (`MLFEFR_FONT`), `MLM_SETTABSTOP`
//!   (`MLFEFR_TABSTOP`), `MLM_SETWRAP` (`MLFEFR_WORDWRAP`), `MLM_IMPORT`,
//!   `MLM_DELETE`, `MLM_CUT`, `MLM_PASTE`, `MLM_UNDO` (`MLFEFR_TEXT`); past
//!   the text limit `MLM_IMPORT`, `MLM_PASTE` and `MLM_UNDO` send
//!   `MLFETL_TEXTBYTES` with the bytes over, and a key `MLN_TEXTOVERFLOW`
//!   (TRUE types it again), as the PM Reference's MLE `WM_CONTROL` says.
//! * Tab characters are drawn at the tab stops, and the Tab key types one
//!   unless the MLE has `MLS_IGNORETAB` (then the key goes to the owner).
//! * `MLM_SETFONT` / `MLM_QUERYFONT`: mp1 a `FATTRS`; the font is the MLE's
//!   `PP_FONTNAMESIZE` (NULL: none, the system font), its rows as high as
//!   its line; `MLM_QUERYFONT` answers TRUE for the system font.
//! * `MLM_SETTEXTCOLOR` / `MLM_SETBACKCOLOR` (mp1 the colour, mp2
//!   `MLE_INDEX` or `MLE_RGB`) set the MLE's `PP_FOREGROUNDCOLOR` /
//!   `PP_BACKGROUNDCOLOR` and return the previous colour;
//!   `MLM_QUERYTEXTCOLOR` / `MLM_QUERYBACKCOLOR` (mp1 the mode) the colour.
//!
//! Each change tells the owner `MLN_CHANGE`.
//!
//! Unverified (Warpine's own): the undo grouping of typed characters,
//! `MLM_QUERYUNDO`'s answer (TRUE, no operation type), the default limit,
//! that `WinSetWindowText` leaves the changed flag alone, and positions
//! counted in characters; `MLM_EXPORT`'s and `MLM_QUERYFORMAT*`'s counts in
//! bytes of the window's codepage, the selection kept (moved with the text)
//! by `MLM_IMPORT`, `MLM_QUERYSELTEXT`'s NUL, the default tab interval and
//! that tab stops count from each row's start; a key retried once after
//! the owner's TRUE (refused without another notification should it
//! overflow again), the notification posted when the owner has no
//! procedure; `MLN_OVERFLOW` queued after the message refused, a refused
//! text change, `nBytesOver` in characters (see `doc/unverified.md`); the font and colour messages kept as
//! presentation parameters (`WM_PRESPARAMCHANGED` not sent), the colour
//! index answered for an RGB colour, a smaller font keeping the system
//! font's rows.

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::pm_types::OS2Window;
use super::guest_ptr::GuestPtr;
use super::we_exec::message_pointer;
use super::pm_presparam::{PP_BACKGROUNDCOLOR, PP_BACKGROUNDCOLORINDEX, PP_FONTNAMESIZE, PP_FOREGROUNDCOLOR,
                           PP_FOREGROUNDCOLORINDEX};

/// Where `MLE_SEARCHDATA`'s members are: cb, pchFind, pchReplace,
/// cchFind, cchReplace, iptStart, iptStop, cchFound (cchReplace is the two
/// bytes after cchFind).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SearchLayout {
    find: u32,
    replace: u32,
    cch_find: u32,
    start: u32,
    stop: u32,
    cch_found: u32,
    /// The bytes of each of its two pointers.
    pointer: u32,
}

/// The 32-bit layout (natural alignment, as in the Toolkit's `pmwin.h`).
const SEARCH_32: SearchLayout =
    SearchLayout { find: 4, replace: 8, cch_find: 12, start: 16, stop: 20, cch_found: 24, pointer: 4 };
/// A WE program's (ADR-0148 addendum): the SDK's `pmctl.h` packs it to 4
/// with 8-byte pointers, so everything after pchFind moves.
const SEARCH_64: SearchLayout =
    SearchLayout { find: 4, replace: 12, cch_find: 20, start: 24, stop: 28, cch_found: 32, pointer: 8 };
/// The largest transfer buffer (the PM Reference: 64 KB).
pub const MAX_TRANSFER: u32 = 64 * 1024;
/// The tab interval in pels an MLE starts with (Warpine's own).
pub const DEFAULT_TAB_STOP: i32 = 64;

/// The colour indices `MLM_QUERYTEXTCOLOR` / `MLM_QUERYBACKCOLOR` answer
/// in `MLE_INDEX` mode: black, white and `CLR_BLUE` … `CLR_PALEGRAY`.
fn mle_color_indices() -> impl Iterator<Item = i32> {
    [CLR_BLACK, CLR_WHITE].into_iter().chain(1..=CLR_PALEGRAY)
}

/// The longest text read for `MLM_INSERT` and `MLM_SEARCH`.
const MAX_MLE_TEXT: usize = 1 << 20;
/// The most characters an MLE holds whatever its text limit (code review
/// 2026-12-03: MLFSEARCH_CHANGEALL with a long replacement grew a text
/// without bound).
pub const MAX_MLE_CHARS: usize = 16 << 20;

/// Warpine's own MLE messages (ADR-0174): an undo history of more than one
/// change, and redo. In the range of Warpine's own messages (`WM_WRPBUS`
/// 0x0FB0, `WM_WRPHOSTNOTE` 0x0FB1).
pub const MLM_WRPSETUNDOLEVELS: u32 = 0x0FB2;
pub const MLM_WRPQUERYUNDOLEVELS: u32 = 0x0FB3;
pub const MLM_WRPREDO: u32 = 0x0FB4;
pub const MLM_WRPQUERYREDO: u32 = 0x0FB5;
/// The most changes an MLE's undo history keeps (ADR-0174).
pub const MAX_UNDO_LEVELS: usize = 1000;
/// The most text, in bytes, an MLE's undo and redo histories keep together;
/// the oldest changes go first (ADR-0174).
pub const MAX_UNDO_BYTES: usize = 64 << 20;

/// The text and selection before a change.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    text: String,
    anchor: usize,
    caret: usize,
}

impl Snapshot {
    pub fn of(win: &OS2Window) -> Snapshot {
        Snapshot { text: win.text.clone(), anchor: win.edit_anchor, caret: win.edit_caret }
    }
}

/// What a change an MLE refuses for overflowing puts back: its text,
/// selection, style, presentation parameters and MLE state.
pub struct Saved {
    text: String,
    sel: (usize, usize),
    style: u32,
    pres_params: super::pm_presparam::PresParams,
    mle: MleState,
}

impl Saved {
    pub fn of(win: &OS2Window) -> Saved {
        Saved { text: win.text.clone(), sel: (win.edit_anchor, win.edit_caret), style: win.style,
                pres_params: win.pres_params.clone(), mle: win.mle.clone() }
    }

    pub fn restore(self, win: &mut OS2Window) {
        win.text = self.text;
        (win.edit_anchor, win.edit_caret) = self.sel;
        win.style = self.style;
        win.pres_params = self.pres_params;
        win.mle = self.mle;
    }
}

/// An MLE's changed flag, undo state and view.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MleState {
    pub changed: bool,
    /// The changes to undo, the last on top (at most one with one level),
    /// and those undone to redo (ADR-0174). Shared, so saving the state
    /// before a change copies no text.
    undo: Vec<std::sync::Arc<Snapshot>>,
    redo: Vec<std::sync::Arc<Snapshot>>,
    /// `MLM_WRPSETUNDOLEVELS`'s levels; 0 (the default) is 1, OS/2's.
    levels: usize,
    /// The last change was a typed character (the next one joins it).
    typing: bool,
    /// Its scroll bars (`MLS_VSCROLL`, `MLS_HSCROLL`; 0: none).
    pub vbar: u32,
    pub hbar: u32,
    /// Pixels the whole view is scrolled to the right.
    pub h_offset: i32,
    /// The selection and text length the view last followed: the view
    /// scrolls to the caret only when they change, and otherwise stays
    /// where the scroll bars, the wheel or `MLM_SETFIRSTCHAR` put it.
    pub followed: Option<ViewKey>,
    /// `MLM_SETIMPORTEXPORT`'s buffer: address and size (0: none).
    pub transfer: (u32, u32),
    /// `MLM_FORMAT`'s format (`MLFIE_*`).
    pub format: u32,
    /// `MLM_SETTABSTOP`'s interval in pels (0: the default).
    pub tab_stop: i32,
    /// `MLM_SETFORMATRECT`'s size and flags, when one was set.
    pub format_rect: Option<(i32, i32, u32)>,
    /// The overflow the last key was refused for (`MLN_PIX*OVERFLOW` and
    /// pels, `MLN_TEXTOVERFLOW` and characters), until its owner is told.
    pub overflow: Option<(u32, u32)>,
}

/// The text `MLM_EXPORT` writes for the stored character at `i` (a CR LF
/// pair as one line end) in `format`, after a soft line break when
/// `soft_before`: the text and the next index.
pub fn export_piece(chars: &[char], i: usize, format: u32, soft_before: bool) -> (usize, String) {
    let eol = if format == MLFIE_NOTRANS { "\n" } else { "\r\n" };
    let mut out = if soft_before && format == MLFIE_WINFMT { "\r\r\n".to_string() } else { String::new() };
    let next = match chars[i] {
        '\r' if chars.get(i + 1) == Some(&'\n') => { out.push_str(eol); i + 2 }
        '\n' => { out.push_str(eol); i + 1 }
        c => { out.push(c); i + 1 }
    };
    (next, out)
}

/// Imported text in `format` as the MLE keeps it: `MLFIE_WINFMT`'s soft
/// line breaks (CR CR LF) dropped; line ends kept as they come.
pub fn import_text(text: &str, format: u32) -> String {
    if format == MLFIE_WINFMT { text.replace("\r\r\n", "") } else { text.to_string() }
}

/// Where word wrap breaks a line without a line end: the first character
/// of each such display row.
pub fn soft_breaks(lines: &[std::ops::Range<usize>]) -> std::collections::HashSet<usize> {
    lines.windows(2).filter(|p| p[0].end == p[1].start && p[1].start > p[0].start).map(|p| p[1].start).collect()
}

/// What the view follows: anchor, caret and text length.
pub type ViewKey = (usize, usize, usize);

impl MleState {
    /// The changes kept: 1 (OS/2's) unless `MLM_WRPSETUNDOLEVELS` set more.
    pub fn levels(&self) -> usize {
        self.levels.max(1)
    }

    /// `MLM_WRPSETUNDOLEVELS`: keep `n` changes (clamped to 1 ..=
    /// `MAX_UNDO_LEVELS`); the oldest go, and with one level nothing can be
    /// redone. Returns the levels before.
    pub fn set_levels(&mut self, n: usize) -> usize {
        let old = self.levels();
        self.levels = n.clamp(1, MAX_UNDO_LEVELS);
        if self.levels == 1 { self.redo.clear(); }
        self.trim();
        old
    }

    /// The text changed from `before`; `typed` for a typed character, which
    /// joins a run of them in one undo step. A new change ends what could be
    /// redone.
    pub fn changed(&mut self, before: Snapshot, typed: bool) {
        self.changed = true;
        if !(typed && self.typing && !self.undo.is_empty()) {
            self.undo.push(std::sync::Arc::new(before));
            self.redo.clear();
            self.trim();
        }
        self.typing = typed;
    }

    /// The histories within their levels and `MAX_UNDO_BYTES`, the oldest
    /// changes dropped first (the redo history's farthest before them).
    fn trim(&mut self) {
        let excess = self.undo.len().saturating_sub(self.levels());
        self.undo.drain(..excess);
        let bytes = |v: &[std::sync::Arc<Snapshot>]| v.iter().map(|s| s.text.len()).sum::<usize>();
        let mut total = bytes(&self.undo) + bytes(&self.redo);
        while total > MAX_UNDO_BYTES {
            let gone = if let Some(s) = self.redo.first().cloned() { self.redo.remove(0); s }
                       else if self.undo.len() > 1 { self.undo.remove(0) }
                       else { break };
            total -= gone.text.len();
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn reset_undo(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.typing = false;
    }
}

/// Put snapshot `s`'s text and selection into `win`.
fn apply(win: &mut OS2Window, s: &Snapshot) {
    win.text = s.text.clone();
    win.edit_anchor = s.anchor;
    win.edit_caret = s.caret;
    win.mle.typing = false;
    win.mle.changed = true;
}

/// Undo `win`'s last change: its text and selection as before it. With one
/// level (OS/2's) the present ones are kept to undo again, which redoes
/// it; with more, they go to the redo history. Returns whether there was
/// one.
pub fn undo(win: &mut OS2Window) -> bool {
    let Some(before) = win.mle.undo.pop() else { return false };
    let now = std::sync::Arc::new(Snapshot::of(win));
    apply(win, &before);
    if win.mle.levels() == 1 { win.mle.undo.push(now) } else { win.mle.redo.push(now) }
    true
}

/// Redo the change `win`'s last undo took back (ADR-0174); FALSE when
/// there is none.
pub fn redo(win: &mut OS2Window) -> bool {
    let Some(after) = win.mle.redo.pop() else { return false };
    let now = std::sync::Arc::new(Snapshot::of(win));
    apply(win, &after);
    win.mle.undo.push(now);
    true
}

/// MLE `win`'s tab interval in pels.
pub fn tab_stop(win: &OS2Window) -> i32 {
    if win.mle.tab_stop > 0 { win.mle.tab_stop } else { DEFAULT_TAB_STOP }
}

/// Width of an MLE's scroll bars: the frame's.
pub const MLE_SCROLLBAR_W: i32 = super::pm_frame::FRAME_SCROLLBAR_W;
/// Inside the sunken border's two rings, where the scroll bars lie.
const MLE_BORDER: i32 = 2;
/// Pixels a horizontal `SB_LINELEFT` / `SB_LINERIGHT` scrolls (Warpine's
/// own: about a character of the system font).
pub const MLE_HSCROLL_STEP: i32 = 8;

/// The rectangles `(x, y, cx, cy)` inside an MLE `cx` × `cy` of `style`:
/// its text area (left of a vertical scroll bar, above a horizontal one,
/// the border included) and its vertical and horizontal scroll bars.
pub fn mle_layout(style: u32, cx: i32, cy: i32) -> [(i32, i32, i32, i32); 3] {
    let vw = if style & MLS_VSCROLL != 0 { MLE_SCROLLBAR_W } else { 0 };
    let hh = if style & MLS_HSCROLL != 0 { MLE_SCROLLBAR_W } else { 0 };
    let inner_h = (cy - 2 * MLE_BORDER - hh).max(0);
    [
        (0, hh, (cx - vw).max(0), (cy - hh).max(0)),
        (cx - MLE_BORDER - vw, MLE_BORDER + hh, vw, inner_h),
        (MLE_BORDER, MLE_BORDER, (cx - 2 * MLE_BORDER - vw).max(0), hh),
    ]
}

/// The part of an MLE's text area that its text is drawn in: inside the
/// border.
pub fn mle_text_clip((x, y, cx, cy): (i32, i32, i32, i32)) -> (i32, i32, i32, i32) {
    (x + MLE_BORDER, y + MLE_BORDER, (cx - 2 * MLE_BORDER).max(0), (cy - 2 * MLE_BORDER).max(0))
}

/// The horizontal scroll that shows a caret at `caret_x` (pixels from the
/// start of its line) in a view `view_w` wide scrolled `offset` pixels:
/// unchanged when it is in view; moved left to it with a quarter of the
/// view as context, or right just far enough.
pub fn scroll_x_to(caret_x: i32, offset: i32, view_w: i32) -> i32 {
    if caret_x < offset {
        (caret_x - view_w / 4).max(0)
    } else if caret_x > offset + view_w {
        caret_x - view_w
    } else {
        offset
    }
}

/// The furthest top line of `lines` lines `rows` at a time: the last line
/// at the top, or at the bottom with `MLS_LIMITVSCROLL`.
pub fn max_top(style: u32, lines: usize, rows: usize) -> usize {
    if style & MLS_LIMITVSCROLL != 0 { lines.saturating_sub(rows) } else { lines.saturating_sub(1) }
}

/// The line of `lines` (character ranges without their breaks, as
/// [`super::pm_edit::EditBuffer::lines`] gives them) that insertion point
/// `ipt` is in: the last one starting at or before it.
pub fn line_of(lines: &[std::ops::Range<usize>], ipt: usize) -> usize {
    lines.partition_point(|l| l.start <= ipt).saturating_sub(1)
}

/// The characters of line `line`, its break included: up to the next
/// line's start, or the end of the text `len`.
pub fn line_len(lines: &[std::ops::Range<usize>], line: usize, len: usize) -> usize {
    let start = lines.get(line).map_or(len, |l| l.start);
    lines.get(line + 1).map_or(len, |n| n.start) - start
}

/// `chars[at..]` starts with `pat`, case ignored unless `case`.
fn matches_at(chars: &[char], at: usize, pat: &[char], case: bool) -> bool {
    chars.get(at..at + pat.len()).is_some_and(|w| {
        w.iter().zip(pat).all(|(a, b)| if case { a == b } else { a.to_lowercase().eq(b.to_lowercase()) })
    })
}

/// The first match of `pat` in `chars` starting at or after `start` and
/// ending at or before `stop`.
pub fn find(chars: &[char], pat: &[char], start: usize, stop: usize, case: bool) -> Option<usize> {
    if pat.is_empty() { return None; }
    let stop = stop.min(chars.len());
    (start..=stop.saturating_sub(pat.len())).find(|&i| i + pat.len() <= stop && matches_at(chars, i, pat, case))
}

/// `chars` with every match of `pat` in `start..stop` replaced by `with`;
/// how many were replaced. `None` when the result would pass `limit`
/// characters.
pub fn replace_all(chars: &[char], pat: &[char], with: &[char], start: usize, stop: usize, case: bool,
                   limit: usize) -> Option<(Vec<char>, usize)> {
    let stop = stop.min(chars.len());
    let mut out = chars[..start.min(stop)].to_vec();
    let mut i = start.min(stop);
    let mut n = 0;
    while i < stop {
        if !pat.is_empty() && i + pat.len() <= stop && matches_at(chars, i, pat, case) {
            if out.len() + with.len() + (chars.len() - i - pat.len()) > limit { return None; }
            out.extend_from_slice(with);
            i += pat.len();
            n += 1;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out.extend_from_slice(&chars[stop..]);
    Some((out, n))
}

/// The format rectangle of MLE `w` that follows its window: the window's
/// size less the margins.
fn window_format_size(w: &super::pm_types::OS2Window) -> (i32, i32) {
    let [(_, _, cx, cy), ..] = mle_layout(w.style, w.cx, w.cy);
    (cx, cy)
}

/// A `POINTL` as it lies in the program's memory.
fn pointl(x: i32, y: i32) -> [u8; 8] {
    let mut p = [0; 8];
    p[..4].copy_from_slice(&x.to_le_bytes());
    p[4..].copy_from_slice(&y.to_le_bytes());
    p
}

impl super::Loader {
    /// An `MLM_*` text message for MLE `hwnd`; `None` for other messages.
    pub(super) fn mle_message(&self, hwnd: u32, msg: u32, mp1: u32, mp2: u32) -> Option<u32> {
        let r = match msg {
            MLM_QUERYCHANGED => self.with_mle(hwnd, |w| w.mle.changed as u32),
            MLM_SETCHANGED => self.with_mle(hwnd, |w| {
                std::mem::replace(&mut w.mle.changed, mp1 & 0xFFFF != 0) as u32
            }),
            MLM_QUERYUNDO => self.with_mle(hwnd, |w| w.mle.can_undo() as u32),
            MLM_RESETUNDO => self.with_mle(hwnd, |w| { w.mle.reset_undo(); 1 }),
            MLM_UNDO => self.mle_undo(hwnd, false),
            MLM_WRPREDO => self.mle_undo(hwnd, true),
            MLM_WRPQUERYREDO => self.with_mle(hwnd, |w| w.mle.can_redo() as u32),
            MLM_WRPSETUNDOLEVELS => self.with_mle(hwnd, |w| w.mle.set_levels(mp1 as usize) as u32),
            MLM_WRPQUERYUNDOLEVELS => self.with_mle(hwnd, |w| w.mle.levels() as u32),
            MLM_QUERYTEXTLENGTH => {
                let cp = self.window_codepage(hwnd);
                self.with_mle(hwnd, |w| super::codepage::cp_encode(&w.text, cp).len() as u32)
            }
            MLM_SETTEXTLIMIT => self.with_mle(hwnd, |w| { w.text_limit = mp1 as usize; 0 }),
            MLM_QUERYTEXTLIMIT => self.with_mle(hwnd, |w| w.text_limit as u32),
            MLM_INSERT => self.mle_insert(hwnd, message_pointer(1, mp1)),
            MLM_DELETE => self.mle_delete(hwnd, mp1 as usize, mp2 as usize),
            MLM_SEARCH => self.mle_search(hwnd, mp1, message_pointer(2, mp2)),
            MLM_SETIMPORTEXPORT => {
                // The buffer's address as the word Warpine keeps: a WE
                // program's in the reservation area as a stand-in, which
                // `MLM_IMPORT` / `MLM_EXPORT` follow (`alias_ptr`).
                let buf = self.alias_of_message(1, mp1);
                self.with_mle(hwnd, |w| {
                    // (NO_MEMORY is no address of any program's: a
                    // pointer the boundary could not place.)
                    if buf == 0 || buf == super::guest_ptr::NO_MEMORY || mp2 == 0 || mp2 > MAX_TRANSFER { return 0; }
                    w.mle.transfer = (buf, mp2);
                    1
                })
            }
            MLM_QUERYIMPORTEXPORT => {
                let (buf, size) = self.with_mle_value(hwnd, |w| w.mle.transfer);
                // The buffer's address at the program's width, as it gave it.
                let place = message_pointer(1, mp1);
                // (None is written for NULL: code review of round
                // thirty-four.)
                let address = place.is_null() || if self.is_we() {
                    self.write_at::<u64>(place, if buf == 0 { 0 } else { self.we_raise(buf) }).is_some()
                } else {
                    self.write_at::<u32>(place, buf).is_some()
                };
                let ok = address
                    && (mp2 == 0 || self.write_at::<u32>(message_pointer(2, mp2), size).is_some());
                (ok && buf != 0) as u32
            }
            MLM_FORMAT => self.with_mle(hwnd, |w| {
                if !matches!(mp1, MLFIE_CFTEXT | MLFIE_NOTRANS | MLFIE_WINFMT) { return 0; }
                w.mle.format = mp1;
                1
            }),
            MLM_IMPORT => self.mle_import(hwnd, message_pointer(1, mp1), mp2),
            MLM_EXPORT => self.mle_export(hwnd, message_pointer(1, mp1), message_pointer(2, mp2)),
            MLM_QUERYFORMATTEXTLENGTH => self.mle_formatted_len(hwnd, mp1 as usize, Some(mp2 as usize)),
            MLM_QUERYFORMATLINELENGTH => self.mle_formatted_len(hwnd, mp1 as usize, None),
            MLM_QUERYSELTEXT => self.mle_query_sel_text(hwnd, message_pointer(1, mp1)),
            MLM_SETTABSTOP => {
                let pels = (mp1 & 0xFFFF) as i16 as i32;
                if pels > 0 {
                    let (saved, before) = self.mle_before_change(hwnd);
                    self.with_mle(hwnd, |w| { w.mle.tab_stop = pels; 0 });
                    if saved.is_some_and(|saved| self.mle_change_fits(hwnd, saved, before, MLFEFR_TABSTOP)) {
                        self.repaint_control(hwnd);
                    }
                }
                self.with_mle(hwnd, |w| tab_stop(w) as u32)
            }
            MLM_QUERYTABSTOP => self.with_mle(hwnd, |w| tab_stop(w) as u32),
            MLM_DISABLEREFRESH => {
                self.shared.window_mgr.lock_or_recover().refresh_disabled.insert(hwnd);
                1
            }
            MLM_ENABLEREFRESH => {
                self.shared.window_mgr.lock_or_recover().refresh_disabled.remove(&hwnd);
                self.repaint_control(hwnd);
                1
            }
            MLM_SETFORMATRECT => self.mle_set_format_rect(hwnd, message_pointer(1, mp1), mp2),
            MLM_SETFONT => self.mle_set_font(hwnd, message_pointer(1, mp1)),
            MLM_QUERYFONT => self.mle_query_font(hwnd, message_pointer(1, mp1)),
            MLM_SETTEXTCOLOR => self.mle_set_color(hwnd, PP_FOREGROUNDCOLOR, mp1, mp2),
            MLM_SETBACKCOLOR => self.mle_set_color(hwnd, PP_BACKGROUNDCOLOR, mp1, mp2),
            MLM_QUERYTEXTCOLOR => self.mle_color(hwnd, PP_FOREGROUNDCOLOR, mp1),
            MLM_QUERYBACKCOLOR => self.mle_color(hwnd, PP_BACKGROUNDCOLOR, mp1),
            MLM_QUERYFORMATRECT => self.mle_query_format_rect(hwnd, message_pointer(1, mp1), message_pointer(2, mp2)),
            _ => return None,
        };
        Some(r)
    }

    /// MLM_SETFONT: the font of `FATTRS` `pfat` (NULL: the system font)
    /// becomes the MLE's own `PP_FONTNAMESIZE` (its face, style, the size
    /// whose line is nearest `lMaxBaselineExt`, underscore and strikeout),
    /// and it is drawn again. TRUE, or FALSE for an unreadable `FATTRS`.
    fn mle_set_font(&self, hwnd: u32, pfat: GuestPtr) -> u32 {
        use super::pm_fontdlg::FATTRS_SIZE;
        let value = if pfat.is_null() {
            None
        } else {
            let Some(b) = self.read_bytes_at(pfat, FATTRS_SIZE) else { return 0 };
            Some(super::pm_fontdlg::choice_from_fattrs(&b).pres_param())
        };
        if let Some(v) = &value { super::pm_presparam::warm_font(PP_FONTNAMESIZE, v); }
        let (Some(saved), before) = self.mle_before_change(hwnd) else { return 0 };
        {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let Some(w) = wm.get_window_mut(hwnd) else { return 0 };
            match &value {
                Some(v) => { w.pres_params.set(PP_FONTNAMESIZE, v); }
                None => { w.pres_params.remove(PP_FONTNAMESIZE); }
            }
            // The rows follow the font: the view is placed again.
            w.mle.followed = None;
        }
        // A font the text would no longer fit the format rectangle's
        // limits in is refused (MLN_OVERFLOW, MLFEFR_FONT).
        if !self.mle_change_fits(hwnd, saved, before, MLFEFR_FONT) {
            return 0;
        }
        self.repaint_control(hwnd);
        1
    }

    /// MLE `hwnd` as it is before a change that may overflow: its state to
    /// put back and its overflow now ([`Self::mle_change_fits`]).
    pub(super) fn mle_before_change(&self, hwnd: u32) -> (Option<Saved>, (i32, i32)) {
        (self.with_mle_value(hwnd, |w| Some(Saved::of(w))), self.mle_overflow_now(hwnd))
    }

    /// By how many pels MLE `hwnd`'s text passes its own format
    /// rectangle's limits, `(across, down)`; `(0, 0)` without limits.
    pub(super) fn mle_overflow_now(&self, hwnd: u32) -> (i32, i32) {
        match self.with_mle_value(hwnd, |w| w.mle.format_rect) {
            Some(r) if r.2 & (MLFFMTRECT_LIMITHORZ | MLFFMTRECT_LIMITVERT) != 0 => self.format_rect_overflow(hwnd, r),
            _ => (0, 0),
        }
    }

    /// Check a change just made to MLE `hwnd` by a message (`saved` the
    /// state before it, `before` its overflow then): when its text now
    /// passes its format rectangle's limits further than before, the
    /// change is undone and the owner told `MLN_OVERFLOW` with `cause`
    /// (the PM Reference: the change "is rejected"). Whether it stands.
    pub(super) fn mle_change_fits(&self, hwnd: u32, saved: Saved, before: (i32, i32), cause: u32) -> bool {
        let after = self.mle_overflow_now(hwnd);
        if after.0 <= before.0 && after.1 <= before.1 {
            return true;
        }
        self.with_mle(hwnd, |w| { saved.restore(w); 0 });
        self.mle_overflow_message(hwnd, cause, 0, after);
        false
    }

    /// Tell MLE `hwnd`'s owner `MLN_OVERFLOW` with an `MLEOVERFLOW`:
    /// `cause` (`MLFEFR_*` / `MLFETL_TEXTBYTES`), the bytes over the text
    /// limit and the pels over the format rectangle's width and height.
    pub(super) fn mle_overflow_message(&self, hwnd: u32, cause: u32, bytes: u32, (across, down): (i32, i32)) {
        self.shared.window_mgr.lock_or_recover().queue_owner_call(super::pm_owner::OwnerCall {
            control: hwnd,
            kind: super::pm_owner::OwnerCallKind::MleOverflow { block: [cause, bytes, across as u32, down as u32] },
        });
    }

    /// `MLM_UNDO` (`redo_it` FALSE) or Warpine's `MLM_WRPREDO`: the change
    /// undone or redone, unless that takes the text past its text limit
    /// (`MLFETL_TEXTBYTES`) or its format rectangle's limits
    /// (`MLFEFR_TEXT`): then it stays and the owner is told `MLN_OVERFLOW`.
    fn mle_undo(&self, hwnd: u32, redo_it: bool) -> u32 {
        let (Some(saved), before) = self.mle_before_change(hwnd) else { return 0 };
        let over = std::cell::Cell::new(0);
        let done = self.with_mle(hwnd, |w| {
            let len = w.text.chars().count();
            if !(if redo_it { redo(w) } else { undo(w) }) { return 0; }
            let now = w.text.chars().count();
            if w.text_limit > 0 && now > w.text_limit && now > len {
                over.set(now - w.text_limit);
            }
            1
        }) != 0;
        if !done {
            return 0;
        }
        if over.get() > 0 {
            self.with_mle(hwnd, |w| { saved.restore(w); 0 });
            self.mle_overflow_message(hwnd, MLFETL_TEXTBYTES, over.get() as u32, (0, 0));
            return 0;
        }
        if !self.mle_change_fits(hwnd, saved, before, MLFEFR_TEXT) {
            return 0;
        }
        self.mle_changed(hwnd);
        1
    }

    /// MLM_QUERYFONT: the MLE's font (its `PP_FONTNAMESIZE`, inherited, else
    /// the system font) written as a `FATTRS` at `pfat`; TRUE when it is the
    /// system font.
    fn mle_query_font(&self, hwnd: u32, pfat: GuestPtr) -> u32 {
        // The codepage first: it takes the window manager's lock itself.
        let cp = self.window_codepage(hwnd);
        let value = self.shared.window_mgr.lock_or_recover()
            .query_pres_param(hwnd, PP_FONTNAMESIZE, 0, 0).map(|(_, v)| v);
        let choice = value.as_deref().and_then(super::pm_fontdlg::choice_from_pres_param);
        let system = choice.is_none();
        let choice = choice.unwrap_or_else(super::pm_fontdlg::system_choice);
        let fattrs = super::pm_fontdlg::fattrs_for(&choice, cp as u16);
        if pfat.is_null() || self.write_bytes_at(pfat, &fattrs).is_none() { return 0; }
        system as u32
    }

    /// MLM_SETTEXTCOLOR / MLM_SETBACKCOLOR: colour `color` (a `CLR_*`
    /// index with `MLE_INDEX`, else RGB) becomes the MLE's own colour
    /// attribute `rgb_id`; the previous colour, in the same mode, is
    /// returned.
    fn mle_set_color(&self, hwnd: u32, rgb_id: u32, color: u32, mode: u32) -> u32 {
        let old = self.mle_color(hwnd, rgb_id, mode);
        {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let rgb = if mode == MLE_RGB { color & 0x00FF_FFFF } else { wm.index_rgb(color) };
            let index_id = if rgb_id == PP_FOREGROUNDCOLOR { PP_FOREGROUNDCOLORINDEX } else { PP_BACKGROUNDCOLORINDEX };
            let Some(w) = wm.get_window_mut(hwnd) else { return 0 };
            w.pres_params.remove(index_id);
            w.pres_params.set(rgb_id, &rgb.to_le_bytes());
        }
        self.repaint_control(hwnd);
        old
    }

    /// MLM_QUERYTEXTCOLOR / MLM_QUERYBACKCOLOR: the colour the MLE draws
    /// with for attribute `rgb_id` (its presentation parameter, else the
    /// default: the window text colour or the field's white), as RGB with
    /// `MLE_RGB`, else as the `CLR_*` index of that colour (`CLR_DEFAULT`
    /// when none has it; Warpine's own).
    fn mle_color(&self, hwnd: u32, rgb_id: u32, mode: u32) -> u32 {
        let wm = self.shared.window_mgr.lock_or_recover();
        let rgb = wm.pres_color(hwnd, rgb_id, rgb_id == PP_BACKGROUNDCOLOR).unwrap_or_else(|| {
            if rgb_id == PP_FOREGROUNDCOLOR { super::CONTROL_TEXT_COLOR }
            else { wm.sys_colors.get(SYSCLR_ENTRYFIELD).unwrap_or(super::CONTROL_FIELD_COLOR) }
        });
        if mode == MLE_RGB { return rgb; }
        mle_color_indices().find(|&i| wm.index_rgb(i as u32) == rgb).unwrap_or(CLR_DEFAULT) as u32
    }

    /// `f` on MLE `hwnd`'s window (0 when it is gone).
    fn with_mle(&self, hwnd: u32, f: impl FnOnce(&mut OS2Window) -> u32) -> u32 {
        self.shared.window_mgr.lock_or_recover().get_window_mut(hwnd).map_or(0, f)
    }

    /// `f` on MLE `hwnd`'s window, or the default when it is gone.
    fn with_mle_value<T: Default>(&self, hwnd: u32, f: impl FnOnce(&OS2Window) -> T) -> T {
        self.shared.window_mgr.lock_or_recover().get_window(hwnd).map_or_else(T::default, f)
    }

    /// MLE `hwnd`'s characters, format and, in `MLFIE_WINFMT`, its soft
    /// line breaks.
    fn mle_export_view(&self, hwnd: u32) -> (Vec<char>, u32, std::collections::HashSet<usize>) {
        let (chars, format) = self.with_mle_value(hwnd, |w| (w.text.chars().collect::<Vec<char>>(), w.mle.format));
        let soft = if format == MLFIE_WINFMT {
            self.mle_lines(hwnd).map(|v| soft_breaks(&v.lines)).unwrap_or_default()
        } else {
            Default::default()
        };
        (chars, format, soft)
    }

    /// The text from character `from` on, exported in the MLE's format, as
    /// whole pieces of at most `budget` bytes in all: the bytes and the
    /// index after the last piece taken. `to` stops it earlier.
    fn mle_export_bytes(&self, hwnd: u32, from: usize, to: Option<usize>, budget: usize) -> (Vec<u8>, usize) {
        let cp = self.window_codepage(hwnd);
        let (chars, format, soft) = self.mle_export_view(hwnd);
        let end = to.map_or(chars.len(), |t| t.min(chars.len()));
        let (mut i, mut out) = (from.min(end), Vec::new());
        while i < end {
            let (next, piece) = export_piece(&chars, i, format, soft.contains(&i) && i > from);
            let bytes = super::codepage::cp_encode(&piece, cp);
            if out.len() + bytes.len() > budget { break; }
            out.extend_from_slice(&bytes);
            i = next;
        }
        (out, i)
    }

    /// `MLM_IMPORT`: `cb` bytes of the transfer buffer inserted at `*pipt`.
    fn mle_import(&self, hwnd: u32, pipt: GuestPtr, cb: u32) -> u32 {
        let ((buf, size), format) = self.with_mle_value(hwnd, |w| (w.mle.transfer, w.mle.format));
        if buf == 0 || cb == 0 || cb > size { return 0; }
        // `*pipt` is moved past the import: checked before the text changes
        // (ADR-0193 rule 6).
        if !self.output_ok_at(pipt, 4) { return 0; }
        let (Some(at), Some(bytes)) = (self.read_at::<u32>(pipt), self.read_bytes_at(self.alias_ptr(buf), cb as usize)) else { return 0 };
        let text: Vec<char> = import_text(&super::codepage::cp_decode(&bytes, self.window_codepage(hwnd)), format).chars().collect();
        let len = self.with_mle_value(hwnd, |w| w.text.chars().count());
        let at = (at as usize).min(len);
        // The selection stays on its text, moved past the import when after it.
        let (a, c) = self.edit_selection(hwnd, true);
        let shift = |p: usize| if p >= at { p + text.len() } else { p };
        if !self.mle_replace(hwnd, at, at, &text, (shift(a), shift(c)), true) { return 0; }
        // Writable, as checked above.
        let _ = self.write_at::<u32>(pipt, (at + text.len()) as u32);
        cb
    }

    /// `MLM_EXPORT`: text from `*pipt` into the transfer buffer, at most
    /// `*pcb` bytes.
    fn mle_export(&self, hwnd: u32, pipt: GuestPtr, pcb: GuestPtr) -> u32 {
        let (buf, size) = self.with_mle_value(hwnd, |w| w.mle.transfer);
        let (Some(at), Some(want)) = (self.read_at::<u32>(pipt), self.read_at::<u32>(pcb)) else { return 0 };
        if buf == 0 || !self.output_ok_at(pipt, 4) || !self.output_ok_at(pcb, 4) { return 0; }
        let (bytes, next) = self.mle_export_bytes(hwnd, at as usize, None, want.min(size) as usize);
        if self.write_bytes_at(self.alias_ptr(buf), &bytes).is_none() { return 0; }
        // Both writable, as checked above.
        let _ = self.write_at::<u32>(pipt, next as u32);
        let _ = self.write_at::<u32>(pcb, want - bytes.len() as u32);
        bytes.len() as u32
    }

    /// `MLM_QUERYFORMATTEXTLENGTH` (`count` characters from `from`) and
    /// `MLM_QUERYFORMATLINELENGTH` (`count` None: to the end of its line,
    /// the line end included): their bytes exported.
    fn mle_formatted_len(&self, hwnd: u32, from: usize, count: Option<usize>) -> u32 {
        let to = match count {
            Some(n) => from.saturating_add(n),
            None => {
                let chars: Vec<char> = self.with_mle_value(hwnd, |w| w.text.chars().collect());
                match chars.iter().skip(from).position(|&c| c == '\n') {
                    Some(p) => from + p + 1,
                    None => chars.len(),
                }
            }
        };
        self.mle_export_bytes(hwnd, from, Some(to), usize::MAX).0.len() as u32
    }

    /// `MLM_QUERYSELTEXT`: the selection, exported, at `buf` with a NUL.
    fn mle_query_sel_text(&self, hwnd: u32, buf: GuestPtr) -> u32 {
        let (a, c) = self.edit_selection(hwnd, true);
        let (mut bytes, _) = self.mle_export_bytes(hwnd, a.min(c), Some(a.max(c)), MAX_MLE_TEXT);
        let len = bytes.len() as u32;
        bytes.push(0);
        if buf.is_null() || self.write_bytes_at(buf, &bytes).is_none() { return 0; }
        len
    }

    /// `MLM_SETFORMATRECT`: the width and height of the `POINTL` at `size`
    /// and `flags`. The window's size, less the margins, stands for a NULL
    /// `size` and for a negative width or height (the PM Reference).
    fn mle_set_format_rect(&self, hwnd: u32, size: GuestPtr, flags: u32) -> u32 {
        if flags & MLFFMTRECT_MATCHWINDOW != 0 {
            self.with_mle(hwnd, |w| { w.mle.format_rect = None; 1 });
        } else {
            let given = if size.is_null() { Some((-1, -1)) } else { self.i32_at(size, 0).zip(self.i32_at(size, 4)) };
            let Some((cx, cy)) = given else { return 0 };
            let Some(window) = self.with_mle_value(hwnd, |w| Some(window_format_size(w))) else { return 0 };
            let (cx, cy) = (if cx < 0 { window.0 } else { cx }, if cy < 0 { window.1 } else { cy });
            let limits = flags & (MLFFMTRECT_LIMITHORZ | MLFFMTRECT_LIMITVERT);
            // A rectangle with limits the text already passes is refused:
            // FALSE, the width and height replaced with the overflow (the
            // PM Reference).
            let (hover, vover) = self.format_rect_overflow(hwnd, (cx, cy, limits));
            if hover > 0 || vover > 0 {
                if !size.is_null() {
                    let _ = self.write_bytes_at(size, &pointl(hover, vover)); // best effort: the message fails (FALSE) either way
                }
                return 0;
            }
            self.with_mle(hwnd, |w| { w.mle.format_rect = Some((cx, cy, limits)); 1 });
        }
        self.repaint_control(hwnd);
        1
    }

    /// By how many pels MLE `hwnd`'s text, as it stands, passes a format
    /// rectangle `(cx, cy, limits)`: `(across, down)`, 0 where it fits or
    /// that way is not limited (across only without word wrap).
    fn format_rect_overflow(&self, hwnd: u32, (cx, cy, limits): (i32, i32, u32)) -> (i32, i32) {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let face = self.control_face(&wm, hwnd);
        let Some(w) = wm.get_window_mut(hwnd) else { return (0, 0) };
        // Laid out under the new rectangle (word wrap follows its width),
        // the old one put back.
        let old = w.mle.format_rect.replace((cx, cy, limits));
        let buf = super::pm_controls::edit_buffer(w, true, face);
        w.mle.format_rect = old;
        let down = if limits & MLFFMTRECT_LIMITVERT != 0 {
            (buf.lines().len() as i32 * super::pm_controls::mle_row_h(face) - cy).max(0)
        } else { 0 };
        let across = if limits & MLFFMTRECT_LIMITHORZ != 0 && w.style & MLS_WORDWRAP == 0 {
            (super::pm_controls::mle_widest(&buf, face, tab_stop(w)) - super::pm_edit::CARET_W - cx).max(0)
        } else { 0 };
        (across, down)
    }

    /// `MLM_QUERYFORMATRECT`: the format rectangle's width and height in the
    /// `POINTL` at `size` (the text area's when none was set) and its flags
    /// at `pfl`.
    fn mle_query_format_rect(&self, hwnd: u32, size: GuestPtr, pfl: GuestPtr) -> u32 {
        let Some((cx, cy, flags)) = self.with_mle_value(hwnd, |w| Some(w.mle.format_rect.unwrap_or_else(|| {
            let (cx, cy) = window_format_size(w);
            (cx, cy, MLFFMTRECT_MATCHWINDOW)
        }))) else { return 0 };
        let ok = (size.is_null() || self.write_bytes_at(size, &pointl(cx, cy)).is_some())
            && (pfl.is_null() || self.write_at::<u32>(pfl, flags).is_some());
        ok as u32
    }

    /// The MLE's text changed: repaint it and tell its owner.
    fn mle_changed(&self, hwnd: u32) {
        self.repaint_control(hwnd);
        self.shared.window_mgr.lock_or_recover().notify_owner(hwnd, MLN_CHANGE, 0);
    }

    /// Replace MLE `hwnd`'s characters `from..to` with `with`, selecting
    /// `sel` afterwards, as one change. A change past the text limit is
    /// refused; with `checked` (the messages the PM Reference names for
    /// `MLN_OVERFLOW`: `MLM_IMPORT`, `MLM_DELETE`) so is one taking the text
    /// past the format rectangle's limits, and the owner is told.
    fn mle_replace(&self, hwnd: u32, from: usize, to: usize, with: &[char], sel: (usize, usize), checked: bool) -> bool {
        let (saved, before) = if checked { self.mle_before_change(hwnd) } else { (None, (0, 0)) };
        let over = std::cell::Cell::new(0);
        let done = self.with_mle(hwnd, |w| {
            if w.style & MLS_READONLY != 0 { return 0; }
            let chars: Vec<char> = w.text.chars().collect();
            let (from, to) = (from.min(chars.len()), to.min(chars.len()));
            let mut new: Vec<char> = chars[..from].to_vec();
            new.extend_from_slice(with);
            new.extend_from_slice(&chars[to.max(from)..]);
            if w.text_limit > 0 && new.len() > w.text_limit && new.len() > chars.len() {
                over.set(new.len() - w.text_limit);
                return 0;
            }
            if new.len() > MAX_MLE_CHARS && new.len() > chars.len() { return 0; }
            let before = Snapshot::of(w);
            w.text = new.into_iter().collect();
            let len = w.text.chars().count();
            (w.edit_anchor, w.edit_caret) = (sel.0.min(len), sel.1.min(len));
            w.mle.changed(before, false);
            1
        }) != 0;
        if checked && over.get() > 0 {
            self.mle_overflow_message(hwnd, MLFETL_TEXTBYTES, over.get() as u32, (0, 0));
        }
        let done = done && saved.is_none_or(|saved| self.mle_change_fits(hwnd, saved, before, MLFEFR_TEXT));
        if done { self.mle_changed(hwnd); }
        done
    }

    /// `MLM_INSERT`: the text at `psz` replaces the selection; bytes inserted.
    fn mle_insert(&self, hwnd: u32, psz: GuestPtr) -> u32 {
        let Some(bytes) = self.cstr_at(psz, MAX_MLE_TEXT) else { return 0 };
        let text: Vec<char> = super::codepage::cp_decode(&bytes, self.window_codepage(hwnd)).chars().collect();
        let (a, c) = self.edit_selection(hwnd, true);
        let (from, to) = (a.min(c), a.max(c));
        let end = from + text.len();
        if self.mle_replace(hwnd, from, to, &text, (end, end), false) { bytes.len() as u32 } else { 0 }
    }

    /// `MLM_DELETE`: `count` characters from `at`; how many went.
    fn mle_delete(&self, hwnd: u32, at: usize, count: usize) -> u32 {
        let len = self.with_mle(hwnd, |w| w.text.chars().count() as u32) as usize;
        let to = at.saturating_add(count).min(len);
        if at >= to { return 0; }
        if self.mle_replace(hwnd, at, to, &[], (at, at), true) { (to - at) as u32 } else { 0 }
    }

    /// A string of `MLE_SEARCHDATA`: `cch` bytes at `ptr`, or up to its NUL
    /// when `cch` is -1.
    fn search_string(&self, ptr: GuestPtr, cch: i16, cp: u32) -> Option<Vec<char>> {
        let bytes = if cch < 0 { self.cstr_at(ptr, MAX_MLE_TEXT)? } else { self.read_bytes_at(ptr, cch as usize)? };
        Some(super::codepage::cp_decode(&bytes, cp).chars().collect())
    }

    /// `MLM_SEARCH`: see the module comment.
    fn mle_search(&self, hwnd: u32, flags: u32, pdata: GuestPtr) -> u32 {
        let layout = if self.is_we() { SEARCH_64 } else { SEARCH_32 };
        let member = |off: u32| pdata.checked_add(u64::from(off));
        let read = |off: u32| self.read_bytes_at(member(off)?, 4);
        // One of its pointers, at the program's width and wherever the
        // program has the string (round thirty-four).
        let pointer = |off: u32| -> Option<GuestPtr> {
            if layout.pointer == 8 {
                Some(GuestPtr::wide(self.read_at::<u64>(member(off)?)?))
            } else {
                Some(GuestPtr::narrow(self.read_at::<u32>(member(off)?)?))
            }
        };
        let (Some(find_p), Some(cch)) = (pointer(layout.find), read(layout.cch_find)) else { return 0 };
        let cch_find = i16::from_le_bytes([cch[0], cch[1]]);
        let cch_replace = i16::from_le_bytes([cch[2], cch[3]]);
        let word = |off: u32| read(off).map_or(0, |b| i32::from_le_bytes(b.try_into().unwrap_or([0; 4])));
        let (start, stop) = (word(layout.start).max(0) as usize, word(layout.stop));
        let cp = self.window_codepage(hwnd);
        let Some(pat) = self.search_string(find_p, cch_find, cp) else { return 0 };
        let chars: Vec<char> = {
            let wm = self.shared.window_mgr.lock_or_recover();
            wm.get_window(hwnd).map_or_else(Vec::new, |w| w.text.chars().collect())
        };
        let stop = if stop < 0 { chars.len() } else { stop as usize };
        let case = flags & MLFSEARCH_CASESENSITIVE != 0;
        if flags & MLFSEARCH_CHANGEALL != 0 {
            let Some(replace_p) = pointer(layout.replace) else { return 0 };
            let Some(with) = self.search_string(replace_p, cch_replace, cp) else { return 0 };
            let limit = {
                let wm = self.shared.window_mgr.lock_or_recover();
                wm.get_window(hwnd).map_or(0, |w| w.text_limit)
            };
            let limit = if limit == 0 { MAX_MLE_CHARS } else { limit.min(MAX_MLE_CHARS) };
            let Some((new, n)) = replace_all(&chars, &pat, &with, start, stop, case, limit) else { return 0 };
            if n == 0 { return 0; }
            let len = new.len();
            return self.mle_replace(hwnd, 0, chars.len(), &new, (len.min(start), len.min(start)), false) as u32;
        }
        // Where it was found goes into the MLE_SEARCHDATA (ADR-0193 rule 6).
        let (Some(p_start), Some(p_found)) = (member(layout.start), member(layout.cch_found)) else { return 0 };
        if !self.output_ok_at(p_start, 4) || !self.output_ok_at(p_found, 2) { return 0; }
        let Some(at) = find(&chars, &pat, start, stop, case) else { return 0 };
        // Both writable, as checked above.
        let _ = self.write_bytes_at(p_start, &(at as i32).to_le_bytes());
        let _ = self.write_bytes_at(p_found, &(pat.len() as u16).to_le_bytes());
        if flags & MLFSEARCH_SELECTMATCH != 0 {
            self.edit_set_selection(hwnd, true, at, at + pat.len());
        }
        1
    }
}

/// The selection and length a view follows (see [`MleState::followed`]).
pub fn view_key(buf: &super::pm_edit::EditBuffer) -> ViewKey {
    (buf.anchor(), buf.caret(), buf.chars().len())
}

/// An MLE's lines as it shows them, and its view.
pub struct MleLines {
    /// Character ranges of the lines (display rows with word wrap), their
    /// breaks left out.
    pub lines: Vec<std::ops::Range<usize>>,
    /// The text's length in characters.
    pub len: usize,
    pub caret: usize,
    /// The first line in view, and how many fit.
    pub top: usize,
    pub rows: usize,
}

impl super::pm_types::WindowManager {
    /// Create the scroll bars of new MLE `hwnd` that its style asks for
    /// (`MLS_VSCROLL`, `MLS_HSCROLL`): `WC_SCROLLBAR` children it owns, so
    /// their `WM_VSCROLL` / `WM_HSCROLL` come to it.
    pub fn build_mle_bars(&mut self, hwnd: u32) {
        let Some((style, hmq)) = self.get_window(hwnd)
            .filter(|w| w.class_name == super::pm_controls::CLASS_MLE && w.mle.vbar == 0 && w.mle.hbar == 0)
            .map(|w| (w.style, w.hmq)) else { return };
        for (flag, id, sbs) in [(MLS_VSCROLL, FID_VERTSCROLL, SBS_VERT), (MLS_HSCROLL, FID_HORZSCROLL, SBS_HORZ)] {
            if style & flag == 0 { continue; }
            let sb = self.create_window(super::pm_scrollbar::CLASS_SCROLLBAR.to_string(), hwnd, hmq);
            if let Some(c) = self.get_window_mut(sb) {
                (c.id, c.style, c.owner, c.visible) = (id, sbs | WS_VISIBLE, hwnd, true);
            }
            if let Some(w) = self.get_window_mut(hwnd) {
                if flag == MLS_VSCROLL { w.mle.vbar = sb } else { w.mle.hbar = sb }
            }
        }
        self.layout_mle_bars(hwnd);
    }

    /// Place the scroll bars of MLE `hwnd` for its size.
    pub fn layout_mle_bars(&mut self, hwnd: u32) {
        let Some((style, cx, cy, vbar, hbar)) = self.get_window(hwnd)
            .map(|w| (w.style, w.cx, w.cy, w.mle.vbar, w.mle.hbar)) else { return };
        let [_, v, h] = mle_layout(style, cx, cy);
        for (bar, (x, y, bcx, bcy)) in [(vbar, v), (hbar, h)] {
            if bar == 0 { continue; }
            if let Some(w) = self.get_window_mut(bar) {
                (w.x, w.y, w.cx, w.cy) = (x, y, bcx, bcy);
            }
        }
    }

    /// Bring scroll bar `bar` of an MLE to `pos` in `0..=last`, its thumb
    /// `visible` of `total`; repainted when that changed.
    pub fn sync_mle_bar(&mut self, bar: u32, pos: i32, last: i32, (visible, total): (i32, i32)) {
        let clamp = |v: i32| v.clamp(0, i16::MAX as i32);
        let Some(w) = self.get_window_mut(bar) else { return };
        let before = w.scrollbar.clone();
        w.scrollbar.set_range(clamp(pos) as i16, 0, clamp(last) as i16);
        w.scrollbar.thumb_size = Some((clamp(visible).max(1) as u16, clamp(total).max(1) as u16));
        if w.scrollbar != before {
            self.invalidate(bar, None, false);
        }
    }
}

impl super::Loader {
    /// MLE `hwnd`'s lines and view, measured as it is painted.
    pub(super) fn mle_lines(&self, hwnd: u32) -> Option<MleLines> {
        let wm = self.shared.window_mgr.lock_or_recover();
        let face = self.control_face(&wm, hwnd);
        let w = wm.get_window(hwnd)?;
        let buf = super::pm_controls::edit_buffer(w, true, face);
        let [text, ..] = mle_layout(w.style, w.cx, w.cy);
        let rows = super::pm_controls::rows_of(text.3, super::pm_controls::mle_row_h(face));
        let lines = buf.lines();
        let top = w.top_row.min(max_top(w.style, lines.len(), rows));
        Some(MleLines { lines, len: buf.chars().len(), caret: buf.caret(), top, rows })
    }

    /// The MLE's line and view messages; `None` for other messages:
    ///
    /// * `MLM_QUERYLINECOUNT`: the number of lines;
    /// * `MLM_CHARFROMLINE`: mp1 a line (-1: the cursor's), the insertion
    ///   point of its first character;
    /// * `MLM_LINEFROMCHAR`: mp1 an insertion point (-1: the cursor), its line;
    /// * `MLM_QUERYLINELENGTH`: mp1 an insertion point (-1: the cursor), the
    ///   characters of its line, the line break included;
    /// * `MLM_QUERYFIRSTCHAR`: the insertion point of the first character
    ///   in view;
    /// * `MLM_SETFIRSTCHAR`: mp1 an insertion point, whose line scrolls to
    ///   the top of the view.
    ///
    /// A line is a row as shown: with word wrap, a wrapped paragraph is
    /// several lines.
    pub(super) fn mle_line_message(&self, hwnd: u32, msg: u32, mp1: u32) -> Option<u32> {
        let v = self.mle_lines(hwnd)?;
        let ipt = || if mp1 as i32 == -1 { v.caret } else { (mp1 as usize).min(v.len) };
        let last = v.lines.len() - 1;
        Some(match msg {
            MLM_QUERYLINECOUNT => v.lines.len() as u32,
            MLM_CHARFROMLINE => {
                let line = if mp1 as i32 == -1 { line_of(&v.lines, v.caret) } else { (mp1 as usize).min(last) };
                v.lines[line].start as u32
            }
            MLM_LINEFROMCHAR => line_of(&v.lines, ipt()) as u32,
            MLM_QUERYLINELENGTH => line_len(&v.lines, line_of(&v.lines, ipt()), v.len) as u32,
            MLM_QUERYFIRSTCHAR => v.lines[v.top].start as u32,
            MLM_SETFIRSTCHAR => {
                let line = line_of(&v.lines, (mp1 as usize).min(v.len));
                self.mle_set_view(hwnd, |w, max, _| { w.top_row = line.min(max); });
                1
            }
            _ => return None,
        })
    }

    /// Change the view of MLE `hwnd` with `f` (given the window, the
    /// furthest top line and the widest scroll), keeping it there until the
    /// selection or text changes; repainted and `MLN_VSCROLL` /
    /// `MLN_HSCROLL` to the owner when it moved. Returns whether it did.
    fn mle_set_view(&self, hwnd: u32, f: impl FnOnce(&mut OS2Window, usize, i32)) -> bool {
        let (vmoved, hmoved) = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let face = self.control_face(&wm, hwnd);
            let Some(w) = wm.get_window_mut(hwnd) else { return false };
            let buf = super::pm_controls::edit_buffer(w, true, face);
            let [text, ..] = mle_layout(w.style, w.cx, w.cy);
            let rows = super::pm_controls::rows_of(text.3, super::pm_controls::mle_row_h(face));
            let max = max_top(w.style, buf.lines().len(), rows);
            let widest = (super::pm_controls::mle_widest(&buf, face, tab_stop(w)) - mle_view_w(text.2)).max(0);
            let before = (w.top_row.min(max), w.mle.h_offset.clamp(0, widest));
            (w.top_row, w.mle.h_offset) = before;
            f(w, max, widest);
            w.top_row = w.top_row.min(max);
            w.mle.h_offset = w.mle.h_offset.clamp(0, widest);
            w.mle.followed = Some(view_key(&buf));
            (w.top_row != before.0, w.mle.h_offset != before.1)
        };
        if vmoved || hmoved {
            self.repaint_control(hwnd);
            let mut wm = self.shared.window_mgr.lock_or_recover();
            if vmoved { wm.notify_owner(hwnd, MLN_VSCROLL, 0); }
            if hmoved { wm.notify_owner(hwnd, MLN_HSCROLL, 0); }
        }
        vmoved || hmoved
    }

    /// `WM_VSCROLL` / `WM_HSCROLL` to MLE `hwnd`, from its scroll bars or
    /// the wheel: lines and pages (the rows in view; the view's width), or
    /// the slider's position (the top line; pixels).
    pub(super) fn mle_scroll(&self, hwnd: u32, msg: u32, mp2: u32) -> u32 {
        let cmd = mp2 >> 16;
        let pos = (mp2 & 0xFFFF) as u16 as i16 as i32;
        let rows = self.mle_lines(hwnd).map_or(1, |v| v.rows.max(1)) as i32;
        let view_w = {
            let wm = self.shared.window_mgr.lock_or_recover();
            wm.get_window(hwnd).map_or(0, |w| mle_view_w(mle_layout(w.style, w.cx, w.cy)[0].2))
        };
        let vertical = msg == WM_VSCROLL;
        let (line, page) = if vertical { (1, rows) } else { (MLE_HSCROLL_STEP, view_w.max(1)) };
        let to = |now: i32| match cmd {
            SB_LINEUP => Some(now - line),
            SB_LINEDOWN => Some(now + line),
            SB_PAGEUP => Some(now - page),
            SB_PAGEDOWN => Some(now + page),
            SB_SLIDERTRACK | SB_SLIDERPOSITION => Some(pos),
            _ => None,
        };
        self.mle_set_view(hwnd, |w, _, _| {
            if vertical {
                if let Some(t) = to(w.top_row as i32) { w.top_row = t.max(0) as usize; }
            } else if let Some(x) = to(w.mle.h_offset) {
                w.mle.h_offset = x;
            }
        });
        0
    }
}

/// The width an MLE's text area `cx` wide shows its text in.
pub fn mle_view_w(cx: i32) -> i32 {
    cx - 2 * super::CONTROL_TEXT_INSET
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(s: &str) -> Vec<char> { s.chars().collect() }

    /// Exported line ends follow the format, a CR LF pair is one line end,
    /// and `MLFIE_WINFMT` marks a soft break; importing drops it again.
    #[test]
    fn exported_line_ends_follow_the_format() {
        let chars = c("a\r\nb\nc");
        let export = |format: u32, soft: &[usize]| {
            let (mut i, mut out) = (0, String::new());
            while i < chars.len() {
                let (next, piece) = export_piece(&chars, i, format, soft.contains(&i));
                out.push_str(&piece);
                i = next;
            }
            out
        };
        assert_eq!(export(MLFIE_CFTEXT, &[]), "a\r\nb\r\nc");
        assert_eq!(export(MLFIE_NOTRANS, &[]), "a\nb\nc");
        assert_eq!(export(MLFIE_WINFMT, &[5]), "a\r\nb\r\n\r\r\nc");
        assert_eq!(export(MLFIE_CFTEXT, &[5]), "a\r\nb\r\nc", "only WINFMT marks soft breaks");
        assert_eq!(import_text("ab\r\r\ncd\r\ne", MLFIE_WINFMT), "abcd\r\ne");
        assert_eq!(import_text("ab\r\r\ncd", MLFIE_CFTEXT), "ab\r\r\ncd");
    }

    /// A soft break is a display row starting where the one before ended,
    /// with no line end between them.
    #[test]
    fn soft_breaks_are_rows_without_a_line_end() {
        // "abcdef\ngh" wrapped after "abc": rows 0..3, 3..6, 7..9.
        let found = soft_breaks(&[0..3, 3..6, 7..9]);
        assert_eq!(found, [3].into_iter().collect());
        assert!(soft_breaks(&[0..0, 1..1]).is_empty(), "empty lines between line ends");
    }

    #[test]
    fn find_respects_case_and_the_range() {
        let text = c("One two ONE two");
        assert_eq!(find(&text, &c("one"), 0, text.len(), false), Some(0));
        assert_eq!(find(&text, &c("one"), 1, text.len(), false), Some(8));
        assert_eq!(find(&text, &c("one"), 1, text.len(), true), None);
        assert_eq!(find(&text, &c("two"), 0, 6, false), None, "the match must end by stop");
        assert_eq!(find(&text, &c(""), 0, text.len(), false), None);
    }

    #[test]
    fn replace_all_counts_and_keeps_the_rest() {
        let (new, n) = replace_all(&c("a-b-a-b"), &c("a"), &c("xy"), 1, 7, false, usize::MAX).unwrap();
        assert_eq!((new.iter().collect::<String>(), n), ("a-b-xy-b".to_string(), 1));
        let (new, n) = replace_all(&c("AaA"), &c("a"), &c("."), 0, 3, false, usize::MAX).unwrap();
        assert!(replace_all(&c("aaaa"), &c("a"), &c("xyz"), 0, 4, false, 10).is_none(), "past the limit");
        assert_eq!((new.iter().collect::<String>(), n), ("...".to_string(), 3));
    }

    /// MLM_SEARCH of a WE program reads its MLE_SEARCHDATA at the 64-bit
    /// places (pointers of 8 bytes, packed to 4): found, iptStart and
    /// cchFound written there; then MLFSEARCH_CHANGEALL through pchReplace.
    /// A 32-bit program's layout is left as it was.
    #[test]
    fn a_we_programs_search_data_is_read_at_its_64_bit_places() {
        const DATA: u32 = 0x0003_0000;
        const FIND: u32 = 0x0003_0100;
        const WITH: u32 = 0x0003_0200;
        let l = super::super::Loader::new_mock();
        l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
        let h = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let h = wm.create_window(super::super::pm_controls::CLASS_MLE.into(), HWND_DESKTOP, 0);
            wm.get_window_mut(h).unwrap().text = "a cat and a Cat".into();
            h
        };
        l.guest_write_bytes(FIND, b"cat\0").unwrap();
        l.guest_write_bytes(WITH, b"dog\0").unwrap();
        let mut b = [0u8; 36];
        b[0..2].copy_from_slice(&36u16.to_le_bytes());
        b[4..12].copy_from_slice(&u64::from(FIND).to_le_bytes());
        b[12..20].copy_from_slice(&u64::from(WITH).to_le_bytes());
        b[20..22].copy_from_slice(&(-1i16).to_le_bytes());
        b[22..24].copy_from_slice(&(-1i16).to_le_bytes());
        b[24..28].copy_from_slice(&3i32.to_le_bytes());
        b[28..32].copy_from_slice(&(-1i32).to_le_bytes());
        l.guest_write_bytes(DATA, &b).unwrap();
        assert_eq!(l.mle_search(h, 0, GuestPtr::narrow(DATA)), 1, "found past iptStart");
        assert_eq!(l.guest_read::<i32>(DATA + 24), Some(12), "iptStart at 24");
        assert_eq!(l.guest_read::<u16>(DATA + 32), Some(3), "cchFound at 32");
        l.guest_write_bytes(DATA + 24, &0i32.to_le_bytes()).unwrap();
        assert_eq!(l.mle_search(h, MLFSEARCH_CHANGEALL, GuestPtr::narrow(DATA)), 1);
        let text = l.shared.window_mgr.lock_or_recover().get_window(h).unwrap().text.clone();
        assert_eq!(text, "a dog and a dog", "pchReplace through its 8-byte place");
        assert_eq!((SEARCH_32.replace, SEARCH_32.cch_found), (8, 24), "the 32-bit layout");
    }

    /// A WE program's MLE messages with their memory in the reservation
    /// area (round thirty-four): the transfer buffer kept as a stand-in
    /// and given back whole at 8 bytes, MLM_IMPORT / MLM_EXPORT through
    /// it with their IPT and count there, MLM_SEARCH's structure and
    /// strings there, MLM_INSERT, MLM_QUERYSELTEXT, the format rectangle
    /// and the font.
    #[test]
    fn a_we_programs_mle_takes_its_memory_in_the_area() {
        let l = super::super::Loader::new_mock();
        l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let mut far = 0u64;
        assert_eq!(l.ext_alloc_mem(0x4000, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { far = v; true }), NO_ERROR);
        let h = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let h = wm.create_window(super::super::pm_controls::CLASS_MLE.into(), HWND_DESKTOP, 0);
            let w = wm.get_window_mut(h).unwrap();
            (w.cx, w.cy) = (300, 100);
            h
        };
        let put = |at: u64, bytes: &[u8]| l.write_bytes_at(GuestPtr::wide(at), bytes).unwrap();
        let get = |at: u64, n: usize| l.read_bytes_at(GuestPtr::wide(at), n).unwrap();
        let send = |msg: u32, mp1: u64, mp2: u64| l.with_builtin_mparams(mp1, mp2, |a, b| l.mle_message(h, msg, a, b)).unwrap().unwrap();
        let text = || l.shared.window_mgr.lock_or_recover().get_window(h).unwrap().text.clone();
        // The transfer buffer at far + 0x1000, 64 bytes.
        let buf = far + 0x1000;
        assert_eq!(send(MLM_SETIMPORTEXPORT, buf, 64), 1);
        assert_eq!(send(MLM_QUERYIMPORTEXPORT, far + 0x100, far + 0x110), 1);
        assert_eq!(get(far + 0x100, 8), buf.to_le_bytes(), "the buffer's address whole, 8 bytes");
        assert_eq!(get(far + 0x110, 4), 64u32.to_le_bytes());
        // Import 11 bytes at IPT 0 (the IPT in the area), export them back.
        put(buf, b"a cat, a Cat");
        put(far + 0x200, &0u32.to_le_bytes());
        assert_eq!(send(MLM_IMPORT, far + 0x200, 12), 12);
        assert_eq!(text(), "a cat, a Cat");
        assert_eq!(get(far + 0x200, 4), 12u32.to_le_bytes(), "the IPT moved past the import");
        put(buf, &[0xEE; 16]);
        put(far + 0x200, &2u32.to_le_bytes());
        put(far + 0x210, &3u32.to_le_bytes());
        assert_eq!(send(MLM_EXPORT, far + 0x200, far + 0x210), 3);
        assert_eq!(get(buf, 4), b"cat\xEE");
        assert_eq!((get(far + 0x200, 4), get(far + 0x210, 4)), (5u32.to_le_bytes().to_vec(), 0u32.to_le_bytes().to_vec()));
        // MLM_SEARCH: the structure, pchFind and pchReplace all there.
        put(far + 0x300, b"cat\0");
        put(far + 0x310, b"dog\0");
        let mut b = [0u8; 36];
        b[0..2].copy_from_slice(&36u16.to_le_bytes());
        b[4..12].copy_from_slice(&(far + 0x300).to_le_bytes());
        b[12..20].copy_from_slice(&(far + 0x310).to_le_bytes());
        b[20..22].copy_from_slice(&(-1i16).to_le_bytes());
        b[22..24].copy_from_slice(&(-1i16).to_le_bytes());
        b[24..28].copy_from_slice(&3i32.to_le_bytes());
        b[28..32].copy_from_slice(&(-1i32).to_le_bytes());
        put(far + 0x400, &b);
        assert_eq!(send(MLM_SEARCH, 0, far + 0x400), 1);
        assert_eq!((get(far + 0x400 + 24, 4), get(far + 0x400 + 32, 2)), (9i32.to_le_bytes().to_vec(), 3u16.to_le_bytes().to_vec()));
        put(far + 0x400 + 24, &0i32.to_le_bytes());
        assert_eq!(send(MLM_SEARCH, u64::from(MLFSEARCH_CHANGEALL), far + 0x400), 1);
        assert_eq!(text(), "a dog, a dog");
        // A string inserted from the area, the selection read into it.
        l.edit_set_selection(h, true, 0, 1);
        put(far + 0x500, b"The\0");
        assert_eq!(send(MLM_INSERT, far + 0x500, 0), 3);
        assert_eq!(text(), "The dog, a dog");
        l.edit_set_selection(h, true, 4, 7);
        put(far + 0x600, &[0xEE; 8]);
        assert_eq!(send(MLM_QUERYSELTEXT, far + 0x600, 0), 3);
        assert_eq!(get(far + 0x600, 5), b"dog\0\xEE");
        // The format rectangle and the font, written there.
        put(far + 0x700, &[0xEE; 12]);
        assert_eq!(send(MLM_QUERYFORMATRECT, far + 0x700, far + 0x720), 1);
        assert_ne!(get(far + 0x700, 4), [0xEE; 4], "a width");
        assert_eq!(get(far + 0x708, 4), [0xEE; 4], "a POINTL, and nothing after it");
        assert_eq!(get(far + 0x720, 4), MLFFMTRECT_MATCHWINDOW.to_le_bytes());
        put(far + 0x800, &[0xEE; 64]);
        send(MLM_QUERYFONT, far + 0x800, 0);
        assert_eq!(get(far + 0x800, 2), (crate::loader::pm_fontdlg::FATTRS_SIZE as u16).to_le_bytes(), "a FATTRS written");
        assert_eq!(send(MLM_SETFONT, far + 0x800, 0), 1);
    }

    #[test]
    fn typing_is_one_undo_step_and_undo_redoes() {
        let l = super::super::Loader::new_mock();
        let mut wm = l.shared.window_mgr.lock_or_recover();
        let h = wm.create_window(super::super::pm_controls::CLASS_MLE.into(), HWND_DESKTOP, 0);
        let w = wm.get_window_mut(h).unwrap();
        w.text = "ab".into();
        let before = Snapshot::of(w);
        w.text = "abc".into();
        w.mle.changed(before, true);
        let before = Snapshot::of(w);
        w.text = "abcd".into();
        w.mle.changed(before, true);
        assert!(w.mle.changed && w.mle.can_undo());
        assert!(undo(w));
        assert_eq!(w.text, "ab", "both typed characters at once");
        assert!(undo(w));
        assert_eq!(w.text, "abcd", "undone again: redone");
        w.mle.reset_undo();
        assert!(!undo(w));
    }

    /// ADR-0174: with more than one level, MLM_UNDO steps back a change at
    /// a time and no longer redoes; redo steps forward; a new change ends
    /// what could be redone; the oldest changes go past the levels.
    #[test]
    fn more_undo_levels_step_back_and_redo_steps_forward() {
        let l = super::super::Loader::new_mock();
        let mut wm = l.shared.window_mgr.lock_or_recover();
        let h = wm.create_window(super::super::pm_controls::CLASS_MLE.into(), HWND_DESKTOP, 0);
        let w = wm.get_window_mut(h).unwrap();
        assert_eq!((w.mle.levels(), w.mle.set_levels(3), w.mle.levels()), (1, 1, 3));
        let edit = |w: &mut OS2Window, t: &str| {
            let before = Snapshot::of(w);
            w.text = t.into();
            w.mle.changed(before, false);
        };
        for t in ["a", "ab", "abc", "abcd"] { edit(w, t); }
        assert!(undo(w) && undo(w) && undo(w));
        assert_eq!(w.text, "a", "three levels back");
        assert!(!undo(w), "the oldest change went past the levels");
        assert!(w.mle.can_redo());
        assert!(redo(w) && redo(w));
        assert_eq!(w.text, "abc");
        edit(w, "abcX");
        assert!(!w.mle.can_redo() && !redo(w), "a new change ends redo");
        assert!(undo(w));
        assert_eq!(w.text, "abc");
        // Back to one level: OS/2's toggle, nothing to redo.
        assert_eq!(w.mle.set_levels(0), 3, "0 is clamped to 1");
        assert!(!w.mle.can_redo());
        assert_eq!(w.mle.set_levels(MAX_UNDO_LEVELS + 5), 1);
        assert_eq!(w.mle.levels(), MAX_UNDO_LEVELS);
    }

    /// The histories keep at most MAX_UNDO_BYTES of text; the oldest
    /// changes go first, the last always stays.
    #[test]
    fn the_undo_history_is_bounded_in_bytes() {
        let mut m = MleState::default();
        m.set_levels(100);
        let big = "x".repeat(MAX_UNDO_BYTES / 3 + 1);
        for _ in 0..5 { m.changed(Snapshot { text: big.clone(), anchor: 0, caret: 0 }, false); }
        assert_eq!(m.undo.len(), 2, "two fit in the bytes allowed");
        m.changed(Snapshot { text: "x".repeat(MAX_UNDO_BYTES + 1), anchor: 0, caret: 0 }, false);
        assert_eq!(m.undo.len(), 1, "the last change stays, however large");
    }

    #[test]
    fn lines_found_by_insertion_point() {
        let lines = [0..2, 4..8, 10..10, 12..13];
        assert_eq!(line_of(&lines, 0), 0);
        assert_eq!(line_of(&lines, 3), 0, "a line break belongs to its line");
        assert_eq!(line_of(&lines, 4), 1);
        assert_eq!(line_of(&lines, 13), 3);
        assert_eq!(line_len(&lines, 1, 13), 6);
        assert_eq!(line_len(&lines, 3, 13), 1);
    }

    #[test]
    fn the_view_scrolls_sideways_only_to_show_the_caret() {
        assert_eq!(scroll_x_to(50, 0, 100), 0, "in view");
        assert_eq!(scroll_x_to(150, 0, 100), 50, "just far enough right");
        assert_eq!(scroll_x_to(60, 80, 100), 35, "left with a quarter as context");
        assert_eq!(scroll_x_to(10, 80, 100), 0);
    }

    #[test]
    fn layout_leaves_room_for_the_scroll_bars() {
        let w = MLE_SCROLLBAR_W;
        assert_eq!(mle_layout(0, 200, 100)[0], (0, 0, 200, 100));
        let [text, v, h] = mle_layout(MLS_VSCROLL | MLS_HSCROLL, 200, 100);
        assert_eq!(text, (0, w, 200 - w, 100 - w));
        assert_eq!(v, (200 - 2 - w, 2 + w, w, 100 - 4 - w));
        assert_eq!(h, (2, 2, 200 - 4 - w, w));
        assert_eq!(max_top(0, 10, 3), 9);
        assert_eq!(max_top(MLS_LIMITVSCROLL, 10, 3), 7);
        assert_eq!(max_top(MLS_LIMITVSCROLL, 2, 3), 0);
    }

}
