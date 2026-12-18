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
//! * `SS_ICON`: the text "#id" names an `RT_POINTER` resource of the
//!   executable; `SS_SYSICON`: "#id" names a system pointer (`SPTR_ICON*`
//!   have pictures). `SS_BITMAP`: "#id" names an `RT_BITMAP` resource. The
//!   picture is drawn at the control's top-left corner, clipped to the
//!   control; with `SS_AUTOSIZE`, or when the control has no size, the
//!   control first takes the picture's size, its top-left corner staying
//!   (unverified: where PM anchors it, and whether it centres an icon).
//!   Resources come from the module the control's dialog was loaded from
//!   (`WinLoadDlg`'s `hmod`), else the executable (round seven P5).

use super::constants::*;
use super::managers::EXE_RESOURCE_MODULE;
use super::mutex_ext::MutexExt;
use super::pm_presparam::{PP_BACKGROUNDCOLOR, PP_FOREGROUNDCOLOR};
use super::{control_label, Loader, Painter, CONTROL_BORDER_COLOR, CONTROL_LINE_H, CONTROL_TEXT_INSET};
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
const SS_KIND_MASK: u32 = 0x003F;
/// Grey of `DT_HALFTONE` text.
const HALFTONE_TEXT_COLOR: u32 = 0x0080_8080;
/// The 50 % checkerboard of the halftone styles.
const HALFTONE_ROWS: [u8; 8] = [0xAA, 0x55, 0xAA, 0x55, 0xAA, 0x55, 0xAA, 0x55];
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

/// `text` broken into lines no wider than `width` (as `measure` gives a
/// line's width): at its line breaks (CR LF, CR or LF), then where the
/// words no longer fit (`pm_edit::wrap_rows`), the spaces ending a line
/// dropped.
pub fn wrapped_rows(text: &str, width: i32, measure: &dyn Fn(&str) -> i32) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.split("\r\n").flat_map(|l| l.split(['\r', '\n'])) {
        let chars: Vec<char> = line.chars().collect();
        for r in super::pm_edit::wrap_rows(&chars, 0..chars.len(), width.max(1), measure) {
            out.push(chars[r].iter().collect::<String>().trim_end().to_string());
        }
    }
    out
}

/// A picture's pels, top row first (`None` = transparent).
struct Picture {
    w: u32,
    h: u32,
    /// ARGB, top row first (alpha in the high byte; 0 transparent).
    pels: Vec<u32>,
    /// The same picture larger, for a surface at a scale (HiDPI step 5).
    hi: Option<std::sync::Arc<crate::gui::surface::HostImage>>,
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
                let module = self.picture_module(hwnd);
                let picture = resource_id(text).and_then(|id| self.static_picture(kind, module, id));
                let Some(pic) = picture else {
                    self.fill_background(p, hwnd, (x, y, x + cx, y + cy), bg, false);
                    return;
                };
                let rect = self.autosize_static(hwnd, style, rect, (pic.w as i32, pic.h as i32));
                let (x, y, cx, cy) = rect;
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

    /// With `SS_AUTOSIZE`, or when the control has no size, it takes the
    /// picture's size `(w, h)` with its top-left corner in place. Returns
    /// the rectangle to paint.
    fn autosize_static(&self, hwnd: u32, style: u32, (x, y, cx, cy): (i32, i32, i32, i32), (w, h): (i32, i32))
        -> (i32, i32, i32, i32) {
        if style & SS_AUTOSIZE == 0 && cx > 0 && cy > 0 || (cx, cy) == (w, h) {
            return (x, y, cx, cy);
        }
        let mut wm = self.shared.window_mgr.lock_or_recover();
        if let Some(win) = wm.get_window_mut(hwnd) {
            win.y += win.cy - h;
            (win.cx, win.cy) = (w, h);
        }
        (x, y + cy - h, w, h)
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
                let (w, h) = (s.width.min(MAX_PICTURE_DIM), s.height.min(MAX_PICTURE_DIM));
                let mut pels = Vec::with_capacity((w * h) as usize);
                for row in (0..h as i32).rev() {
                    let r = s.row_pels(row)?;
                    pels.extend(r[..w as usize].iter().map(|&c| 0xFF00_0000 | c));
                }
                Some(Picture { w, h, pels, hi: None })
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
        s.lock_or_recover().record = Some(Vec::new());
        loader.dispatch_builtin_control(ctl, WM_PAINT, 0, 0);
        let ops = s.lock_or_recover().record.take().unwrap();
        (ops, ctl)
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
