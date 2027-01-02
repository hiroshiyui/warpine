// SPDX-License-Identifier: GPL-3.0-or-later

//! Static controls (`WC_STATIC`): the `SS_*` styles of `<pmwin.h>`.
//!
//! * `SS_TEXT`: the window text, erased to the background first (text drawn
//!   again over itself would grow bolder), aligned by the `DT_*` bits of
//!   the style — `DT_LEFT` / `DT_CENTER` / `DT_RIGHT`, `DT_TOP` /
//!   `DT_VCENTER` / `DT_BOTTOM` — and drawn grey with `DT_HALFTONE`. A `~`
//!   marks a mnemonic, as in dialogs. One line, cut to the control; with
//!   `DT_WORDBREAK` the text is broken into lines at the spaces after the
//!   last word that fits (a word wider than the control between its
//!   characters; a line break in the text starts a new line), each line
//!   aligned on its own and the block placed by `DT_TOP` / `DT_VCENTER` /
//!   `DT_BOTTOM`; lines past the bottom are not drawn (TODO(unverified):
//!   PM's breaking rules and the block's vertical placement).
//! * `SS_GROUPBOX`: a frame round the control with the text in its top
//!   edge; the inside is left alone (the controls in it show through).
//! * `SS_FGNDRECT` / `SS_BKGNDRECT` / `SS_HALFTONERECT` fill the control
//!   with the foreground colour, the background colour or a 50 % halftone of
//!   the foreground over the background; `SS_FGNDFRAME` / `SS_BKGNDFRAME` /
//!   `SS_HALFTONEFRAME` draw only a one-pel frame in them. The foreground is
//!   `PP_FOREGROUNDCOLOR`, else `SYSCLR_WINDOWFRAME`; the background is
//!   `PP_BACKGROUNDCOLOR`, else what is behind the control (the dialog face
//!   or a client's white). Unverified: PM's exact default colours.
//! * `SS_ICON`: the text "#id", or the bytes 0xFF, id low, id high, names
//!   an `RT_POINTER` resource of the executable; `SS_SYSICON`: a system
//!   pointer (`SPTR_ICON*` have pictures); `SS_BITMAP`: an `RT_BITMAP`
//!   resource. `SM_SETHANDLE` shows another picture. It is drawn at the
//!   control's top-left corner, clipped to the control. The control takes
//!   an icon's size, and with `SS_AUTOSIZE`, or when it was made without a
//!   size, a bit map's, its top-left corner staying (unverified: where PM
//!   anchors it).
//!   Resources come from the module the control's dialog was loaded from
//!   (`WinLoadDlg`'s `hmod`), else the executable (round seven P5).

use super::constants::*;
use super::managers::EXE_RESOURCE_MODULE;
use super::mutex_ext::MutexExt;
use super::guest_ptr::GuestPtr;
use super::pm_pointer::PointerManager;
use crate::gui::pointer::PointerShape;
use super::pm_presparam::{PP_BACKGROUNDCOLOR, PP_FOREGROUNDCOLOR};
use crate::lx::header::{RT_BITMAP, RT_POINTER};
use super::{control_label, ApiResult, Loader, Painter, CONTROL_BORDER_COLOR, CONTROL_LINE_H, CONTROL_TEXT_INSET};
use crate::gui::surface::{AreaFill, DrawOp, Mix, Pattern};

// ── <pmwin.h> ────────────────────────────────────────────────────────────────

/// Pels above a text line's bottom where `.Underscore` draws its line
/// (where a mnemonic's underline goes; Warpine's own).
const UNDERSCORE_Y: i32 = 2;
pub const SS_ICON: u32 = 0x0003;
pub const SS_BITMAP: u32 = 0x0004;
pub const SS_FGNDRECT: u32 = 0x0005;
pub const SS_HALFTONERECT: u32 = 0x0006;
pub const SS_BKGNDRECT: u32 = 0x0007;
pub const SS_FGNDFRAME: u32 = 0x0008;
pub const SS_HALFTONEFRAME: u32 = 0x0009;
pub const SS_BKGNDFRAME: u32 = 0x000A;
pub const SS_SYSICON: u32 = 0x000B;
pub const SS_AUTOSIZE: u32 = 0x0040;

/// The bits of the style that hold the `SS_*` kind (the kinds run from 1 to
/// `SS_SYSICON`; `SS_AUTOSIZE` and the `DT_*` bits lie above).
pub(super) const SS_KIND_MASK: u32 = 0x003F;
/// Grey of `DT_HALFTONE` text.
const HALFTONE_TEXT_COLOR: u32 = 0x0080_8080;
/// The 50 % checkerboard of the halftone styles.
const HALFTONE_ROWS: [u8; 8] = [0xAA, 0x55, 0xAA, 0x55, 0xAA, 0x55, 0xAA, 0x55];
/// A width or height at a control's creation that asks for its contents'.
pub(super) const FIT_CONTENTS: i32 = -1;
/// The bytes of a picture's name given as a number.
const NUMBERED_PICTURE_LEN: usize = 3;
/// Largest picture a static control draws (pels per side).
const MAX_PICTURE_DIM: u32 = 1024;

/// What a static control of `style` shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StaticKind {
    Text,
    GroupBox,
    Icon,
    SysIcon,
    Bitmap,
    /// A filled rectangle or a frame: which colour, whether only the frame.
    Rect { color: RectColor, frame: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RectColor {
    Foreground,
    Background,
    Halftone,
}

/// The kind of a static control's `style`; an unknown kind shows its text.
pub fn static_kind(style: u32) -> StaticKind {
    use RectColor::*;
    match style & SS_KIND_MASK {
        SS_GROUPBOX => StaticKind::GroupBox,
        SS_ICON => StaticKind::Icon,
        SS_SYSICON => StaticKind::SysIcon,
        SS_BITMAP => StaticKind::Bitmap,
        SS_FGNDRECT => StaticKind::Rect { color: Foreground, frame: false },
        SS_BKGNDRECT => StaticKind::Rect { color: Background, frame: false },
        SS_HALFTONERECT => StaticKind::Rect { color: Halftone, frame: false },
        SS_FGNDFRAME => StaticKind::Rect { color: Foreground, frame: true },
        SS_BKGNDFRAME => StaticKind::Rect { color: Background, frame: true },
        SS_HALFTONEFRAME => StaticKind::Rect { color: Halftone, frame: true },
        _ => StaticKind::Text,
    }
}

/// The resource id of a static control's text "#123"; `None` otherwise.
pub fn resource_id(text: &str) -> Option<u16> {
    text.trim().strip_prefix('#')?.parse().ok()
}

/// Where a `w`-pel-wide text line goes in a control `(x, y, cx, cy)` for
/// the `DT_*` bits of `style`: the bottom-left of its `line_h`-high line
/// box. `DT_TOP | DT_LEFT` (0) is the top-left corner.
pub fn text_origin(style: u32, (x, y, cx, cy): (i32, i32, i32, i32), w: i32, line_h: i32) -> (i32, i32) {
    let tx = if style & DT_RIGHT != 0 {
        x + (cx - w).max(0)
    } else if style & DT_CENTER != 0 {
        x + (cx - w).max(0) / 2
    } else {
        x
    };
    let ty = if style & DT_BOTTOM != 0 {
        y
    } else if style & DT_VCENTER != 0 {
        y + (cy - line_h).max(0) / 2
    } else {
        y + (cy - line_h).max(0)
    };
    (tx, ty)
}

/// The lines of `text` at its line breaks (CR LF, CR or LF).
fn text_lines(text: &str) -> impl Iterator<Item = &str> {
    text.split("\r\n").flat_map(|l| l.split(['\r', '\n']))
}

/// `text` broken into lines no wider than `width` (as `measure` gives a
/// line's width): at its line breaks (CR LF, CR or LF), then where the
/// words no longer fit (`pm_edit::wrap_rows`), the spaces ending a line
/// dropped.
pub fn wrapped_rows(text: &str, width: i32, measure: &dyn Fn(&str) -> i32) -> Vec<String> {
    let mut out = Vec::new();
    for line in text_lines(text) {
        let chars: Vec<char> = line.chars().collect();
        for r in super::pm_edit::wrap_rows(&chars, 0..chars.len(), width.max(1), measure) {
            out.push(chars[r].iter().collect::<String>().trim_end().to_string());
        }
    }
    out
}

/// Whether a static control of `kind` shows a picture.
fn shows_a_picture(kind: StaticKind) -> bool {
    matches!(kind, StaticKind::Icon | StaticKind::SysIcon | StaticKind::Bitmap)
}

/// Whether a static control of `style` has the size of its contents:
/// `SS_AUTOSIZE`, an icon ("resized to the size of the icon"), and a
/// picture's when it was made with none.
fn fits_its_contents(style: u32, no_size: bool) -> bool {
    let kind = static_kind(style);
    style & SS_AUTOSIZE != 0 || matches!(kind, StaticKind::Icon | StaticKind::SysIcon) || no_size && shows_a_picture(kind)
}

/// The pels of bit map `s`, at most [`MAX_PICTURE_DIM`] either way.
fn bitmap_picture(s: &crate::gui::surface::Surface) -> Option<Picture> {
    let (w, h) = (s.width.min(MAX_PICTURE_DIM), s.height.min(MAX_PICTURE_DIM));
    let mut pels = Vec::with_capacity((w * h) as usize);
    for row in (0..h as i32).rev() {
        pels.extend(s.row_pels(row)?.get(..w as usize)?.iter().map(|&c| 0xFF00_0000 | c));
    }
    Some(Picture { w, h, pels, hi: None })
}

/// A picture's pels, top row first (`None` = transparent).
pub(super) struct Picture {
    w: u32,
    h: u32,
    /// ARGB, top row first (alpha in the high byte; 0 transparent).
    pels: Vec<u32>,
    /// The same picture larger, for a surface at a scale (HiDPI step 5).
    hi: Option<std::sync::Arc<crate::gui::surface::HostImage>>,
}

impl Picture {
    pub(super) fn size(&self) -> (i32, i32) { (self.w as i32, self.h as i32) }
}

impl Loader {
    /// Paint static control `hwnd` at `rect` (frame surface coordinates).
    pub(super) fn paint_static(&self, p: &Painter, hwnd: u32, rect: (i32, i32, i32, i32), text: &str) {
        self.paint_static_parts(p, hwnd, rect, text);
        // A font dialog's sample its owner may draw (pm_fontdlg.rs).
        self.font_dlg_sample_drawn(hwnd);
    }

    fn paint_static_parts(&self, p: &Painter, hwnd: u32, rect: (i32, i32, i32, i32), text: &str) {
        let style = self.shared.window_mgr.lock_or_recover().get_window(hwnd).map_or(0, |w| w.style);
        let (x, y, cx, cy) = rect;
        let bg = self.control_background(hwnd);
        // Text and group-box labels without a foreground of their own are in
        // SYSCLR_WINDOWSTATICTEXT (dark blue by default, as OS/2 Warp 3
        // draws dialog labels); disabled, they keep it and are stippled over
        // the control's background (unless PP_DISABLEDFOREGROUNDCOLOR gives
        // them a colour of their own).
        let own_fg = {
            let wm = self.shared.window_mgr.lock_or_recover();
            wm.pres_color(hwnd, PP_FOREGROUNDCOLOR, false).is_some()
        };
        let fg = if !own_fg && (style & WS_DISABLED == 0 || p.stipple) { p.sys_color(SYSCLR_WINDOWSTATICTEXT) } else { p.fg };
        let labelled = Painter { fg, text_bg: Some(bg), ..Painter::new(self, p.frame, hwnd) };
        let p = &labelled;
        match static_kind(style) {
            StaticKind::Text => {
                self.fill_background(p, hwnd, (x, y, x + cx, y + cy), bg, false);
                let grey;
                let p = if style & DT_HALFTONE != 0 {
                    grey = Painter { fg: HALFTONE_TEXT_COLOR, ..Painter::new(self, p.frame, hwnd) };
                    &grey
                } else { p };
                let font = p.font();
                let shown_w = |s: &str| crate::gui::font::text_width(&super::pm_dialog::mnemonic_label(s).0, font);
                if style & DT_WORDBREAK == 0 {
                    let (shown, _) = super::pm_dialog::mnemonic_label(text);
                    let w = crate::gui::font::text_width(crate::gui::font::fit_text(&shown, cx, font), font);
                    let (tx, ty) = text_origin(style, rect, w, CONTROL_LINE_H);
                    let drawn = control_label(p, tx, ty, text, cx);
                    // PP_FONTNAMESIZE's ".Underscore" / ".Strikeout" (the font
                    // dialog's sample shows its emphasis so).
                    let (under, strike) = self.shared.window_mgr.lock_or_recover().pres_font_emphasis(hwnd);
                    if drawn > 0 && under { p.fill((tx, ty + UNDERSCORE_Y, tx + drawn - 1, ty + UNDERSCORE_Y), p.fg); }
                    if drawn > 0 && strike { p.fill((tx, ty + CONTROL_LINE_H / 2, tx + drawn - 1, ty + CONTROL_LINE_H / 2), p.fg); }
                    return;
                }
                let rows = wrapped_rows(text, cx, &shown_w);
                // The block of lines placed as one line would be; one
                // taller than the control starts at its top.
                let block_h = rows.len() as i32 * CONTROL_LINE_H;
                let top = if block_h > cy { y + cy } else {
                    let (_, bottom) = text_origin(style & !(DT_LEFT | DT_CENTER | DT_RIGHT), rect, 0, block_h);
                    bottom + block_h
                };
                for (i, row) in rows.iter().enumerate() {
                    let ty = top - (i as i32 + 1) * CONTROL_LINE_H;
                    if ty < y { break; }
                    let (tx, _) = text_origin(style, rect, shown_w(row), CONTROL_LINE_H);
                    control_label(p, tx, ty, row, cx);
                }
            }
            StaticKind::GroupBox => self.paint_group_box(p, hwnd, rect, text, bg),
            StaticKind::Rect { color, frame } => {
                let fg = self.static_foreground(hwnd);
                let back = self.shared.window_mgr.lock_or_recover()
                    .pres_color(hwnd, PP_BACKGROUNDCOLOR, false).unwrap_or(bg);
                let pattern = match color {
                    RectColor::Foreground => Pattern::solid(fg),
                    RectColor::Background => Pattern::solid(back),
                    RectColor::Halftone => Pattern { rows: HALFTONE_ROWS, fg, bg: back, origin: (x, y) },
                };
                let (x2, y2) = (x + cx - 1, y + cy - 1);
                if cx <= 0 || cy <= 0 { return; }
                let fill = |r: (i32, i32, i32, i32)| p.op(DrawOp::Shape {
                    points: vec![(r.0, r.1), (r.2, r.1), (r.2, r.3), (r.0, r.3)], closed: true,
                    fill: Some(AreaFill { pattern, mix: Mix::Overpaint, back_mix: Some(Mix::Overpaint) }),
                    stroke: None,
                });
                if frame {
                    for r in [(x, y, x2, y), (x, y2, x2, y2), (x, y, x, y2), (x2, y, x2, y2)] {
                        fill(r);
                    }
                } else {
                    fill((x, y, x2, y2));
                }
            }
            kind @ (StaticKind::Icon | StaticKind::SysIcon | StaticKind::Bitmap) => {
                let handle = self.shared.window_mgr.lock_or_recover().get_window(hwnd).map_or(0, |w| w.picture);
                let Some(pic) = self.picture_of(hwnd, kind, handle, text) else {
                    self.fill_background(p, hwnd, (x, y, x + cx, y + cy), bg, false);
                    return;
                };
                // Behind the picture's transparent pels, a wallpaper too.
                self.fill_background(p, hwnd, (x, y, x + cx - 1, y + cy - 1), bg, false);
                // Top-left corner, clipped to the control.
                let (w, h) = (pic.w.min(cx.max(0) as u32), pic.h.min(cy.max(0) as u32));
                if w == 0 || h == 0 { return; }
                let argb: Vec<u32> = (0..h).rev()
                    .flat_map(|row| pic.pels[(row * pic.w) as usize..][..w as usize].iter().copied())
                    .collect();
                // The larger render only for the whole picture.
                let hi = pic.hi.filter(|_| (w, h) == (pic.w, pic.h));
                p.op(DrawOp::BlitAlpha { x, y: y + cy - h as i32, w, h, argb, hi });
            }
        }
    }

    /// The foreground of a rectangle or frame style.
    fn static_foreground(&self, hwnd: u32) -> u32 {
        let wm = self.shared.window_mgr.lock_or_recover();
        wm.pres_color(hwnd, PP_FOREGROUNDCOLOR, false)
            .or_else(|| wm.sys_colors.get(SYSCLR_WINDOWFRAME))
            .unwrap_or(0)
    }

    /// `SS_GROUPBOX`: a frame whose top edge runs through the middle of the
    /// text line, the text over it at the left.
    fn paint_group_box(&self, p: &Painter, hwnd: u32, (x, y, cx, cy): (i32, i32, i32, i32), text: &str, bg: u32) {
        if cx <= 0 || cy <= 0 { return; }
        let own_border = {
            let wm = self.shared.window_mgr.lock_or_recover();
            wm.pres_color(hwnd, super::pm_presparam::PP_BORDERCOLOR, false)
        };
        let frame_color = own_border.unwrap_or(CONTROL_BORDER_COLOR);
        let line_y = y + (cy - CONTROL_LINE_H).max(0);
        let top = (line_y + CONTROL_LINE_H / 2).min(y + cy - 1);
        let (x2, y2) = (x + cx - 1, y);
        // The text band is erased; the inside is left to what is in it.
        self.fill_background(p, hwnd, (x, line_y, x2, y + cy - 1), bg, false);
        // Etched, as OS/2 Warp 3 draws it (ADR-0149 addendum): a white frame
        // one pel right of and below the dark one, so every edge shows a
        // dark line beside a light one (y grows upwards). A frame given a
        // colour of its own (PP_BORDERCOLOR) is that one line, all round.
        let light = p.sys_color(SYSCLR_BUTTONLIGHT);
        let frame = |(l, b, r, t): (i32, i32, i32, i32), color: u32| {
            for (a, z) in [((l, b), (r, b)), ((l, b), (l, t)), ((r, b), (r, t)), ((l, t), (r, t))] {
                p.op(DrawOp::Line { x1: a.0, y1: a.1, x2: z.0, y2: z.1, color, mix: Mix::Overpaint,
                                    style: crate::gui::surface::SOLID_LINE });
            }
        };
        if own_border.is_some() {
            frame((x, y2, x2, top), frame_color);
        } else if x2 > x && top > y2 {
            frame((x + 1, y2, x2, top - 1), light);
            frame((x, y2 + 1, x2 - 1, top), frame_color);
        }
        let (shown, _) = super::pm_dialog::mnemonic_label(text);
        if shown.is_empty() { return; }
        let max_w = cx - 2 * CONTROL_TEXT_INSET;
        let w = crate::gui::font::text_width(crate::gui::font::fit_text(&shown, max_w, p.font()), p.font());
        let tx = x + CONTROL_TEXT_INSET;
        // The text's gap in the frame: the background again, a picture too.
        self.fill_background(p, hwnd, (tx - 1, line_y, tx + w, y + cy - 1), bg, false);
        control_label(p, tx, line_y, text, max_w);
    }

    /// What WinCreateWindow was asked for a new control's width and height:
    /// a static control showing a picture takes the picture's size, as
    /// `SS_ICON` says and with `SS_AUTOSIZE`, or when it was given none; one
    /// with a text its text's, with `SS_AUTOSIZE`; a button of
    /// `BS_AUTOSIZE` or entry field of `ES_AUTOSIZE` its contents' where it
    /// was given -1.
    pub(super) fn fit_new_control(&self, hwnd: u32, (cx, cy): (i32, i32)) {
        let Some((class, style)) = self.shared.window_mgr.lock_or_recover().get_window(hwnd)
            .map(|w| (w.class_name.clone(), w.style)) else { return };
        match class.as_str() {
            "WC_STATIC" if fits_its_contents(style, cx <= 0 || cy <= 0) => { self.fit_control(hwnd, true, true); }
            "WC_BUTTON" if style & BS_AUTOSIZE != 0 => {
                let (w, h) = (cx == FIT_CONTENTS, cy == FIT_CONTENTS);
                if w || h { self.fit_control(hwnd, w, h); }
            }
            "WC_ENTRYFIELD" if style & ES_AUTOSIZE != 0 => {
                let (w, h) = (cx == FIT_CONTENTS, cy == FIT_CONTENTS);
                if w || h { self.fit_control(hwnd, w, h); }
            }
            _ => {}
        }
        // A size of -1 is one only for what is above.
        if let Some(w) = self.shared.window_mgr.lock_or_recover().get_window_mut(hwnd) {
            (w.cx, w.cy) = (w.cx.max(0), w.cy.max(0));
        }
    }

    /// [`Self::fit_new_control`] for the items dialog `dialog` was made with.
    pub(super) fn fit_dialog_controls(&self, dialog: u32) {
        let controls: Vec<(u32, (i32, i32))> = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let mut found = vec![dialog];
            let mut i = 0;
            while i < found.len() {
                if let Some(w) = wm.get_window(found[i]) { found.extend(w.children.iter().copied()); }
                i += 1;
            }
            found[1..].iter().filter_map(|&h| {
                let w = wm.get_window(h)?;
                (w.class_name.starts_with("WC_")).then_some((h, (w.cx, w.cy)))
            }).collect()
        };
        for (h, size) in controls { self.fit_new_control(h, size); }
    }

    /// Give static control or button `hwnd` the width and / or height its
    /// contents take. A static control's top left corner stays (Warpine's
    /// own, unverified), a button's or entry field's bottom left. FALSE where the contents
    /// have no size.
    pub(super) fn fit_control(&self, hwnd: u32, width: bool, height: bool) -> bool {
        let Some((x, y, cx, cy, class)) = self.shared.window_mgr.lock_or_recover().get_window(hwnd)
            .map(|w| (w.x, w.y, w.cx, w.cy, w.class_name.clone())) else { return false };
        let contents = match class.as_str() {
            "WC_BUTTON" => self.button_contents_size(hwnd),
            "WC_ENTRYFIELD" => self.entry_contents_size(hwnd),
            _ => self.static_contents_size(hwnd),
        };
        let Some((w, h)) = contents else { return false };
        let to = (if width { w } else { cx }, if height { h } else { cy });
        if to == (cx, cy) { return true; }
        let y = if class != "WC_STATIC" { y } else { y.saturating_add(cy.max(0)).saturating_sub(to.1) };
        self.set_window_pos(hwnd, 0, x, y, to.0, to.1, SWP_SIZE | SWP_MOVE);
        true
    }

    /// The size of static control `hwnd`'s picture, or text: its lines, as
    /// they are broken with `DT_WORDBREAK` in the width it has.
    fn static_contents_size(&self, hwnd: u32) -> Option<(i32, i32)> {
        let (style, text, cx, handle, font) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let w = wm.get_window(hwnd)?;
            (w.style, w.text.clone(), w.cx, w.picture, self.control_face(&wm, hwnd))
        };
        let kind = static_kind(style);
        if shows_a_picture(kind) { return self.picture_of(hwnd, kind, handle, &text).map(|p| p.size()); }
        if kind != StaticKind::Text { return None; }
        let shown_w = |s: &str| crate::gui::font::text_width(&super::pm_dialog::mnemonic_label(s).0, font);
        if style & DT_WORDBREAK == 0 { return Some((shown_w(&text), CONTROL_LINE_H)); }
        // Without a width only the text's own line breaks count.
        let rows = if cx > 0 { wrapped_rows(&text, cx, &shown_w) }
            else { text_lines(&text).map(|l| l.trim_end().to_string()).collect() };
        let widest = rows.iter().map(|r| shown_w(r)).max().unwrap_or(0);
        Some((if cx > 0 { cx } else { widest }, i32::try_from(rows.len()).ok()?.saturating_mul(CONTROL_LINE_H)))
    }

    /// Static control `hwnd` was given a text: what it names is its picture
    /// now, whatever `SM_SETHANDLE` gave it, and its size follows.
    pub(super) fn static_text_changed(&self, hwnd: u32) {
        let style = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let Some(w) = wm.get_window_mut(hwnd).filter(|w| w.class_name == "WC_STATIC") else { return };
            w.picture = 0;
            w.style
        };
        if fits_its_contents(style, false) { self.fit_control(hwnd, true, true); }
    }

    /// `SM_SETHANDLE` / `SM_QUERYHANDLE` to static control `hwnd`: the icon
    /// or bit map it shows. Both answer its handle, NULLHANDLE for a control
    /// of another style, without a picture, or for a handle that is none.
    /// `SM_SETHANDLE` with NULLHANDLE goes back to what the text names
    /// (Warpine's own, unverified).
    pub(super) fn static_message(&self, hwnd: u32, msg: u32, handle: u32) -> ApiResult {
        let Some((style, text, shown)) = self.shared.window_mgr.lock_or_recover().get_window(hwnd)
            .map(|w| (w.style, w.text.clone(), w.picture)) else { return ApiResult::Normal(0) };
        let kind = static_kind(style);
        if !shows_a_picture(kind) { return ApiResult::Normal(0); }
        if msg == SM_QUERYHANDLE {
            if shown != 0 { return ApiResult::Normal(shown); }
            let named = resource_id(&text).and_then(|id| match kind {
                StaticKind::Bitmap => self.named_picture(RT_BITMAP, self.picture_module(hwnd), id),
                StaticKind::Icon => self.named_picture(RT_POINTER, self.picture_module(hwnd), id),
                _ => crate::gui::assets::icon_argb(u32::from(id)).map(|_| PointerManager::system_handle(u32::from(id))),
            });
            return ApiResult::Normal(named.unwrap_or(0));
        }
        if handle != 0 && self.shown_picture(kind, handle).is_none() {
            let error = if kind == StaticKind::Bitmap { PMERR_INV_HBITMAP } else { PMERR_INVALID_HPTR };
            return self.pm_fail(super::interrupt::current_vcpu().unwrap_or(0), error);
        }
        if let Some(w) = self.shared.window_mgr.lock_or_recover().get_window_mut(hwnd) { w.picture = handle; }
        if fits_its_contents(style, false) { self.fit_control(hwnd, true, true); }
        self.repaint_control(hwnd);
        ApiResult::Normal(handle)
    }

    /// A text a program gives a control of `class` and `style`: the number
    /// naming a static control's picture (`0xFF`, low byte, high byte) as
    /// `#n`.
    pub(super) fn control_text_at(&self, class: &str, style: u32, p: GuestPtr, codepage: u32) -> String {
        if !p.is_null() && super::res_templates::shows_named_picture(class, style)
            && let Some(id) = self.read_bytes_at(p, NUMBERED_PICTURE_LEN).as_deref().and_then(super::res_templates::numbered_picture) {
            return format!("#{id}");
        }
        self.window_text_at(p, codepage)
    }

    /// The handle of the picture `id` of `module`, an `RT_BITMAP` or
    /// `RT_POINTER` resource, loaded when it is first asked for. It is kept,
    /// one for each resource, unless the program destroys it.
    pub(super) fn named_picture(&self, resource: u16, module: u32, id: u16) -> Option<u32> {
        let key = (resource, module, id);
        let kept = self.shared.window_mgr.lock_or_recover().named_pictures.get(&key).copied();
        let kind = if resource == RT_BITMAP { StaticKind::Bitmap } else { StaticKind::Icon };
        if let Some(h) = kept && self.shown_picture(kind, h).is_some() { return Some(h); }
        let handle = if resource == RT_BITMAP {
            self.load_bitmap(module, u32::from(id), (0, 0)).unwrap_or(0)
        } else {
            self.load_named_pointer(super::interrupt::current_vcpu().unwrap_or(0), module, id).unwrap_or(0)
        };
        if handle == 0 { return None; }
        self.shared.window_mgr.lock_or_recover().named_pictures.insert(key, handle);
        Some(handle)
    }

    /// The picture static control `hwnd` of `kind` shows: `handle`'s, or
    /// the one its `text` names.
    fn picture_of(&self, hwnd: u32, kind: StaticKind, handle: u32, text: &str) -> Option<Picture> {
        if handle != 0 { return self.shown_picture(kind, handle); }
        self.static_picture(kind, self.picture_module(hwnd), resource_id(text)?)
    }

    /// The pels of bit map or icon `handle`; `None` when it is none.
    pub(super) fn shown_picture(&self, kind: StaticKind, handle: u32) -> Option<Picture> {
        if kind == StaticKind::Bitmap {
            let surface = self.shared.window_mgr.lock_or_recover().bitmaps.get(&handle).map(|b| b.surface.clone())?;
            let s = surface.lock_or_recover();
            return bitmap_picture(&s);
        }
        let shape = self.shared.pointers.lock_or_recover().shape(handle)?;
        match shape {
            PointerShape::Image(img) => Some(Picture { w: img.width, h: img.height,
                pels: crate::gui::assets::rgba_to_argb(&img.rgba), hi: img.hi.clone() }),
            PointerShape::System(_) => self.static_picture(StaticKind::SysIcon, EXE_RESOURCE_MODULE,
                u16::try_from(handle.wrapping_sub(PointerManager::system_handle(0))).ok()?),
        }
    }

    /// The module a static control `hwnd`'s picture comes from: that of
    /// the nearest dialog holding it that was loaded from a module (a
    /// DLL's dialog takes its pictures from the DLL), else the executable.
    /// Unverified: PM's lookup is not described; the dialog's module is
    /// where its template came from (round seven P5).
    pub(super) fn picture_module(&self, hwnd: u32) -> u32 {
        let wm = self.shared.window_mgr.lock_or_recover();
        let mut at = hwnd;
        // A parent chain is bounded by the windows there are.
        for _ in 0..=wm.window_count() {
            let Some(w) = wm.get_window(at) else { break };
            if w.resource_module != EXE_RESOURCE_MODULE { return w.resource_module; }
            if w.parent == 0 || w.parent == at { break; }
            at = w.parent;
        }
        EXE_RESOURCE_MODULE
    }

    /// The picture of an icon / system icon / bitmap static control, its
    /// resource `id` from `module`.
    fn static_picture(&self, kind: StaticKind, module: u32, id: u16) -> Option<Picture> {
        match kind {
            StaticKind::Icon => {
                let res = self.shared.resource_mgr.lock_or_recover()
                    .find(module, crate::lx::header::RT_POINTER, id)?;
                let bytes = self.guest_read_bytes(res.0, res.1 as usize)?;
                // With its bitmap array's larger entry (HiDPI step 5).
                let (img, _) = super::pm_pointer::pointer_from_resource(&bytes)?;
                Some(Picture { w: img.width, h: img.height, pels: crate::gui::assets::rgba_to_argb(&img.rgba), hi: img.hi })
            }
            StaticKind::SysIcon => {
                let pels = crate::gui::assets::icon_argb(id as u32)?.to_vec();
                let n = super::pm_msgbox::MSGBOX_ICON_SIZE as u32;
                // Top row first, as a Picture.
                Some(Picture { w: n, h: n, pels, hi: crate::gui::assets::icon_host_image(id as u32) })
            }
            StaticKind::Bitmap => {
                let res = self.shared.resource_mgr.lock_or_recover()
                    .find(module, crate::lx::header::RT_BITMAP, id)?;
                let bytes = self.guest_read_bytes(res.0, res.1 as usize)?;
                let (_, s) = super::pm_bitmap::parse_bitmap_resource(&bytes)?;
                bitmap_picture(&s)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::surface::DrawOp;

    #[test]
    fn kinds_come_from_the_low_style_bits() {
        assert_eq!(static_kind(SS_TEXT | DT_CENTER | WS_VISIBLE), StaticKind::Text);
        assert_eq!(static_kind(SS_GROUPBOX), StaticKind::GroupBox);
        assert_eq!(static_kind(SS_ICON | SS_AUTOSIZE), StaticKind::Icon);
        assert_eq!(static_kind(SS_SYSICON), StaticKind::SysIcon);
        assert_eq!(static_kind(SS_BITMAP), StaticKind::Bitmap);
        assert_eq!(static_kind(SS_HALFTONEFRAME), StaticKind::Rect { color: RectColor::Halftone, frame: true });
        assert_eq!(static_kind(SS_BKGNDRECT), StaticKind::Rect { color: RectColor::Background, frame: false });
        assert_eq!(static_kind(0), StaticKind::Text);
        assert_eq!(static_kind(0x0030), StaticKind::Text);
    }

    #[test]
    fn resource_ids_are_hash_numbers() {
        assert_eq!(resource_id("#42"), Some(42));
        assert_eq!(resource_id(" #7 "), Some(7));
        assert_eq!(resource_id("42"), None);
        assert_eq!(resource_id("#x"), None);
        assert_eq!(resource_id("#70000"), None);
    }

    #[test]
    fn text_is_aligned_by_the_dt_bits() {
        let r = (10, 20, 100, 40);
        assert_eq!(text_origin(0, r, 30, 16), (10, 44), "top left");
        assert_eq!(text_origin(DT_CENTER | DT_VCENTER, r, 30, 16), (45, 32));
        assert_eq!(text_origin(DT_RIGHT | DT_BOTTOM, r, 30, 16), (80, 20));
        assert_eq!(text_origin(DT_RIGHT, r, 300, 16), (10, 44), "too wide: from the left");
        // DT_WORDBREAK: broken where the words stop fitting, at line
        // breaks too, a long word between its characters.
        let w = |s: &str| s.chars().count() as i32 * 10;
        assert_eq!(wrapped_rows("one two three", 80, &w), vec!["one two", "three"]);
        assert_eq!(wrapped_rows("a\r\nb\nc", 80, &w), vec!["a", "b", "c"]);
        assert_eq!(wrapped_rows("abcdefghij", 50, &w), vec!["abcde", "fghij"]);
        assert_eq!(wrapped_rows("", 50, &w), vec![""]);
    }

    fn static_ops(style: u32, text: &str, pres: &[(u32, u32)]) -> (Vec<DrawOp>, u32) {
        static_ops_sized(style, text, pres, 30)
    }

    fn static_ops_sized(style: u32, text: &str, pres: &[(u32, u32)], cy: i32) -> (Vec<DrawOp>, u32) {
        let loader = Loader::new_mock();
        let (frame, ctl) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let frame = wm.create_window(super::super::pm_types::WindowManager::DIALOG_CLASS.into(), 0, 0);
            let w = wm.get_window_mut(frame).unwrap();
            (w.cx, w.cy, w.visible) = (200, 100, true);
            let ctl = wm.create_window("WC_STATIC".into(), frame, 0);
            let w = wm.get_window_mut(ctl).unwrap();
            (w.x, w.y, w.cx, w.cy, w.style, w.text, w.owner, w.visible) =
                (10, 10, 50, cy, style, text.into(), frame, true);
            for &(id, v) in pres { w.pres_params.set(id, &v.to_le_bytes()); }
            (frame, ctl)
        };
        let s = loader.shared.window_mgr.lock_or_recover().frame_surface(frame).unwrap();
        loader.fit_new_control(ctl, (50, cy));
        s.lock_or_recover().record = Some(Vec::new());
        loader.dispatch_builtin_control(ctl, WM_PAINT, 0, 0);
        let ops = s.lock_or_recover().record.take().unwrap();
        (ops, ctl)
    }

    /// A static control of `style` and `text` at (10, 10), 50 × 30 pels, in
    /// a dialog; the module's bitmap 5 is 24 × 16 pels, its bitmap 6 8 × 8.
    fn a_static(style: u32, text: &str) -> (Loader, u32) {
        const AT: u32 = 0x0300_0000;
        let loader = Loader::new_mock();
        for (at, id, b) in [(AT, 5, one_bit_bitmap(24, 16)), (AT + 0x1000, 6, one_bit_bitmap(8, 8))] {
            loader.guest_write_bytes(at, &b).unwrap();
            loader.shared.resource_mgr.lock_or_recover().add(EXE_RESOURCE_MODULE, RT_BITMAP, id, at, b.len() as u32);
        }
        let ctl = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let dlg = wm.create_window(super::super::pm_types::WindowManager::DIALOG_CLASS.into(), 0, 0);
            let w = wm.get_window_mut(dlg).unwrap();
            (w.cx, w.cy, w.visible) = (200, 100, true);
            let ctl = wm.create_window("WC_STATIC".into(), dlg, 0);
            let w = wm.get_window_mut(ctl).unwrap();
            (w.x, w.y, w.cx, w.cy, w.style, w.text, w.visible) = (10, 10, 50, 30, style, text.into(), true);
            ctl
        };
        (loader, ctl)
    }

    fn place(l: &Loader, h: u32) -> (i32, i32, i32, i32) {
        let wm = l.shared.window_mgr.lock_or_recover();
        let w = wm.get_window(h).unwrap();
        (w.x, w.y, w.cx, w.cy)
    }

    fn send(l: &Loader, h: u32, msg: u32, mp1: u32) -> u32 {
        match l.dispatch_builtin_control(h, msg, mp1, 0) { ApiResult::Normal(v) => v, _ => panic!("answered at once") }
    }

    /// PM Reference, `SS_AUTOSIZE` and `SS_ICON`: the control takes the size
    /// of its contents, when it is made and when they change, its top left
    /// corner staying; painting changes nothing.
    #[test]
    fn a_static_takes_the_size_of_its_contents() {
        let font = super::super::pm_controls::system_font(437);
        let w = |s: &str| crate::gui::font::text_width(s, font);
        let (l, h) = a_static(SS_TEXT | SS_AUTOSIZE, "Some text");
        l.fit_new_control(h, (50, 30));
        assert_eq!(place(&l, h), (10, 40 - CONTROL_LINE_H, w("Some text"), CONTROL_LINE_H));
        l.set_window_text(h, "A longer text than that".into());
        assert_eq!(place(&l, h), (10, 40 - CONTROL_LINE_H, w("A longer text than that"), CONTROL_LINE_H));
        // Made without a width, it is as wide as its widest line.
        let (l, h) = a_static(SS_TEXT | SS_AUTOSIZE | DT_WORDBREAK, "Some text\r\nMore");
        l.shared.window_mgr.lock_or_recover().get_window_mut(h).unwrap().cx = 0;
        l.fit_new_control(h, (0, 30));
        assert_eq!(place(&l, h), (10, 40 - 2 * CONTROL_LINE_H, w("Some text"), 2 * CONTROL_LINE_H));
        // Without the style it keeps the size it was made with.
        let (l, h) = a_static(SS_TEXT, "Some text");
        l.fit_new_control(h, (50, 30));
        assert_eq!(place(&l, h), (10, 10, 50, 30));
        // An icon's size always, a bit map's with SS_AUTOSIZE.
        let n = super::super::pm_msgbox::MSGBOX_ICON_SIZE;
        let (l, h) = a_static(SS_SYSICON, &format!("#{SPTR_ICONINFORMATION}"));
        l.fit_new_control(h, (50, 30));
        assert_eq!(place(&l, h), (10, 40 - n, n, n));
        for (style, asked, size) in [(SS_BITMAP, 30, (10, 10, 50, 30)), (SS_BITMAP, 0, (10, 24, 24, 16)),
                                     (SS_BITMAP | SS_AUTOSIZE, 30, (10, 24, 24, 16))] {
            let (l, h) = a_static(style, "#5");
            l.fit_new_control(h, (50, asked));
            send(&l, h, WM_PAINT, 0);
            assert_eq!(place(&l, h), size, "{style:#x}, {asked} high");
        }
    }

    /// PM Reference, `SM_SETHANDLE` and `SM_QUERYHANDLE`: the handle of the
    /// icon or bit map shown; NULLHANDLE for a control of another style, no
    /// picture, or a handle of another kind.
    #[test]
    fn a_statics_picture_is_set_and_asked_by_handle() {
        let (l, h) = a_static(SS_BITMAP | SS_AUTOSIZE, "#5");
        let named = send(&l, h, SM_QUERYHANDLE, 0);
        assert_ne!(named, 0, "the text's bitmap has a handle");
        assert_eq!(send(&l, h, SM_QUERYHANDLE, 0), named, "the same one again");
        let other = l.load_bitmap(EXE_RESOURCE_MODULE, 6, (0, 0)).unwrap();
        assert_eq!(send(&l, h, SM_SETHANDLE, other), other);
        assert_eq!(send(&l, h, SM_QUERYHANDLE, 0), other);
        assert_eq!(place(&l, h).2, 8, "its size");
        // No bitmap: nothing changes.
        assert_eq!(send(&l, h, SM_SETHANDLE, PointerManager::system_handle(SPTR_ICONINFORMATION)), 0);
        assert_eq!(l.shared.pm_errors.take(0) & 0xFFFF, PMERR_INV_HBITMAP);
        assert_eq!(send(&l, h, SM_QUERYHANDLE, 0), other);
        // A bitmap deleted since is drawn no more; NULLHANDLE and a new text
        // go back to the text's.
        assert_eq!(l.gpi_delete_bitmap(other), Ok(()));
        send(&l, h, WM_PAINT, 0);
        assert_eq!((send(&l, h, SM_SETHANDLE, 0), send(&l, h, SM_QUERYHANDLE, 0)), (0, named));
        l.set_window_text(h, "#6".into());
        assert_eq!(place(&l, h).2, 8);
        assert_ne!(send(&l, h, SM_QUERYHANDLE, 0), named);
        // An icon's handle for an icon, no other.
        let (l, h) = a_static(SS_SYSICON, "#999");
        assert_eq!(send(&l, h, SM_QUERYHANDLE, 0), 0, "no picture");
        let icon = PointerManager::system_handle(SPTR_ICONWARNING);
        assert_eq!((send(&l, h, SM_SETHANDLE, icon), send(&l, h, SM_QUERYHANDLE, 0)), (icon, icon));
        assert_eq!(send(&l, h, SM_SETHANDLE, 77), 0);
        assert_eq!(l.shared.pm_errors.take(0) & 0xFFFF, PMERR_INVALID_HPTR);
        let (l, h) = a_static(SS_TEXT, "#5");
        assert_eq!((send(&l, h, SM_SETHANDLE, icon), send(&l, h, SM_QUERYHANDLE, 0)), (0, 0), "a text shows none");
    }

    /// PM Reference, `SS_ICON`: the picture's id as the bytes 0xFF, low,
    /// high, for the styles that show one.
    #[test]
    fn a_pictures_id_can_be_a_number() {
        let l = Loader::new_mock();
        l.guest_write_bytes(0x2000, &[0xFF, 0x2C, 0x01, 0]).unwrap();
        l.guest_write_bytes(0x2010, &[0xFF, 0x05, 0x00, b'x']).unwrap();
        let read = |style: u32, at: u32| l.control_text_at("WC_STATIC", style, GuestPtr::narrow(at), 437);
        assert_eq!(read(SS_ICON, 0x2000), "#300");
        assert_eq!(read(SS_BITMAP | SS_AUTOSIZE, 0x2010), "#5");
        assert_ne!(read(SS_TEXT, 0x2010), "#5", "a text is a text");
        assert_eq!(read(SS_ICON, 0), "");
    }

    /// An OS/2 1.x 1-bit bitmap resource `w` × `h`, all pels 0.
    fn one_bit_bitmap(w: u16, h: u16) -> Vec<u8> {
        let row = (w as usize).div_ceil(32) * 4;
        let off: u32 = 14 + 12 + 6;
        let mut b = b"BM".to_vec();
        b.extend_from_slice(&(off + (row * h as usize) as u32).to_le_bytes());
        b.extend_from_slice(&[0; 4]);
        b.extend_from_slice(&off.to_le_bytes());
        b.extend_from_slice(&12u32.to_le_bytes());
        for v in [w, h, 1, 1] { b.extend_from_slice(&v.to_le_bytes()); }
        b.extend_from_slice(&[0, 0, 0, 0xFF, 0xFF, 0xFF]);
        b.extend(std::iter::repeat_n(0u8, row * h as usize));
        b
    }

    /// Round seven P5: a bitmap static in a dialog loaded from a DLL draws
    /// the DLL's bitmap of that id, not the executable's; in a dialog of the
    /// executable, the executable's.
    #[test]
    fn a_dialogs_pictures_come_from_its_module() {
        const DLL: u32 = 0x1000;
        const AT: u32 = 0x0300_0000;
        let loader = Loader::new_mock();
        let (exe, dll) = (one_bit_bitmap(8, 8), one_bit_bitmap(24, 16));
        loader.guest_write_bytes(AT, &exe).unwrap();
        loader.guest_write_bytes(AT + 0x1000, &dll).unwrap();
        {
            let mut r = loader.shared.resource_mgr.lock_or_recover();
            r.add(EXE_RESOURCE_MODULE, crate::lx::header::RT_BITMAP, 5, AT, exe.len() as u32);
            r.add(DLL, crate::lx::header::RT_BITMAP, 5, AT + 0x1000, dll.len() as u32);
        }
        let blit = |module: u32| {
            let (dlg, ctl) = {
                let mut wm = loader.shared.window_mgr.lock_or_recover();
                let dlg = wm.create_window(super::super::pm_types::WindowManager::DIALOG_CLASS.into(), 0, 0);
                let w = wm.get_window_mut(dlg).unwrap();
                (w.cx, w.cy, w.visible, w.resource_module) = (200, 100, true, module);
                let ctl = wm.create_window("WC_STATIC".into(), dlg, 0);
                let w = wm.get_window_mut(ctl).unwrap();
                (w.x, w.y, w.cx, w.cy, w.style, w.text, w.owner, w.visible) =
                    (10, 10, 50, 30, SS_BITMAP, "#5".into(), dlg, true);
                (dlg, ctl)
            };
            assert_eq!(loader.picture_module(ctl), module);
            let s = loader.shared.window_mgr.lock_or_recover().frame_surface(dlg).unwrap();
            s.lock_or_recover().record = Some(Vec::new());
            loader.dispatch_builtin_control(ctl, WM_PAINT, 0, 0);
            let ops = s.lock_or_recover().record.take().unwrap();
            ops.iter().find_map(|o| match o { DrawOp::BlitAlpha { w, h, .. } => Some((*w, *h)), _ => None })
        };
        assert_eq!(blit(DLL), Some((24, 16)), "the DLL's bitmap");
        assert_eq!(blit(EXE_RESOURCE_MODULE), Some((8, 8)), "the executable's");
    }

    /// DT_WORDBREAK: a long text in the 50 × 30 control drawn as lines one
    /// below the other from the top; without it, one line.
    #[test]
    fn word_break_draws_several_lines() {
        let texts = |style| -> Vec<(i32, String)> {
            static_ops(style, "aa bb cc dd ee ff", &[]).0.into_iter().filter_map(|o| match o {
                DrawOp::Text { y, text, .. } => Some((y, text)), _ => None,
            }).collect()
        };
        let wrapped = texts(SS_TEXT | DT_WORDBREAK);
        assert!(!wrapped.is_empty(), "{wrapped:?}");
        assert!(wrapped.windows(2).all(|w| w[1].0 == w[0].0 - CONTROL_LINE_H), "one below the other: {wrapped:?}");
        assert!("aa bb cc dd ee ff".starts_with(&wrapped.iter().map(|t| t.1.as_str()).collect::<Vec<_>>().join(" ")),
                "the words in order, broken at spaces: {wrapped:?}");
        assert_eq!(texts(SS_TEXT).len(), 1, "without DT_WORDBREAK, one line");
        // The control is 30 pels high at y 10 (frame 100 high, y up): the
        // first line at its top, none above it or below its bottom.
        assert!(wrapped.iter().all(|t| t.0 >= 10 && t.0 + CONTROL_LINE_H <= 40), "inside the control: {wrapped:?}");
        let tall: Vec<(i32, String)> = static_ops_sized(SS_TEXT | DT_WORDBREAK, "aa bb cc dd ee ff", &[], 60).0
            .into_iter().filter_map(|o| match o { DrawOp::Text { y, text, .. } => Some((y, text)), _ => None }).collect();
        assert!(tall.len() >= 2, "a taller control: several lines {tall:?}");
        assert!(tall.windows(2).all(|w| w[1].0 == w[0].0 - CONTROL_LINE_H), "one below the other: {tall:?}");
        assert_eq!(tall[0].0, 10 + 60 - CONTROL_LINE_H, "the first at the top");
    }

    #[test]
    fn rectangles_and_frames_use_the_colours() {
        let (ops, _) = static_ops(SS_FGNDRECT, "", &[(PP_FOREGROUNDCOLOR, 0x00AB_CDEF)]);
        assert!(ops.iter().any(|o| matches!(o, DrawOp::Shape { fill: Some(f), points, .. }
            if f.pattern.fg == 0x00AB_CDEF && f.pattern.is_solid() && points.len() == 4)), "{ops:?}");
        let (ops, _) = static_ops(SS_HALFTONEFRAME, "", &[(PP_BACKGROUNDCOLOR, 0x0011_2233)]);
        let shapes: Vec<_> = ops.iter().filter_map(|o| match o {
            DrawOp::Shape { fill: Some(f), .. } => Some(*f), _ => None }).collect();
        assert_eq!(shapes.len(), 4, "a frame is four edges");
        assert!(shapes.iter().all(|f| f.pattern.bg == 0x0011_2233 && !f.pattern.is_solid()));
        // Each kind: how many shapes, and whether they are of one colour.
        let look = |style: u32| {
            let (ops, _) = static_ops(style, "", &[]);
            let fills: Vec<bool> = ops.iter().filter_map(|o| match o { DrawOp::Shape { fill: Some(f), .. } => Some(f.pattern.is_solid()), _ => None }).collect();
            (fills.len(), fills.iter().all(|&s| s))
        };
        assert_eq!([SS_FGNDRECT, SS_BKGNDRECT, SS_HALFTONERECT].map(look), [(1, true), (1, true), (1, false)]);
        assert_eq!([SS_FGNDFRAME, SS_BKGNDFRAME, SS_HALFTONEFRAME].map(look), [(4, true), (4, true), (4, false)]);
    }

    #[test]
    fn text_takes_the_presentation_colours() {
        let (ops, _) = static_ops(SS_TEXT | DT_CENTER, "Hi", &[(PP_FOREGROUNDCOLOR, 0x00FF_0000),
                                                               (PP_BACKGROUNDCOLOR, 0x0000_FF00)]);
        assert!(ops.iter().any(|o| matches!(o, DrawOp::Box { color: 0x0000_FF00, fill: true, .. })));
        // The text is drawn last (an outline before it: red on green is
        // 2.9:1, ADR-0208).
        let text = ops.iter().rev().find_map(|o| match o { DrawOp::Text { x, color, .. } => Some((*x, *color)), _ => None });
        let (x, color) = text.expect("text drawn");
        assert_eq!(color, 0x00FF_0000);
        assert!(x > 10, "centred");
    }

    fn texts(ops: &[DrawOp]) -> Vec<u32> {
        ops.iter().filter_map(|o| match o { DrawOp::Text { color, .. } => Some(*color), _ => None }).collect()
    }

    /// A label of the default colour over a dark background of the
    /// program's choice turns white (WCAG 1.4.3, ADR-0208).
    #[test]
    fn a_default_label_over_a_dark_background_turns_white() {
        let (ops, _) = static_ops(SS_TEXT, "Hi", &[(PP_BACKGROUNDCOLOR, 0x0000_0040)]);
        assert_eq!(texts(&ops), vec![crate::gui::contrast::WHITE]);
        // Over a light one it keeps its colour, drawn once.
        let (ops, _) = static_ops(SS_TEXT, "Hi", &[(PP_BACKGROUNDCOLOR, 0x00F0_F0F0)]);
        assert_eq!(texts(&ops).len(), 1);
        assert_ne!(texts(&ops)[0], crate::gui::contrast::WHITE);
    }

    /// A colour the program chose is kept, and outlined where it fails the
    /// contrast (the user's rule, 2026-12-17).
    #[test]
    fn a_chosen_colour_that_fails_is_kept_and_outlined() {
        let (ops, _) = static_ops(SS_TEXT, "Hi", &[(PP_FOREGROUNDCOLOR, 0x0000_0080), (PP_BACKGROUNDCOLOR, 0x0000_0040)]);
        let t = texts(&ops);
        let copies = crate::gui::contrast::outline_offsets().count();
        assert_eq!(t.len(), copies + 1, "the outline's copies and the text: {t:?}");
        assert!(t[..copies].iter().all(|&c| c == crate::gui::contrast::WHITE));
        assert_eq!(t[copies], 0x0000_0080);
        // Without a chosen background nothing changes.
        let (ops, _) = static_ops(SS_TEXT, "Hi", &[(PP_FOREGROUNDCOLOR, 0x0000_0080)]);
        assert_eq!(texts(&ops), vec![0x0000_0080]);
    }

    #[test]
    fn a_font_presentation_parameter_changes_the_face() {
        let loader_ops = {
            let loader = Loader::new_mock();
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let frame = wm.create_window(super::super::pm_types::WindowManager::DIALOG_CLASS.into(), 0, 0);
            let ctl = wm.create_window("WC_STATIC".into(), frame, 0);
            let w = wm.get_window_mut(ctl).unwrap();
            (w.cx, w.cy, w.style, w.text, w.visible) = (80, 30, SS_TEXT, "Mono".into(), true);
            w.pres_params.set(super::super::pm_presparam::PP_FONTNAMESIZE, b"12.Courier\0");
            let s = wm.frame_surface(frame).unwrap();
            drop(wm);
            s.lock_or_recover().record = Some(Vec::new());
            loader.dispatch_builtin_control(ctl, WM_PAINT, 0, 0);
            s.lock_or_recover().record.take().unwrap()
        };
        assert!(loader_ops.iter().any(|o| matches!(o, DrawOp::TextFont { font, text, .. }
            if font.family == crate::gui::font::FontFamily::Mono && font.px == 20 && text == "Mono")), "{loader_ops:?}");
    }

    /// `.Underscore` and `.Strikeout` in a static's `PP_FONTNAMESIZE` draw
    /// a line under and through its text, as wide as the text.
    #[test]
    fn underscore_and_strikeout_draw_their_lines() {
        let lines = |font: &[u8]| {
            let loader = Loader::new_mock();
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let frame = wm.create_window(super::super::pm_types::WindowManager::DIALOG_CLASS.into(), 0, 0);
            let ctl = wm.create_window("WC_STATIC".into(), frame, 0);
            let w = wm.get_window_mut(ctl).unwrap();
            (w.cx, w.cy, w.style, w.text, w.visible) = (120, 30, SS_TEXT, "Sample".into(), true);
            w.pres_params.set(super::super::pm_presparam::PP_FONTNAMESIZE, font);
            let s = wm.frame_surface(frame).unwrap();
            drop(wm);
            s.lock_or_recover().record = Some(Vec::new());
            loader.dispatch_builtin_control(ctl, WM_PAINT, 0, 0);
            let ops = s.lock_or_recover().record.take().unwrap();
            ops.iter().filter_map(|o| match o {
                DrawOp::Box { x1, y1, x2, y2, fill: true, .. } if y1 == y2 && x2 > x1 => Some(*y1),
                _ => None,
            }).collect::<Vec<i32>>()
        };
        assert!(lines(b"10.Helv\0").is_empty());
        assert_eq!(lines(b"10.Helv.Underscore\0").len(), 1);
        let both = lines(b"10.Helv.Underscore.Strikeout\0");
        assert_eq!(both.len(), 2);
        assert!(both[1] > both[0], "the strikeout above the underscore: {both:?}");
    }

    #[test]
    fn a_group_box_leaves_its_inside_alone() {
        let (ops, _) = static_ops(SS_GROUPBOX, "Group", &[]);
        // Etched, as in OS/2 Warp 3: a light frame and a dark one.
        let lines = |c: u32| ops.iter().filter(|o| matches!(o, DrawOp::Line { color, .. } if *color == c)).count();
        assert_eq!(lines(0x00FF_FFFF), 4, "the light frame");
        assert_eq!(lines(0x0080_8080), 4, "the dark frame");
        // No fill reaches below the text band.
        assert!(!ops.iter().any(|o| matches!(o, DrawOp::Box { fill: true, y1, .. } if *y1 < 10 + 30 - CONTROL_LINE_H)));
    }

    #[test]
    fn system_icons_are_drawn_and_size_the_control() {
        let (ops, ctl) = static_ops(SS_SYSICON | SS_AUTOSIZE, &format!("#{SPTR_ICONINFORMATION}"), &[]);
        let n = super::super::pm_msgbox::MSGBOX_ICON_SIZE as u32;
        assert!(ops.iter().any(|o| matches!(o, DrawOp::BlitAlpha { w, h, .. } if *w == n && *h == n)), "{ops:?}");
        // Upright: the warning triangle's apex is near the top (the blit
        // takes the bottom row first).
        let (ops, _) = static_ops(SS_SYSICON | SS_AUTOSIZE, &format!("#{SPTR_ICONWARNING}"), &[]);
        let src = ops.iter().find_map(|o| match o { DrawOp::BlitAlpha { argb, .. } => Some(argb.clone()), _ => None })
            .expect("a blit");
        assert_eq!(src.len(), (n * n) as usize);
        // Its soft edges kept: alpha between transparent and opaque.
        assert!(src.iter().any(|p| (1..0xFF).contains(&(p >> 24))), "partial alpha");
        let row = |r: usize| src[r * n as usize..][..n as usize].iter().filter(|p| *p >> 24 >= 0x80).count();
        assert!(row(4) > row(n as usize - 5), "base {} at the bottom, apex {} at the top", row(4), row(n as usize - 5));
        // A missing icon draws only the background.
        let (ops, _) = static_ops(SS_ICON, "#999", &[]);
        assert!(!ops.iter().any(|o| matches!(o, DrawOp::Blit { .. } | DrawOp::BlitAlpha { .. })));
        let _ = ctl;
    }
}
