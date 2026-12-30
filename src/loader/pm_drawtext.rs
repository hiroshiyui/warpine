// SPDX-License-Identifier: GPL-3.0-or-later
//
// WinDrawText: one line of text formatted into a rectangle.
//
// From the PM Programming Reference: a carriage return or line feed ends the
// line; `cchText` -1 means a NUL-terminated string; the rectangle's boundary
// points are inside it; DT_LEFT / DT_CENTER / DT_RIGHT and DT_TOP /
// DT_VCENTER / DT_BOTTOM place the text; DT_WORDBREAK draws only the words
// that fit ("any number of leading spaces followed by one or more visible
// characters", trailing blanks not counted) but always at least one;
// DT_QUERYEXTENT changes the rectangle to the one that bounds the text;
// DT_ERASERECT erases the rectangle first; DT_TEXTATTRS takes the
// presentation space's colours instead of `clrFore` / `clrBack`; the
// background, the box bounding the text, is drawn with the PS's background
// mix (left alone by default); DT_MNEMONIC draws the character after the
// mnemonic prefix with emphasis; the result is the count of characters
// drawn — without DT_WORDBREAK the whole string's length; an invalid flag
// fails with PMERR_INVALID_FLAG.
//
// Warpine's own choices where the reference is silent (unverified): the
// count with DT_WORDBREAK takes in trailing blanks and the line end (CR, LF
// or CR LF) when the whole line fit, so a caller that advances by it moves
// on to the next line; nothing is drawn with DT_QUERYEXTENT; the rectangle
// written by DT_QUERYEXTENT includes its boundary, like the input one;
// DT_ERASERECT erases with the background colour; DT_HALFTONE draws the
// text in the mean of the foreground and background colours; the mnemonic
// prefix is `~` as in control texts, and emphasis is an underline, as is
// DT_UNDERSCORE; DT_EXTERNALLEADING adds nothing (Warpine's fonts have no
// external leading); the text is not clipped to the rectangle; the current
// position does not move.

use super::guest_ptr::GuestPtr;
use super::ApiResult;
use super::pm_attrs::Prim;
use super::constants::*;
use super::mutex_ext::MutexExt;
use super::pm_fontdlg::{FATTR_SEL_STRIKEOUT, FATTR_SEL_UNDERSCORE};
use super::pm_rect::Rectl;
use crate::gui::font::{self, CjkRegion, FontSpec};
use crate::gui::surface::{DrawOp, Mix};

/// Every flag WinDrawText knows.
const DT_ALL_FLAGS: u32 = DT_LEFT | DT_QUERYEXTENT | DT_UNDERSCORE | DT_STRIKEOUT | DT_TEXTATTRS
    | DT_EXTERNALLEADING | DT_CENTER | DT_RIGHT | DT_TOP | DT_VCENTER | DT_BOTTOM | DT_HALFTONE
    | DT_MNEMONIC | DT_WORDBREAK | DT_ERASERECT;

/// `cchText` meaning "NUL-terminated".
const CCH_NUL_TERMINATED: i32 = -1;
/// Most characters one call reads from the guest.
const MAX_DRAW_TEXT_CHARS: usize = 4096;
/// `WinDrawText`'s ordinal (PMWIN), run again after its find-word hooks.
const ORD_WIN_DRAW_TEXT: u32 = 913;
/// The find-word hooks' `pichStart`, `pichEnd`, `pichNext`.
const FIND_WORD_BLOCK_BYTES: u32 = 12;
/// `pszText` among a find-word hook's arguments, as `raised` bits.
const FIND_WORD_TEXT_ARG: u8 = 1 << 1;
/// Its index among the arguments.
const FIND_WORD_TEXT_INDEX: u8 = 1;
/// Pels between the bottom of the line box and an underline.
const UNDERLINE_RISE: i32 = 2;

const CR: u8 = b'\r';
const LF: u8 = b'\n';
const SPACE: u8 = b' ';

/// What one WinDrawText call draws from `bytes`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineLayout {
    /// Bytes `0..drawn` are drawn.
    pub drawn: usize,
    /// The count the call returns.
    pub count: usize,
}

/// Lay out the first line of `bytes`: everything up to the first CR or LF,
/// or with `word_break` only the words that fit in `max_width` pels
/// (`width` measures a prefix). Words are split at spaces only, which are
/// never DBCS trail bytes, so a DBCS character is never cut in two.
pub fn layout_line(bytes: &[u8], word_break: bool, max_width: i32, width: impl Fn(&[u8]) -> i32) -> LineLayout {
    let line_end = bytes.iter().position(|&b| b == CR || b == LF).unwrap_or(bytes.len());
    if !word_break {
        return LineLayout { drawn: line_end, count: bytes.len() };
    }
    let terminator = match &bytes[line_end..] {
        [CR, LF, ..] => 2,
        [CR | LF, ..] => 1,
        _ => 0,
    };
    let mut drawn = 0;
    let mut i = 0;
    while i < line_end {
        // A word: leading spaces, then visible characters up to a space.
        let mut end = i;
        while end < line_end && bytes[end] == SPACE { end += 1; }
        if end == line_end { break; }
        while end < line_end && bytes[end] != SPACE { end += 1; }
        if drawn > 0 && width(&bytes[..end]) > max_width { break; }
        drawn = end;
        i = end;
    }
    let rest_blank = bytes[drawn..line_end].iter().all(|&b| b == SPACE);
    let count = if rest_blank { line_end + terminator } else { drawn };
    LineLayout { drawn, count }
}

/// The index of the character crossing the right edge (`max_width` pels)
/// of a `DT_WORDBREAK` line that `layout` broke before its end, the
/// find-word hook's `ich`; `None` when the whole line was drawn.
fn right_edge_char(bytes: &[u8], layout: LineLayout, max_width: i32, width: impl Fn(&[u8]) -> i32) -> Option<usize> {
    let line_end = bytes.iter().position(|&b| b == CR || b == LF).unwrap_or(bytes.len());
    if layout.count >= line_end { return None; }
    // Widths grow with the prefix: the first prefix too wide ends at it.
    let (mut lo, mut hi) = (layout.drawn, line_end);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if width(&bytes[..=mid]) > max_width { hi = mid; } else { lo = mid + 1; }
    }
    Some(lo.min(line_end - 1))
}

/// `text` without its mnemonic prefix, and the character index the prefix
/// marked.
fn strip_mnemonic(text: &str) -> (String, Option<usize>) {
    super::pm_dialog::mnemonic_label(text)
}

/// Per-channel mean of two 0x00RRGGBB colours (DT_HALFTONE).
fn halftone(a: u32, b: u32) -> u32 {
    let mean = |shift: u32| ((((a >> shift) & 0xFF) + ((b >> shift) & 0xFF)) / 2) << shift;
    mean(16) | mean(8) | mean(0)
}

/// Where the text goes in `rc` (boundary inside): the left end and baseline.
/// Computed in i64 and clamped: the rectangle is the guest's (code review
/// 2026-12-03: i32::MIN..i32::MAX overflowed).
fn place(rc: &Rectl, flags: u32, text_w: i32, ascent: i32, descent: i32) -> (i32, i32) {
    let (l, r, b, t) = (i64::from(rc.x_left), i64::from(rc.x_right), i64::from(rc.y_bottom), i64::from(rc.y_top));
    let (text_w, ascent, descent) = (i64::from(text_w), i64::from(ascent), i64::from(descent));
    let avail_w = r - l + 1;
    let avail_h = t - b + 1;
    let x = if flags & DT_RIGHT != 0 {
        r + 1 - text_w
    } else if flags & DT_CENTER != 0 {
        l + (avail_w - text_w) / 2
    } else {
        l
    };
    let y = if flags & DT_BOTTOM != 0 {
        b + descent
    } else if flags & DT_VCENTER != 0 {
        b + (avail_h - (ascent + descent)) / 2 + descent
    } else {
        t + 1 - ascent
    };
    // To the device coordinate limit, so that the extent and the boxes
    // drawn from it (x + width, y ± ascent) cannot overflow (code review
    // 2026-12-04: clamped to i32 only, they still did).
    let limit = i64::from(super::pm_xform::COORD_LIMIT);
    let clamp = |v: i64| v.clamp(-limit, limit) as i32;
    (clamp(x), clamp(y))
}

impl super::Loader {
    /// WinDrawText(hps, cchText, lpchText, prcl, clrFore, clrBack, flCmd).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn win_draw_text(&self, tid: u32, hps: u32, cch: i32, pch: GuestPtr, prcl: GuestPtr,
                                fore: u32, back: u32, flags: u32) -> ApiResult {
        // The find-word hooks' answer is for this call alone, the rerun of
        // the one that called them: taken first, so a rerun that fails
        // early leaves none for an unrelated later call (code review
        // 2026-12-16).
        let answer = self.shared.window_mgr.lock_or_recover().find_word.remove(&tid);
        if flags & !DT_ALL_FLAGS != 0 {
            return self.pm_fail(tid, PMERR_INVALID_FLAG);
        }
        if !self.shared.window_mgr.lock_or_recover().ps_map.contains_key(&hps) {
            return self.pm_fail(tid, PMERR_INV_HPS);
        }
        let Some(bytes) = self.draw_text_bytes(cch, pch) else { return ApiResult::Normal(0) };
        let Some(rc) = self.read_rectl_at(prcl) else { return ApiResult::Normal(0) };
        let cp = self.ps_codepage(hps);
        let font = FontSpec { cjk: CjkRegion::from_codepage(cp), ..self.ps_font(hps) };
        let mnemonic = flags & DT_MNEMONIC != 0;
        let shown = |b: &[u8]| -> (String, Option<usize>) {
            let text = super::codepage::cp_decode(b, cp);
            if mnemonic { strip_mnemonic(&text) } else { (text, None) }
        };
        let measure = |b: &[u8]| font::text_width(&shown(b).0, font);

        let avail = rc.x_right.saturating_sub(rc.x_left).saturating_add(1);
        let mut layout = layout_line(&bytes, flags & DT_WORDBREAK != 0, avail, measure);
        if flags & DT_WORDBREAK != 0 {
            match answer {
                // The hooks broke the line before the word at `start`,
                // within the line as it reads now (a hook may have
                // changed the string).
                Some(Some(start)) if start <= layout.drawn => layout = LineLayout { drawn: start, count: start },
                Some(_) => {}
                None => if let Some(hit) = right_edge_char(&bytes, layout, avail, measure)
                    && let Some(chain) = self.find_word_hooks(tid, cp, pch, cch, hit) {
                    return chain;
                },
            }
        }
        let (text, mark) = shown(&bytes[..layout.drawn]);
        let m = font::metrics(font);
        let text_w = font::text_width(&text, font);
        let (x, y) = place(&rc, flags, text_w, m.ascent, m.descent);

        if flags & DT_QUERYEXTENT != 0 {
            let extent = Rectl::new(x, y - m.descent, x + text_w - 1, y + m.ascent - 1);
            if !self.write_rectl_at(prcl, extent) { return ApiResult::Normal(0); }
            return ApiResult::Normal(layout.count as u32);
        }

        let Some(t) = self.ps_target_checked(hps) else { return ApiResult::Normal(0) };
        let chars = t.of(Prim::Char);
        let (fg, bg) = if flags & DT_TEXTATTRS != 0 {
            (chars.color, chars.back_color)
        } else {
            let wm = self.shared.window_mgr.lock_or_recover();
            // The PS may have been destroyed by another thread since it was
            // checked (code review 2026-12-03: indexing panicked).
            let Some(ps) = wm.ps_map.get(&hps) else { return ApiResult::Normal(0) };
            (ps.resolve_color(fore), ps.resolve_color(back))
        };
        let fg = if flags & DT_HALFTONE != 0 { halftone(fg, bg) } else { fg };
        let bottom = y - m.descent;
        let box_op = |x1: i32, y1: i32, x2: i32, y2: i32, color: u32, mix: Mix| DrawOp::Box {
            x1, y1, x2, y2, color, fill: true, mix,
        };
        if flags & DT_ERASERECT != 0 {
            self.draw_ps(&t, box_op(rc.x_left, rc.y_bottom, rc.x_right, rc.y_top, bg, Mix::Overpaint));
        }
        if text_w > 0 {
            if let Some(mix) = chars.back_mix {
                self.draw_ps(&t, box_op(x, bottom, x + text_w - 1, y + m.ascent - 1, bg, mix));
            }
            self.draw_ps(&t, DrawOp::TextFont { x, y, text: text.clone(), color: fg, font, mix: chars.mix });
            let lines = self.shared.window_mgr.lock_or_recover().ps_map.get(&hps).map_or(0, |ps| ps.font_lines());
            if flags & DT_UNDERSCORE != 0 || lines & FATTR_SEL_UNDERSCORE != 0 {
                let uy = bottom + UNDERLINE_RISE;
                self.draw_ps(&t, box_op(x, uy, x + text_w - 1, uy, fg, chars.mix));
            }
            if flags & DT_STRIKEOUT != 0 || lines & FATTR_SEL_STRIKEOUT != 0 {
                let sy = y + m.x_height / 2;
                self.draw_ps(&t, box_op(x, sy, x + text_w - 1, sy, fg, chars.mix));
            }
            if let Some(mark) = mark
                && let Some((start, ch)) = text.char_indices().nth(mark)
            {
                let x1 = x + font::text_width(&text[..start], font);
                let w = font::text_width(&text[start..start + ch.len_utf8()], font);
                let uy = bottom + UNDERLINE_RISE;
                self.draw_ps(&t, box_op(x1, uy, x1 + w - 1, uy, fg, chars.mix));
            }
        }
        ApiResult::Normal(layout.count as u32)
    }

    /// The find-word hooks (`HK_FINDWORD`, `BOOL FindWordHook(USHORT
    /// usCodepage, PSZ pszText, ULONG cb, ULONG ich, PULONG pichStart,
    /// PULONG pichEnd, PULONG pichNext)`) of thread `tid`'s queue for a
    /// `DT_WORDBREAK` line broken at character `ich`: "called from within
    /// WinDrawText" (the PM Reference); `None` without hooks. The first
    /// returning TRUE decides; `WinDrawText` is then made again.
    fn find_word_hooks(&self, tid: u32, cp: u32, pch: GuestPtr, cch: i32, ich: usize) -> Option<ApiResult> {
        use super::pm_hook::{CallChain, CallStep, ChainThen, HK_FINDWORD};
        // A hook's arguments are 32-bit words, raised for a WE hook; a
        // text no 32-bit address reaches (the reservation area) goes to it
        // whole (ADR-0213 stage 5b).
        // (One that is neither, as before: the default breaks.)
        if self.low_of(pch).is_none() && self.ext_of(pch).is_none() { return None; }
        let (pch, pch_whole) = self.split_pointer(pch);
        let hmq = self.shared.window_mgr.lock_or_recover().thread_queue(tid)?;
        let procs = self.hooks_to_call(tid, hmq, HK_FINDWORD);
        if procs.is_empty() { return None; }
        let buf = self.shared.mem_mgr.lock_or_recover().alloc_kept(FIND_WORD_BLOCK_BYTES)?;
        if self.guest_write_bytes(buf, &[0; FIND_WORD_BLOCK_BYTES as usize]).is_none() {
            self.shared.mem_mgr.lock_or_recover().free(buf);
            return None;
        }
        // cb: 0 for a NUL-terminated string (the PM Reference).
        let cb = if cch == CCH_NUL_TERMINATED { 0 } else { cch as u32 };
        let args = vec![cp & 0xFFFF, pch, cb, ich as u32, buf, buf + 4, buf + 8];
        // The text is the program's (a WE program's lowered when above
        // 4 GB): given back raised (code review); the rest are values and
        // Warpine's block.
        let steps = procs.into_iter().map(|p| if pch_whole != 0 {
            CallStep::hook_whole(p, args.clone(), FIND_WORD_TEXT_INDEX, pch_whole, true)
        } else {
            CallStep::hook_raised(p, args.clone(), FIND_WORD_TEXT_ARG, true)
        }).collect();
        let then = ChainThen::FindWord { ordinal: ORD_WIN_DRAW_TEXT, buf, len: ich as u32 };
        Some(self.start_chain(CallChain::new(tid, steps, true, then)))
    }

    /// The find-word hooks returned (`stopped`: one returned TRUE): note
    /// where the line breaks for the call made again, the hook's
    /// `*pichStart` ("draws the string only up to, but not including, the
    /// specified word"); a start of 0 or past the right edge's character
    /// `ich` keeps the default (unverified), as does FALSE.
    pub(crate) fn find_word_done(&self, tid: u32, stopped: bool, buf: u32, ich: u32) {
        let start = self.guest_read::<u32>(buf).unwrap_or(0);
        self.shared.mem_mgr.lock_or_recover().free(buf);
        let answer = (stopped && start > 0 && start <= ich).then_some(start as usize);
        self.shared.window_mgr.lock_or_recover().find_word.insert(tid, answer);
    }

    /// The string of a WinDrawText call: `cch` bytes, or up to the NUL for
    /// -1, at most `MAX_DRAW_TEXT_CHARS`; `None` for a count below -1 or an
    /// unreadable string.
    fn draw_text_bytes(&self, cch: i32, pch: GuestPtr) -> Option<Vec<u8>> {
        let len = match cch {
            CCH_NUL_TERMINATED => MAX_DRAW_TEXT_CHARS,
            n if n < CCH_NUL_TERMINATED => return None,
            n => (n as usize).min(MAX_DRAW_TEXT_CHARS),
        };
        if len == 0 { return Some(Vec::new()); }
        if cch != CCH_NUL_TERMINATED { return self.read_bytes_at(pch, len); }
        // To the NUL, a page at a time: every byte before it must read.
        let mut bytes = Vec::with_capacity(len.min(256));
        let mut at = pch;
        while bytes.len() < len {
            let n = at.page_left().min(len - bytes.len());
            let piece = self.read_bytes_at(at, n)?;
            if let Some(end) = piece.iter().position(|&b| b == 0) {
                bytes.extend_from_slice(&piece[..end]);
                break;
            }
            bytes.extend_from_slice(&piece);
            at = at.checked_add(n as u64)?;
        }
        Some(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::super::pm_attrs::{Attr, Prim, Value};
    use super::*;

    /// 10 pels per byte.
    fn w(b: &[u8]) -> i32 { b.len() as i32 * 10 }

    #[test]
    fn a_line_ends_at_cr_or_lf_and_counts_the_whole_string() {
        assert_eq!(layout_line(b"Hello", false, 0, w), LineLayout { drawn: 5, count: 5 });
        assert_eq!(layout_line(b"one\r\ntwo", false, 999, w), LineLayout { drawn: 3, count: 8 });
        assert_eq!(layout_line(b"one\ntwo", false, 999, w).drawn, 3);
        assert_eq!(layout_line(b"", false, 999, w), LineLayout { drawn: 0, count: 0 });
    }

    #[test]
    fn the_right_edge_character_is_the_first_past_the_width() {
        // "aa bb cc" in 45 pels: "aa bb" ends at 50, so byte 4 crosses.
        let l = layout_line(b"aa bb cc", true, 45, w);
        assert_eq!(right_edge_char(b"aa bb cc", l, 45, w), Some(4));
        // The whole line fits: no hook.
        let l = layout_line(b"aa bb", true, 999, w);
        assert_eq!(right_edge_char(b"aa bb", l, 999, w), None);
        // Only the first line counts.
        let l = layout_line(b"aa\nbb cc dd", true, 25, w);
        assert_eq!(right_edge_char(b"aa\nbb cc dd", l, 25, w), None);
    }

    #[test]
    fn word_break_draws_the_words_that_fit() {
        // "aa bb cc": "aa bb" is 50 pels.
        assert_eq!(layout_line(b"aa bb cc", true, 50, w), LineLayout { drawn: 5, count: 5 });
        assert_eq!(layout_line(b"aa bb cc", true, 49, w), LineLayout { drawn: 2, count: 2 });
        // Everything fits: the count takes the whole line.
        assert_eq!(layout_line(b"aa bb", true, 999, w), LineLayout { drawn: 5, count: 5 });
        // Trailing blanks do not count for the fit, and are taken in.
        assert_eq!(layout_line(b"aa   ", true, 20, w), LineLayout { drawn: 2, count: 5 });
    }

    #[test]
    fn word_break_always_draws_one_word() {
        assert_eq!(layout_line(b"toolongword next", true, 5, w), LineLayout { drawn: 11, count: 11 });
        assert_eq!(layout_line(b"  lead", true, 5, w), LineLayout { drawn: 6, count: 6 }, "leading spaces belong to the word");
    }

    #[test]
    fn word_break_moves_past_the_line_end_when_the_line_fit() {
        assert_eq!(layout_line(b"aa\r\nbb", true, 999, w), LineLayout { drawn: 2, count: 4 });
        assert_eq!(layout_line(b"aa \nbb", true, 999, w), LineLayout { drawn: 2, count: 4 });
        assert_eq!(layout_line(b"\nbb", true, 999, w), LineLayout { drawn: 0, count: 1 }, "an empty line");
        assert_eq!(layout_line(b"aa bb\ncc", true, 20, w), LineLayout { drawn: 2, count: 2 });
    }

    #[test]
    fn placement_in_an_inclusive_rectangle() {
        let rc = Rectl::new(10, 20, 109, 59); // 100 × 40 pels
        // Top-left: the line's top row is yTop.
        assert_eq!(place(&rc, DT_LEFT | DT_TOP, 30, 12, 4), (10, 48));
        assert_eq!(place(&rc, DT_RIGHT | DT_BOTTOM, 30, 12, 4), (80, 24));
        assert_eq!(place(&rc, DT_CENTER | DT_VCENTER, 30, 12, 4), (45, 36));
        // The widest rectangle a guest can give: no overflow.
        let all = Rectl::new(i32::MIN, i32::MIN, i32::MAX, i32::MAX);
        let _ = place(&all, DT_RIGHT | DT_VCENTER, 30, 12, 4);
        let _ = place(&all, DT_CENTER | DT_BOTTOM, i32::MAX, i32::MAX, i32::MAX);
        let (x, y) = place(&all, DT_LEFT | DT_TOP, 30, 12, 4);
        assert!(x.checked_add(30).is_some() && y.checked_sub(4).is_some() && y.checked_add(12).is_some());
    }

    #[test]
    fn halftone_is_the_mean_colour() {
        assert_eq!(halftone(0x000000, 0xFFFFFF), 0x7F7F7F);
        assert_eq!(halftone(0xFF0000, 0x0000FF), 0x7F007F);
    }

    // ── Through the API ────────────────────────────────────────────────

    use crate::loader::Loader;
    use crate::loader::mutex_ext::MutexExt;
    use crate::loader::pm_error::error_id;

    // CLR_RED, CLR_WHITE, CLR_BLUE (<pmgpi.h>).
    const CLR_RED_VALUE: u32 = 2;
    const CLR_WHITE_VALUE: u32 = (-2i32) as u32;
    const CLR_BLUE_VALUE: u32 = 1;

    const TEXT: u32 = 0x5000;
    const RC: u32 = 0x5100;

    fn window_ps(loader: &Loader) -> (u32, crate::gui::SharedSurface) {
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        let hwnd = wm.create_window("Test".to_string(), 0, 0);
        let w = wm.get_window_mut(hwnd).unwrap();
        (w.cx, w.cy) = (200, 100);
        let hps = wm.create_ps(hwnd);
        let surface = wm.frame_surface(hwnd).unwrap();
        surface.lock().unwrap().record = Some(Vec::new());
        (hps, surface)
    }

    fn put_text(loader: &Loader, s: &[u8]) {
        for (i, &b) in s.iter().enumerate() { loader.guest_write::<u8>(TEXT + i as u32, b).unwrap(); }
        loader.guest_write::<u8>(TEXT + s.len() as u32, 0).unwrap();
    }

    fn draw(loader: &Loader, hps: u32, cch: i32, flags: u32) -> u32 {
        match loader.win_draw_text(0, hps, cch, GuestPtr::narrow(TEXT), GuestPtr::narrow(RC), CLR_RED_VALUE, CLR_WHITE_VALUE, flags) {
            ApiResult::Normal(v) => v,
            _ => panic!("unexpected ApiResult"),
        }
    }

    fn texts(surface: &crate::gui::SharedSurface) -> Vec<(i32, i32, String, u32)> {
        surface.lock().unwrap().record.as_ref().unwrap().iter().filter_map(|op| match op {
            DrawOp::TextFont { x, y, text, color, .. } => Some((*x, *y, text.clone(), *color)),
            _ => None,
        }).collect()
    }

    #[test]
    fn draws_the_first_line_and_returns_the_length() {
        let loader = Loader::new_mock();
        let (hps, surface) = window_ps(&loader);
        put_text(&loader, b"Hi\r\nthere");
        assert!(loader.write_rectl(RC, Rectl::new(0, 0, 199, 99)));
        assert_eq!(draw(&loader, hps, -1, DT_LEFT | DT_TOP), 9);
        let drawn = texts(&surface);
        assert_eq!(drawn.len(), 1);
        assert_eq!(drawn[0].2, "Hi");
        assert_eq!(drawn[0].3, 0x00FF_0000, "clrFore");
        assert_eq!(drawn[0].0, 0, "left");
        let m = font::metrics(FontSpec::system());
        assert_eq!(drawn[0].1, 100 - m.ascent, "top row at yTop");
        // An explicit count.
        assert_eq!(draw(&loader, hps, 2, DT_LEFT), 2);
    }

    /// A find-word answer past the string as it now reads (a hook changed
    /// it) keeps the default break, and an answer is taken by the next
    /// call even when that call fails early (code review 2026-12-16).
    #[test]
    fn a_stale_find_word_answer_is_never_used() {
        let loader = Loader::new_mock();
        let (hps, surface) = window_ps(&loader);
        put_text(&loader, b"Hi");
        assert!(loader.write_rectl(RC, Rectl::new(0, 0, 199, 99)));
        loader.shared.window_mgr.lock().unwrap().find_word.insert(0, Some(1000));
        assert_eq!(draw(&loader, hps, -1, DT_LEFT | DT_WORDBREAK), 2, "no panic, the default break");
        assert_eq!(texts(&surface).last().map(|t| t.2.clone()), Some("Hi".to_string()));
        loader.shared.window_mgr.lock().unwrap().find_word.insert(0, Some(1));
        assert_eq!(draw(&loader, 0xBAD, -1, DT_LEFT | DT_WORDBREAK), 0, "an unknown PS");
        assert!(loader.shared.window_mgr.lock().unwrap().find_word.is_empty(), "the answer taken");
    }

    #[test]
    fn query_extent_draws_nothing_and_bounds_the_text() {
        let loader = Loader::new_mock();
        let (hps, surface) = window_ps(&loader);
        put_text(&loader, b"Warp");
        assert!(loader.write_rectl(RC, Rectl::new(10, 10, 109, 59)));
        assert_eq!(draw(&loader, hps, -1, DT_QUERYEXTENT | DT_RIGHT | DT_BOTTOM), 4);
        assert!(texts(&surface).is_empty());
        let w = font::text_width("Warp", FontSpec::system());
        let m = font::metrics(FontSpec::system());
        assert_eq!(loader.read_rectl(RC), Some(Rectl::new(110 - w, 10, 109, 10 + m.line_height - 1)));
    }

    #[test]
    fn text_attrs_mnemonic_and_erase() {
        let loader = Loader::new_mock();
        let (hps, surface) = window_ps(&loader);
        loader.shared.window_mgr.lock_or_recover().ps_map.get_mut(&hps).unwrap()
            .attrs.change((Attr::Color(Prim::Char), Some(Value::One(CLR_BLUE_VALUE))));
        put_text(&loader, b"~File");
        assert!(loader.write_rectl(RC, Rectl::new(0, 0, 199, 99)));
        assert_eq!(draw(&loader, hps, -1, DT_TEXTATTRS | DT_MNEMONIC | DT_ERASERECT), 5);
        let rec = surface.lock().unwrap().record.clone().unwrap();
        assert!(matches!(rec[0], DrawOp::Box { x1: 0, y1: 0, x2: 199, y2: 99, fill: true, .. }), "erased first");
        let drawn = texts(&surface);
        assert_eq!(drawn[0].2, "File", "prefix not drawn");
        assert_eq!(drawn[0].3, 0x0000_00FF, "the PS colour");
        assert!(rec.iter().skip(2).any(|op| matches!(op, DrawOp::Box { .. })), "mnemonic underline");
    }

    /// The lines of the presentation space's logical font (`fsSelection`)
    /// are drawn as `DT_UNDERSCORE` and `DT_STRIKEOUT` draw them, once.
    #[test]
    fn a_fonts_lines_are_drawn() {
        let drawn = |lines: u16, flags: u32| {
            let loader = Loader::new_mock();
            let (hps, surface) = window_ps(&loader);
            if let Some(ps) = loader.shared.window_mgr.lock_or_recover().ps_map.get_mut(&hps) {
                let font = super::super::pm_types::LogFont { spec: FontSpec::system(), lines };
                ps.log_fonts.insert(1, super::super::pm_types::LogicalFont { font, name: [0; 8], attrs: [0; super::super::pm_fontdlg::FATTRS_SIZE] });
                ps.attrs.change((Attr::CharSet, Some(Value::One(1))));
            }
            put_text(&loader, b"File");
            assert!(loader.write_rectl(RC, Rectl::new(0, 0, 199, 99)));
            draw(&loader, hps, -1, flags);
            let boxes: Vec<_> = surface.lock().unwrap().record.as_ref().unwrap().iter().filter_map(|op| match op {
                DrawOp::Box { x1, y1, x2, y2, .. } => Some((*x1, *y1, *x2, *y2)),
                _ => None,
            }).collect();
            boxes
        };
        assert_eq!(drawn(0, DT_LEFT), []);
        for (line, flag) in [(FATTR_SEL_UNDERSCORE, DT_UNDERSCORE), (FATTR_SEL_STRIKEOUT, DT_STRIKEOUT)] {
            let by_font = drawn(line, DT_LEFT);
            assert_eq!(by_font.len(), 1);
            assert_eq!(by_font, drawn(0, DT_LEFT | flag));
            assert_eq!(by_font, drawn(line, DT_LEFT | flag));
        }
    }

    #[test]
    fn bad_flags_counts_and_handles_fail() {
        let loader = Loader::new_mock();
        let (hps, _) = window_ps(&loader);
        put_text(&loader, b"x");
        assert!(loader.write_rectl(RC, Rectl::new(0, 0, 9, 9)));
        assert_eq!(draw(&loader, hps, -1, 0x0001), 0, "reserved bit");
        assert_eq!(loader.shared.pm_errors.take(0), error_id(SEVERITY_ERROR, PMERR_INVALID_FLAG));
        assert_eq!(draw(&loader, hps, -2, DT_LEFT), 0);
        assert_eq!(draw(&loader, 0xBAD, -1, DT_LEFT), 0);
        assert_eq!(loader.shared.pm_errors.take(0), error_id(SEVERITY_ERROR, PMERR_INV_HPS));
        assert!(matches!(loader.win_draw_text(0, hps, -1, GuestPtr::narrow(TEXT), GuestPtr::narrow(0), 0, 0, DT_LEFT), ApiResult::Normal(0)), "NULL prcl");
    }
}
