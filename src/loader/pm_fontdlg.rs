// SPDX-License-Identifier: GPL-3.0-or-later

//! `WinFontDlg` / `WinDefFontDlgProc` (PMCTLS): the standard font dialog,
//! over the fonts Warpine has.
//!
//! Warpine's fonts are the three IBM Plex families (`gui/font.rs`), each
//! in four styles and any size; GPI maps OS/2 face names onto them
//! (`FontSpec::from_facename`). The dialog (see `pm_stddlg.rs`) offers:
//!
//! * Name (`DID_NAME`): "IBM Plex Mono", "IBM Plex Sans", "IBM Plex Serif"
//!   — Mono only with `FNTS_FIXEDWIDTHONLY`, Sans and Serif only with
//!   `FNTS_PROPORTIONALONLY`;
//! * Style (`DID_STYLE`): Normal, Italic, Bold, Bold Italic;
//! * Size (`DID_SIZE`, an editable combination box): `pszPtSizeList` or a
//!   default list of point sizes, any whole size from 1 to
//!   `MAX_FONT_POINTS` typed;
//! * Emphasis (`DID_OUTLINE`, `DID_UNDERSCORE`, `DID_STRIKEOUT` check
//!   boxes): passed back in `fsSelection` / `flStyle`; the sample shows
//!   underscore and strikeout (not outline: Warpine draws no outline
//!   glyphs);
//! * a sample (`DID_SAMPLE`): `pszPreview` (default "abcdABCD") in the
//!   chosen font, size and `clrFore` / `clrBack` — a static whose
//!   `PP_FONTNAMESIZE` follows the choice, `.Underscore` / `.Strikeout`
//!   included;
//! * OK / Cancel and, with `FNTS_RESETBUTTON` / `FNTS_APPLYBUTTON` /
//!   `FNTS_HELPBUTTON`, Reset (back to the initial choice), Apply (writes
//!   the structure without closing — unverified) and Help (`WM_HELP`,
//!   which goes to the `HK_HELP` hooks and the Help Manager).
//!
//! The initial choice comes from `fAttrs` with `FNTS_INITFROMFATTRS`, else
//! from `pszFamilyname`, `flStyle` and `fxPointSize`. OK writes back the
//! family name (`pszFamilyname`, at most `usFamilyBufLen` bytes),
//! `fxPointSize`, `sNominalPointSize`, `flStyle` (`FATTR_SEL_*`), `flType`
//! (`FTYPE_ITALIC`), `usWeight` / `usWidth`, `lEmHeight` / `lXHeight` /
//! `lExternalLeading` and an `fAttrs` that `GpiCreateLogFont` turns back
//! into the same font (face name with the style words, `lMaxBaselineExt`,
//! `lAveCharWidth`, `FATTR_FONTUSE_OUTLINE`; `usCodePage` kept), with
//! `lReturn` / `lSRC`.
//!
//! With a dialog procedure, the dialog sends it, through
//! `WinDefFontDlgProc` (`pm_stddlg.rs`): `FNTM_FILTERLIST` (mp1 = the
//! name, mp2 = `MPFROM2SHORT(FNTI_FAMILYNAME, FNTI_STYLENAME or
//! FNTI_POINTSIZE, the font type)`, as the PM Reference gives it) for
//! every family, style and size it lists — FALSE leaves it out (a refused
//! chosen family or style gives way to the first left); the lists are filled
//! when the dialog is created, so the first call of the default procedure
//! (normally for `WM_INITDLG`) filters them —; and, when the choice
//! changes, `FNTM_FACENAMECHANGED` (mp1 = the family name),
//! `FNTM_POINTSIZECHANGED` (mp1 = the size as text, mp2 = the FIXED size)
//! and `FNTM_STYLECHANGED` (mp1 = a `STYLECHANGE`: new and old weight,
//! width, type and style with their masks), then `FNTM_UPDATEPREVIEW`
//! (mp1 = the sample static) before the sample is drawn again. Unverified: the
//! `FNTM_FILTERLIST` font-type bits and the `STYLECHANGE` layout (taken
//! from the PM Reference; `<pmstddlg.h>` of Open Watcom lacks it).
//!
//! `FNTS_OWNERDRAWPREVIEW` (`FONTDLG.fl`, the PM Reference's font dialog
//! `WM_DRAWITEM`): the dialog's owner gets `WM_DRAWITEM` (mp1
//! `DID_SAMPLE`, `OWNERITEM.hwnd` the sample, `rclItem` its rectangle)
//! whenever the sample is drawn, after Warpine drew it, TRUE keeping the
//! owner's drawing; the emphasis check boxes are three-state, those
//! `flStyleMask` leaves out starting indeterminate, and OK writes back the
//! bits the user set (`flStyleMask`; the style list's always); `clrFore`
//! may be `CLR_NOINDEX` (the default text colour).
//!
//! The sample's colours are chosen as any window's are: a colour of the
//! Shell's Color Palette dropped on the sample (with Ctrl the text's), or
//! applied to it by the keyboard (`pm_userpres.rs`). It is a choice of the
//! dialog, not kept for the program: the sample shows it, the dialog
//! procedure is sent `FNTM_COLORCHANGED` (mp1 the colour, mp2
//! `CLRC_FOREGROUND` or `CLRC_BACKGROUND`) then `FNTM_UPDATEPREVIEW`, OK and
//! Apply write `clrFore` / `clrBack`, and Reset takes it back. Which act
//! sends the message is Warpine's own reading (ADR-0218, unverified).
//!
//! Not supported: printer fonts (`hpsPrinter`, `FNTS_*FILTER`), and
//! `FNTS_BITMAPONLY` (all of Warpine's fonts are outline fonts that scale
//! to any size, so the filter is ignored rather than leaving nothing).

use crate::gui::font::{self, FontFamily, FontSpec};

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::pm_presparam::{MAX_FONT_POINTS, PP_BACKGROUNDCOLOR, PP_FONTNAMESIZE, PP_FOREGROUNDCOLOR};
use super::pm_button::{CHECK_INDETERMINATE, CHECK_ON};
use super::pm_records::PaletteItem;
use super::pm_stddlg::*;
use super::{ApiResult, Loader};
use crate::texts;

// ── <pmstddlg.h>, <os2def.h>, <pmgpi.h> ─────────────────────────────────────

pub const FNTS_CENTER: u32 = 0x0000_0001;
pub const FNTS_CUSTOM: u32 = 0x0000_0002;
/// The owner draws the sample; the emphasis check boxes are three-state.
pub const FNTS_OWNERDRAWPREVIEW: u32 = 0x0000_0004;
pub const FNTS_HELPBUTTON: u32 = 0x0000_0008;
pub const FNTS_APPLYBUTTON: u32 = 0x0000_0010;
pub const FNTS_RESETBUTTON: u32 = 0x0000_0020;
pub const FNTS_MODELESS: u32 = 0x0000_0040;
pub const FNTS_INITFROMFATTRS: u32 = 0x0000_0080;
pub const FNTS_FIXEDWIDTHONLY: u32 = 0x0000_0400;
pub const FNTS_PROPORTIONALONLY: u32 = 0x0000_0800;

pub const FNTS_SUCCESSFUL: u32 = 0;
pub const FNTS_ERR_INVALID_DIALOG: u32 = 3;
pub const FNTS_ERR_INVALID_VERSION: u32 = 10;
pub const FNTS_ERR_DIALOG_LOAD_ERROR: u32 = 12;

pub const FNTF_SCREENFONTSELECTED: u32 = 4;

pub const DID_NAME: u32 = 301;
/// The dialog itself.
pub const DID_FONT_DIALOG: u32 = 300;
pub const DID_STYLE: u32 = 302;
pub const DID_SIZE: u32 = 305;
pub const DID_SAMPLE: u32 = 306;
pub const DID_OUTLINE: u32 = 307;
pub const DID_UNDERSCORE: u32 = 308;
pub const DID_STRIKEOUT: u32 = 309;
pub const DID_HELP_BUTTON: u32 = 310;
pub const DID_APPLY_BUTTON: u32 = 311;
pub const DID_RESET_BUTTON: u32 = 312;
pub const DID_NAME_PREFIX: u32 = 313;
pub const DID_STYLE_PREFIX: u32 = 314;
pub const DID_SIZE_PREFIX: u32 = 315;
pub const DID_SAMPLE_GROUPBOX: u32 = 316;
pub const DID_EMPHASIS_GROUPBOX: u32 = 317;

/// Messages to the dialog procedure (`<pmstddlg.h>`).
pub const FNTM_FACENAMECHANGED: u32 = WM_USER + 50;
pub const FNTM_POINTSIZECHANGED: u32 = WM_USER + 51;
pub const FNTM_STYLECHANGED: u32 = WM_USER + 52;
pub const FNTM_COLORCHANGED: u32 = WM_USER + 53;
pub const FNTM_UPDATEPREVIEW: u32 = WM_USER + 54;
pub const FNTM_FILTERLIST: u32 = WM_USER + 55;
/// `FNTM_COLORCHANGED`'s mp2: whose colour changed (`<pmstddlg.h>`).
pub const CLRC_FOREGROUND: u32 = 1;
pub const CLRC_BACKGROUND: u32 = 2;
/// Font-type bits of `FNTM_FILTERLIST` (`<pmstddlg.h>`).
pub const FNTI_VECTORFONT: u32 = 0x0002;
pub const FNTI_FIXEDWIDTHFONT: u32 = 0x0004;
pub const FNTI_PROPORTIONALFONT: u32 = 0x0008;
pub const FNTI_DEFAULTLIST: u32 = 0x0020;
/// `FNTM_FILTERLIST`'s field ids (mp2's low word, the font-type bits in its
/// high word: the PM Reference).
pub const FNTI_FAMILYNAME: u32 = 0x0100;
pub const FNTI_STYLENAME: u32 = 0x0200;
pub const FNTI_POINTSIZE: u32 = 0x0400;
/// `sizeof(STYLECHANGE)`.
pub const STYLECHANGE_SIZE: usize = 40;

pub const FATTR_SEL_ITALIC: u16 = 0x0001;
pub const FATTR_SEL_UNDERSCORE: u16 = 0x0002;
pub const FATTR_SEL_OUTLINE: u16 = 0x0008;
pub const FATTR_SEL_STRIKEOUT: u16 = 0x0010;
pub const FATTR_SEL_BOLD: u16 = 0x0020;
pub const FATTR_FONTUSE_OUTLINE: u16 = 0x0004;
// The FONTDLG / FATTRS layout and FONTDLG's decoder are pure, in
// pm_records (fuzzed, ADR-0112).
pub use super::pm_records::fontdlg::*;
pub const FWEIGHT_NORMAL: u16 = 5;
pub const FWEIGHT_BOLD: u16 = 7;
pub const FWIDTH_NORMAL: u16 = 5;
pub const FTYPE_ITALIC: u32 = 0x01;

/// The emphasis bits the check boxes set.
const EMPHASIS: u16 = FATTR_SEL_UNDERSCORE | FATTR_SEL_OUTLINE | FATTR_SEL_STRIKEOUT;


/// Sizes offered without `pszPtSizeList`, and the most read from one.
const DEFAULT_SIZES: &[u32] = &[8, 9, 10, 11, 12, 14, 16, 18, 20, 24, 28, 36, 48, 72];
const MAX_SIZES: usize = 64;
/// The size a choice starts with when the structure gives none.
const DEFAULT_POINTS: u32 = 10;
/// The sample without `pszPreview`.
const DEFAULT_PREVIEW: &str = "abcdABCD";
/// Style names, indexed `bold * 2 + italic`: what a program is told.
pub const STYLES: [&str; 4] = ["Normal", "Italic", "Bold", "Bold Italic"];
/// The same as the list shows them.
const SHOWN_STYLES: [texts::Text; 4] = [texts::FONT_NORMAL, texts::FONT_ITALIC, texts::FONT_BOLD, texts::FONT_BOLD_ITALIC];

// Layout (Warpine's own).
const NAME_W: i32 = 220;
const SIZE_W: i32 = 90;
const CHECK_W: i32 = 110;
const SAMPLE_H: i32 = 96;
const GROUP_PAD: i32 = 8;
const COMBO_DROP_H: i32 = 6 * super::CONTROL_LINE_H + 4;

/// The family name Warpine reports for `f` (as `GpiQueryFontMetrics`).
pub fn family_name(f: FontFamily) -> String {
    f.name()
}

/// The families the dialog offers under `fl`, in list order: IBM Plex's,
/// then the host's (ADR-0205). Both filters at once leave none out: each
/// family is one or the other, and the dialog shows one.
pub fn families(fl: u32) -> Vec<FontFamily> {
    const BOTH: u32 = FNTS_PROPORTIONALONLY | FNTS_FIXEDWIDTHONLY;
    let fl = if fl & BOTH == BOTH { fl & !BOTH } else { fl };
    FontFamily::all().into_iter()
        .filter(|f| if f.fixed() { fl & FNTS_PROPORTIONALONLY == 0 } else { fl & FNTS_FIXEDWIDTHONLY == 0 })
        .collect()
}

/// The point sizes of a `pszPtSizeList` ("8 10 12"), ascending, without
/// duplicates; the default list when it gives none.
pub fn parse_sizes(list: Option<&str>) -> Vec<u32> {
    let mut v: Vec<u32> = list.map(|l| l.split([' ', ',', ';', '\t'])
        .filter_map(parse_points).take(MAX_SIZES).collect()).unwrap_or_default();
    if v.is_empty() {
        v = DEFAULT_SIZES.to_vec();
    }
    v.sort_unstable();
    v.dedup();
    v
}

/// A typed point size ("12", "10.5" → 10): 1..=`MAX_FONT_POINTS`.
pub fn parse_points(s: &str) -> Option<u32> {
    let whole = s.trim().split('.').next()?;
    whole.parse::<u32>().ok().filter(|&p| (1..=MAX_FONT_POINTS).contains(&p))
}

/// The font chosen in the dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FontChoice {
    pub family: FontFamily,
    pub bold: bool,
    pub italic: bool,
    /// `FATTR_SEL_UNDERSCORE` / `OUTLINE` / `STRIKEOUT`.
    pub emphasis: u16,
    pub points: u32,
}

impl FontChoice {
    /// `fsSelection` / `flStyle` of the choice.
    pub fn selection(&self) -> u16 {
        let mut s = self.emphasis & EMPHASIS;
        if self.bold { s |= FATTR_SEL_BOLD; }
        if self.italic { s |= FATTR_SEL_ITALIC; }
        s
    }

    /// The face name with the style words ("IBM Plex Serif Bold Italic").
    pub fn face(&self) -> String {
        let style = STYLES[usize::from(self.bold) * 2 + usize::from(self.italic)];
        if style == STYLES[0] {
            family_name(self.family).to_string()
        } else {
            format!("{} {style}", family_name(self.family))
        }
    }

    /// The `PP_FONTNAMESIZE` value that draws the sample ("12.IBM Plex Sans
    /// Bold", with ".Underscore" / ".Strikeout" for those emphases).
    pub fn pres_param(&self) -> Vec<u8> {
        let mut text = format!("{}.{}", self.points, self.face());
        if self.emphasis & FATTR_SEL_UNDERSCORE != 0 { text.push_str(".Underscore"); }
        if self.emphasis & FATTR_SEL_STRIKEOUT != 0 { text.push_str(".Strikeout"); }
        let mut v = text.into_bytes();
        v.push(0);
        v
    }

    /// The font spec GPI draws the choice with.
    pub fn spec(&self) -> FontSpec {
        super::pm_presparam::parse_font_name_size(&self.pres_param()).unwrap_or(FontSpec::system())
    }
}

/// The initial choice: a face name (FATTRS `szFacename` or
/// `pszFamilyname`) with `selection` bits, `points` (0 = default), mapped
/// onto the families offered.
pub fn initial_choice(face: &str, selection: u16, points: u32, offered: &[FontFamily]) -> FontChoice {
    let spec = FontSpec::from_facename(face, selection & FATTR_SEL_BOLD != 0,
                                       selection & FATTR_SEL_ITALIC != 0, 0);
    let family = if offered.contains(&spec.family) { spec.family } else { offered.first().copied().unwrap_or(FontFamily::Sans) };
    let points = if (1..=MAX_FONT_POINTS).contains(&points) { points } else { DEFAULT_POINTS };
    FontChoice { family, bold: spec.bold, italic: spec.italic, emphasis: selection & EMPHASIS, points }
}

/// The choice a `FATTRS` (`b`, `FATTRS_SIZE` bytes) selects: its face name
/// with its style bits (`fsSelection`), at the size whose line is nearest
/// its `lMaxBaselineExt` (the default size for 0), as [`fattrs_for`]
/// writes it.
pub fn choice_from_fattrs(b: &[u8]) -> FontChoice {
    let field = |at: usize, n: usize| b.get(at..at + n).unwrap_or(&[]);
    let sel = field(FA_SELECTION, 2).try_into().map_or(0, u16::from_le_bytes);
    let ext = field(FA_MAX_BASELINE_EXT, 4).try_into().map_or(0, i32::from_le_bytes);
    let face = field(FA_FACENAME, FACESIZE);
    let face = String::from_utf8_lossy(&face[..face.iter().position(|&c| c == 0).unwrap_or(face.len())]).into_owned();
    let choice = initial_choice(&face, sel, DEFAULT_POINTS, &families(0));
    if ext <= 0 { return choice; }
    let line = |points| font::metrics(FontChoice { points, ..choice }.spec()).line_height;
    let points = (1..=MAX_FONT_POINTS).min_by_key(|&p| (line(p) - ext).abs()).unwrap_or(DEFAULT_POINTS);
    FontChoice { points, ..choice }
}

/// The choice a `PP_FONTNAMESIZE` value ("12.Courier.Underscore") names;
/// `None` when it names no font.
pub fn choice_from_pres_param(value: &[u8]) -> Option<FontChoice> {
    super::pm_presparam::parse_font_name_size(value)?;
    let text = String::from_utf8_lossy(&value[..value.iter().position(|&b| b == 0).unwrap_or(value.len())]).into_owned();
    let mut parts = text.split('.');
    let points = parts.next()?.trim().parse().ok()?;
    let face = parts.next()?.trim().to_string();
    let (under, strike) = super::pm_presparam::font_emphasis(value);
    let sel = if under { FATTR_SEL_UNDERSCORE } else { 0 } | if strike { FATTR_SEL_STRIKEOUT } else { 0 };
    Some(initial_choice(&face, sel, points, &families(0)))
}

/// The system font as a choice (Warpine's own: its family at the default
/// size).
pub fn system_choice() -> FontChoice {
    initial_choice("", 0, DEFAULT_POINTS, &families(0))
}

/// The `FATTRS` that selects `choice` (codepage `codepage`).
pub fn fattrs_for(choice: &FontChoice, codepage: u16) -> [u8; FATTRS_SIZE] {
    let mut b = [0u8; FATTRS_SIZE];
    let m = font::metrics(choice.spec());
    b[FA_RECORD_LENGTH..FA_RECORD_LENGTH + 2].copy_from_slice(&(FATTRS_SIZE as u16).to_le_bytes());
    b[FA_SELECTION..FA_SELECTION + 2].copy_from_slice(&choice.selection().to_le_bytes());
    let face = choice.face();
    let n = face.len().min(FACESIZE - 1);
    b[FA_FACENAME..FA_FACENAME + n].copy_from_slice(&face.as_bytes()[..n]);
    b[FA_CODEPAGE..FA_CODEPAGE + 2].copy_from_slice(&codepage.to_le_bytes());
    b[FA_MAX_BASELINE_EXT..FA_MAX_BASELINE_EXT + 4].copy_from_slice(&m.line_height.to_le_bytes());
    b[FA_AVE_CHAR_WIDTH..FA_AVE_CHAR_WIDTH + 4].copy_from_slice(&m.avg_char_width.to_le_bytes());
    b[FA_FONT_USE..FA_FONT_USE + 2].copy_from_slice(&FATTR_FONTUSE_OUTLINE.to_le_bytes());
    b
}

/// The controls of the built-in dialog and its size.
pub fn layout(fl: u32) -> ((i32, i32), Vec<StdControl>) {
    let b = CHROME_BORDER_W;
    let (l, e) = (STD_LABEL_H, STD_ENTRY_H);
    let label = SS_TEXT | DT_LEFT | DT_VCENTER;
    let x0 = b + STD_MARGIN;
    let x1 = x0 + NAME_W + STD_COL_GAP;
    let content_w = NAME_W + STD_COL_GAP + SIZE_W.max(STD_BUTTON_W);
    let mut buttons = vec![(DID_OK, texts::OK.shown(), BS_DEFAULT | WS_GROUP), (DID_CANCEL, texts::CANCEL.shown(), 0)];
    if fl & FNTS_RESETBUTTON != 0 { buttons.push((DID_RESET_BUTTON, texts::RESET.shown(), 0)); }
    if fl & FNTS_APPLYBUTTON != 0 { buttons.push((DID_APPLY_BUTTON, texts::APPLY.shown(), 0)); }
    if fl & FNTS_HELPBUTTON != 0 { buttons.push((DID_HELP_BUTTON, texts::HELP.shown(), BS_HELP)); }
    let buttons_w = buttons.len() as i32 * (STD_BUTTON_W + STD_BUTTON_GAP) - STD_BUTTON_GAP;
    let content_w = content_w.max(buttons_w).max(3 * CHECK_W + 2 * GROUP_PAD);
    let cx = 2 * (b + STD_MARGIN) + content_w;
    let mut v = Vec::new();

    let mut y = b + STD_MARGIN;
    for (i, (id, text, style)) in buttons.into_iter().enumerate() {
        let x = x0 + i as i32 * (STD_BUTTON_W + STD_BUTTON_GAP);
        v.push(StdControl::new("WC_BUTTON", text, (x, y, STD_BUTTON_W, STD_BUTTON_H), id,
                               BS_PUSHBUTTON | WS_TABSTOP | style));
    }
    y += STD_BUTTON_H + STD_MARGIN;
    // Sample: a group box around the static the font is shown in.
    let group_h = SAMPLE_H + l + GROUP_PAD;
    v.push(StdControl::new("WC_STATIC", texts::FONT_SAMPLE.shown(), (x0, y, content_w, group_h), DID_SAMPLE_GROUPBOX, SS_GROUPBOX));
    v.push(StdControl::new("WC_STATIC", "", (x0 + GROUP_PAD, y + GROUP_PAD, content_w - 2 * GROUP_PAD, SAMPLE_H),
                           DID_SAMPLE, SS_TEXT | DT_CENTER | DT_VCENTER));
    y += group_h + STD_ROW_GAP;
    // Emphasis: three check boxes in a group box.
    let emph_h = e + l + GROUP_PAD;
    v.push(StdControl::new("WC_STATIC", texts::FONT_EMPHASIS.shown(), (x0, y, content_w, emph_h), DID_EMPHASIS_GROUPBOX, SS_GROUPBOX));
    for (i, (id, text)) in [(DID_OUTLINE, texts::FONT_OUTLINE), (DID_UNDERSCORE, texts::FONT_UNDERSCORE), (DID_STRIKEOUT, texts::FONT_STRIKEOUT)]
        .into_iter().enumerate() {
        // FNTS_OWNERDRAWPREVIEW makes them three-state, "enabling the
        // user to leave certain style attributes unchanged" (FONTDLG.fl).
        let kind = if fl & FNTS_OWNERDRAWPREVIEW != 0 { BS_AUTO3STATE } else { BS_AUTOCHECKBOX };
        let style = kind | WS_TABSTOP | if i == 0 { WS_GROUP } else { 0 };
        v.push(StdControl::new("WC_BUTTON", text.shown(), (x0 + GROUP_PAD + i as i32 * CHECK_W, y + GROUP_PAD / 2, CHECK_W, e),
                               id, style));
    }
    y += emph_h + STD_ROW_GAP;
    // Style row, then the name and size row above it; combination boxes
    // reach down over what their lists cover.
    let combo = |x: i32, y: i32, w: i32, id: u32, kind: u32| StdControl::new(
        "WC_COMBOBOX", "", (x, y - COMBO_DROP_H, w, e + COMBO_DROP_H), id, kind | WS_TABSTOP | WS_GROUP);
    let style_y = y;
    y += e;
    let style_label_y = y;
    y += l + STD_ROW_GAP;
    let name_y = y;
    y += e;
    v.push(StdControl::new("WC_STATIC", texts::FONT_NAME.shown(), (x0, y, NAME_W, l), DID_NAME_PREFIX, label));
    v.push(StdControl::new("WC_STATIC", texts::FONT_SIZE.shown(), (x1, y, SIZE_W, l), DID_SIZE_PREFIX, label));
    v.push(combo(x0, name_y, NAME_W, DID_NAME, CBS_DROPDOWNLIST));
    v.push(combo(x1, name_y, SIZE_W, DID_SIZE, CBS_DROPDOWN));
    v.push(StdControl::new("WC_STATIC", texts::FONT_STYLE.shown(), (x0, style_label_y, NAME_W, l), DID_STYLE_PREFIX, label));
    v.push(combo(x0, style_y, NAME_W, DID_STYLE, CBS_DROPDOWNLIST));
    y += l + STD_MARGIN;
    let cy = y + chrome_title_height() + b;
    // Creation order = tab order: the name first, the buttons last. The
    // group boxes come before what they hold (painted under it).
    let order = [DID_NAME_PREFIX, DID_NAME, DID_SIZE_PREFIX, DID_SIZE, DID_STYLE_PREFIX, DID_STYLE,
                 DID_EMPHASIS_GROUPBOX, DID_OUTLINE, DID_UNDERSCORE, DID_STRIKEOUT,
                 DID_SAMPLE_GROUPBOX, DID_SAMPLE];
    let mut sorted: Vec<StdControl> = order.iter().filter_map(|id| v.iter().find(|c| c.id == *id).cloned()).collect();
    sorted.extend(v.into_iter().filter(|c| !order.contains(&c.id)));
    ((cx, cy), sorted)
}

/// A font dialog's state.
#[derive(Debug, Clone)]
pub struct FontDlgState {
    /// The program's `FONTDLG`, or Warpine's 32-bit copy of a WE program's
    /// (`program`).
    pub pfontdlg: u32,
    /// A WE program's own 64-bit `FONTDLG` (round six W2): the dialog works
    /// on the copy, widened back into it at each commit.
    pub program: Option<u32>,
    pub fl: u32,
    pub cp: u32,
    pub families: Vec<FontFamily>,
    /// The styles listed, as indices into [`STYLES`].
    pub styles: Vec<usize>,
    pub sizes: Vec<u32>,
    pub choice: FontChoice,
    /// The choice the dialog started with (Reset).
    pub initial: FontChoice,
    /// The sample's text and background colours.
    pub colors: SampleColors,
    /// What `clrFore` / `clrBack` hold: given, or written by Apply.
    pub written_clr: (u32, u32),
    /// [`Self::colors`] as the dialog started (Reset).
    pub initial_colors: SampleColors,
    pub committed: bool,
    pub modeless: bool,
    /// With `FNTS_OWNERDRAWPREVIEW`: the emphasis bits the user set or
    /// cleared (`flStyleMask`); the others' check boxes are indeterminate.
    pub mask: u16,
    /// [`Self::mask`] as the dialog started (Reset).
    pub initial_mask: u16,
}

/// The sample's text and background colours, text first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SampleColors {
    /// As `clrFore` / `clrBack` hold them: `CLR_*` or RGB.
    pub clr: (u32, u32),
    /// As the sample shows them.
    pub rgb: (u32, u32),
}

impl SampleColors {
    /// The colours `clrFore` / `clrBack` ask for.
    fn new(fore: u32, back: u32) -> Self {
        SampleColors { clr: (fore, back), rgb: sample_colors(fore, back) }
    }

    /// The user chose `rgb` for the text or the background, or, with
    /// `None`, took back the choice there (`initial`).
    fn pick(&mut self, foreground: bool, rgb: Option<u32>, initial: &SampleColors) {
        // Two alike, as in a structure left zero, are shown black on white:
        // then each is told and written back as it is shown.
        let (f, b) = asked_colors(initial.clr.0, initial.clr.1);
        let start = if f == b { (color_value(initial.rgb.0), color_value(initial.rgb.1)) } else { initial.clr };
        if self == initial { self.clr = start; }
        let (clr, shown) = match rgb {
            Some(rgb) => (color_value(rgb), rgb),
            None if foreground => (start.0, initial.rgb.0),
            None => (start.1, initial.rgb.1),
        };
        if foreground { (self.clr.0, self.rgb.0) = (clr, shown) } else { (self.clr.1, self.rgb.1) = (clr, shown) }
    }
}

/// `rgb` as a `clrFore` that means it in either colour mode: the `CLR_*`
/// value of the default colour table's colours (black as RGB is 0, which is
/// `CLR_BACKGROUND`), else the RGB value.
fn color_value(rgb: u32) -> u32 {
    /// The first of the default table's colours after `CLR_BACKGROUND`.
    const CLR_BLUE: i32 = 1;
    [CLR_BLACK, CLR_WHITE].into_iter().chain(CLR_BLUE..=CLR_PALEGRAY).map(|c| c as u32)
        .find(|&c| super::pm_types::default_color(c) == rgb).unwrap_or(rgb)
}

impl FontDlgState {
    /// Whether the owner draws the sample and the emphasis check boxes have
    /// three states (`FNTS_OWNERDRAWPREVIEW`).
    pub fn three_state(&self) -> bool {
        self.fl & FNTS_OWNERDRAWPREVIEW != 0
    }
}

/// The `STYLECHANGE` of a change from `old` to `new`: weight, width, type
/// and style, new and old, with the masks of the bits the dialog sets.
pub fn style_change(new: &FontChoice, old: &FontChoice) -> [u8; STYLECHANGE_SIZE] {
    let weight = |c: &FontChoice| if c.bold { FWEIGHT_BOLD } else { FWEIGHT_NORMAL };
    let ftype = |c: &FontChoice| if c.italic { FTYPE_ITALIC } else { 0 };
    let style_mask = (EMPHASIS | FATTR_SEL_BOLD | FATTR_SEL_ITALIC) as u32;
    let mut b = [0u8; STYLECHANGE_SIZE];
    for (i, v) in [weight(new), weight(old), FWIDTH_NORMAL, FWIDTH_NORMAL].into_iter().enumerate() {
        b[2 * i..2 * i + 2].copy_from_slice(&v.to_le_bytes());
    }
    let longs = [ftype(new), ftype(old), FTYPE_ITALIC, FTYPE_ITALIC,
                 new.selection() as u32, old.selection() as u32, style_mask, style_mask];
    for (i, v) in longs.into_iter().enumerate() {
        b[8 + 4 * i..12 + 4 * i].copy_from_slice(&v.to_le_bytes());
    }
    b
}

/// The `FNTM_*CHANGED` notifications of a change from `old` to `new`.
pub fn change_notifications(old: &FontChoice, new: &FontChoice) -> Vec<StdSend> {
    let mut out = Vec::new();
    if new.family != old.family {
        out.push(StdSend {
            msg: FNTM_FACENAMECHANGED, mp1: StdArg::Field(family_name(new.family), FACESIZE),
            mp2: StdArg::Value(0), tag: StdTag::FontName(family_name(new.family)),
        });
    }
    if new.points != old.points {
        out.push(StdSend {
            msg: FNTM_POINTSIZECHANGED, mp1: StdArg::Field(new.points.to_string(), FACESIZE),
            mp2: StdArg::Value(new.points << 16), tag: StdTag::FontSize(new.points.to_string()),
        });
    }
    if (new.bold, new.italic, new.emphasis) != (old.bold, old.italic, old.emphasis) {
        out.push(StdSend {
            msg: FNTM_STYLECHANGED, mp1: StdArg::Block(style_change(new, old).to_vec()),
            mp2: StdArg::Value(0), tag: StdTag::Notify,
        });
    }
    out
}

/// RGB of the sample's colours `clrFore` / `clrBack` (`CLR_*` indices or
/// RGB); black on white when they would be the same.
pub fn sample_colors(fore: u32, back: u32) -> (u32, u32) {
    let (f, b) = asked_colors(fore, back);
    if f == b { (0x000000, 0xFF_FFFF) } else { (f, b) }
}

/// The colours `clrFore` and `clrBack` stand for, alike or not.
fn asked_colors(fore: u32, back: u32) -> (u32, u32) {
    // CLR_NOINDEX leaves the foreground "as is" (FONTDLG.clrFore, with
    // FNTS_OWNERDRAWPREVIEW): the default text colour.
    let fore = if fore as i32 == CLR_NOINDEX { CLR_DEFAULT as u32 } else { fore };
    (super::pm_types::default_color(fore), super::pm_types::default_color(back))
}

impl super::pm_types::WindowManager {
    /// The sample of font dialog `dialog`; `None` for any other window.
    pub(super) fn font_sample(&self, dialog: u32) -> Option<u32> {
        self.std_dialogs.font(dialog)?;
        self.find_child_by_id(dialog, DID_SAMPLE)
    }

    /// The sample of font dialog `dialog` when desktop point `pos` is over
    /// it.
    pub(super) fn font_sample_at(&self, dialog: u32, pos: (i32, i32)) -> Option<u32> {
        let sample = self.font_sample(dialog)?;
        let (lx, ly) = self.pointer_local(dialog, pos.0, pos.1);
        let (sx, sy) = self.frame_surface_point(dialog, lx, ly);
        let (x, y, cx, cy) = self.get_abs_rect_in_frame(sample);
        (sx >= x && sx < x + cx && sy >= y && sy < y + cy).then_some(sample)
    }
}

impl Loader {
    /// WinFontDlg(hwndP, hwndO, pfntd): open the font dialog. Modal:
    /// TRUE when it has ended (the outcome in `lReturn`); modeless
    /// (`FNTS_MODELESS`): the dialog's handle; NULLHANDLE with `lSRC` set on
    /// an error.
    pub(crate) fn win_font_dlg(&self, tid: u32, hwnd_p: u32, hwnd_o: u32, pfntd: u32) -> ApiResult {
        // check only: keeps the error order; one destroyed since is taken
        // as none under the lock the dialog is made under.
        if !self.pm_check_hwnd(tid, hwnd_p, true) || !self.pm_check_hwnd(tid, hwnd_o, true) { return ApiResult::Normal(0); }
        if !(self.is_we() && pfntd != 0) { return self.win_font_dlg_at(tid, hwnd_p, hwnd_o, pfntd, None); }
        // A WE program's FONTDLG (round six W2), as WinFileDlg's FILEDLG.
        use super::we_exec::WideStruct;
        if !self.output_ok_at(self.alias_ptr(pfntd), WideStruct::FontDlg.size64() as usize) {
            return self.pm_fail(tid, PMERR_INVALID_PARAMETERS);
        }
        let Some(copy) = self.we_narrow_copy(WideStruct::FontDlg, pfntd) else {
            return self.pm_fail(tid, PMERR_INVALID_PARAMETERS);
        };
        let r = self.win_font_dlg_at(tid, hwnd_p, hwnd_o, copy, Some(pfntd));
        if !self.shared.window_mgr.lock_or_recover().std_dialogs.holds_copy(copy) {
            self.we_widen_from(WideStruct::FontDlg, pfntd, copy);
            self.we_free_copy(copy);
        }
        r
    }

    /// [`Self::win_font_dlg`] on the 32-bit `FONTDLG` at `pfntd`, a WE
    /// program's own at `program`.
    fn win_font_dlg_at(&self, tid: u32, hwnd_p: u32, hwnd_o: u32, pfntd: u32, program: Option<u32>) -> ApiResult {
        let Some(fd) = self.guest_read_bytes(pfntd, FONTDLG_SIZE).filter(|_| pfntd != 0)
            .as_deref().and_then(parse_fontdlg) else {
            return self.pm_fail(tid, PMERR_INVALID_PARAMETERS);
        };
        // The dialog writes its outcome there, now or when it ends:
        // checked first (ADR-0193 rule 6), then written with `write_out`.
        if !self.guest_output_ok(pfntd, FONTDLG_SIZE) {
            return self.pm_fail(tid, PMERR_INVALID_PARAMETERS);
        }
        let fail = |code: u32| {
            self.write_out::<u32>(pfntd.wrapping_add(FN_LSRC), code);
            ApiResult::Normal(0)
        };
        if (fd.cb_size as usize) < FONTDLG_SIZE {
            return fail(FNTS_ERR_INVALID_VERSION);
        }
        let Some(hmq) = self.shared.window_mgr.lock_or_recover().thread_queue(tid) else {
            return fail(FNTS_ERR_INVALID_DIALOG);
        };
        let cp = self.thread_codepage(tid);
        let read = |p: u32| (p != 0).then(|| self.std_string(p, cp));
        let offered = families(fd.fl);
        let points = fd.fx_point_size >> 16;
        let choice = if fd.fl & FNTS_INITFROMFATTRS != 0 {
            let face = super::codepage::cp_decode(&fd.fa_facename, cp);
            initial_choice(&face, fd.fa_selection, points, &offered)
        } else {
            initial_choice(&read(fd.psz_familyname).unwrap_or_default(), fd.fl_style as u16, points, &offered)
        };
        let sizes = parse_sizes(read(fd.psz_pt_size_list).as_deref());
        let title = read(fd.psz_title).unwrap_or_else(|| texts::FONT_TITLE.shown().to_string());
        let preview = read(fd.psz_preview).filter(|p| !p.is_empty()).unwrap_or_else(|| DEFAULT_PREVIEW.to_string());
        let modeless = fd.fl & FNTS_MODELESS != 0;

        let hwnd = if fd.fl & FNTS_CUSTOM != 0 {
            let Some(h) = self.std_custom_dialog(tid, hwnd_p, hwnd_o, fd.pfn_dlg_proc, fd.hmod, fd.dlg_id as u32)
            else { return fail(FNTS_ERR_DIALOG_LOAD_ERROR) };
            self.std_center_custom(h, hwnd_p, fd.fl & FNTS_CENTER != 0);
            if fd.psz_title != 0 && let Some(w) = self.shared.window_mgr.lock_or_recover().get_window_mut(h) {
                w.text = title;
            }
            h
        } else {
            let (size, controls) = layout(fd.fl);
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let area = parent_area(&wm, hwnd_p);
            let pos = place(fd.fl & FNTS_CENTER != 0, area, (fd.x as i32, fd.y as i32), size);
            let h = create_std_dialog(&mut wm, hmq, hwnd_o, fd.pfn_dlg_proc, &title, pos, size, &controls);
            if let Some(w) = wm.get_window_mut(h) { w.id = DID_FONT_DIALOG; }
            h
        };
        let state = FontDlgState {
            pfontdlg: pfntd, program, fl: fd.fl, cp, families: offered.clone(), styles: (0..STYLES.len()).collect(),
            sizes: sizes.clone(), choice,
            initial: choice, colors: SampleColors::new(fd.clr_fore, fd.clr_back),
            written_clr: (fd.clr_fore, fd.clr_back),
            initial_colors: SampleColors::new(fd.clr_fore, fd.clr_back), committed: false, modeless,
            mask: fd.fl_style_mask as u16 & EMPHASIS, initial_mask: fd.fl_style_mask as u16 & EMPHASIS,
        };
        self.shared.window_mgr.lock_or_recover().std_dialogs.insert(hwnd, StdDialog::Font(Box::new(state)));

        self.std_set_list(hwnd, DID_NAME, offered.iter().map(|&f| family_name(f).to_string()).collect());
        self.std_set_list(hwnd, DID_STYLE, SHOWN_STYLES.iter().map(|s| s.shown().to_string()).collect());
        self.std_set_list(hwnd, DID_SIZE, sizes.iter().map(u32::to_string).collect());
        if fd.pfn_dlg_proc != 0 {
            // The dialog procedure filters the lists (FNTM_FILTERLIST).
            let default_sizes = fd.psz_pt_size_list == 0;
            let mut wm = self.shared.window_mgr.lock_or_recover();
            // mp2: MPFROM2SHORT(the field, the font type), as the PM
            // Reference gives it (code review: it was the list's DID_*).
            let mut filter = |id: u32, text: String, field: u32, fnti: u32| wm.std_dialogs.queue(hwnd, StdSend {
                msg: FNTM_FILTERLIST, mp1: StdArg::Text(text.clone()), mp2: StdArg::Value(field | (fnti << 16)),
                tag: StdTag::FontFilter { id, text },
            });
            for &f in &offered {
                let pitch = if f.fixed() { FNTI_FIXEDWIDTHFONT } else { FNTI_PROPORTIONALFONT };
                filter(DID_NAME, family_name(f), FNTI_FAMILYNAME, FNTI_VECTORFONT | pitch);
            }
            // Warpine's styles are faces of their own, never synthesized.
            for style in STYLES {
                filter(DID_STYLE, style.to_string(), FNTI_STYLENAME, FNTI_VECTORFONT);
            }
            for p in &sizes {
                let list = if default_sizes { FNTI_DEFAULTLIST } else { 0 };
                filter(DID_SIZE, p.to_string(), FNTI_POINTSIZE, list);
            }
        }
        self.std_set_item_text(hwnd, DID_SAMPLE, &preview);
        self.font_dlg_show(hwnd, &choice);
        let focus = {
            let wm = self.shared.window_mgr.lock_or_recover();
            wm.find_child_by_id(hwnd, DID_NAME).map_or(0, |h| wm.focus_window_for(wm.text_window(h)))
        };
        // The program's own structure in QWL_USER and WM_INITDLG.
        self.std_dialog_start(hwnd, hmq, focus, program.unwrap_or(pfntd), modeless, fd.pfn_dlg_proc)
    }

    /// Show `choice` in the controls and the sample.
    fn font_dlg_show(&self, hwnd: u32, choice: &FontChoice) {
        let Some(s) = self.shared.window_mgr.lock_or_recover().std_dialogs.font(hwnd).cloned() else { return };
        if let Some(i) = s.families.iter().position(|&f| f == choice.family) {
            self.std_select_item(hwnd, DID_NAME, i);
        }
        if let Some(i) = s.styles.iter().position(|&st| st == usize::from(choice.bold) * 2 + usize::from(choice.italic)) {
            self.std_select_item(hwnd, DID_STYLE, i);
        }
        match s.sizes.iter().position(|&p| p == choice.points) {
            Some(i) => self.std_select_item(hwnd, DID_SIZE, i),
            None => self.std_set_item_text(hwnd, DID_SIZE, &choice.points.to_string()),
        }
        for (id, bit) in [(DID_OUTLINE, FATTR_SEL_OUTLINE), (DID_UNDERSCORE, FATTR_SEL_UNDERSCORE),
                          (DID_STRIKEOUT, FATTR_SEL_STRIKEOUT)] {
            let h = self.shared.window_mgr.lock_or_recover().find_child_by_id(hwnd, id);
            // A three-state box the mask leaves out: indeterminate.
            let state = if s.three_state() && s.mask & bit == 0 { CHECK_INDETERMINATE } else { u32::from(choice.emphasis & bit != 0) };
            if let Some(h) = h {
                self.dispatch_builtin_control(h, BM_SETCHECK, state, 0);
            }
        }
        self.font_dlg_preview(hwnd);
    }

    /// Draw the sample in the chosen font.
    fn font_dlg_preview(&self, hwnd: u32) {
        let sample = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let Some((choice, (fore, back))) = wm.std_dialogs.font(hwnd).map(|s| (s.choice, s.colors.rgb)) else { return };
            let Some(h) = wm.find_child_by_id(hwnd, DID_SAMPLE) else { return };
            let Some(w) = wm.get_window_mut(h) else { return };
            w.pres_params.set(PP_FONTNAMESIZE, &choice.pres_param());
            w.pres_params.set(PP_FOREGROUNDCOLOR, &fore.to_le_bytes());
            w.pres_params.set(PP_BACKGROUNDCOLOR, &back.to_le_bytes());
            h
        };
        self.repaint_control(sample);
    }

    /// The sample static `sample` was drawn: in a dialog with
    /// `FNTS_OWNERDRAWPREVIEW` its owner is asked to draw it
    /// (`WM_DRAWITEM`, the PM Reference's font dialog page), its TRUE
    /// keeping its drawing.
    pub(super) fn font_dlg_sample_drawn(&self, sample: u32) {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let Some(w) = wm.get_window(sample) else { return };
        if w.id != DID_SAMPLE { return; }
        let dialog = w.parent;
        if !wm.std_dialogs.font(dialog).is_some_and(FontDlgState::three_state) { return; }
        wm.queue_owner_call(super::pm_owner::OwnerCall { control: sample, kind: super::pm_owner::OwnerCallKind::FontPreview });
    }

    /// The owner call for the sample `sample` of a font dialog: `WM_DRAWITEM`
    /// to the dialog's owner, mp1 `DID_SAMPLE`, an `OWNERITEM` with the
    /// sample, a presentation space and the sample's rectangle (the other
    /// fields reserved: 0).
    pub(super) fn font_preview_setup(&self, sample: u32) -> super::pm_owner::OwnerSetup {
        use super::pm_owner::OwnerSetup;
        let (owner, wnd_proc, cx, cy) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let Some(w) = wm.get_window(sample) else { return OwnerSetup::Skip };
            let owner = wm.get_window(w.parent).map_or(0, |d| d.owner);
            let wnd_proc = wm.get_window(owner).map_or(0, |o| o.pfn_wp);
            (owner, wnd_proc, w.cx, w.cy)
        };
        if wnd_proc == 0 { return OwnerSetup::Skip; }
        let hps = self.owner_ps(sample);
        OwnerSetup::Call { wnd_proc, owner, msg: WM_DRAWITEM, mp1: DID_SAMPLE, mp2: 0,
                           block: self.owner_item([sample, hps, 0, 0, 0, 0, 0, 0, cx as u32, cy as u32, 0], 0), hps }
    }

    /// Change the choice with `f` and show it; a dialog procedure is told
    /// what changed (`FNTM_*CHANGED`).
    fn font_dlg_change(&self, hwnd: u32, f: impl FnOnce(&mut FontChoice)) {
        let changed = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let has_proc = wm.get_window(hwnd).is_some_and(|w| w.pfn_wp != 0);
            let Some(s) = wm.std_dialogs.font_mut(hwnd) else { return };
            let before = s.choice;
            f(&mut s.choice);
            let after = s.choice;
            if has_proc {
                for send in change_notifications(&before, &after) {
                    wm.std_dialogs.queue(hwnd, send);
                }
                // FNTM_UPDATEPREVIEW (mp1 the sample static) before the
                // sample is drawn again.
                let sample = wm.find_child_by_id(hwnd, DID_SAMPLE).unwrap_or(0);
                if after != before && sample != 0 {
                    wm.std_dialogs.queue(hwnd, StdSend {
                        msg: FNTM_UPDATEPREVIEW, mp1: StdArg::Value(sample), mp2: StdArg::Value(0), tag: StdTag::Notify,
                    });
                }
            }
            after != before
        };
        if changed {
            self.font_dlg_preview(hwnd);
        }
    }

    /// The dialog procedure changed the family's name or the size it was
    /// told of to `now`: that is the choice, when it is one the dialog has
    /// (the procedure's way to limit what the user picks).
    pub(super) fn font_dlg_corrected(&self, hwnd: u32, family: bool, now: &str) {
        let choice = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let Some(s) = wm.std_dialogs.font_mut(hwnd) else { return };
            if family {
                let Some(&f) = s.families.iter().find(|&&f| family_name(f).eq_ignore_ascii_case(now)) else { return };
                s.choice.family = f;
            } else {
                let Some(points) = parse_points(now) else { return };
                s.choice.points = points;
            }
            s.choice
        };
        self.font_dlg_show(hwnd, &choice);
    }

    /// The font dialog whose sample `hwnd` is.
    pub(super) fn font_sample_dialog(&self, hwnd: u32) -> Option<u32> {
        let wm = self.shared.window_mgr.lock_or_recover();
        let w = wm.get_window(hwnd).filter(|w| w.id == DID_SAMPLE)?;
        wm.std_dialogs.font(w.parent).map(|_| w.parent)
    }

    /// The user gave the sample of font dialog `hwnd` a palette's `item`,
    /// for its text with `foreground`: the messages for the dialog procedure
    /// are queued, and a message posted to the dialog has them sent
    /// ([`Self::std_flush`]). Whether it was a colour.
    pub(super) fn font_dlg_color(&self, hwnd: u32, item: &PaletteItem, foreground: bool) -> bool {
        let rgb = match item {
            PaletteItem::Color(rgb) => Some(*rgb),
            PaletteItem::Default { wallpaper: false } => None,
            _ => return false,
        };
        {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let has_proc = wm.get_window(hwnd).is_some_and(|w| w.pfn_wp != 0);
            let sample = wm.find_child_by_id(hwnd, DID_SAMPLE).unwrap_or(0);
            let Some(s) = wm.std_dialogs.font_mut(hwnd) else { return false };
            let mut after = s.colors;
            after.pick(foreground, rgb, &s.initial_colors);
            if after.rgb == s.colors.rgb { return true; }
            s.colors = after;
            let (clr, whose) = if foreground { (after.clr.0, CLRC_FOREGROUND) } else { (after.clr.1, CLRC_BACKGROUND) };
            if has_proc {
                for (msg, mp1, mp2) in [(FNTM_COLORCHANGED, clr, whose), (FNTM_UPDATEPREVIEW, sample, 0)] {
                    wm.std_dialogs.queue(hwnd, StdSend {
                        msg, mp1: StdArg::Value(mp1), mp2: StdArg::Value(mp2), tag: StdTag::Notify,
                    });
                }
                // The next message sends them: a drop's step of a call
                // chain cannot start a chain of its own.
                drop(wm);
                self.post_to_window(hwnd, WM_NULL, 0, 0);
            }
        }
        self.font_dlg_preview(hwnd);
        true
    }

    /// The dialog procedure refused `items` (`FNTM_FILTERLIST`): take them
    /// out of their lists (families from `DID_NAME`, sizes from
    /// `DID_SIZE`); a refused chosen family gives way to the first left.
    pub(super) fn font_dlg_drop_items(&self, hwnd: u32, items: &[(u32, String)]) {
        let refused = |id: u32, t: &str| items.iter().any(|(i, x)| *i == id && x == t);
        let choice = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let Some(s) = wm.std_dialogs.font_mut(hwnd) else { return };
            let families: Vec<FontFamily> = s.families.iter().copied()
                .filter(|&f| !refused(DID_NAME, &family_name(f))).collect();
            // A list may not end up empty (unverified: what PM does).
            if !families.is_empty() {
                s.families = families;
            }
            let styles: Vec<usize> = s.styles.iter().copied().filter(|&i| !refused(DID_STYLE, STYLES[i])).collect();
            if !styles.is_empty() {
                s.styles = styles;
            }
            s.sizes.retain(|p| !refused(DID_SIZE, &p.to_string()));
            if !s.families.contains(&s.choice.family) {
                s.choice.family = s.families[0];
            }
            // A refused chosen style gives way to the first left too.
            if !s.styles.contains(&(usize::from(s.choice.bold) * 2 + usize::from(s.choice.italic))) {
                let first = s.styles[0];
                (s.choice.bold, s.choice.italic) = (first >= 2, first % 2 == 1);
            }
            (s.choice, s.families.clone(), s.styles.clone(), s.sizes.clone())
        };
        let (choice, families, styles, sizes) = choice;
        self.std_set_list(hwnd, DID_NAME, families.iter().map(|&f| family_name(f).to_string()).collect());
        self.std_set_list(hwnd, DID_STYLE, styles.iter().map(|&i| SHOWN_STYLES[i].shown().to_string()).collect());
        self.std_set_list(hwnd, DID_SIZE, sizes.iter().map(u32::to_string).collect());
        self.font_dlg_show(hwnd, &choice);
    }

    /// `WinDefFontDlgProc` (and the messages of a font dialog without a
    /// dialog procedure): the font dialog's default processing, then the
    /// messages it has for the dialog procedure (`FNTM_*`).
    pub(crate) fn font_dlg_message(&self, hwnd: u32, msg: u32, mp1: u32, mp2: u32) -> ApiResult {
        let result = self.font_dlg_default(hwnd, msg, mp1, mp2);
        self.std_flush(hwnd, result)
    }

    /// The font dialog's default processing of one message.
    fn font_dlg_default(&self, hwnd: u32, msg: u32, mp1: u32, mp2: u32) -> ApiResult {
        let state = self.shared.window_mgr.lock_or_recover().std_dialogs.font(hwnd).cloned();
        let Some(s) = state else { return self.def_dlg_proc(hwnd, msg, mp1, mp2) };
        match msg {
            WM_CONTROL => {
                let (id, code) = (mp1 & 0xFFFF, mp1 >> 16);
                let picked = || self.std_selected(hwnd, id).into_iter().next().map(|x| x.0);
                match (id, code) {
                    (DID_NAME, CBN_LBSELECT) => {
                        if let Some(&fam) = picked().and_then(|i| s.families.get(i)) {
                            self.font_dlg_change(hwnd, |c| c.family = fam);
                        }
                    }
                    (DID_STYLE, CBN_LBSELECT) => {
                        if let Some(&i) = picked().and_then(|i| s.styles.get(i)) {
                            self.font_dlg_change(hwnd, |c| (c.bold, c.italic) = (i >= 2, i % 2 == 1));
                        }
                    }
                    (DID_SIZE, CBN_LBSELECT | CBN_EFCHANGE) => {
                        if let Some(p) = parse_points(&self.std_item_text(hwnd, DID_SIZE)) {
                            self.font_dlg_change(hwnd, |c| c.points = p);
                        }
                    }
                    (DID_OUTLINE | DID_UNDERSCORE | DID_STRIKEOUT, BN_CLICKED) => {
                        let bit = match id {
                            DID_OUTLINE => FATTR_SEL_OUTLINE,
                            DID_UNDERSCORE => FATTR_SEL_UNDERSCORE,
                            _ => FATTR_SEL_STRIKEOUT,
                        };
                        let state = self.std_check_state(hwnd, id);
                        // Indeterminate: the attribute is left as it is
                        // (out of flStyleMask).
                        if let Some(st) = self.shared.window_mgr.lock_or_recover().std_dialogs.font_mut(hwnd) {
                            if state == CHECK_INDETERMINATE { st.mask &= !bit } else { st.mask |= bit }
                        }
                        let on = state == CHECK_ON;
                        self.font_dlg_change(hwnd, |c| if on { c.emphasis |= bit } else { c.emphasis &= !bit });
                    }
                    _ => {}
                }
                ApiResult::Normal(0)
            }
            WM_COMMAND => {
                match mp1 & 0xFFFF {
                    DID_OK => self.dismiss_dialog(hwnd, DID_OK),
                    DID_CANCEL => self.dismiss_dialog(hwnd, DID_CANCEL),
                    DID_RESET_BUTTON => {
                        if let Some(st) = self.shared.window_mgr.lock_or_recover().std_dialogs.font_mut(hwnd) {
                            st.choice = st.initial;
                            st.mask = st.initial_mask;
                            st.colors = st.initial_colors;
                        }
                        self.font_dlg_show(hwnd, &s.initial);
                    }
                    // TODO(unverified): what PM writes and sends for Apply.
                    DID_APPLY_BUTTON => self.font_dlg_write(hwnd, &s, DID_APPLY_BUTTON),
                    _ => return self.def_dlg_proc(hwnd, msg, mp1, mp2),
                }
                ApiResult::Normal(0)
            }
            WM_CLOSE => {
                self.dismiss_dialog(hwnd, DID_CANCEL);
                ApiResult::Normal(0)
            }
            // Every family and size is listed; the notifications need
            // nothing.
            FNTM_FILTERLIST => ApiResult::Normal(1),
            FNTM_FACENAMECHANGED | FNTM_POINTSIZECHANGED | FNTM_STYLECHANGED | FNTM_COLORCHANGED
            | FNTM_UPDATEPREVIEW => ApiResult::Normal(0),
            _ => self.def_dlg_proc(hwnd, msg, mp1, mp2),
        }
    }

    /// The dialog is being dismissed with `result`: write the `FONTDLG` back.
    pub(super) fn font_dlg_commit(&self, hwnd: u32, result: u32) {
        let s = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let Some(st) = wm.std_dialogs.font_mut(hwnd) else { return };
            st.committed = true;
            st.clone()
        };
        self.font_dlg_write(hwnd, &s, result);
        if s.modeless {
            self.std_hide_modeless(hwnd, CMDSRC_FONTDLG);
        }
    }

    /// Write `lReturn` = `result`, `lSRC` and, unless cancelled, the choice
    /// (into the `FONTDLG` `win_font_dlg` checked when the dialog opened).
    fn font_dlg_write(&self, hwnd: u32, s: &FontDlgState, result: u32) {
        self.font_dlg_write_copy(s, result);
        if result != DID_CANCEL && let Some(st) = self.shared.window_mgr.lock_or_recover().std_dialogs.font_mut(hwnd) {
            st.written_clr = s.colors.clr;
        }
        // A WE program's FONTDLG given what the copy now holds (round six W2).
        if let Some(prog) = s.program {
            self.we_widen_from(super::we_exec::WideStruct::FontDlg, prog, s.pfontdlg);
        }
    }

    fn font_dlg_write_copy(&self, s: &FontDlgState, result: u32) {
        let p = s.pfontdlg;
        self.write_out::<u32>(p.wrapping_add(FN_LRETURN), result);
        self.write_out::<u32>(p.wrapping_add(FN_LSRC), FNTS_SUCCESSFUL);
        if result == DID_CANCEL {
            return;
        }
        let Some(fd) = self.guest_read_bytes(p, FONTDLG_SIZE).as_deref().and_then(parse_fontdlg) else { return };
        let c = s.choice;
        if fd.psz_familyname != 0 && fd.family_buf_len > 0 {
            self.std_write_string(fd.psz_familyname, fd.family_buf_len as usize, &family_name(c.family), s.cp);
        }
        let m = font::metrics(c.spec());
        self.write_out::<u32>(p.wrapping_add(FN_FX_POINT_SIZE as u32), c.points << 16);
        self.write_out::<u32>(p.wrapping_add(FN_FL_STYLE as u32), c.selection() as u32);
        if s.three_state() {
            // The bits the user chose: the style list's always, the
            // emphasis the check boxes not left indeterminate.
            let mask = u32::from(s.mask) | u32::from(FATTR_SEL_BOLD | FATTR_SEL_ITALIC);
            self.write_out::<u32>(p.wrapping_add(FN_FL_STYLE_MASK), mask);
        }
        self.write_out::<u32>(p.wrapping_add(FN_FL_TYPE), if c.italic { FTYPE_ITALIC } else { 0 });
        // Only a colour the user changed: the program may choose colours of
        // its own and keep them there while the dialog is up.
        if s.colors.clr.0 != s.written_clr.0 { self.write_out::<u32>(p.wrapping_add(FN_CLR_FORE as u32), s.colors.clr.0); }
        if s.colors.clr.1 != s.written_clr.1 { self.write_out::<u32>(p.wrapping_add(FN_CLR_BACK as u32), s.colors.clr.1); }
        self.write_out::<u32>(p.wrapping_add(FN_FL_FLAGS), FNTF_SCREENFONTSELECTED);
        self.write_out::<i32>(p.wrapping_add(FN_LEM_HEIGHT), m.line_height);
        self.write_out::<i32>(p.wrapping_add(FN_LX_HEIGHT), m.x_height);
        self.write_out::<i32>(p.wrapping_add(FN_LEXTERNAL_LEADING), 0);
        self.write_out::<i16>(p.wrapping_add(FN_SNOMINAL_POINT_SIZE), (c.points * 10) as i16);
        self.write_out::<u16>(p.wrapping_add(FN_US_WEIGHT), if c.bold { FWEIGHT_BOLD } else { FWEIGHT_NORMAL });
        self.write_out::<u16>(p.wrapping_add(FN_US_WIDTH), FWIDTH_NORMAL);
        let codepage = self.guest_read::<u16>(p.wrapping_add((FN_FATTRS + FA_CODEPAGE) as u32)).unwrap_or(0);
        self.write_out_bytes(p.wrapping_add(FN_FATTRS as u32), &fattrs_for(&c, codepage));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_samples_font_carries_underscore_and_strikeout() {
        let mut c = FontChoice { family: FontFamily::Sans, bold: true, italic: false, emphasis: 0, points: 12 };
        assert_eq!(c.pres_param(), b"12.IBM Plex Sans Bold\0");
        c.emphasis = FATTR_SEL_UNDERSCORE | FATTR_SEL_STRIKEOUT | FATTR_SEL_OUTLINE;
        assert_eq!(c.pres_param(), b"12.IBM Plex Sans Bold.Underscore.Strikeout\0");
        assert!(c.spec().bold, "still the bold face");
    }

    #[test]
    fn families_follow_the_filters() {
        assert_eq!(families(0), [FontFamily::Mono, FontFamily::Sans, FontFamily::Serif]);
        assert_eq!(families(FNTS_FIXEDWIDTHONLY), [FontFamily::Mono]);
        assert_eq!(families(FNTS_PROPORTIONALONLY), [FontFamily::Sans, FontFamily::Serif]);
        assert_eq!(families(FNTS_FIXEDWIDTHONLY | FNTS_PROPORTIONALONLY), families(0), "a dialog without a family ended the program");
        assert_eq!(family_name(FontFamily::Serif), "IBM Plex Serif");
    }

    #[test]
    fn sizes_are_parsed_and_bounded() {
        assert_eq!(parse_sizes(Some("12 8 10 8")), [8, 10, 12]);
        assert_eq!(parse_sizes(Some("9, 10.5; 0 999 x")), [9, 10]);
        assert_eq!(parse_sizes(None), DEFAULT_SIZES);
        assert_eq!(parse_sizes(Some("  ")), DEFAULT_SIZES);
        assert_eq!(parse_points(" 14 "), Some(14));
        assert_eq!(parse_points("0"), None);
        assert_eq!(parse_points(&(MAX_FONT_POINTS + 1).to_string()), None);
        let many = (1..200).map(|n| (n % 100 + 1).to_string()).collect::<Vec<_>>().join(" ");
        assert!(parse_sizes(Some(&many)).len() <= MAX_SIZES);
    }

    #[test]
    fn the_initial_choice_maps_face_names() {
        let all = families(0);
        let c = initial_choice("Times New Roman", FATTR_SEL_BOLD | FATTR_SEL_UNDERSCORE, 14, &all);
        assert_eq!(c, FontChoice { family: FontFamily::Serif, bold: true, italic: false,
                                   emphasis: FATTR_SEL_UNDERSCORE, points: 14 });
        let c = initial_choice("Courier Italic", 0, 0, &all);
        assert_eq!((c.family, c.italic, c.points), (FontFamily::Mono, true, DEFAULT_POINTS));
        let c = initial_choice("IBM Plex Sans", 0, 500, &all);
        assert_eq!((c.family, c.points), (FontFamily::Sans, DEFAULT_POINTS), "out of range");
        let c = initial_choice("Helvetica", 0, 12, &families(FNTS_FIXEDWIDTHONLY));
        assert_eq!(c.family, FontFamily::Mono, "a family not offered falls to the first offered");
    }

    #[test]
    fn a_choice_names_its_face_and_selection() {
        let c = FontChoice { family: FontFamily::Serif, bold: true, italic: true,
                             emphasis: FATTR_SEL_STRIKEOUT, points: 12 };
        assert_eq!(c.face(), "IBM Plex Serif Bold Italic");
        assert_eq!(c.selection(), FATTR_SEL_BOLD | FATTR_SEL_ITALIC | FATTR_SEL_STRIKEOUT);
        assert_eq!(c.pres_param(), b"12.IBM Plex Serif Bold Italic.Strikeout\0");
        let spec = c.spec();
        assert_eq!((spec.family, spec.bold, spec.italic), (FontFamily::Serif, true, true));
        let plain = FontChoice { bold: false, italic: false, emphasis: 0, ..c };
        assert_eq!(plain.face(), "IBM Plex Serif");
        assert!(c.spec().px > plain.spec().px / 2, "same size");
    }

    /// MLM_SETFONT's FATTRS read back as the choice that wrote it, and a
    /// PP_FONTNAMESIZE value as its choice.
    #[test]
    fn fattrs_and_font_names_give_their_choice() {
        let c = FontChoice { family: FontFamily::Mono, bold: true, italic: false,
                             emphasis: FATTR_SEL_UNDERSCORE, points: 14 };
        assert_eq!(choice_from_fattrs(&fattrs_for(&c, 437)), c);
        let mut zero = fattrs_for(&c, 437);
        zero[FA_MAX_BASELINE_EXT..FA_MAX_BASELINE_EXT + 4].fill(0);
        assert_eq!(choice_from_fattrs(&zero).points, DEFAULT_POINTS);
        assert_eq!(choice_from_pres_param(&c.pres_param()), Some(c));
        assert_eq!(choice_from_pres_param(b"Courier\0"), None);
        assert_eq!(system_choice().family, FontFamily::Sans);
    }

    #[test]
    fn fattrs_select_the_choice_again() {
        let c = FontChoice { family: FontFamily::Mono, bold: true, italic: false, emphasis: 0, points: 20 };
        let b = fattrs_for(&c, 850);
        assert_eq!(u16::from_le_bytes([b[0], b[1]]), FATTRS_SIZE as u16);
        assert_eq!(u16::from_le_bytes([b[2], b[3]]), FATTR_SEL_BOLD);
        assert_eq!(&b[8..8 + 18], b"IBM Plex Mono Bold");
        assert_eq!(b[8 + 18], 0);
        assert_eq!(u16::from_le_bytes([b[42], b[43]]), 850);
        let ext = i32::from_le_bytes(b[44..48].try_into().unwrap());
        assert_eq!(ext, font::metrics(c.spec()).line_height);
        assert!(i32::from_le_bytes(b[48..52].try_into().unwrap()) > 0);
        assert_eq!(u16::from_le_bytes([b[54], b[55]]), FATTR_FONTUSE_OUTLINE);
        // GPI reads the face back as the same family and style.
        let back = FontSpec::from_facename("IBM Plex Mono Bold", false, false, 0);
        assert_eq!((back.family, back.bold), (FontFamily::Mono, true));
    }

    #[test]
    fn fontdlg_is_parsed_at_the_header_offsets() {
        let mut b = vec![0u8; FONTDLG_SIZE];
        b[0..4].copy_from_slice(&(FONTDLG_SIZE as u32).to_le_bytes());
        b[28..32].copy_from_slice(&0x5000u32.to_le_bytes());
        b[32..36].copy_from_slice(&(12u32 << 16).to_le_bytes());
        b[36..40].copy_from_slice(&(FNTS_CENTER | FNTS_INITFROMFATTRS).to_le_bytes());
        b[52..56].copy_from_slice(&(FATTR_SEL_BOLD as u32).to_le_bytes());
        b[60..64].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        b[96 + 2..96 + 4].copy_from_slice(&FATTR_SEL_ITALIC.to_le_bytes());
        b[96 + 8..96 + 15].copy_from_slice(b"Courier");
        b[162..164].copy_from_slice(&400u16.to_le_bytes());
        b[164..166].copy_from_slice(&64u16.to_le_bytes());
        let f = parse_fontdlg(&b).unwrap();
        assert_eq!((f.cb_size, f.psz_familyname, f.fx_point_size >> 16), (168, 0x5000, 12));
        assert_eq!((f.fl, f.fl_style), (FNTS_CENTER | FNTS_INITFROMFATTRS, FATTR_SEL_BOLD as u32));
        assert_eq!((f.clr_fore, f.fa_selection), (0xFFFF_FFFF, FATTR_SEL_ITALIC));
        assert_eq!(f.fa_facename, b"Courier");
        assert_eq!((f.dlg_id, f.family_buf_len), (400, 64));
        assert!(parse_fontdlg(&b[..FONTDLG_SIZE - 1]).is_none());
    }

    #[test]
    fn the_layout_has_the_standard_controls() {
        let ((cx, cy), v) = layout(FNTS_RESETBUTTON | FNTS_APPLYBUTTON | FNTS_HELPBUTTON);
        for id in [DID_NAME, DID_STYLE, DID_SIZE, DID_SAMPLE, DID_OUTLINE, DID_UNDERSCORE, DID_STRIKEOUT,
                   DID_OK, DID_CANCEL, DID_RESET_BUTTON, DID_APPLY_BUTTON, DID_HELP_BUTTON,
                   DID_SAMPLE_GROUPBOX, DID_EMPHASIS_GROUPBOX] {
            assert!(v.iter().any(|c| c.id == id), "control {id}");
        }
        assert_eq!(v[1].id, DID_NAME, "the name list first in tab order");
        for c in &v {
            let (x, y, w, h) = c.rect;
            assert!(x >= CHROME_BORDER_W && x + w <= cx - CHROME_BORDER_W, "{c:?}");
            assert!(y >= CHROME_BORDER_W && y + h <= cy - chrome_title_height(), "{c:?}");
        }
        let (_, plain) = layout(0);
        assert!(!plain.iter().any(|c| c.id == DID_RESET_BUTTON || c.id == DID_HELP_BUTTON));
        let size = plain.iter().find(|c| c.id == DID_SIZE).unwrap();
        assert_eq!(size.style & CBS_DROPDOWN, CBS_DROPDOWN, "a size can be typed");
    }

    #[test]
    fn sample_colours_never_vanish() {
        assert_eq!(sample_colors(-1i32 as u32, -2i32 as u32), (0x000000, 0xFF_FFFF), "CLR_BLACK on CLR_WHITE");
        assert_eq!(sample_colors(0, 0), (0x000000, 0xFF_FFFF), "a zeroed structure");
        assert_eq!(sample_colors(2, 0), (0xFF_0000, 0xFF_FFFF), "CLR_RED on CLR_BACKGROUND");
    }

    // ── The dialog on a mock loader ─────────────────────────────────────────

    use crate::loader::mutex_ext::MutexExt;

    const CLR_BLUE: u32 = 1;
    const CLR_RED: u32 = 2;
    const CLR_YELLOW: u32 = 6;
    const FD: u32 = 0x0008_0000;
    const FAMILY: u32 = 0x0008_1000;
    const FAMILY_LEN: u16 = 64;

    fn session() -> (Loader, u32) {
        let loader = Loader::new_mock();
        let frame = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(0, hmq);
            let frame = wm.create_window("App".into(), 0, hmq);
            wm.z_push_top(frame);
            frame
        };
        (loader, frame)
    }

    /// A FONTDLG for `family` (`pszFamilyname`) at `points` with `fl`.
    fn fontdlg(l: &Loader, fl: u32, family: &str, points: u32, style: u16) {
        let mut b = vec![0u8; FONTDLG_SIZE];
        b[0..4].copy_from_slice(&(FONTDLG_SIZE as u32).to_le_bytes());
        b[28..32].copy_from_slice(&FAMILY.to_le_bytes());
        b[32..36].copy_from_slice(&(points << 16).to_le_bytes());
        b[36..40].copy_from_slice(&fl.to_le_bytes());
        b[52..56].copy_from_slice(&(style as u32).to_le_bytes());
        b[60..64].copy_from_slice(&(-1i32).to_le_bytes()); // CLR_BLACK
        b[64..68].copy_from_slice(&(-2i32).to_le_bytes()); // CLR_WHITE
        b[96 + 42..96 + 44].copy_from_slice(&850u16.to_le_bytes());
        b[164..166].copy_from_slice(&FAMILY_LEN.to_le_bytes());
        l.guest_write_bytes(FD, &b).unwrap();
        let mut name = family.as_bytes().to_vec();
        name.push(0);
        l.guest_write_bytes(FAMILY, &name).unwrap();
    }

    /// A parent or owner that is no window: no dialog (api_abuse: one was
    /// made, its owner a number).
    #[test]
    fn an_owner_or_parent_that_is_no_window_is_refused() {
        let (l, frame) = session();
        fontdlg(&l, 0, "", 12, 0);
        for (parent, owner) in [(HWND_DESKTOP, 0xFFFF_FFFF), (0x1234, frame)] {
            assert!(matches!(l.win_font_dlg(0, parent, owner, FD), ApiResult::Normal(0)));
        }
        let wm = l.shared.window_mgr.lock_or_recover();
        assert_eq!(wm.check_invariants(), Ok(()));
        assert_eq!(wm.window_handles(), vec![frame]);
    }

    fn open(l: &Loader, frame: u32) -> u32 {
        match l.win_font_dlg(0, HWND_DESKTOP, frame, FD) {
            ApiResult::DlgRunLoop { hwnd_dlg, .. } => hwnd_dlg,
            other => panic!("expected the modal loop, got {other:?}"),
        }
    }

    fn choice(l: &Loader, dlg: u32) -> FontChoice {
        l.shared.window_mgr.lock_or_recover().std_dialogs.font(dlg).unwrap().choice
    }

    fn sample_font(l: &Loader, dlg: u32) -> Vec<u8> {
        let wm = l.shared.window_mgr.lock_or_recover();
        let h = wm.find_child_by_id(dlg, DID_SAMPLE).unwrap();
        wm.get_window(h).unwrap().pres_params.get(PP_FONTNAMESIZE).unwrap().to_vec()
    }

    #[test]
    fn the_dialog_starts_from_the_structure() {
        let (l, frame) = session();
        fontdlg(&l, FNTS_CENTER, "Times New Roman", 14, FATTR_SEL_BOLD);
        let dlg = open(&l, frame);
        assert_eq!(choice(&l, dlg), FontChoice { family: FontFamily::Serif, bold: true, italic: false,
                                                  emphasis: 0, points: 14 });
        assert_eq!(l.std_item_text(dlg, DID_NAME), "IBM Plex Serif");
        assert_eq!(l.std_item_text(dlg, DID_STYLE), "Bold");
        assert_eq!(l.std_item_text(dlg, DID_SIZE), "14");
        assert_eq!(l.std_item_text(dlg, DID_SAMPLE), DEFAULT_PREVIEW);
        assert_eq!(sample_font(&l, dlg), b"14.IBM Plex Serif Bold\0");
        let wm = l.shared.window_mgr.lock_or_recover();
        let name_entry = wm.find_child_by_id(dlg, DID_NAME).and_then(|h| wm.get_window(h)).unwrap().combo.unwrap().entry;
        assert_eq!(wm.focus_hwnd(), name_entry, "the focus on the name list");
        assert_eq!(wm.get_window(dlg).unwrap().text, "Font");
    }

    /// FNTS_OWNERDRAWPREVIEW: drawing the sample asks the dialog's owner
    /// (WM_DRAWITEM, DID_SAMPLE, the sample's rectangle); the emphasis check
    /// boxes are three-state, those flStyleMask leaves out indeterminate,
    /// and OK writes back the mask of what the user set; clrFore may be
    /// CLR_NOINDEX.
    #[test]
    fn an_owner_drawn_preview_and_three_state_emphasis() {
        use super::super::pm_owner::{OwnerCallKind, OwnerSetup};
        let (l, frame) = session();
        l.shared.window_mgr.lock_or_recover().get_window_mut(frame).unwrap().pfn_wp = 0x1_0000;
        fontdlg(&l, FNTS_OWNERDRAWPREVIEW, "Helvetica", 12, FATTR_SEL_UNDERSCORE);
        // flStyleMask: only underscore is the user's to change.
        l.guest_write::<u32>(FD + FN_FL_STYLE_MASK, u32::from(FATTR_SEL_UNDERSCORE)).unwrap();
        l.guest_write::<i32>(FD + FN_CLR_FORE as u32, CLR_NOINDEX).unwrap();
        let dlg = open(&l, frame);
        assert_eq!(l.shared.window_mgr.lock_or_recover().std_dialogs.font(dlg).unwrap().colors.rgb.0, 0x000000,
                   "CLR_NOINDEX: the default text colour");
        assert_eq!(l.std_check_state(dlg, DID_UNDERSCORE), CHECK_ON);
        assert_eq!(l.std_check_state(dlg, DID_STRIKEOUT), CHECK_INDETERMINATE, "left as it is");
        let (sample, (cx, cy)) = {
            let wm = l.shared.window_mgr.lock_or_recover();
            let h = wm.find_child_by_id(dlg, DID_SAMPLE).unwrap();
            (h, wm.get_window(h).map(|w| (w.cx, w.cy)).unwrap())
        };
        l.shared.window_mgr.lock_or_recover().owner_calls.clear();
        l.repaint_control(sample);
        let calls = l.shared.window_mgr.lock_or_recover().owner_calls.clone();
        assert!(calls.iter().any(|c| c.control == sample && c.kind == OwnerCallKind::FontPreview), "{calls:?}");
        let OwnerSetup::Call { owner, msg, mp1, block, .. } =
            l.owner_call_setup(&super::super::pm_owner::OwnerCall { control: sample, kind: OwnerCallKind::FontPreview })
        else { panic!("no call") };
        assert_eq!((owner, msg, mp1), (frame, WM_DRAWITEM, DID_SAMPLE));
        assert_eq!((block[0], block[6..10].to_vec()), (sample, vec![0, 0, cx as u32, cy as u32]));
        // The strikeout box set by the user, the underscore box cleared:
        // both in the mask now.
        let set = |id: u32, state: u32| {
            let h = l.shared.window_mgr.lock_or_recover().find_child_by_id(dlg, id).unwrap();
            l.dispatch_builtin_control(h, BM_SETCHECK, state, 0);
            l.font_dlg_message(dlg, WM_CONTROL, (BN_CLICKED << 16) | id, 0);
        };
        set(DID_STRIKEOUT, CHECK_ON);
        set(DID_UNDERSCORE, super::super::pm_button::CHECK_OFF);
        set(DID_OUTLINE, CHECK_INDETERMINATE);
        l.font_dlg_commit(dlg, DID_OK);
        assert_eq!(l.guest_read::<u32>(FD + FN_FL_STYLE as u32), Some(u32::from(FATTR_SEL_STRIKEOUT)));
        assert_eq!(l.guest_read::<u32>(FD + FN_FL_STYLE_MASK),
                   Some(u32::from(FATTR_SEL_UNDERSCORE | FATTR_SEL_STRIKEOUT | FATTR_SEL_BOLD | FATTR_SEL_ITALIC)));
        // Without the flag the boxes are plain and nobody is asked.
        let (l, frame) = session();
        fontdlg(&l, 0, "Helvetica", 12, 0);
        let dlg = open(&l, frame);
        let sample = l.shared.window_mgr.lock_or_recover().find_child_by_id(dlg, DID_SAMPLE).unwrap();
        l.shared.window_mgr.lock_or_recover().owner_calls.clear();
        l.repaint_control(sample);
        assert!(l.shared.window_mgr.lock_or_recover().owner_calls.iter().all(|c| c.kind != OwnerCallKind::FontPreview));
        assert_eq!(l.std_check_state(dlg, DID_STRIKEOUT), super::super::pm_button::CHECK_OFF);
    }

    #[test]
    fn choosing_changes_the_sample_and_ok_writes_the_font_back() {
        let (l, frame) = session();
        fontdlg(&l, 0, "Helvetica", 12, 0);
        let dlg = open(&l, frame);
        assert_eq!(choice(&l, dlg).family, FontFamily::Sans);
        // Mono, Bold Italic, 20 points, underscore.
        l.std_select_item(dlg, DID_NAME, 0);
        l.font_dlg_message(dlg, WM_CONTROL, (CBN_LBSELECT << 16) | DID_NAME, 0);
        l.std_select_item(dlg, DID_STYLE, 3);
        l.font_dlg_message(dlg, WM_CONTROL, (CBN_LBSELECT << 16) | DID_STYLE, 0);
        l.std_set_item_text(dlg, DID_SIZE, "20");
        l.font_dlg_message(dlg, WM_CONTROL, (CBN_EFCHANGE << 16) | DID_SIZE, 0);
        let under = l.shared.window_mgr.lock_or_recover().find_child_by_id(dlg, DID_UNDERSCORE).unwrap();
        l.dispatch_builtin_control(under, BM_SETCHECK, 1, 0);
        l.font_dlg_message(dlg, WM_CONTROL, (BN_CLICKED << 16) | DID_UNDERSCORE, 0);
        let c = choice(&l, dlg);
        assert_eq!(c, FontChoice { family: FontFamily::Mono, bold: true, italic: true,
                                   emphasis: FATTR_SEL_UNDERSCORE, points: 20 });
        assert_eq!(sample_font(&l, dlg), b"20.IBM Plex Mono Bold Italic.Underscore\0");
        l.font_dlg_message(dlg, WM_COMMAND, DID_OK, 0);
        assert_eq!(l.std_dialog_return(dlg, DID_OK), 1);
        assert_eq!(l.guest_read::<u32>(FD + FN_LRETURN), Some(DID_OK));
        assert_eq!(l.read_guest_string(FAMILY), "IBM Plex Mono");
        assert_eq!(l.guest_read::<u32>(FD + FN_FX_POINT_SIZE as u32), Some(20 << 16));
        assert_eq!(l.guest_read::<u32>(FD + FN_FL_STYLE as u32),
                   Some((FATTR_SEL_BOLD | FATTR_SEL_ITALIC | FATTR_SEL_UNDERSCORE) as u32));
        assert_eq!(l.guest_read::<u32>(FD + FN_FL_TYPE), Some(FTYPE_ITALIC));
        assert_eq!(l.guest_read::<u16>(FD + FN_US_WEIGHT), Some(FWEIGHT_BOLD));
        assert_eq!(l.guest_read::<i16>(FD + FN_SNOMINAL_POINT_SIZE), Some(200));
        assert_eq!(l.read_guest_string(FD + (FN_FATTRS + FA_FACENAME) as u32), "IBM Plex Mono Bold Italic");
        assert_eq!(l.guest_read::<u16>(FD + (FN_FATTRS + FA_CODEPAGE) as u32), Some(850), "codepage kept");
        assert!(l.guest_read::<i32>(FD + FN_LEM_HEIGHT).unwrap() > 0);
    }

    #[test]
    fn reset_cancel_and_short_family_buffers() {
        let (l, frame) = session();
        fontdlg(&l, FNTS_RESETBUTTON | FNTS_FIXEDWIDTHONLY, "Courier", 10, 0);
        let dlg = open(&l, frame);
        assert_eq!(l.shared.window_mgr.lock_or_recover().std_dialogs.font(dlg).unwrap().families, [FontFamily::Mono]);
        l.std_select_item(dlg, DID_STYLE, 2);
        l.font_dlg_message(dlg, WM_CONTROL, (CBN_LBSELECT << 16) | DID_STYLE, 0);
        assert!(choice(&l, dlg).bold);
        l.font_dlg_message(dlg, WM_COMMAND, DID_RESET_BUTTON, 0);
        assert!(!choice(&l, dlg).bold, "back to the start");
        assert_eq!(l.std_item_text(dlg, DID_STYLE), "Normal");
        l.font_dlg_message(dlg, WM_COMMAND, DID_CANCEL, 0);
        assert_eq!(l.guest_read::<u32>(FD + FN_LRETURN), Some(DID_CANCEL));
        assert_eq!(l.read_guest_string(FAMILY), "Courier", "untouched");
        // A family buffer of 5 bytes takes 4 characters and the NUL.
        fontdlg(&l, 0, "Courier", 10, 0);
        l.guest_write::<u16>(FD + FN_US_FAMILY_BUF_LEN as u32, 5).unwrap();
        l.guest_write_bytes(FAMILY + 5, b"ZZ").unwrap();
        let dlg = open(&l, frame);
        l.std_dialog_procless(dlg, WM_COMMAND, DID_OK, 0).unwrap();
        assert_eq!(l.read_guest_string(FAMILY), "IBM ");
        assert_eq!(l.guest_read::<u8>(FAMILY + 5), Some(b'Z'), "nothing past the buffer");
    }

    #[test]
    fn a_dialog_procedure_filters_the_lists_and_hears_changes() {
        use super::super::pm_hook::{CallChain, CallStep, ChainEnd};
        const PROC: u32 = 0x0040_0000;
        fn sends(r: ApiResult) -> (Box<CallChain>, Vec<[u32; 4]>) {
            let ApiResult::CallChain(chain) = r else { panic!("expected a call chain, got {r:?}") };
            let v = chain.steps.iter().map(|s| match s {
                CallStep::Guest { proc_addr: PROC, args, .. } => [args[0], args[1], args[2], args[3]],
                other => panic!("{other:?}"),
            }).collect();
            (chain, v)
        }
        let answer = |l: &Loader, mut chain: Box<CallChain>, results: &[u32]| {
            for &r in results { chain.returned(r, false); }
            chain.steps.clear();
            assert!(matches!(l.finish_chain(&chain), ChainEnd::Return(_)));
        };
        let (l, frame) = session();
        fontdlg(&l, 0, "Courier", 12, 0);
        l.guest_write::<u32>(FD + FN_PFN_DLG_PROC as u32, PROC).unwrap();
        let dlg = open(&l, frame);
        assert_eq!(choice(&l, dlg).family, FontFamily::Mono);
        // FNTM_FILTERLIST for the three families, the four styles and the
        // default sizes, mp2 MPFROM2SHORT(the field, the font type).
        let (chain, s) = sends(l.font_dlg_message(dlg, WM_INITDLG, 0, FD));
        assert!(s.iter().all(|m| m[0] == dlg && m[1] == FNTM_FILTERLIST));
        let names: Vec<String> = s.iter().map(|m| l.read_guest_string(m[2])).collect();
        assert_eq!(&names[..3], ["IBM Plex Mono", "IBM Plex Sans", "IBM Plex Serif"]);
        assert_eq!(s[0][3], FNTI_FAMILYNAME | ((FNTI_VECTORFONT | FNTI_FIXEDWIDTHFONT) << 16));
        assert_eq!(s[1][3] >> 16 & FNTI_PROPORTIONALFONT, FNTI_PROPORTIONALFONT);
        assert_eq!(&names[3..7], STYLES);
        assert_eq!(s[3][3], FNTI_STYLENAME | (FNTI_VECTORFONT << 16));
        assert_eq!(s[7][3], FNTI_POINTSIZE | (FNTI_DEFAULTLIST << 16));
        assert_eq!(names.len(), 3 + STYLES.len() + DEFAULT_SIZES.len());
        // Mono, Italic and the first size refused: gone, and the choice moves on.
        let mut results = vec![1; names.len()];
        results[0] = 0;
        results[4] = 0;
        results[7] = 0;
        answer(&l, chain, &results);
        assert_eq!(l.shared.window_mgr.lock_or_recover().std_dialogs.font(dlg).unwrap().families,
                   [FontFamily::Sans, FontFamily::Serif]);
        assert_eq!(choice(&l, dlg).family, FontFamily::Sans);
        assert!(!l.shared.window_mgr.lock_or_recover().std_dialogs.font(dlg).unwrap().sizes.contains(&DEFAULT_SIZES[0]));
        assert_eq!(l.shared.window_mgr.lock_or_recover().std_dialogs.font(dlg).unwrap().styles, [0, 2, 3], "Italic gone");
        // Choosing Serif Bold Italic: FNTM_FACENAMECHANGED, then
        // FNTM_STYLECHANGED, each followed by FNTM_UPDATEPREVIEW with the sample.
        let sample = l.shared.window_mgr.lock_or_recover().find_child_by_id(dlg, DID_SAMPLE).unwrap();
        l.std_select_item(dlg, DID_NAME, 1);
        let (chain, s) = sends(l.font_dlg_message(dlg, WM_CONTROL, (CBN_LBSELECT << 16) | DID_NAME, 0));
        assert_eq!((s.len(), s[0][1], s[1][1], s[1][2]), (2, FNTM_FACENAMECHANGED, FNTM_UPDATEPREVIEW, sample));
        assert_eq!(l.read_guest_string(s[0][2]), "IBM Plex Serif");
        answer(&l, chain, &[0, 0]);
        // Bold Italic is the third style left.
        l.std_select_item(dlg, DID_STYLE, 2);
        let (chain, s) = sends(l.font_dlg_message(dlg, WM_CONTROL, (CBN_LBSELECT << 16) | DID_STYLE, 0));
        assert_eq!((s[0][1], s[1][1]), (FNTM_STYLECHANGED, FNTM_UPDATEPREVIEW));
        let sc = l.guest_read_bytes(s[0][2], STYLECHANGE_SIZE).unwrap();
        assert_eq!(&sc[0..4], [FWEIGHT_BOLD as u8, 0, FWEIGHT_NORMAL as u8, 0], "usWeight, usWeightOld");
        assert_eq!(u32::from_le_bytes(sc[8..12].try_into().unwrap()), FTYPE_ITALIC, "flType");
        assert_eq!(u32::from_le_bytes(sc[24..28].try_into().unwrap()),
                   (FATTR_SEL_BOLD | FATTR_SEL_ITALIC) as u32, "flStyle");
        answer(&l, chain, &[0, 0]);
        // A typed size: FNTM_POINTSIZECHANGED with the text and the FIXED size.
        l.std_set_item_text(dlg, DID_SIZE, "17");
        let (chain, s) = sends(l.font_dlg_message(dlg, WM_CONTROL, (CBN_EFCHANGE << 16) | DID_SIZE, 0));
        assert_eq!((s[0][1], s[0][3]), (FNTM_POINTSIZECHANGED, 17 << 16));
        assert_eq!(l.read_guest_string(s[0][2]), "17");
        // It allows no more than 14 points, and no Serif.
        l.guest_write_bytes(s[0][2], b"14\0").unwrap();
        answer(&l, chain, &[0, 0]);
        assert_eq!(choice(&l, dlg).points, 14);
        assert_eq!(l.std_item_text(dlg, DID_SIZE), "14");
        l.std_select_item(dlg, DID_NAME, 0);
        let (chain, _) = sends(l.font_dlg_message(dlg, WM_CONTROL, (CBN_LBSELECT << 16) | DID_NAME, 0));
        answer(&l, chain, &[0, 0]);
        l.std_select_item(dlg, DID_NAME, 1);
        let (chain, s) = sends(l.font_dlg_message(dlg, WM_CONTROL, (CBN_LBSELECT << 16) | DID_NAME, 0));
        let before = l.guest_read_bytes(s[0][2], FACESIZE).unwrap();
        assert!(before[14..].iter().all(|&b| b == 0), "FACESIZE bytes of its own");
        l.guest_write_bytes(s[0][2], b"IBM Plex Sans\0").unwrap();
        answer(&l, chain, &[0, 0]);
        assert_eq!((choice(&l, dlg).family, l.std_item_text(dlg, DID_NAME)), (FontFamily::Sans, "IBM Plex Sans".into()));
        // The default procedure's answers.
        assert!(matches!(l.font_dlg_message(dlg, FNTM_FILTERLIST, 0, 0), ApiResult::Normal(1)));
    }

    /// A program's own template has the controls it has: the sample of this
    /// one is filled, and OK writes the font.
    #[test]
    fn a_custom_template_is_the_font_dialog() {
        const RES: u32 = 0x0009_0000;
        const DLG_ID: u16 = 300;
        let (l, frame) = session();
        let t = super::super::pm_filedlg::tests::custom_template(5, DID_SAMPLE); // WC_STATIC
        l.guest_write_bytes(RES, &t).unwrap();
        l.shared.resource_mgr.lock_or_recover().add(0, crate::lx::header::RT_DIALOG, DLG_ID, RES, t.len() as u32);
        fontdlg(&l, FNTS_CUSTOM, "Courier", 14, 0);
        l.guest_write::<u16>(FD + FN_US_DLG_ID as u32, DLG_ID).unwrap();
        let dlg = open(&l, frame);
        assert_eq!(sample_font(&l, dlg), b"14.IBM Plex Mono\0");
        assert_eq!(l.shared.window_mgr.lock_or_recover().find_child_by_id(dlg, DID_NAME), None, "no list of names in this one");
        l.font_dlg_message(dlg, WM_COMMAND, DID_OK, 0);
        assert_eq!(l.guest_read::<u32>(FD + FN_LRETURN), Some(DID_OK));
        assert_eq!(l.read_guest_string(FD + FN_FATTRS as u32 + FA_FACENAME as u32), "IBM Plex Mono");
    }

    /// The font of `fAttrs` counts, not the name and styles beside it.
    #[test]
    fn a_dialog_begins_with_the_font_of_its_fattrs() {
        let (l, frame) = session();
        for (fl, family, bold, italic) in [(FNTS_INITFROMFATTRS, FontFamily::Mono, false, true), (0, FontFamily::Serif, true, false)] {
            fontdlg(&l, fl, "Times New Roman", 14, FATTR_SEL_BOLD);
            l.guest_write_bytes(FD + FN_FATTRS as u32 + FA_FACENAME as u32, b"Courier\0").unwrap();
            l.guest_write::<u16>(FD + FN_FATTRS as u32 + FA_SELECTION as u32, FATTR_SEL_ITALIC).unwrap();
            let c = choice(&l, open(&l, frame));
            assert_eq!((c.family, c.bold, c.italic, c.points), (family, bold, italic, 14));
        }
    }

    /// ADR-0218: a palette's colour on the sample is told to the dialog
    /// procedure, shown, written back by OK, taken back by "DEFAULT" and by
    /// Reset, and not kept for the program.
    #[test]
    fn a_palettes_colour_on_the_sample_is_the_dialogs() {
        use super::super::pm_presparam::PP_BACKGROUNDCOLOR;
        use super::super::pm_userpres::{WM_WRPAPPLYPALETTE, WRP_PALETTE_FOREGROUND};
        const PROC: u32 = 0x0002_0000;
        let (l, frame) = session();
        fontdlg(&l, FNTS_RESETBUTTON | FNTS_APPLYBUTTON, "Courier", 12, 0);
        // Colours left zero: black on white.
        l.guest_write::<u32>(FD + FN_CLR_FORE as u32, 0).unwrap();
        l.guest_write::<u32>(FD + FN_CLR_BACK as u32, 0).unwrap();
        l.guest_write::<u32>(FD + FN_PFN_DLG_PROC as u32, PROC).unwrap();
        let dlg = open(&l, frame);
        // The calls a message makes, each answered 1.
        let sends = |r: ApiResult| -> Vec<[u32; 4]> {
            let ApiResult::CallChain(mut chain) = r else { return Vec::new() };
            let calls: Vec<[u32; 4]> = chain.steps.iter().map(|s| match s {
                super::super::pm_hook::CallStep::Guest { proc_addr: PROC, args, .. } => [args[0], args[1], args[2], args[3]],
                other => panic!("{other:?}"),
            }).collect();
            for _ in &calls { chain.returned(1, false); }
            chain.steps.clear();
            l.finish_chain(&chain);
            calls
        };
        assert!(!sends(l.std_flush(dlg, ApiResult::Normal(0))).is_empty(), "FNTM_FILTERLIST");
        let sample = l.shared.window_mgr.lock_or_recover().find_child_by_id(dlg, DID_SAMPLE).unwrap();
        let shown = || {
            let wm = l.shared.window_mgr.lock_or_recover();
            let get = |id: u32| wm.pres_color(sample, id, true).unwrap();
            (get(PP_FOREGROUNDCOLOR), get(PP_BACKGROUNDCOLOR))
        };
        let apply = |text: &[u8], flags: u32| -> Vec<[u32; 4]> {
            let item = l.shared.window_mgr.lock_or_recover().drag.strings.add(text).expect("handle");
            // Its answer is a value, as a step of a call chain needs; the
            // dialog's next message sends what it has to tell.
            assert!(matches!(l.palette_apply_message(dlg, WM_WRPAPPLYPALETTE, item, flags), Some(ApiResult::Normal(1))));
            sends(l.font_dlg_message(dlg, WM_NULL, 0, 0))
        };
        assert_eq!(apply(b"DRF_WRPCOLOR|#123456", 0),
                   [[dlg, FNTM_COLORCHANGED, 0x123456, CLRC_BACKGROUND], [dlg, FNTM_UPDATEPREVIEW, sample, 0]]);
        assert_eq!(shown(), (0x000000, 0x123456));
        // A colour of the default table by its index.
        assert_eq!(apply(b"DRF_WRPCOLOR|#FF0000", WRP_PALETTE_FOREGROUND)[0],
                   [dlg, FNTM_COLORCHANGED, CLR_RED, CLRC_FOREGROUND]);
        assert_eq!(shown(), (0xFF0000, 0x123456));
        assert!(apply(b"DRF_WRPCOLOR|#FF0000", WRP_PALETTE_FOREGROUND).is_empty(), "no change, no message");
        // A change of the font keeps them; a "DEFAULT" takes one back.
        l.font_dlg_change(dlg, |c| c.points = 20);
        assert_eq!(shown(), (0xFF0000, 0x123456));
        let told = apply(b"DRF_WRPCOLOR|DEFAULT", WRP_PALETTE_FOREGROUND);
        assert_eq!(told.len(), 2 + 2, "with the font's two, still queued");
        assert_eq!(told[2], [dlg, FNTM_COLORCHANGED, CLR_BLACK as u32, CLRC_FOREGROUND], "as shown, not the 0 given");
        assert_eq!(shown(), (0x000000, 0x123456));
        assert!(l.shared.user_presparams.lock_or_recover().windows.is_empty(), "nothing kept for the program");
        let written = || (l.guest_read::<u32>(FD + FN_CLR_FORE as u32).unwrap(), l.guest_read::<u32>(FD + FN_CLR_BACK as u32).unwrap());
        apply(b"DRF_WRPCOLOR|#0000FF", WRP_PALETTE_FOREGROUND);
        l.font_dlg_message(dlg, WM_COMMAND, DID_APPLY_BUTTON, 0);
        assert_eq!(written(), (CLR_BLUE, 0x123456), "Apply");
        l.font_dlg_message(dlg, WM_COMMAND, DID_RESET_BUTTON, 0);
        assert_eq!(shown(), (0x000000, 0xFF_FFFF));
        l.font_dlg_commit(dlg, DID_OK);
        assert_eq!(written(), (0, 0), "as the program gave them");
    }

    /// A palette's drop on the dialog is the sample's over the sample only,
    /// though a static lets the pointer through; a wallpaper finds no place
    /// there.
    #[test]
    fn a_palettes_drag_finds_the_sample() {
        let (l, frame) = session();
        fontdlg(&l, FNTS_CENTER, "Courier", 12, 0);
        let dlg = open(&l, frame);
        let (sample, over, beside) = {
            let wm = l.shared.window_mgr.lock_or_recover();
            let sample = wm.font_sample(dlg).unwrap();
            let (x, y, cx, cy) = wm.get_abs_rect_in_frame(sample);
            let d = wm.get_window(dlg).unwrap();
            let to_desktop = |x: i32, y: i32| (d.x + frame_border_width(d.frame_flags) + x, d.y + y);
            (sample, to_desktop(x + cx / 2, y + cy / 2), to_desktop(x + cx / 2, y - 4))
        };
        {
            let wm = l.shared.window_mgr.lock_or_recover();
            assert_eq!(wm.window_under(over.0, over.1).map(|w| w.0), Some(dlg), "the pointer goes through");
            assert_eq!(wm.font_sample_at(dlg, over), Some(sample));
            assert_eq!(wm.font_sample_at(dlg, beside), None);
            assert_eq!(wm.font_sample_at(frame, over), None, "no font dialog");
        }
    }

    /// Without a colour chosen, OK leaves what the program itself put into
    /// clrFore and clrBack while the dialog was up.
    #[test]
    fn ok_leaves_the_programs_own_colours() {
        let (l, frame) = session();
        fontdlg(&l, 0, "Courier", 12, 0);
        let dlg = open(&l, frame);
        l.guest_write::<u32>(FD + FN_CLR_FORE as u32, CLR_BLUE).unwrap();
        l.font_dlg_commit(dlg, DID_OK);
        assert_eq!(l.guest_read::<u32>(FD + FN_CLR_FORE as u32), Some(CLR_BLUE));
    }

    /// The one colour chosen of two left alike: the other is written back as
    /// it was shown.
    #[test]
    fn a_colour_chosen_of_two_alike_keeps_the_other_as_shown() {
        let initial = SampleColors::new(0, 0);
        let mut c = initial;
        c.pick(false, Some(0xFFFF00), &initial);
        assert_eq!(c, SampleColors { clr: (CLR_BLACK as u32, CLR_YELLOW), rgb: (0, 0xFFFF00) });
        // Taken back at once: nothing changed on the screen.
        let mut d = initial;
        d.pick(true, None, &initial);
        assert_eq!((d.rgb, d.clr), (initial.rgb, (CLR_BLACK as u32, CLR_WHITE as u32)));
        // CLR_NOINDEX is the default text colour, alike with black.
        let noindex = SampleColors::new(CLR_NOINDEX as u32, CLR_BLACK as u32);
        let mut e = noindex;
        e.pick(true, Some(0xFFFF00), &noindex);
        assert_eq!(e.clr, (CLR_YELLOW, CLR_WHITE as u32), "the background as shown");
        // Alike by choice: shown as chosen.
        c.pick(true, Some(0xFFFF00), &initial);
        assert_eq!(c.rgb, (0xFFFF00, 0xFFFF00));
        assert_eq!((color_value(0), color_value(0xFF_FFFF), color_value(0xC0C0C0), color_value(0xC0C0C1)),
                   (CLR_BLACK as u32, CLR_WHITE as u32, CLR_PALEGRAY as u32, 0xC0C0C1));
    }

    #[test]
    fn errors_and_modeless() {
        let (l, frame) = session();
        fontdlg(&l, 0, "", 0, 0);
        l.guest_write::<u32>(FD, 40).unwrap();
        assert!(matches!(l.win_font_dlg(0, HWND_DESKTOP, frame, FD), ApiResult::Normal(0)));
        assert_eq!(l.guest_read::<u32>(FD + FN_LSRC), Some(FNTS_ERR_INVALID_VERSION));
        fontdlg(&l, FNTS_CUSTOM, "", 0, 0);
        assert!(matches!(l.win_font_dlg(0, HWND_DESKTOP, frame, FD), ApiResult::Normal(0)));
        assert_eq!(l.guest_read::<u32>(FD + FN_LSRC), Some(FNTS_ERR_DIALOG_LOAD_ERROR));
        // A thread without a message queue.
        fontdlg(&l, 0, "", 0, 0);
        assert!(matches!(l.win_font_dlg(77, HWND_DESKTOP, frame, FD), ApiResult::Normal(0)));
        assert_eq!(l.guest_read::<u32>(FD + FN_LSRC), Some(FNTS_ERR_INVALID_DIALOG));
        fontdlg(&l, FNTS_MODELESS, "", 0, 0);
        let ApiResult::Normal(dlg) = l.win_font_dlg(0, HWND_DESKTOP, frame, FD) else { panic!("modeless") };
        assert_ne!(dlg, 0);
        assert_eq!(choice(&l, dlg).points, DEFAULT_POINTS);
        l.std_dialog_procless(dlg, WM_CLOSE, 0, 0).unwrap();
        assert_eq!(l.guest_read::<u32>(FD + FN_LRETURN), Some(DID_CANCEL));
        assert_eq!(l.guest_read::<u32>(FD + FN_LSRC), Some(FNTS_SUCCESSFUL));
        let wm = l.shared.window_mgr.lock_or_recover();
        assert!(!wm.get_window(dlg).unwrap().visible);
        let told: Vec<_> = wm.find_hmq_for_hwnd(frame).and_then(|q| wm.get_mq(q)).unwrap().lock_or_recover().messages.iter()
            .filter(|m| m.msg == WM_COMMAND).map(|m| (m.hwnd, m.mp1, m.mp2)).collect();
        assert_eq!(told, [(frame, DID_FONT_DIALOG, CMDSRC_FONTDLG)], "its owner hears of it");
    }
}
