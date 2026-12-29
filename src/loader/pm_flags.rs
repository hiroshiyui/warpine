// SPDX-License-Identifier: GPL-3.0-or-later
//! The bits PM's calls take in their flags (ADR-0249): "An invalid bit was
//! set for a parameter. Use constants defined by PM for options, and do not
//! set any reserved bits" (PM Reference, `PMERR_INVALID_FLAG`). Each mask
//! holds what Open Watcom's `<os2.h>` defines, what Warpine does nothing
//! with included.

use super::constants::*;
use super::pm_paint_style::{CS_CLIPCHILDREN, CS_CLIPSIBLINGS, CS_MOVENOTIFY, CS_PARENTCLIP, CS_SAVEBITS,
                            CS_SIZEREDRAW, CS_SYNCPAINT, WS_CLIPSIBLINGS, WS_PARENTCLIP, WS_SAVEBITS, WS_SYNCPAINT};

const WS_ANIMATE: u32 = 0x0040_0000;
const WS_MULTISELECT: u32 = 0x0004_0000;
/// `flStyle` of `WinCreateWindow` and `WinCreateStdWindow`: the low 16 bits
/// are the class's own.
pub(super) const WINDOW_STYLES: u32 = 0xFFFF | WS_VISIBLE | WS_DISABLED | WS_CLIPCHILDREN | WS_CLIPSIBLINGS | WS_PARENTCLIP
    | WS_SAVEBITS | WS_SYNCPAINT | WS_MINIMIZED | WS_MAXIMIZED | WS_ANIMATE | WS_MULTISELECT | WS_TABSTOP | WS_GROUP;

/// `flStyle` of `WinRegisterClass`.
pub(super) const CLASS_STYLES: u32 = CS_MOVENOTIFY | CS_SIZEREDRAW | super::pm_input::CS_HITTEST | CS_PUBLIC | CS_FRAME
    | CS_SYNCPAINT | CS_SAVEBITS | CS_PARENTCLIP | CS_CLIPSIBLINGS | CS_CLIPCHILDREN;

const FCF_NOMOVEWITHOWNER: u32 = 0x0000_2000;
const FCF_SCREENALIGN: u32 = 0x0002_0000;
const FCF_MOUSEALIGN: u32 = 0x0004_0000;
const FCF_CLOSEBUTTON: u32 = 0x0400_0000;
const FCF_AUTOICON: u32 = 0x4000_0000;
const FCF_DBE_APPSTAT: u32 = 0x8000_0000;
/// The frame creation flags.
pub(super) const FRAME_FLAGS: u32 = FCF_STANDARD | FCF_VERTSCROLL | FCF_HORZSCROLL | FCF_DLGBORDER | FCF_BORDER
    | FCF_NOBYTEALIGN | FCF_NOMOVEWITHOWNER | FCF_SYSMODAL | FCF_SCREENALIGN | FCF_MOUSEALIGN | FCF_HIDEBUTTON
    | FCF_CLOSEBUTTON | FCF_AUTOICON | FCF_DBE_APPSTAT;

const SWP_NOREDRAW: u32 = 0x0020;
const SWP_NOADJUST: u32 = 0x0040;
const SWP_EXTSTATECHANGE: u32 = 0x0200;
const SWP_FOCUSACTIVATE: u32 = 0x2000;
const SWP_FOCUSDEACTIVATE: u32 = 0x4000;
const SWP_NOAUTOCLOSE: u32 = 0x8000;
const PLACE_FLAGS: u32 = SWP_SIZE | SWP_MOVE | SWP_ZORDER | SWP_SHOW | SWP_HIDE | SWP_NOREDRAW | SWP_NOADJUST | SWP_ACTIVATE
    | SWP_DEACTIVATE | SWP_EXTSTATECHANGE | STATE_FLAGS | SWP_FOCUSACTIVATE | SWP_FOCUSDEACTIVATE | SWP_NOAUTOCLOSE;
const STATE_FLAGS: u32 = SWP_MINIMIZE | SWP_MAXIMIZE | SWP_RESTORE;

/// Whether `fl` are flags `WinSetWindowPos` takes: `SWP_MINIMIZE`,
/// `SWP_MAXIMIZE` and `SWP_RESTORE` are "mutually exclusive".
pub(super) fn is_place(fl: u32) -> bool { fl & !PLACE_FLAGS == 0 && (fl & STATE_FLAGS).count_ones() <= 1 }

const DBM_HALFTONE: u32 = 0x0002;
const DBM_IMAGEATTRS: u32 = 0x0008;
/// `fl` of `WinDrawBitmap`.
pub(super) const BITMAP_FLAGS: u32 = DBM_INVERT | DBM_HALFTONE | DBM_STRETCH | DBM_IMAGEATTRS | DBM_XOR;

const CFI_OWNERFREE: u32 = 0x0001;
const CFI_OWNERDISPLAY: u32 = 0x0002;
const CFI_POINTER: u32 = 0x0400;
const CF_DSPTEXT: u32 = 3;
const CF_DSPBITMAP: u32 = 4;
const CF_DSPMETAFILE: u32 = 6;

/// Whether `flags` are ones `WinSetClipbrdData` takes for format `fmt`: one
/// memory model, unless the owner draws the format, and the one the page
/// wants for the formats PM knows.
pub(super) fn is_clipboard_format_info(fmt: u32, flags: u32) -> bool {
    let models = CFI_POINTER | CFI_HANDLE;
    let model_fits = match (flags & models, fmt) {
        (0, _) => flags & CFI_OWNERDISPLAY != 0,
        (CFI_POINTER, _) => !matches!(fmt, CF_BITMAP | CF_DSPBITMAP | CF_METAFILE | CF_DSPMETAFILE),
        (CFI_HANDLE, _) => !matches!(fmt, CF_TEXT | CF_DSPTEXT),
        _ => false,
    };
    flags & !(models | CFI_OWNERFREE | CFI_OWNERDISPLAY) == 0 && model_fits
}

/// Whether `style` is one `WinMessageBox` takes: "only one value can be
/// taken from each of the following groups".
pub(super) fn is_message_box_style(style: u32) -> bool {
    const BUTTONS: u32 = 0x000F;
    const ICONS: u32 = 0x00F0;
    const DEFAULTS: u32 = 0x0F00;
    style & BUTTONS <= MB_ENTERCANCEL
        && matches!(style & ICONS, MB_NOICON | MB_ICONQUESTION | MB_ICONEXCLAMATION | MB_ICONASTERISK | MB_ICONHAND | MB_CUSTOMICON)
        && matches!(style & DEFAULTS, MB_DEFBUTTON1 | MB_DEFBUTTON2 | MB_DEFBUTTON3)
        && style & !(BUTTONS | ICONS | DEFAULTS | MB_SYSTEMMODAL | MB_HELP | MB_MOVEABLE | MB_NONMODAL) == 0
}

impl super::Loader {
    /// Whether `flags` has no bit but those of `mask`; else
    /// `PMERR_INVALID_FLAG` is thread `tid`'s last error.
    pub(super) fn pm_check_flags(&self, tid: u32, flags: u32, mask: u32) -> bool {
        self.pm_check(tid, flags & !mask == 0, PMERR_INVALID_FLAG)
    }

    /// `ok`; when not, `error` is thread `tid`'s last error.
    pub(super) fn pm_check(&self, tid: u32, ok: bool, error: u32) -> bool {
        if !ok { self.pm_error(tid, error); }
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_has_one_state_at_most() {
        assert!(is_place(0) && is_place(SWP_SIZE | SWP_MOVE | SWP_SHOW | SWP_ZORDER | SWP_ACTIVATE) && is_place(SWP_MINIMIZE | SWP_MOVE));
        assert!(!is_place(SWP_MINIMIZE | SWP_RESTORE) && !is_place(SWP_MAXIMIZE | SWP_MINIMIZE) && !is_place(0x1_0000));
    }

    #[test]
    fn a_message_box_takes_one_of_each_group() {
        assert!(is_message_box_style(0) && is_message_box_style(MB_YESNOCANCEL | MB_ICONHAND | MB_DEFBUTTON3 | MB_MOVEABLE | MB_HELP));
        for style in [0x9, 0x50, 0x90, 0x300, 0x400, 0x1_0000] { assert!(!is_message_box_style(style), "{style:#x}"); }
    }

    #[test]
    fn clipboard_data_has_one_memory_model() {
        assert!(is_clipboard_format_info(CF_TEXT, CFI_POINTER) && is_clipboard_format_info(CF_BITMAP, CFI_HANDLE | CFI_OWNERFREE));
        assert!(is_clipboard_format_info(0xC001, CFI_HANDLE) && is_clipboard_format_info(0xC001, CFI_OWNERDISPLAY));
        for (fmt, flags) in [(CF_TEXT, 0), (CF_TEXT, CFI_HANDLE), (CF_BITMAP, CFI_POINTER), (0xC001, CFI_POINTER | CFI_HANDLE),
                             (0xC001, CFI_OWNERFREE), (CF_TEXT, CFI_POINTER | 0x8000)] {
            assert!(!is_clipboard_format_info(fmt, flags), "{fmt} {flags:#x}");
        }
    }
}
