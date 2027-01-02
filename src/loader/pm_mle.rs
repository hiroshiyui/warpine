// SPDX-License-Identifier: GPL-3.0-or-later

//! The multi-line entry field's text messages (`WC_MLE`, ADR-0148), after
//! the PM Reference's `MLM_*` pages:
//!
//! * `MLM_QUERYCHANGED` / `MLM_SETCHANGED`: the changed flag, set by every
//!   change the user or a message makes; `MLM_SETCHANGED` returns the flag
//!   it replaces.
//! * `MLM_QUERYUNDO` / `MLM_UNDO` / `MLM_RESETUNDO`: one level of undo.
//!   `MLM_UNDO` puts back the text and selection from before the last
//!   change, or the font or colour; undoing again redoes it. Characters
//!   typed one after another are one change. `MLM_QUERYUNDO` names the
//!   change in its low word, and whether it is to be undone (TRUE) or redone
//!   in its high one. Changes of no name there get the nearest (Warpine's
//!   own): `MLM_INSERT` `WM_CHAR`, `MLM_DELETE` `MLM_CLEAR`, `MLM_IMPORT` and
//!   `MLFSEARCH_CHANGEALL` `MLM_PASTE`. A change whose text and its redo's
//!   are more than `MAX_UNDO_BYTES` cannot be undone: `MLN_UNDOOVERFLOW`.
//! * Warpine's own (ADR-0174, `<os2/warpine.h>`): `MLM_WRPSETUNDOLEVELS`
//!   (mp1 the levels, 1 to `MAX_UNDO_LEVELS`; returns the previous) keeps a
//!   history of that many changes: `MLM_UNDO` then steps back one change at
//!   a time (it no longer redoes), `MLM_WRPREDO` steps forward again,
//!   `MLM_WRPQUERYREDO` tells whether it can, and a new change ends what
//!   could be redone. `MLM_WRPQUERYUNDOLEVELS` gives the levels. The history
//!   keeps at most `MAX_UNDO_BYTES` of text; the oldest changes go first. One
//!   level, the default, is OS/2's undo above.
//! * A line break is one character, an LF, whatever it came as, and counts
//!   as one in every insertion point, length and limit. It is CR LF in the
//!   window's text, `CF_TEXT` and the formats that say so. (A CR LF that
//!   came with `MLFIE_NOTRANS` stays two characters: text imported in that
//!   format "can be recovered in exactly the same form on export".)
//! * `MLM_QUERYTEXTLENGTH`: the text's length in bytes of the window's
//!   codepage.
//! * `MLM_SETTEXTLIMIT` / `MLM_QUERYTEXTLIMIT`: the most bytes the text may
//!   have (0: no limit, Warpine's default). Typing stops at it; one below
//!   the text is refused with the bytes over it.
//! * `MLM_INSERT`: the NUL-terminated text at mp1 replaces the selection;
//!   the result is the number of bytes inserted. Past the limit nothing is.
//! * `MLM_DELETE`: mp2 characters from insertion point mp1 go; the result
//!   is the number deleted.
//! * `MLM_SEARCH`: mp1 the `MLFSEARCH_*` flags, mp2 a `MLE_SEARCHDATA`. The
//!   text `pchFind` (`cchFind` bytes, or NUL-terminated when -1) is looked
//!   for from `iptStart` up to `iptStop` (-1: the end), round the end when the
//!   stop is not after the start, case ignored unless
//!   `MLFSEARCH_CASESENSITIVE`. Found: `iptStart` is moved to it, `cchFound`
//!   set, and with `MLFSEARCH_SELECTMATCH` it is selected; the result is
//!   TRUE. `MLFSEARCH_CHANGEALL` replaces every match in the range with
//!   `pchReplace` (`cchReplace` bytes, or NUL-terminated) and tells in
//!   `iptStart` where it stopped.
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
//!   imported, fewer when the last character or line break is cut.
//! * `MLM_EXPORT`: mp1 a `PIPT`, mp2 a `PULONG` byte count: text from
//!   `*mp1` is written to the buffer in the format, whole characters and
//!   line ends, until the count or the buffer is used up; `*mp1` moves past
//!   it and `*mp2` goes down by the bytes written, which are the result.
//! * `MLM_QUERYFORMATTEXTLENGTH`: mp1 an insertion point, mp2 a number of
//!   characters: the bytes they take exported. `MLM_QUERYFORMATLINELENGTH`:
//!   mp1 an insertion point: the bytes from it to the end of its line, the
//!   line end included.
//! * `MLM_QUERYSELTEXT`: the selection written at mp1 as `CF_TEXT`, with a
//!   NUL; the result is its bytes, the NUL counted.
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
//!   `MLM_DELETE`, `MLM_CUT`, `MLM_CLEAR`, `MLM_PASTE`, `MLM_UNDO` (`MLFEFR_TEXT`); past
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
//! by `MLM_IMPORT`, the default tab interval and that tab stops count from
//! each row's start; a key retried once after the owner's TRUE (refused
//! without another notification should it overflow again); a refused text
//! change, `nBytesOver` in characters (see `doc/unverified.md`); the font
//! and colour messages kept as presentation parameters (`WM_PRESPARAMCHANGED` not sent), the colour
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
/// The widest tab interval taken (Warpine's own bound).
const MAX_TAB_STOP: i32 = i16::MAX as i32;
/// `MLM_SETTABSTOP`'s and `MLM_QUERYTABSTOP`'s failure: below 0.
const TAB_STOP_ERROR: u32 = -1i32 as u32;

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

/// The presentation parameters `MLM_SETFONT` and the colour messages set.
const LOOK: [u32; 5] =
    [PP_FONTNAMESIZE, PP_FOREGROUNDCOLOR, PP_FOREGROUNDCOLORINDEX, PP_BACKGROUNDCOLOR, PP_BACKGROUNDCOLORINDEX];

/// An MLE's own values of [`LOOK`].
type Look = [Option<Vec<u8>>; LOOK.len()];

/// The text and selection before a change.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    text: String,
    anchor: usize,
    caret: usize,
    /// The font and colours, before a change of those.
    look: Option<Look>,
    /// The change, as `MLM_QUERYUNDO` names it.
    op: u32,
}

impl Snapshot {
    pub fn of(win: &OS2Window) -> Snapshot {
        Snapshot { text: win.text.clone(), anchor: win.edit_anchor, caret: win.edit_caret, look: None, op: 0 }
    }

    /// The font and colours alone: a change of those keeps the text.
    fn look_of(win: &OS2Window) -> Snapshot {
        Snapshot { look: Some(LOOK.map(|id| win.pres_params.get(id).map(<[u8]>::to_vec))), ..Snapshot::default() }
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
    /// The character the last key gave whose bytes came one by one
    /// (codepage 1208): its last byte alone does not make it again.
    pub typed: Option<char>,
    /// The last change was undone, with one level: undoing redoes it.
    undone: bool,
    /// A change could not be kept to be undone, until the owner is told.
    pub undo_lost: bool,
    /// A press in a margin was left to the MLE and the button is not up
    /// yet; the owner has just left it the message that comes next
    /// (`pm_mlenotice.rs`).
    pub margin_drag: bool,
    pub margin_answered: bool,
}

/// `text` with its line breaks as an MLE has them: one character each.
/// What is left is no CR LF: of CR CR LF nothing but the break stays.
pub fn joined(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c == '\n' { while out.ends_with('\r') { out.pop(); } }
        out.push(c);
    }
    out
}

/// MLE text `text` with its line breaks as a window's text has them, CR LF.
pub fn broken(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c == '\n' && !out.ends_with('\r') { out.push('\r'); }
        out.push(c);
    }
    out
}

/// The text `MLM_EXPORT` writes for the stored character at `i` (a CR LF
/// pair as one line end) in `format`: the text and the next index.
pub fn export_piece(chars: &[char], i: usize, format: u32) -> (usize, String) {
    let pair = chars[i..].starts_with(&['\r', '\n']);
    match chars[i] {
        _ if pair => (i + 2, "\r\n".to_string()),
        '\n' if format != MLFIE_NOTRANS => (i + 1, "\r\n".to_string()),
        c => (i + 1, c.to_string()),
    }
}

/// [`export_piece`], with the soft line break of `soft` that follows it: a
/// soft break goes with what stands before it, so that an export in parts
/// has it whichever part ends there.
fn export_unit(chars: &[char], i: usize, format: u32, soft: &std::collections::HashSet<usize>) -> (usize, String) {
    let (next, mut piece) = export_piece(chars, i, format);
    if next < chars.len() && soft.contains(&next) { piece.push_str(SOFT_BREAK); }
    (next, piece)
}

/// A soft line break as `MLFIE_WINFMT` has it.
const SOFT_BREAK: &str = "\r\r\n";

/// Imported text in `format` as the MLE keeps it: `MLFIE_WINFMT`'s soft
/// line breaks (CR CR LF) dropped, line ends joined but for `MLFIE_NOTRANS`.
pub fn import_text(text: &str, format: u32) -> String {
    match format {
        MLFIE_WINFMT => joined(&text.replace(SOFT_BREAK, "")),
        MLFIE_NOTRANS => text.to_string(),
        _ => joined(text),
    }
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

    /// The text changed from `before` by `op` (as `MLM_QUERYUNDO` names
    /// it); `typed` for a typed character, which joins a run of them in one
    /// undo step. A new change ends what could be redone.
    pub fn changed(&mut self, before: Snapshot, op: u32, typed: bool) {
        self.changed = true;
        self.keep(before, op, typed);
    }

    /// Keep `before`, as it was before `op`, to be undone.
    fn keep(&mut self, before: Snapshot, op: u32, typed: bool) {
        if before.text.len() > MAX_UNDO_BYTES / 2 {
            self.reset_undo();
            self.undo_lost = true;
            return;
        }
        if !(typed && self.typing && !self.undo.is_empty()) {
            self.undo.push(std::sync::Arc::new(Snapshot { op, ..before }));
            self.redo.clear();
            self.trim();
        }
        (self.typing, self.undone) = (typed, false);
    }

    /// `MLM_QUERYUNDO`: the change that can be undone or redone, and which.
    fn names(&self) -> u32 {
        let (change, undo) = match (self.undo.last(), self.redo.last()) {
            (Some(s), _) => (s.op, !self.undone),
            (None, Some(s)) => (s.op, false),
            _ => return 0,
        };
        change | u32::from(undo) << 16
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
        (self.typing, self.undone) = (false, false);
    }
}

/// Whether `win` undoes changes: not with `MLS_DISABLEUNDO`.
fn undo_allowed(win: &OS2Window) -> bool {
    win.style & MLS_DISABLEUNDO == 0
}

/// Put snapshot `s`'s text and selection, or its font and colours, into
/// `win`. What `win` was, to come back to.
fn apply(win: &mut OS2Window, s: &Snapshot) -> std::sync::Arc<Snapshot> {
    let now = if s.look.is_some() { Snapshot::look_of(win) } else { Snapshot::of(win) };
    let now = std::sync::Arc::new(Snapshot { op: s.op, ..now });
    win.mle.typing = false;
    if let Some(look) = &s.look {
        for (id, value) in LOOK.into_iter().zip(look) {
            match value {
                Some(v) => { win.pres_params.set(id, v); }
                None => { win.pres_params.remove(id); }
            }
        }
        // The rows follow the font: the view is placed again.
        win.mle.followed = None;
        return now;
    }
    win.text = s.text.clone();
    win.edit_anchor = s.anchor;
    win.edit_caret = s.caret;
    win.mle.changed = true;
    now
}

/// Undo `win`'s last change: its text and selection as before it. With one
/// level (OS/2's) the present ones are kept to undo again, which redoes
/// it; with more, they go to the redo history. Returns whether there was
/// one.
pub fn undo(win: &mut OS2Window) -> bool {
    if !undo_allowed(win) { return false; }
    let Some(before) = win.mle.undo.pop() else { return false };
    let now = apply(win, &before);
    if win.mle.levels() == 1 {
        win.mle.undo.push(now);
        win.mle.undone = !win.mle.undone;
    } else {
        win.mle.redo.push(now);
    }
    true
}

/// Redo the change `win`'s last undo took back (ADR-0174); FALSE when
/// there is none.
pub fn redo(win: &mut OS2Window) -> bool {
    if !undo_allowed(win) { return false; }
    let Some(after) = win.mle.redo.pop() else { return false };
    let now = apply(win, &after);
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
/// at the top, or at the bottom with `MLS_LIMITVSCROLL` (an MLE too low for
/// a line counts as one of a line).
pub fn max_top(style: u32, lines: usize, rows: usize) -> usize {
    if style & MLS_LIMITVSCROLL != 0 { lines.saturating_sub(rows.max(1)) } else { lines.saturating_sub(1) }
}

/// The line of `lines` (character ranges without their breaks, as
/// [`super::pm_edit::EditBuffer::lines`] gives them) that insertion point
/// `ipt` is in: the last one starting at or before it.
pub fn line_of(lines: &[std::ops::Range<usize>], ipt: usize) -> usize {
    lines.partition_point(|l| l.start <= ipt).saturating_sub(1)
}

/// Where the line insertion point `ipt` is in ends, its break included:
/// the next line's start, or the end of the text `len`.
pub fn line_end(lines: &[std::ops::Range<usize>], ipt: usize, len: usize) -> usize {
    lines.get(line_of(lines, ipt) + 1).map_or(len, |n| n.start)
}

/// Whether `a` is `b`, their case ignored unless `case`.
fn same_char(a: char, b: char, case: bool) -> bool {
    a == b || !case && a.to_lowercase().eq(b.to_lowercase())
}

/// A pattern looked for in one pass over a text (Knuth, Morris, Pratt): a
/// long one that nearly matches everywhere held the window manager for
/// minutes when each place was compared anew.
struct Pattern<'a> {
    pat: &'a [char],
    case: bool,
    /// For each length matched, the longest shorter one that still is when
    /// the next character is another.
    shorter: Vec<usize>,
}

impl<'a> Pattern<'a> {
    /// `None` for an empty one.
    fn new(pat: &'a [char], case: bool) -> Option<Self> {
        if pat.is_empty() { return None; }
        let mut p = Pattern { pat, case, shorter: vec![0; pat.len()] };
        let mut n = 0;
        for i in 1..pat.len() {
            n = p.next(n, pat[i]);
            p.shorter[i] = n;
        }
        Some(p)
    }

    /// How many of its characters the text ends with after `c`, `n` before.
    fn next(&self, mut n: usize, c: char) -> usize {
        loop {
            if n < self.pat.len() && same_char(c, self.pat[n], self.case) { return n + 1; }
            if n == 0 { return 0; }
            n = self.shorter[n - 1];
        }
    }
}

/// The first match of `pat` in `chars` starting at or after `start` and
/// ending at or before `stop`.
pub fn find(chars: &[char], pat: &[char], start: usize, stop: usize, case: bool) -> Option<usize> {
    let p = Pattern::new(pat, case)?;
    let mut n = 0;
    chars.get(start..stop.min(chars.len()))?.iter().position(|&c| { n = p.next(n, c); n == pat.len() })
        .map(|last| start + last + 1 - pat.len())
}

/// The matches of `pat` in `chars`, each in one of `ranges` and none over
/// another, where they start.
fn find_all(chars: &[char], pat: &[char], ranges: &[std::ops::Range<usize>], case: bool) -> Vec<usize> {
    let Some(p) = Pattern::new(pat, case) else { return Vec::new() };
    let (mut n, mut found) = (0, Vec::new());
    for (last, &c) in chars.iter().enumerate() {
        n = p.next(n, c);
        let (at, end) = (last + 1 - n, last + 1);
        if n == pat.len() && ranges.iter().any(|w| at >= w.start && end <= w.end) { found.push(at); n = 0; }
    }
    found
}

/// A text with its replacements made ([`replace_all`]).
#[derive(Debug, PartialEq, Eq)]
pub struct Replaced {
    pub text: Vec<char>,
    /// How many matches were replaced.
    pub count: usize,
    /// The caret, still at the text it was at (after the replacement when
    /// it was inside a match).
    pub caret: usize,
    /// Where the matches began, in the old text.
    matches: Vec<usize>,
}

impl Replaced {
    /// Where a search that stopped after the character before `point`, in
    /// the old text, goes on in the new one: back by what a match may have
    /// begun with (not before `from`), and not into a
    /// replaced match. `pat` and `with` are their lengths.
    fn goes_on_at(&self, point: usize, from: usize, (pat, with): (usize, usize)) -> usize {
        let last = self.matches.partition_point(|&m| m < point);
        let after = last.checked_sub(1).map_or(0, |k| self.matches[k] + pat);
        let at = point.saturating_sub(pat.saturating_sub(1)).max(from).max(after);
        at - last * pat + last * with
    }
}

/// `chars` with every match of `pat` that lies in one of `ranges` replaced
/// by `with`. `None` when the result would pass `limit` characters.
pub fn replace_all(chars: &[char], (pat, with): (&[char], &[char]), ranges: &[std::ops::Range<usize>], case: bool,
                   limit: usize, caret: usize) -> Option<Replaced> {
    let mut r = Replaced { text: Vec::with_capacity(chars.len()), count: 0, caret: 0, matches: Vec::new() };
    let mut i = 0;
    let caret = caret.min(chars.len());
    let mut found = find_all(chars, pat, ranges, case);
    found.sort_unstable();
    let mut matches = found.iter().copied().peekable();
    while i < chars.len() {
        if i == caret { r.caret = r.text.len(); }
        let end = i + pat.len();
        if matches.next_if_eq(&i).is_some() {
            if r.text.len() + with.len() + (chars.len() - end) > limit { return None; }
            r.text.extend_from_slice(with);
            if (i + 1..end).contains(&caret) { r.caret = r.text.len(); }
            i = end;
            r.count += 1;
        } else {
            r.text.push(chars[i]);
            i += 1;
        }
    }
    if caret == chars.len() { r.caret = r.text.len(); }
    r.matches = found;
    Some(r)
}

/// `text` as `CF_TEXT` in codepage `cp`: its line ends as CR LF.
pub fn cf_text(text: &str, cp: u32) -> Vec<u8> {
    super::codepage::cp_encode(&broken(text), cp)
}

/// How many of `bytes` `MLM_IMPORT` takes: no character and no line break
/// is cut in two (the PM Reference), so not a lead byte alone at the end,
/// nor a CR whose LF may follow in the next buffer.
pub fn importable(bytes: &[u8], cp: u32) -> usize {
    let whole = &bytes[..super::codepage::whole_characters(bytes, cp)];
    whole.iter().rposition(|&b| b != b'\r').map_or(0, |i| i + 1)
}

/// Insertion point `at` of `chars`, never between the CR and LF of a line
/// break and never past the text's end.
fn round_point(chars: &[char], at: usize) -> usize {
    let at = at.min(chars.len());
    let split = at > 0 && chars.get(at) == Some(&'\n') && chars[at - 1] == '\r';
    at - usize::from(split)
}

/// The scroll-bar command of Ctrl+PageUp / Ctrl+PageDown in an MLE: a page
/// to the left or right (the PM Reference). `None` for other keys and
/// classes.
pub fn side_page_key(class: &str, mp1: u32, mp2: u32) -> Option<u32> {
    if class != super::pm_controls::CLASS_MLE || mp1 & (KC_VIRTUALKEY | KC_CTRL | KC_ALT) != KC_VIRTUALKEY | KC_CTRL { return None; }
    match mp2 >> WM_CHAR_VKEY_SHIFT {
        VK_PAGEUP => Some(SB_PAGEUP),
        VK_PAGEDOWN => Some(SB_PAGEDOWN),
        _ => None,
    }
}

/// What an MLE's `MLECTLDATA` holds before its pointer: cbCtlData and
/// afIEFormat (USHORTs), cchText, iptAnchor, iptCursor, cxFormat, cyFormat
/// and afFormatFlags (LONGs).
const MLECTLDATA_FIELDS_SIZE: u32 = 28;

/// What a change to an MLE's text makes of it.
struct Edit {
    text: Vec<char>,
    /// The selection after it, `(anchor, caret)`.
    sel: (usize, usize),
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
            MLM_QUERYUNDO => self.with_mle(hwnd, |w| if undo_allowed(w) { w.mle.names() } else { 0 }),
            MLM_RESETUNDO => self.with_mle(hwnd, |w| { w.mle.reset_undo(); 1 }),
            MLM_UNDO => self.mle_undo(hwnd, false),
            MLM_WRPREDO => self.mle_undo(hwnd, true),
            MLM_WRPQUERYREDO => self.with_mle(hwnd, |w| (undo_allowed(w) && w.mle.can_redo()) as u32),
            MLM_WRPSETUNDOLEVELS => self.with_mle(hwnd, |w| w.mle.set_levels(mp1 as usize) as u32),
            MLM_WRPQUERYUNDOLEVELS => self.with_mle(hwnd, |w| w.mle.levels() as u32),
            MLM_QUERYTEXTLENGTH => {
                let cp = self.window_codepage(hwnd);
                self.with_mle(hwnd, |w| super::codepage::cp_encode(&w.text, cp).len() as u32)
            }
            // Not below the text there is: by how much it would pass is the
            // answer. None for a limit of 0 or less.
            MLM_SETTEXTLIMIT => {
                let cp = self.window_codepage(hwnd);
                self.with_mle(hwnd, |w| {
                    let limit = usize::try_from(mp1 as i32).unwrap_or(0);
                    let over = super::codepage::cp_encode(&w.text, cp).len().saturating_sub(limit);
                    if limit > 0 && over > 0 { return over as u32; }
                    w.text_limit = limit;
                    0
                })
            }
            MLM_QUERYTEXTLIMIT => self.with_mle(hwnd, |w| w.text_limit as u32),
            MLM_INSERT => self.mle_insert(hwnd, message_pointer(1, mp1)),
            MLM_DELETE => self.mle_delete(hwnd, mp1 as i32, mp2 as usize),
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
                let (place, size_place) = (message_pointer(1, mp1), message_pointer(2, mp2));
                // Both checked before either is written (ADR-0193 rule 6).
                let width = if self.is_we() { 8 } else { 4 };
                let writable = |p: GuestPtr, n: usize| p.is_null() || self.output_ok_at(p, n);
                if !writable(place, width) || !writable(size_place, 4) { return Some(0); }
                // (None is written for NULL: code review of round
                // thirty-four.)
                let address = place.is_null() || if self.is_we() {
                    self.write_at::<u64>(place, if buf == 0 { 0 } else { self.we_raise(buf) }).is_some()
                } else {
                    self.write_at::<u32>(place, buf).is_some()
                };
                let ok = address && (size_place.is_null() || self.write_at::<u32>(size_place, size).is_some());
                (ok && buf != 0) as u32
            }
            MLM_FORMAT => self.with_mle(hwnd, |w| {
                // The previous format; one that is none changes nothing.
                let previous = w.mle.format;
                let format = mp1 & 0xFFFF;
                if matches!(format, MLFIE_CFTEXT | MLFIE_NOTRANS | MLFIE_WINFMT) { w.mle.format = format; }
                previous
            }),
            MLM_IMPORT => self.mle_import(hwnd, message_pointer(1, mp1), mp2),
            MLM_EXPORT => self.mle_export(hwnd, message_pointer(1, mp1), message_pointer(2, mp2)),
            MLM_QUERYFORMATTEXTLENGTH => self.mle_formatted_len(hwnd, mp1 as i32, (mp2 != u32::MAX).then_some(mp2 as usize)),
            MLM_QUERYFORMATLINELENGTH => self.mle_formatted_len(hwnd, mp1 as i32, None),
            MLM_QUERYSELTEXT => self.mle_query_sel_text(hwnd, message_pointer(1, mp1)),
            MLM_SETTABSTOP => {
                let pels = mp1 as i32;
                if mp2 != 0 || !(1..=MAX_TAB_STOP).contains(&pels) { return Some(TAB_STOP_ERROR); }
                let (saved, before) = self.mle_before_change(hwnd);
                self.with_mle(hwnd, |w| { w.mle.tab_stop = pels; 0 });
                if !saved.is_some_and(|saved| self.mle_change_fits(hwnd, saved, before, MLFEFR_TABSTOP)) {
                    return Some(TAB_STOP_ERROR);
                }
                self.repaint_control(hwnd);
                pels as u32
            }
            MLM_QUERYTABSTOP if mp1 != 0 || mp2 != 0 => TAB_STOP_ERROR,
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
            let before = Snapshot::look_of(w);
            w.mle.keep(before, MLM_SETFONT, false);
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
        let text = saved.text.clone();
        let cp = self.window_codepage(hwnd);
        let bytes = |w: &OS2Window| if w.text_limit > 0 { super::codepage::cp_encode(&w.text, cp).len() } else { 0 };
        let over = std::cell::Cell::new(0);
        let done = self.with_mle(hwnd, |w| {
            let len = bytes(w);
            if !(if redo_it { redo(w) } else { undo(w) }) { return 0; }
            let now = bytes(w);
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
        // (A font or a colour is no change of the text.)
        if self.with_mle(hwnd, |w| (w.text != text) as u32) != 0 { self.mle_changed(hwnd); } else { self.repaint_control(hwnd); }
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
            let before = Snapshot::look_of(w);
            w.mle.keep(before, MLM_SETTEXTCOLOR, false);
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

    /// MLE `hwnd`'s characters and, in `MLFIE_WINFMT`, its soft line breaks.
    fn mle_export_view(&self, hwnd: u32, format: u32) -> (Vec<char>, std::collections::HashSet<usize>) {
        let chars = self.with_mle_value(hwnd, |w| w.text.chars().collect::<Vec<char>>());
        let soft = if format == MLFIE_WINFMT {
            self.mle_lines(hwnd).map(|v| soft_breaks(&v.lines)).unwrap_or_default()
        } else {
            Default::default()
        };
        (chars, soft)
    }

    /// The text from character `from` to `to` (or its end), exported in
    /// `format`, as whole pieces of at most `budget` bytes in all: the bytes
    /// and the index after the last piece taken.
    fn mle_export_bytes(&self, hwnd: u32, format: u32, (from, to): (usize, Option<usize>), budget: usize) -> (Vec<u8>, usize) {
        let cp = self.window_codepage(hwnd);
        let (chars, soft) = self.mle_export_view(hwnd, format);
        let end = to.map_or(chars.len(), |t| t.min(chars.len()));
        let (mut i, mut out) = (from.min(end), Vec::new());
        while i < end {
            let (next, piece) = export_unit(&chars[..end], i, format, &soft);
            let bytes = super::codepage::cp_encode(&piece, cp);
            if out.len() + bytes.len() > budget { break; }
            out.extend_from_slice(&bytes);
            i = next;
        }
        (out, i)
    }

    /// `MLM_IMPORT`: `cb` bytes of the transfer buffer inserted at `*pipt`
    /// (-1: the caret); how many of them, a character or line break cut at
    /// the end left to the program (`importable`). A buffer with nothing
    /// else in it is taken as it is: no more comes, and a program that goes
    /// on until all is taken gets to its end.
    fn mle_import(&self, hwnd: u32, pipt: GuestPtr, cb: u32) -> u32 {
        let ((buf, size), format) = self.with_mle_value(hwnd, |w| (w.mle.transfer, w.mle.format));
        if buf == 0 || cb == 0 || cb > size { return 0; }
        // `*pipt` is moved past the import: checked before the text changes
        // (ADR-0193 rule 6).
        if !self.output_ok_at(pipt, 4) { return 0; }
        let (Some(at), Some(bytes)) = (self.read_at::<u32>(pipt), self.read_bytes_at(self.alias_ptr(buf), cb as usize)) else { return 0 };
        let cp = self.window_codepage(hwnd);
        let taken = match importable(&bytes, cp) { 0 => bytes.len(), n => n };
        let text: Vec<char> = import_text(&super::codepage::cp_decode(&bytes[..taken], cp), format).chars().collect();
        let mut after = 0;
        let done = self.mle_edit(hwnd, MLM_PASTE, |chars, (a, c)| {
            let at = round_point(chars, usize::try_from(at as i32).unwrap_or(c));
            after = at + text.len();
            // The selection stays on its text, moved past the import when after it.
            let shift = |p: usize| if p >= at { p + text.len() } else { p };
            Some(Edit { text: spliced(chars, at..at, &text), sel: (shift(a), shift(c)) })
        });
        if !done { return 0; }
        // Writable, as checked above.
        let _ = self.write_at::<u32>(pipt, after as u32);
        taken as u32
    }

    /// `MLM_EXPORT`: text from `*pipt` into the transfer buffer, at most
    /// `*pcb` bytes; the selection, whole, for a `*pipt` of -1.
    fn mle_export(&self, hwnd: u32, pipt: GuestPtr, pcb: GuestPtr) -> u32 {
        let (buf, size) = self.with_mle_value(hwnd, |w| w.mle.transfer);
        let (Some(at), Some(want)) = (self.read_at::<u32>(pipt), self.read_at::<u32>(pcb)) else { return 0 };
        if buf == 0 || !self.output_ok_at(pipt, 4) || !self.output_ok_at(pcb, 4) { return 0; }
        let format = self.with_mle_value(hwnd, |w| w.mle.format);
        let (from, to, want) = match usize::try_from(at as i32) {
            Ok(at) => (at, None, want),
            Err(_) => {
                let (a, c) = self.edit_selection(hwnd, true);
                let sel = (a.min(c), Some(a.max(c)));
                (sel.0, sel.1, self.mle_export_bytes(hwnd, format, sel, usize::MAX).0.len() as u32)
            }
        };
        let (bytes, next) = self.mle_export_bytes(hwnd, format, (from, to), want.min(size) as usize);
        if self.write_bytes_at(self.alias_ptr(buf), &bytes).is_none() { return 0; }
        // Both writable, as checked above.
        let _ = self.write_at::<u32>(pipt, next as u32);
        let _ = self.write_at::<u32>(pcb, want - bytes.len() as u32);
        bytes.len() as u32
    }

    /// `MLM_QUERYFORMATTEXTLENGTH` (`count` characters from `from`) and
    /// `MLM_QUERYFORMATLINELENGTH` (`count` None: to the end of its line as
    /// shown, a line break included): their bytes exported. A negative
    /// `from` is the caret.
    fn mle_formatted_len(&self, hwnd: u32, from: i32, count: Option<usize>) -> u32 {
        let Some(v) = self.mle_lines(hwnd) else { return 0 };
        let from = usize::try_from(from).unwrap_or(v.caret).min(v.len);
        let to = count.map_or_else(|| line_end(&v.lines, from, v.len), |n| from.saturating_add(n));
        let format = self.with_mle_value(hwnd, |w| w.mle.format);
        self.mle_export_bytes(hwnd, format, (from, Some(to)), usize::MAX).0.len() as u32
    }

    /// `MLM_QUERYSELTEXT`: the selection as `CF_TEXT` at `buf` with a NUL,
    /// which the bytes answered count too.
    fn mle_query_sel_text(&self, hwnd: u32, buf: GuestPtr) -> u32 {
        let (a, c) = self.edit_selection(hwnd, true);
        let (mut bytes, _) = self.mle_export_bytes(hwnd, MLFIE_CFTEXT, (a.min(c), Some(a.max(c))), MAX_MLE_TEXT);
        bytes.push(0);
        if buf.is_null() || self.write_bytes_at(buf, &bytes).is_none() { return 0; }
        bytes.len() as u32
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
            super::pm_controls::mle_rows_h(buf.lines().len(), face).saturating_sub(cy).max(0)
        } else { 0 };
        let across = if limits & MLFFMTRECT_LIMITHORZ != 0 && w.style & MLS_WORDWRAP == 0 {
            (super::pm_controls::mle_widest(&buf, face, tab_stop(w)) - super::pm_edit::CARET_W).saturating_sub(cx).max(0)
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
        // Both checked before either is written (ADR-0193 rule 6).
        if (!size.is_null() && !self.output_ok_at(size, 8)) || (!pfl.is_null() && !self.output_ok_at(pfl, 4)) { return 0; }
        let ok = (size.is_null() || self.write_bytes_at(size, &pointl(cx, cy)).is_some())
            && (pfl.is_null() || self.write_at::<u32>(pfl, flags).is_some());
        ok as u32
    }

    /// The MLE's text changed: repaint it and tell its owner.
    pub(super) fn mle_changed(&self, hwnd: u32) {
        self.repaint_control(hwnd);
        let mut wm = self.shared.window_mgr.lock_or_recover();
        // (One that undoes nothing has nothing to lose.)
        if wm.get_window_mut(hwnd).is_some_and(|w| std::mem::take(&mut w.mle.undo_lost) && undo_allowed(w)) {
            wm.notify_owner(hwnd, MLN_UNDOOVERFLOW, 0);
        }
        wm.notify_owner(hwnd, MLN_CHANGE, 0);
    }

    /// Change MLE `hwnd`'s text for a message, as one change: `f` is given
    /// its characters and selection `(anchor, caret)` and makes the new
    /// ones (`None`: no change), under one lock. One past the text limit or
    /// taking the text past the format rectangle's limits is refused and
    /// the owner told `MLN_OVERFLOW`. A read-only MLE refuses its user, not
    /// these messages (the PM Reference: "the API insertion interface,
    /// however, is still functional"). A text longer than an MLE holds is
    /// refused with `MLN_MEMERROR`. `op`: the change as `MLM_QUERYUNDO`
    /// names it. Whether the change was made.
    fn mle_edit(&self, hwnd: u32, op: u32, f: impl FnOnce(&[char], (usize, usize)) -> Option<Edit>) -> bool {
        let (saved, before) = self.mle_before_change(hwnd);
        let cp = self.window_codepage(hwnd);
        let (mut over, mut too_long) = (0, false);
        let done = self.with_mle(hwnd, |w| {
            let chars: Vec<char> = w.text.chars().collect();
            let sel = (w.edit_anchor.min(chars.len()), w.edit_caret.min(chars.len()));
            let Some(Edit { text, sel }) = f(&chars, sel) else { return 0 };
            too_long = text.len() > MAX_MLE_CHARS && text.len() > chars.len();
            if too_long { return 0; }
            let (len, text) = (text.len(), text.into_iter().collect::<String>());
            if w.text_limit > 0 {
                let bytes = super::codepage::cp_encode(&text, cp).len();
                if bytes > w.text_limit && bytes > super::codepage::cp_encode(&w.text, cp).len() {
                    over = bytes - w.text_limit;
                    return 0;
                }
            }
            let before = Snapshot::of(w);
            (w.edit_anchor, w.edit_caret) = (sel.0.min(len), sel.1.min(len));
            w.text = text;
            w.mle.changed(before, op, false);
            1
        }) != 0;
        if too_long { self.notify_owner(hwnd, MLN_MEMERROR, 0); }
        if over > 0 {
            self.mle_overflow_message(hwnd, MLFETL_TEXTBYTES, over as u32, (0, 0));
        }
        let done = done && saved.is_none_or(|saved| self.mle_change_fits(hwnd, saved, before, MLFEFR_TEXT));
        if done { self.mle_changed(hwnd); }
        done
    }

    /// `MLM_INSERT`: the text at `psz` replaces the selection; bytes inserted.
    fn mle_insert(&self, hwnd: u32, psz: GuestPtr) -> u32 {
        let Some(bytes) = self.cstr_at(psz, MAX_MLE_TEXT) else { return 0 };
        let cp = self.window_codepage(hwnd);
        // "The line-break (CR LF, LF, and so on) is counted as one byte".
        let text = joined(&super::codepage::cp_decode(&bytes, cp));
        let inserted = super::codepage::cp_encode(&text, cp).len();
        let text: Vec<char> = text.chars().collect();
        let done = self.mle_edit(hwnd, WM_CHAR, |chars, (a, c)| {
            let end = a.min(c) + text.len();
            Some(Edit { text: spliced(chars, a.min(c)..a.max(c), &text), sel: (end, end) })
        });
        if done { inserted as u32 } else { 0 }
    }

    /// `MLM_DELETE`: `count` characters from `at`, or the selection for an
    /// `at` of -1; how many went.
    fn mle_delete(&self, hwnd: u32, at: i32, count: usize) -> u32 {
        let mut gone = 0;
        let done = self.mle_edit(hwnd, MLM_CLEAR, |chars, (a, c)| {
            let range = match usize::try_from(at) {
                Ok(at) => {
                    let at = round_point(chars, at);
                    at..at.saturating_add(count).min(chars.len())
                }
                Err(_) => a.min(c)..a.max(c),
            };
            if range.is_empty() { return None; }
            gone = range.len();
            Some(Edit { text: spliced(chars, range.clone(), &[]), sel: (range.start, range.start) })
        });
        if done { gone as u32 } else { 0 }
    }

    /// A string of `MLE_SEARCHDATA`: `cch` bytes at `ptr`, or up to its NUL
    /// when `cch` is -1.
    fn search_string(&self, ptr: GuestPtr, cch: i16, cp: u32) -> Option<Vec<char>> {
        let bytes = if cch < 0 { self.cstr_at(ptr, MAX_MLE_TEXT)? } else { self.read_bytes_at(ptr, cch as usize)? };
        Some(joined(&super::codepage::cp_decode(&bytes, cp)).chars().collect())
    }

    /// What `MLM_SEARCH`'s `MLE_SEARCHDATA` at `pdata` asks for; `None` when
    /// it cannot be read.
    fn search_wanted(&self, hwnd: u32, flags: u32, pdata: GuestPtr) -> Option<Wanted> {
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
        let (find_p, cch) = (pointer(layout.find)?, read(layout.cch_find)?);
        let cch_find = i16::from_le_bytes([cch[0], cch[1]]);
        let cch_replace = i16::from_le_bytes([cch[2], cch[3]]);
        let word = |off: u32| read(off).map_or(0, |b| i32::from_le_bytes(b.try_into().unwrap_or([0; 4])));
        // A negative start is the caret, a negative stop the text's end.
        let (start, stop) = (usize::try_from(word(layout.start)).ok(), usize::try_from(word(layout.stop)).ok());
        let cp = self.window_codepage(hwnd);
        let replaces = flags & MLFSEARCH_CHANGEALL != 0;
        let with = if replaces { self.search_string(pointer(layout.replace)?, cch_replace, cp)? } else { Vec::new() };
        Some(Wanted {
            pat: self.search_string(find_p, cch_find, cp)?,
            with, start, stop,
            case: flags & MLFSEARCH_CASESENSITIVE != 0,
            p_start: member(layout.start)?,
            p_found: member(layout.cch_found)?,
        })
    }

    /// The point a search comes to after `distance` characters, when it goes
    /// that far without a match.
    pub(super) fn mle_search_passes(&self, hwnd: u32, flags: u32, pdata: GuestPtr, distance: usize) -> Option<usize> {
        let len = self.with_mle_value(hwnd, |w| w.text.len());
        // (At most as many characters as bytes.)
        if len <= distance { return None; }
        let wanted = self.search_wanted(hwnd, flags, pdata)?;
        let (chars, caret) = self.with_mle_value(hwnd, |w| (w.text.chars().collect::<Vec<char>>(), w.edit_caret));
        let ranges = wanted.ranges(chars.len(), caret);
        if ranges.iter().map(|r| r.len()).sum::<usize>() <= distance { return None; }
        let there = super::pm_mlenotice::point_at(&ranges, distance);
        let met = flags & MLFSEARCH_CHANGEALL == 0
            && super::pm_mlenotice::cut_ranges(ranges, distance).into_iter()
                .any(|r| find(&chars, &wanted.pat, r.start, r.end, wanted.case).is_some());
        (!met).then_some(there)
    }

    /// `MLM_SEARCH`: see the module comment. `stopped`: the owner ended it
    /// after that many characters (`MLN_SEARCHPAUSE`), whose place goes into
    /// `iptStart`.
    pub(super) fn mle_search(&self, hwnd: u32, flags: u32, pdata: GuestPtr, stopped: Option<usize>) -> u32 {
        let Some(wanted) = self.search_wanted(hwnd, flags, pdata) else { return 0 };
        let Wanted { ref pat, ref with, stop, case, p_start, p_found, .. } = wanted;
        let ranges = |len: usize, caret: usize| {
            let all = wanted.ranges(len, caret);
            match stopped { Some(n) => super::pm_mlenotice::cut_ranges(all, n), None => all }
        };
        if flags & MLFSEARCH_CHANGEALL != 0 {
            // Where it stopped goes into the MLE_SEARCHDATA (ADR-0193 rule 6).
            if !self.output_ok_at(p_start, 4) { return 0; }
            let (mut len, mut came_to, mut found, mut full) = (0, None, false, false);
            let done = self.mle_edit(hwnd, MLM_PASTE, |chars, (_, caret)| {
                let Some(new) = replace_all(chars, (pat, with), &ranges(chars.len(), caret), case, MAX_MLE_CHARS, caret) else {
                    full = true;
                    return None;
                };
                len = new.text.len();
                found = new.count > 0;
                came_to = stopped.map(|n| {
                    let (from, point) = super::pm_mlenotice::stopped_at(&wanted.ranges(chars.len(), caret), n);
                    new.goes_on_at(point, from, (pat.len(), with.len()))
                });
                // The caret stays, a selection goes.
                found.then_some(Edit { sel: (new.caret, new.caret), text: new.text })
            });
            if full { self.notify_owner(hwnd, MLN_MEMERROR, 0); }
            // It went to the stop, or to where the owner stopped it: not
            // when the change was refused.
            let stop = came_to.or(stop);
            if done || (came_to.is_some() && !found) { let _ = self.write_bytes_at(p_start, &(stop.unwrap_or(len).min(len) as i32).to_le_bytes()); }
            return done as u32;
        }
        // Where it was found goes into the MLE_SEARCHDATA (ADR-0193 rule 6).
        if !self.output_ok_at(p_start, 4) || !self.output_ok_at(p_found, 2) { return 0; }
        let (chars, caret) = self.with_mle_value(hwnd, |w| (w.text.chars().collect::<Vec<char>>(), w.edit_caret));
        if let Some(n) = stopped {
            // A match may have begun before the pause.
            let (from, point) = super::pm_mlenotice::stopped_at(&wanted.ranges(chars.len(), caret), n);
            let at = point.saturating_sub(pat.len().saturating_sub(1)).max(from);
            let _ = self.write_bytes_at(p_start, &(at as i32).to_le_bytes());
            return 0;
        }
        let Some(at) = ranges(chars.len(), caret).into_iter().find_map(|r| find(&chars, pat, r.start, r.end, case)) else { return 0 };
        // Both writable, as checked above.
        let _ = self.write_bytes_at(p_start, &(at as i32).to_le_bytes());
        let _ = self.write_bytes_at(p_found, &(pat.len() as u16).to_le_bytes());
        if flags & MLFSEARCH_SELECTMATCH != 0 {
            self.edit_set_selection(hwnd, true, at, at + pat.len());
        }
        1
    }
}

/// What an `MLM_SEARCH` asks for.
struct Wanted {
    pat: Vec<char>,
    /// `MLFSEARCH_CHANGEALL`: what goes in its place.
    with: Vec<char>,
    /// `iptStart`, `None` for the caret, and `iptStop`, `None` for the end.
    start: Option<usize>,
    stop: Option<usize>,
    case: bool,
    /// Where its `iptStart` and `cchFound` are.
    p_start: GuestPtr,
    p_found: GuestPtr,
}

impl Wanted {
    /// Where it is looked for in a text of `len` characters, in this order:
    /// up to the stop, or round the text's end when the stop is not after
    /// the start.
    fn ranges(&self, len: usize, caret: usize) -> super::pm_mlenotice::Ranges {
        let (from, to) = (self.start.unwrap_or(caret).min(len), self.stop.unwrap_or(len).min(len));
        if to > from { [from..to, 0..0] } else { [from..len, 0..to] }
    }
}

/// `chars` with `range` replaced by `with`.
fn spliced(chars: &[char], range: std::ops::Range<usize>, with: &[char]) -> Vec<char> {
    [&chars[..range.start], with, &chars[range.end..]].concat()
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
    /// The state new MLE `hwnd` starts with, from its `MLECTLDATA` `ctl`
    /// (the fields before its pointer): what its size does not cover, and
    /// what lies outside the text, is left alone.
    pub(super) fn init_mle(&mut self, hwnd: u32, ctl: &[u8]) {
        let Some(w) = self.get_window_mut(hwnd).filter(|w| w.class_name == super::pm_controls::CLASS_MLE) else { return };
        let Some(head) = ctl.get(..4) else { return };
        let cb = usize::from(u16::from_le_bytes([head[0], head[1]])).min(ctl.len());
        let long = |at: usize| ctl[..cb].get(at..at + 4).map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]));
        if cb < 4 { return; }
        let format = u32::from(u16::from_le_bytes([head[2], head[3]]));
        if matches!(format, MLFIE_CFTEXT | MLFIE_NOTRANS | MLFIE_WINFMT) { w.mle.format = format; }
        if let Some(limit) = long(4) { w.text_limit = usize::try_from(limit).unwrap_or(0); }
        let len = w.text.chars().count();
        let point = |v: Option<i32>, now: usize| v.and_then(|v| usize::try_from(v).ok()).map_or(now, |v| v.min(len));
        (w.edit_anchor, w.edit_caret) = (point(long(8), w.edit_anchor), point(long(12), w.edit_caret));
        if let (Some(cx), Some(cy), Some(flags)) = (long(16), long(20), long(24)) {
            let limits = flags as u32 & (MLFFMTRECT_LIMITHORZ | MLFFMTRECT_LIMITVERT);
            if limits != 0 && flags as u32 & MLFFMTRECT_MATCHWINDOW == 0 {
                let (wx, wy) = window_format_size(w);
                w.mle.format_rect = Some((if cx < 0 { wx } else { cx }, if cy < 0 { wy } else { cy }, limits));
            }
        }
    }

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
    /// `WinCreateWindow`'s control data `pctl` for an MLE.
    pub(super) fn init_mle_data(&self, hwnd: u32, pctl: GuestPtr) {
        if pctl.is_null() || !self.with_mle_value(hwnd, |w| w.class_name == super::pm_controls::CLASS_MLE) { return; }
        // As much as its first word says, up to what is known.
        let cb = self.read_at::<u16>(pctl).map_or(0, u32::from).min(MLECTLDATA_FIELDS_SIZE);
        let ctl = self.read_bytes_at(pctl, cb as usize).unwrap_or_default();
        self.shared.window_mgr.lock_or_recover().init_mle(hwnd, &ctl);
    }

    /// Whether MLE `hwnd` ignores its user: while its refresh is disabled
    /// "mouse and keyboard messages are processed by beeping and ignoring
    /// them" (the PM Reference), with `beep` for a press.
    pub(super) fn mle_discards_input(&self, hwnd: u32, beep: bool) -> bool {
        let off = self.shared.window_mgr.lock_or_recover().refresh_disabled.contains(&hwnd);
        if off && beep { self.sound_alarm(WA_WARNING); }
        off
    }

    /// `WM_BUTTON1DBLCLK` on an MLE: its focus and caret as by a press,
    /// then the word under the pointer selected (`EditBuffer::token_at`).
    /// With Shift the anchor stays and the caret goes to the word's start,
    /// or its end when it lies after the anchor.
    pub(super) fn mle_double_click(&self, hwnd: u32, cy: i32, mp1: u32, mp2: u32) -> super::ApiResult {
        use super::pm_controls::{CLASS_MLE, edit_buffer, edit_measure, edit_pos_at, mouse_pos, store_selection};
        let extend = (mp2 >> 16) & KC_SHIFT != 0;
        if self.mle_discards_input(hwnd, false) { return self.control_button_down(hwnd, CLASS_MLE, cy, mp1, mp2); }
        let result = self.control_button_down(hwnd, CLASS_MLE, cy, mp1, mp2);
        if !matches!(result, super::ApiResult::Normal(1)) { return result; }
        {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            // It is no drag: a small move leaves the word selected.
            if wm.pressed_control == hwnd { wm.pressed_control = 0; }
            let face = self.control_face(&wm, hwnd);
            let Some(w) = wm.get_window_mut(hwnd) else { return result };
            let (x, y) = mouse_pos(mp1);
            let near = edit_pos_at(w, true, face, cy, (x, y));
            let mut buf = edit_buffer(w, true, face);
            // The point is the nearest one, so past a character's middle it
            // is the next: back to the character under the pointer.
            let lines = buf.lines();
            let line = &lines[line_of(&lines, near)];
            let left = edit_measure(w, true, face)(&buf.slice(line.start..near));
            let on = near - usize::from(near > line.start && x - super::CONTROL_TEXT_INSET + w.mle.h_offset < left);
            let word = buf.token_at(on);
            if extend {
                buf.extend_to(if on < buf.anchor() { word.start } else { word.end });
            } else {
                buf.set_selection(word.start, word.end);
            }
            store_selection(w, &buf);
        }
        self.repaint_control(hwnd);
        result
    }

    /// `MLM_QUERYFIRSTCHAR`: the insertion point before the character in
    /// the upper left corner of MLE `hwnd`, one shown in part included; its
    /// line's last character when the text is scrolled past it.
    fn mle_first_char(&self, hwnd: u32, line: &std::ops::Range<usize>) -> usize {
        let (chars, face, stop, x) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let face = self.control_face(&wm, hwnd);
            let Some(w) = wm.get_window(hwnd) else { return 0 };
            (w.text.chars().skip(line.start).take(line.len()).collect::<Vec<char>>(), face, tab_stop(w), w.mle.h_offset)
        };
        if x <= 0 { return line.start; }
        let width = super::pm_controls::measure_tabbed(face, stop);
        let first = super::pm_edit::first_where(0..chars.len(), |i| width(&chars[..=i].iter().collect::<String>()) > x);
        line.start + first.min(chars.len().saturating_sub(1))
    }

    /// `MLM_SETFIRSTCHAR`: the character after insertion point `ipt` into
    /// the upper left corner, as far as the view scrolls.
    fn mle_set_first_char(&self, hwnd: u32, v: &MleLines, ipt: usize) {
        let line = line_of(&v.lines, ipt.min(v.len));
        let range = v.lines[line].start..ipt.min(v.lines[line].end);
        let x = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let face = self.control_face(&wm, hwnd);
            let Some(w) = wm.get_window(hwnd) else { return };
            let before: String = w.text.chars().skip(range.start).take(range.len()).collect();
            super::pm_controls::measure_tabbed(face, tab_stop(w))(&before)
        };
        self.mle_set_view(hwnd, |w, max, _| { (w.top_row, w.mle.h_offset) = (line.min(max), x); });
    }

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
    /// * `MLM_LINEFROMCHAR`: mp1 an insertion point (-1: the selection's
    ///   first), its line;
    /// * `MLM_QUERYLINELENGTH`: mp1 an insertion point (-1: the cursor), the
    ///   characters from it to its line's end, the line break included;
    /// * `MLM_QUERYFIRSTCHAR`: the insertion point of the first character
    ///   in view;
    /// * `MLM_SETFIRSTCHAR`: mp1 an insertion point, which scrolls to the
    ///   view's upper left corner.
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
            MLM_LINEFROMCHAR if mp1 as i32 == -1 => {
                let (a, c) = self.edit_selection(hwnd, true);
                line_of(&v.lines, a.min(c)) as u32
            }
            MLM_LINEFROMCHAR => line_of(&v.lines, ipt()) as u32,
            MLM_QUERYLINELENGTH => (line_end(&v.lines, ipt(), v.len) - ipt()) as u32,
            MLM_QUERYFIRSTCHAR => self.mle_first_char(hwnd, &v.lines[v.top]) as u32,
            MLM_SETFIRSTCHAR => {
                self.mle_set_first_char(hwnd, &v, ipt());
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
pub(in crate::loader) mod tests {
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
                let (next, piece) = export_unit(&chars, i, format, &soft.iter().copied().collect());
                out.push_str(&piece);
                i = next;
            }
            out
        };
        assert_eq!(export(MLFIE_CFTEXT, &[]), "a\r\nb\r\nc");
        assert_eq!(export(MLFIE_NOTRANS, &[]), "a\r\nb\nc", "as it was imported");
        assert_eq!(export(MLFIE_WINFMT, &[5]), "a\r\nb\r\n\r\r\nc");
        // Read in two parts, the break is in the first and only once.
        let soft = [3].into_iter().collect();
        let part = |i: usize| export_unit(&c("abcdef"), i, MLFIE_WINFMT, &soft).1;
        assert_eq!((part(2).as_str(), part(3).as_str()), ("c\r\r\n", "d"));
        assert_eq!(import_text("ab\r\r\ncd\r\ne", MLFIE_WINFMT), "abcd\ne");
        assert_eq!(import_text("a\r\nb\nc", MLFIE_CFTEXT), "a\nb\nc");
        assert_eq!(import_text("a\r\nb\nc", MLFIE_NOTRANS), "a\r\nb\nc");
        assert_eq!((joined("a\r\nb"), broken("a\nb\r\nc")), ("a\nb".into(), "a\r\nb\r\nc".into()));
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

    /// A long pattern that nearly matches at every place takes one pass: a
    /// search for it held the window manager for minutes.
    #[test]
    fn a_pattern_that_nearly_matches_everywhere_is_found_soon() {
        let (text, mut pat) = (vec!['a'; 400_000], vec!['a'; 60_000]);
        pat.push('b');
        let began = std::time::Instant::now();
        assert_eq!(find(&text, &pat, 0, text.len(), false), None);
        assert_eq!(find_all(&text, &pat, &[0..text.len(), 0..0], true), Vec::<usize>::new());
        assert!(began.elapsed() < std::time::Duration::from_secs(5), "{:?}", began.elapsed());
        // One that starts again inside itself, and one in no range.
        assert_eq!(find(&c("aabaabaaab"), &c("AABAAA"), 0, 10, false), Some(3));
        assert_eq!(find(&c("aabaabaaab"), &c("aabaaa"), 0, 8, true), None, "past the stop");
        assert_eq!(find_all(&c("aaaaa"), &c("aa"), &[1..5, 0..0], true), [1, 3]);
    }

    #[test]
    fn replace_all_counts_and_keeps_the_rest() {
        let all = |text: &str, with: &str, ranges: &[std::ops::Range<usize>], limit: usize, caret: usize| {
            replace_all(&c(text), (&c("a"), &c(with)), ranges, false, limit, caret)
                .map(|r| (r.text.iter().collect::<String>(), r.count, r.caret))
        };
        let one = |r: std::ops::Range<usize>| [r, 0..0];
        assert_eq!(all("a-b-a-b", "xy", &one(1..7), usize::MAX, 7), Some(("a-b-xy-b".into(), 1, 8)), "the caret moves with its text");
        assert_eq!(all("AaA", ".", &one(0..3), usize::MAX, 0), Some(("...".into(), 3, 0)));
        assert_eq!(all("a.a.a", "bb", &[4..5, 0..2], usize::MAX, 2), Some(("bb.a.bb".into(), 2, 3)), "round the end");
        assert_eq!(all("aaaa", "xyz", &one(0..4), 10, 0), None, "past the limit");
    }

    /// A change of all that its owner stopped goes on behind what it put
    /// in, and far enough back for a match that began before the pause.
    #[test]
    fn a_stopped_change_goes_on_in_the_new_text() {
        let all = |text: &str, pat: &str, with: &str, n: usize| {
            let r = replace_all(&c(text), (&c(pat), &c(with)), &[0..n, 0..0], true, usize::MAX, 0).unwrap();
            (r.goes_on_at(n, 0, (pat.chars().count(), with.chars().count())), r.text.iter().collect::<String>())
        };
        assert_eq!(all("aaaaaa", "a", "aa", 4), (8, "aaaaaaaaaa".into()), "not into what it put in");
        assert_eq!(all("xxabxx", "ab", "-", 3), (2, "xxabxx".into()), "the a may begin a match");
        assert_eq!(all("abxabx", "ab", "", 4), (1, "xabx".into()));
        assert_eq!(all("ababab", "ab", "abab", 4), (8, "abababab".to_string() + "ab"));
    }

    #[test]
    fn line_breaks_are_joined_and_broken_again() {
        for (text, inside) in [("a\r\nb", "a\nb"), ("a\r\r\nb", "a\nb"), ("a\rb\n\n", "a\rb\n\n"), ("\r\n\r\n", "\n\n")] { assert_eq!(joined(text), inside); }
        assert_eq!((broken("a\n\nb\r").as_str(), broken("a\r\nb").as_str()), ("a\r\n\r\nb\r", "a\r\nb"));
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
        assert_eq!(l.mle_search(h, 0, GuestPtr::narrow(DATA), None), 1, "found past iptStart");
        assert_eq!(l.guest_read::<i32>(DATA + 24), Some(12), "iptStart at 24");
        assert_eq!(l.guest_read::<u16>(DATA + 32), Some(3), "cchFound at 32");
        l.guest_write_bytes(DATA + 24, &0i32.to_le_bytes()).unwrap();
        assert_eq!(l.mle_search(h, MLFSEARCH_CHANGEALL, GuestPtr::narrow(DATA), None), 1);
        let text = l.shared.window_mgr.lock_or_recover().get_window(h).unwrap().text.clone();
        assert_eq!(text, "a dog and a dog", "pchReplace through its 8-byte place");
        assert_eq!((SEARCH_32.replace, SEARCH_32.cch_found), (8, 24), "the 32-bit layout");
    }

    /// Between a CR and its LF is no place: a deletion from there begins at
    /// the CR and takes as many as asked. An import of a last CR alone is
    /// taken as it is, so that a program's loop ends. MLFSEARCH_CHANGEALL
    /// tells where it stopped.
    #[test]
    fn points_ends_and_stops_are_told_as_they_are() {
        const POINT: u32 = 0x0003_0000;
        const BUFFER: u32 = 0x0003_0100;
        let l = super::super::Loader::new_mock();
        let h = l.shared.window_mgr.lock_or_recover().create_window(super::super::pm_controls::CLASS_MLE.into(), HWND_DESKTOP, 0);
        let set = |text: &str| l.shared.window_mgr.lock_or_recover().get_window_mut(h).unwrap().text = text.into();
        let text = || l.shared.window_mgr.lock_or_recover().get_window(h).unwrap().text.clone();
        set("a\r\nbcd");
        assert_eq!((l.mle_delete(h, 2, 3), text().as_str()), (3, "acd"));
        // The import in parts.
        l.with_mle(h, |w| { w.mle.transfer = (BUFFER, 16); 1 });
        l.guest_write::<u32>(POINT, 3).unwrap();
        for (bytes, taken, now) in [(&b"x\r"[..], 1, "acdx"), (b"\r", 1, "acdx\r")] {
            l.guest_write_bytes(BUFFER, bytes).unwrap();
            assert_eq!((l.mle_import(h, GuestPtr::narrow(POINT), bytes.len() as u32), text().as_str()), (taken, now));
        }
        assert_eq!(l.guest_read::<u32>(POINT), Some(5));
        // A stop past the text's end is its end.
        set("cat cat");
        l.guest_write_bytes(BUFFER, b"cat\0dog\0").unwrap();
        let mut b = Vec::new();
        for v in [28, BUFFER, BUFFER + 4, 0xFFFF_FFFF, 0, 100, 0] { b.extend_from_slice(&u32::to_le_bytes(v)); }
        l.guest_write_bytes(POINT, &b).unwrap();
        assert_eq!((l.mle_search(h, MLFSEARCH_CHANGEALL, GuestPtr::narrow(POINT), None), text().as_str()), (1, "dog dog"));
        assert_eq!(l.guest_read::<i32>(POINT + 16), Some(7));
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
        let send = |msg: u32, mp1: u64, mp2: u64| {
            // (As the window procedure: it may ask the owner.)
            if msg == MLM_SEARCH {
                let crate::loader::ApiResult::Normal(r) = l.mle_search_message(h, mp1 as u32, GuestPtr::wide(mp2)) else { panic!("no owner to ask") };
                return r;
            }
            l.with_builtin_mparams(mp1, mp2, |a, b| l.mle_message(h, msg, a, b)).unwrap().unwrap()
        };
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
        assert_eq!(send(MLM_QUERYSELTEXT, far + 0x600, 0), 4, "and its NUL");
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

    /// Where [`search_data`] puts its `MLE_SEARCHDATA`.
    pub(in crate::loader) const SEARCH_AT: u32 = 0x0003_1000;

    /// A 32-bit program's `MLE_SEARCHDATA` at [`SEARCH_AT`]: `find` from `from` to
    /// `to`, `with` in its place.
    pub(in crate::loader) fn search_data(f: &Fixture, find: &str, with: Option<&str>, (from, to): (i32, i32)) {
        let (p_find, p_with) = (SEARCH_AT + 0x100, SEARCH_AT + 0x200);
        f.loader.guest_write_bytes(p_find, format!("{find}\0").as_bytes()).unwrap();
        f.loader.guest_write_bytes(p_with, format!("{}\0", with.unwrap_or("")).as_bytes()).unwrap();
        let mut b = [0u8; 28];
        b[..2].copy_from_slice(&28u16.to_le_bytes());
        for (at, v) in [(SEARCH_32.find, p_find), (SEARCH_32.replace, p_with), (SEARCH_32.start, from as u32), (SEARCH_32.stop, to as u32)] {
            b[at as usize..at as usize + 4].copy_from_slice(&v.to_le_bytes());
        }
        b[SEARCH_32.cch_find as usize..SEARCH_32.cch_find as usize + 4].fill(0xFF);
        f.loader.guest_write_bytes(SEARCH_AT, &b).unwrap();
    }

    /// `MLM_QUERYUNDO` names the change and whether it is undone or redone;
    /// a font and a colour are undone too, without `MLN_CHANGE`.
    #[test]
    fn undo_is_named_and_undoes_fonts_and_colours() {
        let f = fixture();
        let h = mle(&f, "abc");
        let named = || (f.send(h, MLM_QUERYUNDO, 0, 0) & 0xFFFF, f.send(h, MLM_QUERYUNDO, 0, 0) >> 16);
        assert_eq!(named(), (0, 0));
        f.type_text(h, "x");
        assert_eq!(named(), (WM_CHAR, 1));
        assert_eq!((f.send(h, MLM_UNDO, 0, 0), named()), (1, (WM_CHAR, 0)), "to redo");
        assert_eq!((f.send(h, MLM_UNDO, 0, 0), named()), (1, (WM_CHAR, 1)));
        f.send(h, MLM_SETSEL, 0, 1);
        f.send(h, MLM_CLEAR, 0, 0);
        assert_eq!(named(), (MLM_CLEAR, 1));
        f.posted();
        let red = 0xFF_0000;
        let was = f.send(h, MLM_SETTEXTCOLOR, red, MLE_RGB);
        assert_eq!(named(), (MLM_SETTEXTCOLOR, 1));
        assert_eq!((f.send(h, MLM_UNDO, 0, 0), f.send(h, MLM_QUERYTEXTCOLOR, MLE_RGB, 0)), (1, was));
        assert_eq!((f.send(h, MLM_UNDO, 0, 0), f.send(h, MLM_QUERYTEXTCOLOR, MLE_RGB, 0)), (1, red));
        assert!(!f.posted().iter().any(|m| m.1 == WM_CONTROL && m.2 >> 16 == MLN_CHANGE), "the text is the same");
        f.send(h, MLM_RESETUNDO, 0, 0);
        assert_eq!(named(), (0, 0));
    }

    /// `MLN_UNDOOVERFLOW`, `MLN_MEMERROR` and `MLN_CLPBDFAIL` reach the
    /// owner.
    #[test]
    fn an_owner_hears_what_cannot_be_undone_or_held() {
        let f = fixture();
        let h = mle(&f, "abc");
        f.posted();
        let told = || f.posted().into_iter().filter(|m| m.1 == WM_CONTROL).map(|m| m.2 >> 16).collect::<Vec<_>>();
        f.with(h, |w| w.mle.undo_lost = true);
        f.loader.mle_changed(h);
        assert_eq!(told(), [MLN_UNDOOVERFLOW, MLN_CHANGE]);
        f.with(h, |w| w.text = "x".repeat(MAX_MLE_CHARS));
        f.loader.guest_write_bytes(DATA, b"yy\0").unwrap();
        assert_eq!(f.send(h, MLM_INSERT, DATA, 0), 0);
        assert_eq!(told(), [MLN_MEMERROR]);
        // A font or a colour loses no text, whatever its length.
        f.with(h, |w| w.text = "x".repeat(MAX_UNDO_BYTES / 2 + 1));
        f.send(h, MLM_SETTEXTCOLOR, 0x00FF_0000, MLE_RGB);
        assert!(f.with(h, |w| !w.mle.undo_lost && w.mle.can_undo()));
        // Another thread has the clipboard open.
        f.with(h, |w| (w.text, w.edit_anchor, w.edit_caret) = ("abc".into(), 0, 3));
        assert!(f.loader.shared.window_mgr.lock_or_recover().open_clipboard_for(7));
        assert_eq!((f.send(h, MLM_CUT, 0, 0), f.text(h).as_str()), (0, "abc"), "nothing is cut");
        let failed: Vec<_> = f.posted().into_iter().filter(|m| m.1 == WM_CONTROL).map(|m| (m.2 >> 16, m.3)).collect();
        assert_eq!(failed, [(MLN_CLPBDFAIL, MLFCPBD_CLPBDERROR)]);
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
        w.mle.changed(before, WM_CHAR, true);
        let before = Snapshot::of(w);
        w.text = "abcd".into();
        w.mle.changed(before, WM_CHAR, true);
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
            w.mle.changed(before, MLM_PASTE, false);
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
        let big = "x".repeat(MAX_UNDO_BYTES / 5 + 1);
        for _ in 0..5 { m.changed(Snapshot { text: big.clone(), ..Default::default() }, MLM_PASTE, false); }
        assert_eq!(m.undo.len(), 4, "four fit in the bytes allowed");
        assert!(!m.undo_lost);
        m.changed(Snapshot { text: "x".repeat(MAX_UNDO_BYTES / 2 + 1), ..Default::default() }, MLM_PASTE, false);
        assert!(m.undo_lost && !m.can_undo(), "no room for it and its redo: MLN_UNDOOVERFLOW");
    }

    #[test]
    fn lines_found_by_insertion_point() {
        let lines = [0..2, 4..8, 10..10, 12..13];
        assert_eq!(line_of(&lines, 0), 0);
        assert_eq!(line_of(&lines, 3), 0, "a line break belongs to its line");
        assert_eq!(line_of(&lines, 4), 1);
        assert_eq!(line_of(&lines, 13), 3);
        assert_eq!(line_end(&lines, 5, 13), 10);
        assert_eq!(line_end(&lines, 12, 13), 13);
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
        assert_eq!(max_top(MLS_LIMITVSCROLL, 10, 0), 9, "a line there is");
    }


    use super::super::pm_controls::tests::{fixture, Fixture};
    use super::super::pm_controls::CLASS_MLE;
    const RECT: (i32, i32, i32, i32) = (10, 10, 300, 100);
    const DATA: u32 = 0x0030_0000;
    const BUFFER: u32 = 0x0030_1000;
    const NONE: u32 = u32::MAX;

    fn mle(f: &Fixture, text: &str) -> u32 { f.add(CLASS_MLE, 9, RECT, text) }
    fn sel(f: &Fixture, h: u32) -> (u32, u32) {
        (f.send(h, MLM_QUERYSEL, MLFQS_ANCHORSEL, 0), f.send(h, MLM_QUERYSEL, MLFQS_CURSORSEL, 0))
    }

    /// PM Reference: the clipboard messages answer the bytes moved in
    /// CF_TEXT; a read-only MLE refuses its user, not the program.
    #[test]
    fn a_program_changes_a_read_only_mle_and_hears_how_many_bytes() {
        let f = fixture();
        let h = mle(&f, "one\ntwo");
        assert_eq!(f.send(h, MLM_SETREADONLY, 1, 0), 0);
        f.type_text(h, "x");
        assert_eq!(f.text(h), "one\ntwo", "not its user");
        f.send(h, MLM_SETSEL, 2, 5);
        assert_eq!(f.send(h, MLM_COPY, 0, 0), 4, "e CR LF t");
        assert_eq!((f.send(h, MLM_CUT, 0, 0), f.text(h).as_str()), (4, "onwo"));
        assert_eq!((f.send(h, MLM_PASTE, 0, 0), f.text(h).as_str()), (4, "one\ntwo"));
        assert_eq!(f.send(h, MLM_CLEAR, 0, 0), 0, "nothing selected");
        f.send(h, MLM_SETSEL, 0, 1);
        assert_eq!((f.send(h, MLM_CLEAR, 0, 0), f.text(h).as_str()), (1, "ne\ntwo"));
        f.loader.guest_write_bytes(DATA, b"O\0").unwrap();
        assert_eq!((f.send(h, MLM_INSERT, DATA, 0), f.text(h).as_str()), (1, "One\ntwo"));
        assert_eq!((f.send(h, MLM_DELETE, 0, 4), f.text(h).as_str()), (4, "two"));
        // -1 deletes the selection.
        f.send(h, MLM_SETSEL, 2, 1);
        assert_eq!((f.send(h, MLM_DELETE, NONE, 0), f.text(h).as_str()), (1, "to"));
    }

    /// A negative point is the caret, the selection, or left alone, as each
    /// message's page says.
    #[test]
    fn negative_points_stand_for_what_the_pages_say() {
        let f = fixture();
        let h = mle(&f, "abc\ndefg\nh");
        f.send(h, MLM_SETSEL, 5, 2);
        assert_eq!(f.send(h, MLM_LINEFROMCHAR, NONE, 0), 0, "the selection's first point");
        f.send(h, MLM_SETSEL, 0, 6);
        assert_eq!((f.send(h, MLM_SETSEL, NONE, 7), sel(&f, h)), (1, (0, 7)));
        assert_eq!((f.send(h, MLM_SETSEL, 5, NONE), sel(&f, h)), (1, (5, 7)));
        assert_eq!(f.send(h, MLM_QUERYLINELENGTH, NONE, 0), 2, "from the caret, the break counted");
        assert_eq!(f.send(h, MLM_QUERYLINELENGTH, 4, 0), 5);
        assert_eq!(f.send(h, MLM_QUERYFORMATLINELENGTH, NONE, 0), 3, "CR LF");
        assert_eq!(f.send(h, MLM_QUERYFORMATTEXTLENGTH, 4, NONE), 6, "to the end of the line");
        assert_eq!(f.send(h, MLM_QUERYFORMATTEXTLENGTH, 0, 5), 6);
        // MLM_EXPORT of the selection, whatever *pCopy says.
        f.loader.guest_write_bytes(DATA, &[NONE.to_le_bytes(), 0u32.to_le_bytes()].concat()).unwrap();
        assert_eq!(f.send(h, MLM_SETIMPORTEXPORT, BUFFER, 100), 1);
        assert_eq!(f.send(h, MLM_EXPORT, DATA, DATA + 4), 2);
        assert_eq!(f.loader.guest_read::<[u8; 2]>(BUFFER), Some(*b"ef"));
        assert_eq!((f.loader.guest_read::<u32>(DATA), f.loader.guest_read::<u32>(DATA + 4)), (Some(7), Some(0)));
        // MLM_IMPORT at the caret.
        f.loader.guest_write_bytes(BUFFER, b"XY").unwrap();
        f.loader.guest_write_bytes(DATA, &NONE.to_le_bytes()).unwrap();
        assert_eq!((f.send(h, MLM_IMPORT, DATA, 2), f.text(h).as_str()), (2, "abc\ndefXYg\nh"));
        assert_eq!(f.loader.guest_read::<u32>(DATA), Some(9));
    }

    /// "All imports are done in full characters": neither a DBCS character
    /// nor CR LF is cut in two.
    #[test]
    fn an_import_leaves_what_is_cut_in_two_to_the_program() {
        assert_eq!(importable(b"ab", 437), 2);
        assert_eq!(importable(b"ab\r", 437), 2);
        assert_eq!(importable(b"ab\r\r", 437), 2);
        assert_eq!(importable(b"ab\r\r\n", 437), 5);
        assert_eq!(importable(b"\r", 437), 0);
        assert_eq!(importable(&[0x82, 0xA0, 0x82], 932), 2);
        assert_eq!(importable("a\u{20AC}".as_bytes(), 1208), 4);
        assert_eq!(importable(&"a\u{20AC}".as_bytes()[..3], 1208), 1);
        let f = fixture();
        let h = mle(&f, "");
        f.send(h, MLM_SETIMPORTEXPORT, BUFFER, 100);
        f.loader.guest_write_bytes(DATA, &0u32.to_le_bytes()).unwrap();
        f.loader.guest_write_bytes(BUFFER, b"ab\r\nc").unwrap();
        assert_eq!((f.send(h, MLM_IMPORT, DATA, 3), f.text(h).as_str()), (2, "ab"));
    }

    /// The limits and formats: the previous value, by how much, or a
    /// number below 0.
    #[test]
    fn settings_answer_what_they_were_and_refuse_what_does_not_fit() {
        let f = fixture();
        let h = mle(&f, "abcdef");
        assert_eq!(f.send(h, MLM_FORMAT, MLFIE_NOTRANS, 0), MLFIE_CFTEXT);
        assert_eq!(f.send(h, MLM_FORMAT, MLFIE_RTF, 0), MLFIE_NOTRANS, "none: unchanged");
        assert_eq!(f.send(h, MLM_FORMAT, 0xABCD_0000 | MLFIE_CFTEXT, 0), MLFIE_NOTRANS, "a USHORT");
        assert_eq!(f.send(h, MLM_SETTEXTLIMIT, 4, 0), 2, "two over");
        assert_eq!(f.send(h, MLM_QUERYTEXTLIMIT, 0, 0), 0, "and unchanged");
        assert_eq!((f.send(h, MLM_SETTEXTLIMIT, 6, 0), f.send(h, MLM_QUERYTEXTLIMIT, 0, 0)), (0, 6));
        assert_eq!((f.send(h, MLM_SETTEXTLIMIT, NONE, 0), f.send(h, MLM_QUERYTEXTLIMIT, 0, 0)), (0, 0));
        assert_eq!(f.send(h, MLM_SETTABSTOP, 40, 0), 40);
        for (mp1, mp2) in [(0, 0), (NONE, 0), (40, 1), (0x7FFF_FFFF, 0)] {
            assert!((f.send(h, MLM_SETTABSTOP, mp1, mp2) as i32) < 0, "{mp1:#x} {mp2}");
        }
        assert_eq!(f.send(h, MLM_QUERYTABSTOP, 0, 0), 40);
        assert!((f.send(h, MLM_QUERYTABSTOP, 1, 0) as i32) < 0);
        // The text in CF_TEXT and its NUL counted, whatever the format.
        f.with(h, |w| w.text = "a\nb".into());
        f.send(h, MLM_FORMAT, MLFIE_NOTRANS, 0);
        f.send(h, MLM_SETSEL, 0, 3);
        assert_eq!(f.send(h, MLM_QUERYSELTEXT, BUFFER, 0), 5);
        assert_eq!(f.loader.guest_read::<[u8; 5]>(BUFFER), Some(*b"a\r\nb\0"));
        // Both places are checked before either is written.
        f.loader.guest_write_bytes(DATA, &[7; 8]).unwrap();
        assert_eq!(f.send(h, MLM_QUERYFORMATRECT, DATA, 0xE000_0000), 0);
        assert_eq!(f.send(h, MLM_QUERYIMPORTEXPORT, DATA, 0xE000_0000), 0);
        assert_eq!(f.loader.guest_read::<[u8; 8]>(DATA), Some([7; 8]));
        // A selection past a USHORT is cut to it.
        f.with(h, |w| w.text = "x".repeat(70_000));
        f.send(h, MLM_SETSEL, 65_537, 65_540);
        assert_eq!(f.send(h, MLM_QUERYSEL, MLFQS_MINMAXSEL, 0), NONE);
    }

    #[test]
    fn a_search_starts_at_the_caret_goes_round_and_says_where_it_stopped() {
        let f = fixture();
        let h = mle(&f, "cat dog cat");
        f.loader.guest_write_bytes(DATA + 0x100, b"cat\0cow\0").unwrap();
        let search = |flags: u32, start: i32, stop: i32| {
            let long = |v: u32| v.to_le_bytes();
            let data = [long(28), long(DATA + 0x100), long(DATA + 0x104), long(NONE), long(start as u32), long(stop as u32), long(0)].concat();
            f.loader.guest_write_bytes(DATA, &data).unwrap();
            (f.send(h, MLM_SEARCH, flags, DATA), f.loader.guest_read::<i32>(DATA + 16).unwrap())
        };
        assert_eq!(search(0, 1, -1), (1, 8));
        f.send(h, MLM_SETSEL, 3, 3);
        assert_eq!(search(0, -1, -1), (1, 8), "from the caret");
        assert_eq!(search(0, 9, 5), (1, 0), "round the end");
        assert_eq!(search(0, 9, 11), (0, 9));
        f.send(h, MLM_SETSEL, 0, 5);
        assert_eq!(search(MLFSEARCH_CHANGEALL, 0, 4), (1, 4), "to the stop");
        assert_eq!((f.text(h).as_str(), sel(&f, h)), ("cow dog cat", (5, 5)), "the caret stays, the selection goes");
        f.send(h, MLM_SETREADONLY, 1, 0);
        assert_eq!(search(MLFSEARCH_CHANGEALL, 0, -1), (1, 11));
        assert_eq!(f.text(h), "cow dog cow");
        assert_eq!(search(MLFSEARCH_CHANGEALL, 0, -1).0, 0, "none left");
    }

    /// Ctrl+Left / Right move by words, line breaks and tabs being words;
    /// a double click selects the word and the spaces after it.
    #[test]
    fn words_are_moved_over_and_selected_by_a_double_click() {
        let f = fixture();
        let h = mle(&f, "one  two\n\tx");
        let ctrl = |vk: u32, shift: u32| { f.send(h, WM_CHAR, KC_VIRTUALKEY | KC_CTRL | shift, vk << WM_CHAR_VKEY_SHIFT); f.caret(h) };
        f.send(h, MLM_SETSEL, 0, 0);
        assert_eq!([(); 6].map(|_| ctrl(VK_RIGHT, 0)), [5, 8, 9, 10, 11, 11]);
        assert_eq!([(); 6].map(|_| ctrl(VK_LEFT, 0)), [10, 9, 8, 5, 0, 0]);
        ctrl(VK_RIGHT, KC_SHIFT);
        assert_eq!(sel(&f, h), (0, 5));
        let token = |at: usize| super::super::pm_edit::EditBuffer::new("  ab  cd\r\n\tx", 0, true).token_at(at);
        assert_eq!([0, 1, 2, 3, 4, 5, 6].map(token), [0..2, 0..2, 2..6, 2..6, 2..6, 2..6, 6..8]);
        assert_eq!([8, 9, 10, 11, 12].map(token), [8..10, 8..10, 10..11, 11..12, 11..12]);
        // With the pointer: inside "one", then Shift inside "two".
        let y = RECT.3 - 10;
        let at = |x: i32| (x as u32) | ((y as u32) << 16);
        let width = |s: &str| crate::gui::font::text_width(s, super::super::pm_controls::system_font(850));
        let inset = super::super::CONTROL_TEXT_INSET;
        assert_eq!(f.send(h, WM_BUTTON1DBLCLK, at(inset + width("on") + 1), 0), 1);
        assert_eq!(sel(&f, h), (0, 5), "the word and its spaces");
        f.send(h, WM_BUTTON1DBLCLK, at(inset + width("one  tw") + 1), KC_SHIFT << 16);
        assert_eq!(sel(&f, h), (0, 8), "extended to the word's end");
    }

    /// `MLM_DISABLEREFRESH`: "mouse and keyboard messages are processed by
    /// beeping and ignoring them".
    #[test]
    fn an_mle_without_refresh_ignores_its_user() {
        let f = fixture();
        let h = mle(&f, "text");
        f.send(h, MLM_DISABLEREFRESH, 0, 0);
        f.type_text(h, "x");
        assert_eq!(f.click(h, 100, 90), 1);
        assert_eq!((f.text(h).as_str(), sel(&f, h), f.focus() == h), ("text", (0, 0), false));
        f.send(h, MLM_ENABLEREFRESH, 0, 0);
        f.type_text(h, "x");
        assert_eq!(f.text(h), "xtext");
        f.with(h, |w| w.style |= MLS_DISABLEUNDO);
        assert_eq!((f.send(h, MLM_QUERYUNDO, 0, 0), f.send(h, MLM_UNDO, 0, 0), f.text(h).as_str()), (0, 0, "xtext"));
    }

    /// The upper left corner is a character, scrolled to sideways too.
    #[test]
    fn the_first_character_in_view_is_set_and_asked_for() {
        let f = fixture();
        let long = "wide ".repeat(60);
        let h = mle(&f, &format!("{long}\n{long}\nshort"));
        assert_eq!(f.send(h, MLM_QUERYFIRSTCHAR, 0, 0), 0);
        assert_eq!(f.send(h, MLM_SETFIRSTCHAR, 311, 0), 1);
        assert_eq!(f.send(h, MLM_QUERYFIRSTCHAR, 0, 0), 311, "line 1, its 11th character");
        f.send(h, MLM_SETFIRSTCHAR, 0, 0);
        assert_eq!(f.send(h, MLM_QUERYFIRSTCHAR, 0, 0), 0);
        // Ctrl+PageDown goes a view to the right, the caret where it was.
        f.send(h, WM_CHAR, KC_VIRTUALKEY | KC_CTRL, VK_PAGEDOWN << WM_CHAR_VKEY_SHIFT);
        assert!(f.send(h, MLM_QUERYFIRSTCHAR, 0, 0) > 20);
        assert_eq!(f.caret(h), 0);
    }

    /// `MLECTLDATA`, as much of it as cbCtlData covers.
    #[test]
    fn control_data_sets_the_format_limit_selection_and_rectangle() {
        let f = fixture();
        let data = |cb: u16, format: u16, longs: [i32; 6]| {
            let mut b = [cb.to_le_bytes(), format.to_le_bytes()].concat();
            for v in longs { b.extend_from_slice(&v.to_le_bytes()); }
            f.loader.guest_write_bytes(DATA, &b).unwrap();
        };
        let h = mle(&f, "abcdef");
        data(32, MLFIE_NOTRANS as u16, [20, 1, 3, 200, -1, MLFFMTRECT_LIMITHORZ as i32]);
        f.loader.init_mle_data(h, GuestPtr::narrow(DATA));
        assert_eq!((f.send(h, MLM_QUERYTEXTLIMIT, 0, 0), sel(&f, h)), (20, (1, 3)));
        assert_eq!(f.with(h, |w| (w.mle.format, w.mle.format_rect.map(|r| (r.0, r.2)))), (MLFIE_NOTRANS, Some((200, MLFFMTRECT_LIMITHORZ))));
        let short = mle(&f, "abcdef");
        data(8, MLFIE_CFTEXT as u16, [30, 1, 3, 200, 50, 3]);
        f.loader.init_mle_data(short, GuestPtr::narrow(DATA));
        assert_eq!((f.send(short, MLM_QUERYTEXTLIMIT, 0, 0), sel(&f, short)), (30, (0, 0)));
        assert_eq!(f.with(short, |w| w.mle.format_rect), None);
    }
}
