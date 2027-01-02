// SPDX-License-Identifier: GPL-3.0-or-later

//! Dialog windows and keyboard accelerators.
//!
//! * `WinDlgBox`, `WinProcessDlg`, `WinQueryDlgItemText`,
//!   `WinSetDlgItemText` and `WinSendDlgItemMsg`.
//! * [`parse_dlg_template`] reads a `DLGTEMPLATE` resource (`<pmwin.h>`): a
//!   14-byte header, then 30-byte `DLGTITEM`s in tree order — the dialog
//!   frame first, each item followed by its `cChildren` descendants — with
//!   class names, texts and control data in a pool addressed by offsets.
//! * Dialog keyboard handling for `WinDefDlgProc`: Tab / Shift+Tab move the
//!   focus between `WS_TABSTOP` controls, Enter presses the focused push
//!   button or the default (`BS_DEFAULT`) one, Esc posts `DID_CANCEL`.
//! * Accelerator tables (`ACCELTABLE`): parsed by [`parse_accel_table`] and
//!   matched against `WM_CHAR` by [`accel_matches`]; `WinGetMsg` and the
//!   modal dialog loop translate keystrokes through the active window's
//!   table, the queue's table and the system table (Alt+F4 → `SC_CLOSE`,
//!   Alt+F5 / Alt+F9 / Alt+F10 → `SC_RESTORE` / `SC_MINIMIZE` / `SC_MAXIMIZE`).
//!
//! Dialog coordinates: controls keep the template position converted to
//! pixels, relative to the dialog frame's bottom-left corner as in PM. The
//! dialog's surface starts inside the left border, which
//! `WindowManager::get_abs_rect_in_frame` accounts for.
//!
//! A dialog embedded in a window (ADR-0042) has no frame chrome from the
//! compositor: [`Loader::paint_embedded_dialog_chrome`] draws the title bar
//! and border its template asks for inside its own rectangle (ADR-0069).

use log::debug;

use super::constants::*;
use super::guest_ptr::GuestPtr;
use super::pm_hook::{CallChain, CallStep, ChainThen};
use super::pm_types::{AccelEntry, OS2Message};
use super::{pm_button, ApiResult, Loader, MutexExt};

/// Left inset of the title text in an embedded dialog's title bar, as in a
/// frame's title bar without a system-menu button.
const TITLE_TEXT_INSET: i32 = 4;

/// Pels between an embedded dialog's system-menu button and its title
/// text, as the compositor leaves in a frame's (`TITLE_TEXT_GAP`).
const TITLE_TEXT_GAP: i32 = 11;

/// Pels between the top of a title bar and its buttons, as in a frame's
/// (`CHROME_BTN_INSET_Y` in the compositor).
const TITLE_BTN_INSET_Y: i32 = 2;

/// The ink of a title-bar button's pictogram, as the compositor's.
const TITLE_BTN_INK: u32 = 0x0000_0000;

/// A button on an embedded dialog's title bar (ADR-0069 addendum).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TitleButton {
    /// The system menu, at the left, for `FCF_SYSMENU`.
    SysMenu,
    /// Close, at the right, for `FCF_SYSMENU` (Warpine's own: a frame
    /// always has one).
    Close,
}

/// The buttons on the title bar of an embedded dialog with `flags` whose
/// rectangle is `(x, y, cx, cy)`, each with its rectangle `(left, bottom,
/// right, top)` in the same coordinates, inclusive: none without
/// `FCF_TITLEBAR` and `FCF_SYSMENU`. Placed as a frame's are: the system
/// menu `SYSMENU_ICON_X` inside the left border, Close `CHROME_BTN_MARGIN`
/// inside the right one, both `TITLE_BTN_INSET_Y` below the top.
pub(crate) fn title_buttons(flags: u32, (x, y, cx, cy): (i32, i32, i32, i32)) -> Vec<(TitleButton, (i32, i32, i32, i32))> {
    if flags & FCF_TITLEBAR == 0 || flags & FCF_SYSMENU == 0 { return Vec::new(); }
    let bw = frame_border_width(flags);
    let top = y + cy - 1 - TITLE_BTN_INSET_Y;
    let bottom = top + 1 - (chrome_title_height() - 2 * TITLE_BTN_INSET_Y - 1);
    let menu_left = x + bw + SYSMENU_ICON_X;
    let close_right = x + cx - 1 - bw - CHROME_BTN_MARGIN;
    let mut buttons = vec![(TitleButton::SysMenu, (menu_left, bottom, menu_left + CHROME_BTN_W - 1, top))];
    // Close only where it does not cover the system menu.
    if close_right + 1 - CHROME_BTN_W > menu_left + CHROME_BTN_W {
        buttons.push((TitleButton::Close, (close_right + 1 - CHROME_BTN_W, bottom, close_right, top)));
    }
    buttons
}

/// Draw title-bar button `kind` in `(left, bottom, right, top)` as the
/// compositor draws a frame's (ADR-0140): the system menu a flat
/// mini-icon of a window (a white window with a grey title stripe), Close
/// a raised button with a diagonal cross.
fn paint_title_button(d: &super::Painter, kind: TitleButton, (l, b, r, t): (i32, i32, i32, i32)) {
    use crate::gui::surface::{DrawOp, SmoothShape};
    match kind {
        TitleButton::SysMenu => {
            let (x0, y0, x1, y1) = (l + 2, b + 1, r - 2, t - 2);
            d.fill((x0, y0, x1, y1), CHROME_LIGHT_COLOR);
            d.fill((x0, y1, x1, y1), TITLE_BTN_INK);
            d.fill((x0, y0, x1, y0), TITLE_BTN_INK);
            d.fill((x0, y0, x0, y1), TITLE_BTN_INK);
            d.fill((x1, y0, x1, y1), TITLE_BTN_INK);
            d.fill((x0 + 1, y1 - 3, x1 - 1, y1 - 1), CHROME_SHADOW_COLOR);
        }
        TitleButton::Close => {
            d.fill((l, b, r, t), CHROME_FACE_COLOR);
            d.fill((l, t, r, t), CHROME_LIGHT_COLOR);
            d.fill((l, b, l, t), CHROME_LIGHT_COLOR);
            d.fill((l, b, r, b), CHROME_SHADOW_COLOR);
            d.fill((r, b, r, t), CHROME_SHADOW_COLOR);
            // The cross in the button less a 4-pel margin, square.
            let n = (r - l + 1 - 8).min(t - b + 1 - 8).max(1) as f32;
            let (x0, y0) = (l as f32 + 4.5, t as f32 - 3.5);
            for (xa, xb) in [(x0, x0 + n - 1.0), (x0 + n - 1.0, x0)] {
                d.op(DrawOp::Smooth { shape: SmoothShape::Stroke { x1: xa, y1: y0, x2: xb, y2: y0 - (n - 1.0), width: 1.3 },
                                      color: TITLE_BTN_INK });
            }
        }
    }
}

/// The items of an embedded dialog's system menu (Warpine's own): Move
/// and Close of a frame's, the rest greyed (it cannot be sized, minimized
/// or maximized), no Window list; chosen, each is posted to the dialog as
/// `WM_SYSCOMMAND`. A disabled Close (`close_disabled`) is greyed.
pub(crate) fn embedded_system_menu_items(close_enabled: bool) -> Vec<super::pm_types::MenuItem> {
    use super::pm_types::MenuItem;
    crate::gui::system_menu::window_items(0, 0).into_iter().map(|p| {
        if p.separator {
            return MenuItem { id: 0xFFFF, style: MIS_SEPARATOR, attr: 0, text: String::new(), children: vec![],
                              image: None, row_h: 0, col_w: 0, handle: 0 };
        }
        let enabled = match p.id { SC_MOVE => true, SC_CLOSE => close_enabled, _ => false };
        let text = if p.accel.is_empty() { p.text.clone() } else { format!("{}\t{}", p.text, p.accel) };
        MenuItem { id: p.id as u16, style: MIS_TEXT | MIS_SYSCOMMAND, attr: if enabled { 0 } else { MIA_DISABLED },
                   text, children: vec![], image: None, row_h: 0, col_w: 0, handle: 0 }
    }).collect()
}

// ── DLGTEMPLATE (parsed in res_templates.rs) ─────────────────────────────────

pub(super) use super::res_templates::{DlgTemplate, MAX_DLG_CTL_DATA};
pub(super) use super::res_templates::{parse_accel_table, ACCEL_SIZE, AT_HEADER_SIZE};

/// High word of a predefined class given as `MAKEINTATOM` (`WC_BUTTON` = 0xFFFF0003).
const CLASS_ATOM_BASE: u32 = 0xFFFF_0000;

/// `FCF_*` border flag for the `FS_*` border style of a dialog.
fn border_flags(style: u32) -> u32 {
    if style & FS_SIZEBORDER != 0 {
        FCF_SIZEBORDER
    } else if style & FS_DLGBORDER != 0 {
        FCF_DLGBORDER
    } else if style & FS_BORDER != 0 {
        FCF_BORDER
    } else {
        0
    }
}

/// Parse a `DLGTEMPLATE` resource (`res_templates::parse_dlg_template`):
/// texts decoded with the template's codepage, or `fallback_cp`; classes
/// given as atoms named after the predefined classes; the frame flags with
/// the border the dialog's `FS_*` style asks for.
pub(super) fn parse_dlg_template(data: &[u8], fallback_cp: u32) -> Option<DlgTemplate> {
    let class_atom = |atom: u16| super::pm_create::resolve_class_atom(CLASS_ATOM_BASE | atom as u32, String::new());
    let mut t = super::res_templates::parse_dlg_template(data, fallback_cp, &super::codepage::cp_decode, &class_atom)?;
    t.frame_flags |= border_flags(t.dialog.style);
    Some(t)
}

// ── Accelerator tables ───────────────────────────────────────────────────────

/// The system accelerator table: keystrokes every frame understands.
/// Alt+F4 closes, Alt+F5 restores, Alt+F7 moves, Alt+F8 sizes, Alt+F9
/// minimizes, Alt+F10 maximizes, Alt+Space and Shift+Esc open the system
/// menu (IBM OS/2 1.2 Quick Reference; Alt+F7 also from OS/2 Warp key
/// lists). F10 goes to the menu bar (`SC_APPMENU`) and F1 asks for help
/// (`WM_HELP`), the CUA keys (TODO(unverified): that PM's system table is
/// where they come from). Alt+F11 hides (`SC_HIDE`), as the system menu's
/// Hide item shows it (TODO(unverified): no source maps it; the window
/// list, Ctrl+Esc, shows the frame again; `WinDefWindowProc` hides only a
/// frame with a hide button, round seven P4).
pub(super) const SYSTEM_ACCELS: &[AccelEntry] = &[
    AccelEntry { flags: AF_VIRTUALKEY | AF_ALT | AF_SYSCOMMAND, key: VK_F4 as u16, cmd: SC_CLOSE as u16 },
    AccelEntry { flags: AF_VIRTUALKEY | AF_ALT | AF_SYSCOMMAND, key: VK_F5 as u16, cmd: SC_RESTORE as u16 },
    AccelEntry { flags: AF_VIRTUALKEY | AF_ALT | AF_SYSCOMMAND, key: VK_F7 as u16, cmd: SC_MOVE as u16 },
    AccelEntry { flags: AF_VIRTUALKEY | AF_ALT | AF_SYSCOMMAND, key: VK_F8 as u16, cmd: SC_SIZE as u16 },
    AccelEntry { flags: AF_VIRTUALKEY | AF_ALT | AF_SYSCOMMAND, key: VK_SPACE as u16, cmd: SC_SYSMENU as u16 },
    AccelEntry { flags: AF_VIRTUALKEY | AF_SHIFT | AF_SYSCOMMAND, key: VK_ESC as u16, cmd: SC_SYSMENU as u16 },
    AccelEntry { flags: AF_VIRTUALKEY | AF_ALT | AF_SYSCOMMAND, key: VK_F9 as u16, cmd: SC_MINIMIZE as u16 },
    AccelEntry { flags: AF_VIRTUALKEY | AF_ALT | AF_SYSCOMMAND, key: VK_F10 as u16, cmd: SC_MAXIMIZE as u16 },
    AccelEntry { flags: AF_VIRTUALKEY | AF_ALT | AF_SYSCOMMAND, key: VK_F11 as u16, cmd: SC_HIDE as u16 },
    // F10: menu mode on the menu bar (pm_menubar.rs).
    AccelEntry { flags: AF_VIRTUALKEY | AF_SYSCOMMAND, key: VK_F10 as u16, cmd: SC_APPMENU as u16 },
    // F1: help (TODO(unverified): the command PM puts in WM_HELP's mp1).
    AccelEntry { flags: AF_VIRTUALKEY | AF_HELP, key: VK_F1 as u16, cmd: 0 },
    // Ctrl+Esc: the window list (pm_switch.rs).
    AccelEntry { flags: AF_VIRTUALKEY | AF_CONTROL | AF_SYSCOMMAND, key: VK_ESC as u16, cmd: SC_TASKMANAGER as u16 },
];

/// Whether `WM_CHAR` `(mp1, mp2)` is the keystroke accelerator `entry`
/// describes. Only key presses match. Ctrl and Alt must be held exactly as
/// the entry asks; Shift too for virtual keys and scan codes, while for a
/// character Shift is part of the character itself. Characters compare
/// without case when Ctrl or Alt is held, since such chords report the
/// key's unshifted character.
pub(super) fn accel_matches(entry: &AccelEntry, mp1: u32, mp2: u32) -> bool {
    let fs = mp1 & 0xFFFF;
    if fs & KC_KEYUP != 0 {
        return false;
    }
    let want = |af: u16| entry.flags & af != 0;
    if want(AF_CONTROL) != (fs & KC_CTRL != 0) || want(AF_ALT) != (fs & KC_ALT != 0) {
        return false;
    }
    if want(AF_LONEKEY) && fs & KC_LONEKEY == 0 {
        return false;
    }
    let key = entry.key as u32;
    if want(AF_VIRTUALKEY) || want(AF_SCANCODE) {
        if want(AF_SHIFT) != (fs & KC_SHIFT != 0) {
            return false;
        }
        return if want(AF_VIRTUALKEY) {
            fs & KC_VIRTUALKEY != 0 && mp2 >> WM_CHAR_VKEY_SHIFT == key
        } else {
            fs & KC_SCANCODE != 0 && mp1 >> WM_CHAR_SCANCODE_SHIFT == key
        };
    }
    if want(AF_SHIFT) && fs & KC_SHIFT == 0 {
        return false;
    }
    let chr = mp2 & 0xFFFF;
    if fs & KC_CHAR == 0 || chr == 0 {
        return false;
    }
    let fold = |c: u32| match char::from_u32(c) {
        Some(ch) if ch.is_ascii_alphabetic() && fs & (KC_CTRL | KC_ALT) != 0 => ch.to_ascii_lowercase() as u32,
        _ => c,
    };
    fold(chr) == fold(key)
}

/// The message an accelerator posts: `(msg, mp1, mp2)` with
/// mp2 = MPFROM2SHORT(CMDSRC_ACCELERATOR, FALSE).
pub(super) fn accel_message(entry: &AccelEntry) -> (u32, u32, u32) {
    let msg = if entry.flags & AF_SYSCOMMAND != 0 {
        WM_SYSCOMMAND
    } else if entry.flags & AF_HELP != 0 {
        WM_HELP
    } else {
        WM_COMMAND
    };
    (msg, entry.cmd as u32, CMDSRC_ACCELERATOR)
}

/// The mnemonic of a control text: the character after the first `~`.
/// `WM_QUERYDLGCODE` of a built-in control of class `class` and `style`.
pub fn dialog_code(class: &str, style: u32) -> u32 {
    match class {
        "WC_ENTRYFIELD" => DLGC_ENTRYFIELD,
        "WC_MLE" => DLGC_MLE,
        "WC_STATIC" => DLGC_STATIC,
        "WC_SCROLLBAR" => DLGC_SCROLLBAR,
        "WC_MENU" | "#Menu" => DLGC_MENU,
        "WC_BUTTON" => DLGC_BUTTON | match style & BS_PRIMARYSTYLES {
            BS_PUSHBUTTON | BS_NOTEBOOKBUTTON => DLGC_PUSHBUTTON | if style & BS_DEFAULT != 0 { DLGC_DEFAULT } else { 0 },
            BS_CHECKBOX | BS_AUTOCHECKBOX | BS_3STATE | BS_AUTO3STATE => DLGC_CHECKBOX,
            BS_RADIOBUTTON | BS_AUTORADIOBUTTON => DLGC_RADIOBUTTON,
            _ => 0,
        },
        _ => 0,
    }
}

pub(super) fn mnemonic(text: &str) -> Option<char> {
    let mut chars = text.chars();
    chars.find(|&c| c == '~')?;
    chars.next().filter(|&c| c != '~')
}

/// A control text as shown: without its `~` mnemonic marker, and the
/// character index of the mnemonic (to underline), if any.
pub(crate) fn mnemonic_label(text: &str) -> (String, Option<usize>) {
    let mut shown = String::with_capacity(text.len());
    let mut mark = None;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '~' && mark.is_none() && chars.peek().is_some_and(|&n| n != '~') {
            mark = Some(shown.chars().count());
            continue;
        }
        shown.push(c);
    }
    (shown, mark)
}

/// mp2 of a `WM_COMMAND`: MPFROM2SHORT(source, fPointer).
pub(super) fn command_mp2(source: u32, pointer: bool) -> u32 {
    source | ((pointer as u32) << 16)
}

// ── Dialog behaviour ─────────────────────────────────────────────────────────

/// Whether the virtual key in `(mp1, mp2)` is pressed (not released).
fn vkey_down(mp1: u32, mp2: u32) -> Option<u32> {
    let fs = mp1 & 0xFFFF;
    (fs & KC_VIRTUALKEY != 0 && fs & KC_KEYUP == 0).then_some(mp2 >> WM_CHAR_VKEY_SHIFT)
}

/// How `WinDefDlgProc` took a key (`Loader::dialog_char`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DialogKey {
    /// No control or default handling took it.
    Unused,
    /// Taken: the focus moved, a control was pressed.
    Used,
    /// It presses `button`, subclassed with procedure `pfn`: sent
    /// `BM_CLICK` through it.
    Press { button: u32, pfn: u32 },
}

thread_local! {
    /// This thread runs a built-in step of a call chain
    /// ([`Loader::dispatch_builtin_at_once`]).
    static BUILTIN_STEP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// How deep this thread is in [`Loader::dispatch_builtin_control`]:
    /// a field change recorded inside ([`Loader::show_field_text`]) is
    /// sent through the field's subclass when the outermost returns.
    static FIELD_DEPTH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    /// The field change waiting for that (round thirteen P2).
    static PENDING_FIELD: std::cell::RefCell<Option<FieldText>> = const { std::cell::RefCell::new(None) };
}

/// Whether a built-in step of a chain is running, which can start no chain
/// of its own ([`Loader::dispatch_builtin_at_once`]).
pub(super) fn in_builtin_step() -> bool { BUILTIN_STEP.with(std::cell::Cell::get) }

/// A spin button's or combination box's new field text (round thirteen
/// P2): `text` for field `entry` of control `control`, whose owner is then
/// told `code` (`SPBN_CHANGE` / `CBN_EFCHANGE`); `select_all` shows it
/// selected (a combination box's picked item), else the caret after it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FieldText {
    pub entry: u32,
    pub text: String,
    pub control: u32,
    pub code: u32,
    pub select_all: bool,
}

impl Loader {
    /// Button 1 on embedded dialog `hwnd`'s title bar (`FCF_TITLEBAR`, the
    /// top `chrome_title_height()` pels): the pointer is captured and the dialog
    /// follows it within its parent while the button is held, as a frame
    /// moves by its title bar; the release lets it go. `mp1` is the pointer
    /// in the dialog's coordinates. Returns whether the message was used.
    fn embedded_title_drag(&self, hwnd: u32, msg: u32, mp1: u32) -> bool {
        let (px, py) = ((mp1 & 0xFFFF) as i16 as i32, (mp1 >> 16) as i16 as i32);
        let mut wm = self.shared.window_mgr.lock_or_recover();
        match msg {
            WM_BUTTON1DOWN => {
                // Its title bar's buttons first (ADR-0069 addendum).
                let button = wm.get_window(hwnd).filter(|_| wm.is_embedded_dialog(hwnd)).and_then(|w| {
                    title_buttons(w.frame_flags, (0, 0, w.cx, w.cy)).into_iter()
                        .find(|(_, (l, b, r, t))| (*l..=*r).contains(&px) && (*b..=*t).contains(&py)).map(|(k, _)| k)
                });
                match button {
                    Some(TitleButton::SysMenu) => {
                        drop(wm);
                        self.embedded_system_menu(hwnd, false);
                        return true;
                    }
                    Some(TitleButton::Close) => {
                        drop(wm);
                        self.post_to_window(hwnd, WM_SYSCOMMAND, SC_CLOSE, (1 << 16) | CMDSRC_PUSHBUTTON);
                        return true;
                    }
                    None => {}
                }
                let on_title = wm.is_embedded_dialog(hwnd) && wm.get_window(hwnd)
                    .is_some_and(|w| w.frame_flags & FCF_TITLEBAR != 0 && py >= w.cy - chrome_title_height() && py < w.cy
                        && px >= 0 && px < w.cx);
                if !on_title { return false; }
                wm.dialog_drag = Some((hwnd, px, py));
                wm.set_capture(hwnd);
                true
            }
            WM_MOUSEMOVE => {
                let Some((_, ax, ay)) = wm.dialog_drag.filter(|d| d.0 == hwnd) else { return false };
                drop(wm);
                self.move_embedded_dialog(hwnd, (px - ax, py - ay));
                true
            }
            _ => {
                if wm.dialog_drag.is_none_or(|d| d.0 != hwnd) { return false; }
                wm.dialog_drag = None;
                wm.window_leaves_capture(hwnd);
                true
            }
        }
    }

    /// Open the system menu of embedded dialog `hwnd` (`FCF_SYSMENU`) below
    /// its system-menu button (ADR-0069 addendum): from the keyboard
    /// (`SC_SYSMENU` from the keyboard, Move highlighted) or as button 1
    /// goes down on the button (its release chooses). A chosen item is
    /// posted to the dialog as `WM_SYSCOMMAND`. Whether it opened.
    fn embedded_system_menu(&self, hwnd: u32, keyboard: bool) -> bool {
        let wm = self.shared.window_mgr.lock_or_recover();
        let Some(w) = wm.get_window(hwnd).filter(|_| wm.is_embedded_dialog(hwnd)) else { return false };
        let Some((_, (left, ..))) = title_buttons(w.frame_flags, (0, 0, w.cx, w.cy)).into_iter()
            .find(|(k, _)| *k == TitleButton::SysMenu) else { return false };
        let frame = wm.find_frame_for_hwnd(hwnd);
        let Some(f) = wm.get_window(frame).filter(|_| wm.is_frame(frame)) else { return false };
        let Some(tx) = wm.gui_tx.as_ref() else { return false };
        // The dialog's place on the desktop, as WinPopupMenu finds a
        // parent's: its frame's surface starts inside the left border.
        let (px, py, _, _) = wm.get_abs_rect_in_frame(hwnd);
        let (ox, oy) = (f.x + frame_border_width(f.frame_flags) + px, f.y + py);
        let cjk = wm.queue_codepage(hwnd).map_or(crate::gui::font::CjkRegion::Auto, crate::gui::font::CjkRegion::from_codepage);
        let request = crate::gui::message::PopupRequest {
            owner: hwnd, menu: 0, items: embedded_system_menu_items(!wm.close_disabled(hwnd)),
            face: crate::gui::font::FontSpec { cjk, ..crate::gui::font::FontSpec::system() },
            x: ox + left, y: oy + w.cy - chrome_title_height(), position_on_item: false,
            item: keyboard.then_some(SC_MOVE), default: None, buttons: 1, button_down: !keyboard, drops_down: true,
        };
        let _ = tx.send(crate::gui::GUIMessage::PopupMenu(request));
        true
    }

    /// Move embedded dialog `hwnd` by `(dx, dy)` within its parent, kept
    /// inside it so that its title bar stays in reach (Warpine's own).
    fn move_embedded_dialog(&self, hwnd: u32, (dx, dy): (i32, i32)) {
        let (nx, ny, x, y) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let Some(w) = wm.get_window(hwnd) else { return };
            let (x, y, cx, cy) = (w.x, w.y, w.cx, w.cy);
            let (pcx, pcy) = wm.get_window(w.parent).map_or((cx, cy), |p| (p.cx, p.cy));
            ((x + dx).clamp(-(cx - chrome_title_height()).max(0), (pcx - chrome_title_height()).max(0)),
             (y + dy).clamp(-(cy - chrome_title_height()).max(0), (pcy - cy).max(0)), x, y)
        };
        if (nx, ny) != (x, y) {
            self.set_window_pos(hwnd, 0, nx, ny, 0, 0, SWP_MOVE);
        }
    }

    /// `SC_MOVE` on embedded dialog `hwnd` with a title bar: a keyboard
    /// move, as a frame's (ADR-0069 addendum). The dialog takes the focus;
    /// the arrows move it `FRAME_TRACK_STEP` pels, Enter keeps it there,
    /// Esc puts it back, and the focus returns. Whether it started.
    fn embedded_key_move_start(&self, hwnd: u32) -> bool {
        let start = {
            let wm = self.shared.window_mgr.lock_or_recover();
            // A move whose dialog went away no longer counts.
            wm.is_embedded_dialog(hwnd) && wm.dialog_key_move.is_none_or(|m| !wm.is_window(m.0))
                && wm.get_window(hwnd).is_some_and(|w| w.frame_flags & FCF_TITLEBAR != 0)
        };
        if !start { return false; }
        let at = self.shared.window_mgr.lock_or_recover().get_window(hwnd).map_or((0, 0), |w| (w.x, w.y));
        let before = self.set_focus_window(hwnd);
        self.shared.window_mgr.lock_or_recover().dialog_key_move = Some((hwnd, at, before));
        true
    }

    /// A key during embedded dialog `hwnd`'s keyboard move: whether the
    /// move took it (every key does while it runs; its release too).
    fn embedded_key_move_char(&self, hwnd: u32, mp1: u32, mp2: u32) -> bool {
        use super::track::{TrackKey, FRAME_TRACK_STEP};
        let Some((_, (x0, y0), before)) = self.shared.window_mgr.lock_or_recover().dialog_key_move.filter(|m| m.0 == hwnd)
        else { return false };
        if mp1 & KC_KEYUP != 0 || mp1 & KC_VIRTUALKEY == 0 { return true; }
        let key = match mp2 >> WM_CHAR_VKEY_SHIFT {
            VK_LEFT => TrackKey::Left,
            VK_RIGHT => TrackKey::Right,
            VK_UP => TrackKey::Up,
            VK_DOWN => TrackKey::Down,
            VK_ENTER | VK_NEWLINE => TrackKey::Enter,
            VK_ESC => TrackKey::Esc,
            _ => return true,
        };
        let s = FRAME_TRACK_STEP;
        match key {
            TrackKey::Left => self.move_embedded_dialog(hwnd, (-s, 0)),
            TrackKey::Right => self.move_embedded_dialog(hwnd, (s, 0)),
            TrackKey::Up => self.move_embedded_dialog(hwnd, (0, s)),
            TrackKey::Down => self.move_embedded_dialog(hwnd, (0, -s)),
            TrackKey::Enter | TrackKey::Esc => {
                if key == TrackKey::Esc {
                    self.set_window_pos(hwnd, 0, x0, y0, 0, 0, SWP_MOVE);
                }
                self.shared.window_mgr.lock_or_recover().dialog_key_move = None;
                self.set_focus_window(before);
            }
        }
        true
    }

    /// The chrome of embedded dialog `hwnd` (ADR-0069), drawn inside its
    /// rectangle `(x, y, cx, cy)` in the frame's surface as the compositor
    /// draws a dialog frame's: a title bar with the dialog's text along its
    /// top for `FCF_TITLEBAR`, a border for `FCF_BORDER` / `FCF_DLGBORDER` /
    /// `FCF_SIZEBORDER`. An embedded dialog is never the active window, so
    /// its title bar has the inactive colours; with `FCF_SYSMENU` it has a
    /// system-menu and a Close button (`title_buttons`).
    pub(crate) fn paint_embedded_dialog_chrome(&self, d: &super::Painter, hwnd: u32,
                                               (x, y, cx, cy): (i32, i32, i32, i32)) {
        use crate::gui::font::{self, FontSpec};
        use crate::gui::surface::{DrawOp, Mix};
        let (flags, title, title_bg, title_fg) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let Some(w) = wm.get_window(hwnd) else { return };
            (w.frame_flags, w.text.clone(),
             wm.sys_colors.get(SYSCLR_INACTIVETITLE).unwrap_or(CHROME_TITLE_INACTIVE),
             wm.sys_colors.get(SYSCLR_INACTIVETITLETEXT).unwrap_or(CHROME_TEXT_COLOR))
        };
        let (right, top) = (x + cx - 1, y + cy - 1);
        if flags & FCF_TITLEBAR != 0 {
            let bottom = top + 1 - chrome_title_height();
            d.fill((x, bottom, right, top), title_bg);
            // The hairline between the title bar and what lies below it.
            d.fill((x, bottom, right, bottom), CHROME_SHADOW_COLOR);
            let buttons = title_buttons(flags, (x, y, cx, cy));
            let mut text_left = x + TITLE_TEXT_INSET;
            let mut text_right = right + 1 - TITLE_TEXT_INSET;
            for &(kind, rect) in &buttons {
                paint_title_button(d, kind, rect);
                match kind {
                    TitleButton::SysMenu => text_left = rect.2 + 1 + TITLE_TEXT_GAP,
                    TitleButton::Close => text_right = rect.0 - TITLE_TEXT_INSET,
                }
            }
            let face = FontSpec { cjk: d.cjk, ..FontSpec::system_bold() };
            let line_h = font::SYSTEM_FONT_PX as i32;
            let line_bottom = bottom + (chrome_title_height() - line_h + 1) / 2;
            let text = font::fit_text(&title, (text_right - text_left).max(0), face).to_string();
            d.op(DrawOp::TextFont { x: text_left, y: line_bottom + font::metrics(face).descent,
                                    text, color: title_fg, font: face, mix: Mix::Overpaint });
        }
        if frame_border_width(flags) == 0 { return; }
        // A sizing border is a raised bevel; a plain or dialog border a dark
        // outline; both with a face-coloured inner ring.
        let outer = if flags & FCF_SIZEBORDER != 0 {
            (CHROME_LIGHT_COLOR, CHROME_SHADOW_COLOR)
        } else {
            (CHROME_SHADOW_COLOR, CHROME_SHADOW_COLOR)
        };
        for (i, (lit, shaded)) in [outer, (CHROME_FACE_COLOR, CHROME_FACE_COLOR)].into_iter().enumerate()
            .take(CHROME_BORDER_W as usize)
        {
            let i = i as i32;
            let (l, b, r, t) = (x + i, y + i, right - i, top - i);
            d.fill((l, t, r, t), lit);
            d.fill((l, b, l, t), lit);
            d.fill((l, b, r, b), shaded);
            d.fill((r, b, r, t), shaded);
        }
    }

    /// Queue `msg` for `hwnd` on its message queue.
    /// Within the queue's bound (code review 2026-12-04).
    pub(super) fn post_to_window(&self, hwnd: u32, msg: u32, mp1: u32, mp2: u32) -> bool {
        self.shared.window_mgr.lock_or_recover().post_msg(hwnd, msg, mp1, mp2)
    }

    /// Translate a `WM_CHAR` for `hwnd` through the accelerator tables of
    /// its frame (or dialog), of the message queue and of the system, in that
    /// order. Returns the message to deliver instead — addressed to the
    /// frame's client, or to the dialog — or `None` when nothing matches.
    pub(crate) fn translate_accelerator(&self, hwnd: u32, mp1: u32, mp2: u32) -> Option<OS2Message> {
        let (frame, target, entry) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let frame = wm.find_frame_for_hwnd(hwnd);
            let queue = wm.get_window(hwnd).map_or(0, |w| w.hmq);
            let entry = [wm.accel_table_of(frame), wm.accel_table_of_queue(queue)].into_iter().flatten()
                .flat_map(|t| t.iter()).find(|e| accel_matches(e, mp1, mp2)).cloned();
            (frame, wm.frame_to_client.get(&frame).copied().unwrap_or(frame), entry)
        };
        // A key of neither table: a mnemonic of the frame's menu bar, which
        // has opened its pull-down or posted its command with it.
        if entry.is_none() && self.menu_mnemonic(frame, mp1, mp2) {
            return Some(OS2Message { hwnd: target, msg: WM_NULL, mp1: 0, mp2: 0, time: 0, x: 0, y: 0, wide: None });
        }
        let entry = entry.or_else(|| SYSTEM_ACCELS.iter().find(|e| accel_matches(e, mp1, mp2)).cloned())?;
        let (msg, mp1, mp2) = self.accel_command(frame, &entry);
        Some(OS2Message { hwnd: target, msg, mp1, mp2, time: 0, x: 0, y: 0, wide: None })
    }

    /// Replace a keystroke in `msg` with the accelerator it stands for.
    pub(crate) fn translate_queued_accelerator(&self, msg: &mut OS2Message) {
        // Keyboard menu mode takes the keys first (pm_menubar.rs).
        if self.menu_mode_message(msg) {
            return;
        }
        if msg.msg == WM_CHAR
            && let Some(translated) = self.translate_accelerator(msg.hwnd, msg.mp1, msg.mp2)
        {
            *msg = translated;
        }
    }

    /// Dismiss dialog `hwnd` with `result`: it is hidden, "and re-enables
    /// any windows that were disabled by WinProcessDlg or WinGetDlgMsg"
    /// (`WinDismissDlg`), then its modal loop, if it has one, ends.
    /// A standard file / font dialog writes its structure back first.
    pub(super) fn dismiss_dialog(&self, hwnd: u32, result: u32) {
        self.std_dialog_dismissed(hwnd, result);
        let focus = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            if let Some(win) = wm.get_window_mut(hwnd) {
                win.dialog_dismissed = true;
                win.dialog_result = result;
            }
            wm.end_modal_dialog(hwnd);
            if let Some(mq_arc) = wm.find_hmq_for_hwnd(hwnd).and_then(|hmq| wm.get_mq(hmq)) {
                mq_arc.lock_or_recover().cond.notify_one();
            }
            wm.focus_hwnd()
        };
        self.repaint_control(focus);
    }

    /// `WinDismissDlg(hwndDlg, usResult)`: FALSE for a window that is
    /// neither a dialog nor another frame `WinProcessDlg` may run.
    pub(super) fn win_dismiss_dlg(&self, tid: u32, hwnd: u32, result: u32) -> ApiResult {
        let dialog = {
            let Some(wm) = self.checked_hwnd(tid, hwnd, false) else { return ApiResult::Normal(0) };
            wm.is_dialog(hwnd) || wm.is_frame(hwnd)
        };
        if !dialog { return self.pm_fail(tid, PMERR_INVALID_HWND); }
        self.dismiss_dialog(hwnd, result);
        ApiResult::Normal(1)
    }

    /// `WinDefDlgProc(WM_CHAR)`: [`Self::dialog_char`], and a mnemonic no
    /// built-in control has asked of the application's own controls
    /// (`WM_MATCHMNEMONIC`, a call chain stopping at the first TRUE).
    /// "In other instances, if an owner exists the message is sent to the
    /// owner, otherwise rc is set to FALSE."
    fn dialog_char_result(&self, tid: u32, hwnd: u32, mp1: u32, mp2: u32) -> ApiResult {
        let to_owner = || self.send_to_owner(tid, hwnd, WM_CHAR, mp1, mp2);
        // A disabled one is the owner of a modal dialog that did not use the
        // key: its own buttons are not to be pressed.
        let disabled = self.shared.window_mgr.lock_or_recover().get_window(hwnd).is_some_and(|w| w.style & WS_DISABLED != 0);
        if disabled { return to_owner(); }
        match self.dialog_char(hwnd, mp1, mp2) {
            DialogKey::Used => return ApiResult::Normal(1),
            // A subclassed button is pressed through its procedure, as
            // `BM_CLICK` (round nine P3).
            DialogKey::Press { button, pfn } => {
                let step = CallStep::send(pfn, button, BM_CLICK, 1, 0);
                return self.start_chain(CallChain::new(tid, vec![step], false, ChainThen::Return(1)));
            }
            DialogKey::Unused => {}
        }
        let fs = mp1 & 0xFFFF;
        let Some(ch) = char::from_u32(mp2 & 0xFF).filter(|c| c.is_ascii_alphanumeric())
            .filter(|_| fs & KC_KEYUP == 0 && fs & KC_CHAR != 0 && fs & KC_CTRL == 0) else { return to_owner() };
        let controls = self.mnemonic_candidates(hwnd);
        if controls.is_empty() { return to_owner(); }
        let steps = controls.iter().map(|&(h, pfn)| {
            let mut s = CallStep::send(pfn, h, WM_MATCHMNEMONIC, ch as u32, 0);
            if let CallStep::Guest { stop_on_true, .. } = &mut s { *stop_on_true = true; }
            s
        }).collect();
        self.start_chain(CallChain::new(tid, steps, false, ChainThen::DialogMnemonic { dlg: hwnd }))
    }

    /// The application's own controls of dialog `hwnd` that a mnemonic may
    /// match, in order, with their procedures.
    fn mnemonic_candidates(&self, hwnd: u32) -> Vec<(u32, u32)> {
        let wm = self.shared.window_mgr.lock_or_recover();
        wm.dialog_items(hwnd).into_iter()
            .filter(|&h| wm.is_guest_control(h) && wm.get_window(h).is_some_and(|w| w.style & WS_DISABLED == 0))
            .filter_map(|h| wm.get_window(h).map(|w| (h, w.pfn_wp)))
            .collect()
    }

    /// The `WM_MATCHMNEMONIC` chain of dialog `dlg` ended: the control that
    /// answered TRUE (the last one asked) takes the focus.
    pub(crate) fn dialog_mnemonic_done(&self, dlg: u32, chain: &super::pm_hook::CallChain) -> super::pm_hook::ChainEnd {
        if !chain.stopped { return super::pm_hook::ChainEnd::Return(0); }
        let h = chain.answered;
        let still_there = h != 0 && {
            let wm = self.shared.window_mgr.lock_or_recover();
            wm.is_window(h) && wm.dialog_items(dlg).contains(&h)
        };
        if still_there { self.set_focus_window(h); }
        super::pm_hook::ChainEnd::Return(1)
    }

    /// Tab / Shift+Tab (`WM_CHAR` `mp1` / `mp2`) reaching `WinDefWindowProc`
    /// of `hwnd`, a window that is not a dialog with dialogs embedded in it
    /// and the focus on one of its controls: the focus moves to the next
    /// tab stop among its controls and the embedded dialogs' (ADR-0069).
    /// Returns whether the key was used.
    pub(super) fn tab_around_embedded_dialogs(&self, hwnd: u32, mp1: u32, mp2: u32) -> bool {
        let Some(vk @ (VK_TAB | VK_BACKTAB)) = vkey_down(mp1, mp2) else { return false };
        let backward = vk == VK_BACKTAB || mp1 & KC_SHIFT != 0;
        let next = self.shared.window_mgr.lock_or_recover().tab_around_embedded_dialogs(hwnd, backward);
        match next {
            Some(next) => {
                self.set_focus_window(next);
                true
            }
            None => false,
        }
    }

    /// The keyboard part of `WinDefDlgProc` for `WM_CHAR` on dialog `hwnd`:
    /// keys the focused control did not use: whether the key was used, or
    /// a subclassed button it presses.
    pub(super) fn dialog_char(&self, hwnd: u32, mp1: u32, mp2: u32) -> DialogKey {
        let fs = mp1 & 0xFFFF;
        if fs & KC_KEYUP != 0 {
            return DialogKey::Unused;
        }
        // A character no control took: a mnemonic, typed plainly (the focus
        // is on a button) or with Alt.
        if fs & KC_CHAR != 0 && fs & KC_CTRL == 0
            && let Some(ch) = char::from_u32(mp2 & 0xFF).filter(char::is_ascii_alphanumeric)
        {
            return self.dialog_mnemonic(hwnd, ch);
        }
        let Some(vk) = vkey_down(mp1, mp2) else { return DialogKey::Unused };
        let shift = mp1 & KC_SHIFT != 0;
        match vk {
            // Out of a notebook's page to its tabs.
            VK_UP if self.page_key_to_notebook(hwnd, mp1, mp2) => DialogKey::Used,
            VK_TAB | VK_BACKTAB => {
                let backward = vk == VK_BACKTAB || shift;
                let next = self.shared.window_mgr.lock_or_recover().next_tab_stop(hwnd, backward);
                if let Some(next) = next {
                    self.set_focus_window(next);
                }
                DialogKey::Used
            }
            VK_LEFT | VK_UP | VK_RIGHT | VK_DOWN => {
                let backward = matches!(vk, VK_LEFT | VK_UP);
                let next = {
                    let wm = self.shared.window_mgr.lock_or_recover();
                    wm.next_in_group(hwnd, backward).map(|h| {
                        (h, wm.get_window(h).is_some_and(|w| pm_button::cursor_selects(w.style)))
                    })
                };
                match next {
                    Some((next, select)) => {
                        self.set_focus_window(next);
                        // The cursor moves the selection along an auto-radio group.
                        if select { self.press_dialog_button(next) } else { DialogKey::Used }
                    }
                    None => DialogKey::Unused,
                }
            }
            VK_NEWLINE | VK_ENTER => {
                let button = {
                    let wm = self.shared.window_mgr.lock_or_recover();
                    let focus = wm.focus_hwnd();
                    if wm.find_frame_for_hwnd(focus) == hwnd && wm.is_push_button(focus) {
                        Some(focus)
                    } else {
                        wm.default_button(hwnd)
                    }
                };
                button.map_or(DialogKey::Unused, |button| self.press_dialog_button(button))
            }
            VK_ESC => {
                self.post_to_window(hwnd, WM_COMMAND, DID_CANCEL, command_mp2(CMDSRC_PUSHBUTTON, false));
                DialogKey::Used
            }
            _ => DialogKey::Unused,
        }
    }

    /// The mnemonic of `button` was typed: it takes the focus and is
    /// pressed. (The page of `WM_CHAR` in dialogs presses it only when it
    /// has the focus already, so with the second key; unverified.)
    fn mnemonic_presses(&self, button: u32) -> DialogKey {
        let takes = self.shared.window_mgr.lock_or_recover().can_take_focus(button);
        if takes { self.set_focus_window(button); }
        self.press_dialog_button(button)
    }

    /// A dialog's key presses `button`: at once for Warpine's own, or,
    /// subclassed, through its procedure (round nine P3: the subclass was
    /// passed by).
    fn press_dialog_button(&self, button: u32) -> DialogKey {
        let subclass = self.shared.window_mgr.lock_or_recover().subclass_proc(button);
        match subclass {
            Some(pfn) => DialogKey::Press { button, pfn },
            None => {
                self.click_button(button, false);
                DialogKey::Used
            }
        }
    }

    /// Mnemonic `ch` in dialog `hwnd`: the control whose text marks `ch`
    /// with `~` is activated — a button is clicked, a static label passes the
    /// focus to the next control that can take it (the field it labels), any
    /// other control takes the focus. Returns whether a control matched.
    fn dialog_mnemonic(&self, hwnd: u32, ch: char) -> DialogKey {
        let (target, is_button) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let controls = wm.builtin_control_descendants(hwnd);
            let Some(i) = controls.iter().position(|&h| {
                wm.get_window(h).is_some_and(|w| {
                    w.style & WS_DISABLED == 0
                        && mnemonic(&w.text).is_some_and(|m| m.eq_ignore_ascii_case(&ch))
                })
            }) else { return DialogKey::Unused };
            let h = controls[i];
            match wm.get_window(h).map(|w| w.class_name.as_str()) {
                Some("WC_BUTTON") => (Some(h), true),
                Some("WC_STATIC") => (controls[i + 1..].iter().copied().find(|&c| wm.can_take_focus(c)), false),
                _ => (Some(h).filter(|&c| wm.can_take_focus(c)), false),
            }
        };
        match target {
            Some(button) if is_button => return self.mnemonic_presses(button),
            Some(control) => { self.set_focus_window(control); }
            None => {}
        }
        DialogKey::Used
    }

    /// A button was clicked (`pointer`: with the mouse): a push button posts
    /// `WM_COMMAND` — or `WM_SYSCOMMAND` / `WM_HELP` for `BS_SYSCOMMAND` /
    /// `BS_HELP` — with its id and `CMDSRC_PUSHBUTTON` to its owner; other
    /// buttons notify `WM_CONTROL` / `BN_CLICKED`.
    pub(crate) fn click_button(&self, hwnd: u32, pointer: bool) {
        self.click(hwnd, pointer, false);
    }

    /// [`Self::click_button`] as the result of a guest call into the
    /// button (a pointer's click, Space, `BM_CLICK`): a subclassed button
    /// whose state the click changes, the clicked one or another of its
    /// radio group, is sent `BM_SETCHECK` through its procedure, as a call
    /// chain on the calling thread, then `result` is returned (round nine
    /// follow-ups; Warpine's choice, unverified: the PM Reference says
    /// only that the auto styles change their state themselves).
    pub(super) fn click_button_result(&self, hwnd: u32, pointer: bool, result: u32) -> ApiResult {
        // A built-in step of a running chain takes no chain of its own
        // (`dispatch_builtin_at_once`): the states change at once there.
        let sends = self.click(hwnd, pointer, !BUILTIN_STEP.with(std::cell::Cell::get));
        if sends.is_empty() { return ApiResult::Normal(result); }
        let tid = super::interrupt::current_vcpu().unwrap_or(0);
        let steps = sends.into_iter().map(|(pfn, h, state)| CallStep::send(pfn, h, BM_SETCHECK, state, 0)).collect();
        self.start_chain(CallChain::new(tid, steps, false, ChainThen::Return(result)))
    }

    /// Run `f`, a built-in control's handling of a message
    /// ([`Self::dispatch_builtin_control`]): a field text it changed of a
    /// spin button or combination box whose field the program subclassed
    /// ([`Self::show_field_text`]) is sent `WM_SETWINDOWPARAMS` through that
    /// subclass when the outermost handling returns, as a call chain giving
    /// back its result, the owner told after it (round thirteen P2; it was
    /// set directly, past the subclass). A handling whose result is a chain
    /// already, or a built-in step of one, has it set directly.
    pub(crate) fn with_field_texts(&self, f: impl FnOnce() -> ApiResult) -> ApiResult {
        let outer = FIELD_DEPTH.with(|d| { let v = d.get(); d.set(v.saturating_add(1)); v == 0 });
        let r = f();
        // What a list or field in it told the combination box or spin button
        // is part of the same handling.
        if outer { self.hear_own_parts(); }
        FIELD_DEPTH.with(|d| d.set(d.get().saturating_sub(1)));
        if !outer { return r; }
        let Some(field) = PENDING_FIELD.with(|p| p.borrow_mut().take()) else { return r };
        if let ApiResult::Normal(result) = r {
            let tid = super::interrupt::current_vcpu().unwrap_or(0);
            if let Some(chain) = self.set_field_through_proc(tid, &field, result) { return chain; }
        }
        self.set_field_directly(field);
        r
    }

    /// Show `field`'s text: kept for its subclass when the field is
    /// subclassed and this is a built-in control's handling inside an API
    /// call of any thread of the program ([`Self::with_field_texts`]; a
    /// field of another thread's gets it as a send across threads), else
    /// set at once with its caret, the
    /// control repainted and its owner told.
    pub(crate) fn show_field_text(&self, field: FieldText) {
        let through = FIELD_DEPTH.with(std::cell::Cell::get) > 0 && !BUILTIN_STEP.with(std::cell::Cell::get)
            && self.shared.window_mgr.lock_or_recover().subclass_proc(field.entry).is_some()
            && super::interrupt::current_vcpu().is_some() && self.params_proc(field.entry).is_some();
        if !through { return self.set_field_directly(field); }
        // Asked for by the box and by its list's notification: one change.
        if PENDING_FIELD.with(|p| p.borrow().as_ref().is_some_and(|f| f.entry == field.entry && f.text == field.text)) { return; }
        // One change a handling: an earlier one is set at once.
        if let Some(earlier) = PENDING_FIELD.with(|p| p.borrow_mut().replace(field)) {
            self.set_field_directly(earlier);
        }
    }

    /// Set `field`'s text in its entry field directly, its caret placed,
    /// repaint it and tell the owner.
    pub(crate) fn set_field_directly(&self, field: FieldText) {
        {
            let cp = self.window_codepage(field.entry);
            let mut wm = self.shared.window_mgr.lock_or_recover();
            // (The limit of a spin button's field is for what is typed: a
            // number cut would be another one.)
            let cut = !wm.is_spin(field.control);
            let Some(e) = wm.get_window_mut(field.entry) else { return };
            e.text = if cut { super::pm_entry::within_limit(e, &field.text, cp) } else { field.text };
            e.mle.changed = true;
        }
        self.field_text_settled(field.entry, field.control, field.code, field.select_all);
    }

    /// A field's text is in place (set directly or through its subclass):
    /// its caret after it or all of it selected, the field repainted, the
    /// control's owner told `code`.
    pub(crate) fn field_text_settled(&self, entry: u32, control: u32, code: u32, select_all: bool) {
        {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let Some(e) = wm.get_window_mut(entry) else { return };
            let n = e.text.chars().count();
            (e.edit_anchor, e.edit_caret, e.edit_scroll) = if select_all { (0, n, 0) } else { (n, n, 0) };
        }
        self.repaint_control(entry);
        self.shared.window_mgr.lock_or_recover().notify_owner(control, code, control);
        self.field_moved(entry);
    }

    /// [`Self::dispatch_builtin_control`] for a built-in step of a call
    /// chain, whose result must be a value: a click there changes the
    /// states of subclassed buttons at once, not through a chain of its
    /// own (which the step could not run).
    pub(crate) fn dispatch_builtin_at_once(&self, hwnd: u32, msg: u32, mp1: u32, mp2: u32) -> ApiResult {
        let was = BUILTIN_STEP.with(|s| s.replace(true));
        let result = self.dispatch_builtin_control(hwnd, msg, mp1, mp2);
        BUILTIN_STEP.with(|s| s.set(was));
        result
    }

    /// A click on button `hwnd`; with `through_subclasses`, the subclassed
    /// buttons whose state it changes are returned to be sent `BM_SETCHECK`
    /// (see [`Self::click_button_result`]), else changed at once.
    fn click(&self, hwnd: u32, pointer: bool, through_subclasses: bool) -> Vec<(u32, u32, u32)> {
        let (owner, id, style, twice) = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let owner = wm.notify_target(hwnd);
            let Some(w) = wm.get_window_mut(hwnd) else { return Vec::new() };
            // The second of a double click ended here, whatever comes of it.
            let twice = w.control_state.remove(&super::pm_button::PRESSED_TWICE_KEY).is_some();
            if w.style & WS_DISABLED != 0 { return Vec::new(); }
            (owner, w.id & 0xFFFF, w.style, twice)
        };
        // Auto check boxes and radio buttons change their state themselves.
        let sends = if through_subclasses {
            self.select_button_through_subclasses(hwnd)
        } else {
            self.select_button(hwnd);
            Vec::new()
        };
        if owner == 0 {
            return sends;
        }
        if super::pm_button::is_push_kind(style) {
            // "BS_HELP takes precedence" (PM Reference).
            let msg = if style & BS_HELP != 0 {
                WM_HELP
            } else if style & BS_SYSCOMMAND != 0 {
                WM_SYSCOMMAND
            } else {
                WM_COMMAND
            };
            self.post_to_window(owner, msg, id, command_mp2(CMDSRC_PUSHBUTTON, pointer));
        } else {
            self.shared.window_mgr.lock_or_recover().notify_owner(hwnd, if twice { BN_DBLCLICKED } else { BN_CLICKED }, hwnd);
        }
        sends
    }

    /// `WinDefDlgProc`: default processing of a dialog message.
    pub(crate) fn def_dlg_proc(&self, hwnd: u32, msg: u32, mp1: u32, mp2: u32) -> ApiResult {
        // A dialog's title through its parameters, as WinDefWindowProc's
        // (ADR-0209).
        if let Some(r) = self.window_params_default(hwnd, msg, mp1) { return ApiResult::Normal(r); }
        let tid = super::interrupt::current_vcpu().unwrap_or(0);
        if let Some(r) = self.place_default(tid, hwnd, msg, mp1) { return r; }
        match msg {
            // FALSE: the focus chosen when the dialog was created stays.
            WM_INITDLG => ApiResult::Normal(0),
            WM_PAINT => self.dispatch_builtin_control(hwnd, WM_PAINT, 0, 0),
            // A keyboard move of an embedded dialog takes the keys first.
            WM_CHAR if self.embedded_key_move_char(hwnd, mp1, mp2) => ApiResult::Normal(1),
            WM_CHAR => self.dialog_char_result(tid, hwnd, mp1, mp2),
            // An embedded dialog's title bar moves it (ADR-0069 addendum).
            WM_BUTTON1DOWN | WM_MOUSEMOVE | WM_BUTTON1UP if self.embedded_title_drag(hwnd, msg, mp1) => ApiResult::Normal(1),
            // Any command ends the dialog with the command value as result.
            WM_COMMAND => {
                self.dismiss_dialog(hwnd, mp1 & 0xFFFF);
                ApiResult::Normal(0)
            }
            WM_SYSCOMMAND if mp1 & 0xFFFF == SC_CLOSE => {
                // Not with Close disabled in the system menu (pm_menuitems.rs).
                if !self.shared.window_mgr.lock_or_recover().close_disabled(hwnd) {
                    self.post_to_window(hwnd, WM_CLOSE, 0, 0);
                }
                ApiResult::Normal(0)
            }
            // An embedded dialog moves with the keyboard (ADR-0069
            // addendum); a dialog of its own is a frame (below).
            WM_SYSCOMMAND if mp1 & 0xFFFF == SC_MOVE && self.embedded_key_move_start(hwnd) => ApiResult::Normal(0),
            // Its system menu, below its title bar's button (ADR-0069
            // addendum); mp2's high word says whether the pointer asked.
            WM_SYSCOMMAND if mp1 & 0xFFFF == SC_SYSMENU && self.embedded_system_menu(hwnd, mp2 >> 16 == 0) => ApiResult::Normal(0),
            // F10 or a lone Alt: keyboard menu mode on the dialog's menu
            // bar, if it has one (pm_menubar.rs).
            WM_SYSCOMMAND if mp1 & 0xFFFF == SC_APPMENU => {
                self.app_menu(hwnd);
                ApiResult::Normal(0)
            }
            // The window list (pm_switch.rs), the system menu and keyboard
            // move / size (pm_sysmenu.rs).
            WM_SYSCOMMAND if let Some(r) = self.outward_syscommand(tid, hwnd, mp1 & 0xFFFF, mp2) => r,
            WM_SYSCOMMAND => {
                let cmd = mp1 & 0xFFFF;
                // No caller thread here: the dialog's.
                let tid = {
                    let wm = self.shared.window_mgr.lock_or_recover();
                    wm.get_window(hwnd).and_then(|w| wm.queue_thread(w.hmq)).unwrap_or(0)
                };
                if cmd == SC_TASKMANAGER {
                    self.show_window_list(tid, hwnd);
                } else if !self.window_list_pick(tid, cmd) {
                    self.frame_syscommand(hwnd, cmd, mp2);
                }
                ApiResult::Normal(0)
            }
            WM_CLOSE => {
                self.dismiss_dialog(hwnd, DID_CANCEL);
                ApiResult::Normal(0)
            }
            // "For WM_* messages other than those specified in this section
            // the Default Dialog Procedure takes the same action … as in
            // Frame Control Window Processing": its menu bar, help, its
            // borders, icon and tracking.
            _ => self.def_window_proc(tid, hwnd, msg, mp1, mp2),
        }
    }
}

impl Loader {
    /// WinDlgBox: a dialog from a resource, run until it is dismissed.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn win_dlg_box(&self, vcpu_id: u32, hwnd_parent: u32, hwnd_owner: u32, pfn_dlg_proc: u32, hmod: u32, id_dlg: u32,
                   create_params: GuestPtr) -> ApiResult {
        let hwnd_owner = self.shared.window_mgr.lock_or_recover().dialog_owner(hwnd_parent, hwnd_owner);
        let made = self.make_dialog(vcpu_id, hwnd_parent, hwnd_owner, pfn_dlg_proc, hmod, id_dlg);
        // No dialog made (a parent or owner that is gone): no loop.
        if made.0 == 0 { return ApiResult::Normal(DID_ERROR); }
        // WM_INITDLG sent, then the modal loop (round eight R3).
        self.start_dialog(vcpu_id, made, pfn_dlg_proc, self.mparam_of(create_params), true)
    }

    /// WinProcessDlg: run the modal dialog loop.
    pub(super) fn win_process_dlg(&self, vcpu_id: u32, hwnd_dlg: u32) -> ApiResult {
        debug!("  [VCPU {}] WinProcessDlg hwnd={}", vcpu_id, hwnd_dlg);
        let Some(mut wm) = self.checked_hwnd(vcpu_id, hwnd_dlg, false) else { return ApiResult::Normal(DID_CANCEL) };
        let pfn_wp = wm.get_window(hwnd_dlg).map(|w| w.pfn_wp).unwrap_or(0);
        let hmq = wm.find_hmq_for_hwnd(hwnd_dlg).unwrap_or(0);
        if pfn_wp == 0 || hmq == 0 {
            return ApiResult::Normal(DID_CANCEL);
        }
        // The loop reads this thread's queue: another thread's dialog would
        // have it take that thread's messages, its WM_QUIT among them
        // (TODO(unverified): what OS/2 answers).
        if wm.thread_queue(vcpu_id) != Some(hmq) {
            drop(wm);
            self.pm_error(vcpu_id, PMERR_INVALID_HWND);
            return ApiResult::Normal(DID_CANCEL);
        }
        // Modal until dismissed; the dialog stays for WinDestroyWindow.
        wm.begin_modal_dialog(hwnd_dlg, false);
        wm.dialog_loop_begins(hwnd_dlg);
        drop(wm);
        ApiResult::DlgRunLoop { dlg_proc: pfn_wp, hwnd_dlg, hmq }
    }

    /// WinQueryDlgItemText: the text of a dialog's item.
    pub(super) fn win_query_dlg_item_text(&self, vcpu_id: u32, hwnd_dlg: u32, id_item: u32, cch_max: usize,
                               buffer_ptr: GuestPtr) -> ApiResult {
        let process_cp = self.process_codepage();
        let Some(mut wm) = self.checked_hwnd(vcpu_id, hwnd_dlg, false) else { return ApiResult::Normal(0) };
        let cp = wm.queue_codepage(hwnd_dlg).unwrap_or(process_cp);
        let item = wm.find_child_by_id(hwnd_dlg, id_item);
        let text = item.map(|h| wm.text_asked(h)).unwrap_or_default();
        drop(wm);
        // An item the dialog does not have is an invalid window
        // (PM Reference: PMERR_INVALID_HWND); the buffer gets an
        // empty string.
        if item.is_none() {
            self.pm_error(vcpu_id, PMERR_INVALID_HWND);
            // The empty string, where there is room.
            if cch_max > 0 { let _ = self.write_bytes_at(buffer_ptr, &[0]); } // best effort: the call fails with PMERR_INVALID_HWND either way
            return ApiResult::Normal(0);
        }
        // WinQueryWindowText on the item (ADR-0209).
        if let Some(item) = item && let Some(r) = self.query_text_through_proc(vcpu_id, item, cch_max, buffer_ptr) { return r; }
        match self.write_text_out(buffer_ptr, cch_max, &super::codepage::cp_encode(&text, cp), cp) {
            Some(n) => ApiResult::Normal(n),
            None => self.pm_fail(vcpu_id, PMERR_INVALID_PARAMETERS),
        }
    }

    /// WinSetDlgItemText: the text of a dialog's item, set.
    pub(super) fn win_set_dlg_item_text(&self, vcpu_id: u32, hwnd_dlg: u32, id_item: u32, psz_text: GuestPtr) -> ApiResult {
        // check only: the text is read from guest memory first;
        // set_dlg_item_text looks the item up again under its lock.
        if !self.pm_check_hwnd(vcpu_id, hwnd_dlg, false) { return ApiResult::Normal(0); }
        let text = self.window_text_at(psz_text, self.window_codepage(hwnd_dlg));
        self.set_item_text(vcpu_id, hwnd_dlg, id_item, text)
    }

    /// The text of item `id_item` of `hwnd_dlg`, set for a call.
    pub(super) fn set_item_text(&self, vcpu_id: u32, hwnd_dlg: u32, id_item: u32, text: String) -> ApiResult {
        // An item with a procedure of the program's sets it itself
        // (ADR-0209: WinSetWindowText on the item).
        let item = self.shared.window_mgr.lock_or_recover().find_child_by_id(hwnd_dlg, id_item);
        if let Some(item) = item && let Some(r) = self.set_text_through_proc(vcpu_id, item, &text) { return r; }
        // An item the dialog does not have is an invalid window
        // (PM Reference: PMERR_INVALID_HWND, FALSE).
        if !self.set_dlg_item_text(hwnd_dlg, id_item, text) {
            self.pm_error(vcpu_id, PMERR_INVALID_HWND);
            return ApiResult::Normal(0);
        }
        ApiResult::Normal(1)
    }

    /// WinSendDlgItemMsg: a message to a dialog's item.
    pub(super) fn win_send_dlg_item_msg(&self, vcpu_id: u32, hwnd_dlg: u32, id_item: u32, msg: u32, mp1: u32,
                             mp2: u32) -> ApiResult {
        let item = {
            let Some(wm) = self.checked_hwnd(vcpu_id, hwnd_dlg, false) else { return ApiResult::Normal(0) };
            wm.find_child_by_id(hwnd_dlg, id_item)
        };
        // As WinSendMsg(WinWindowFromID(...)), to NULLHANDLE without the item.
        let Some(item) = item else { return self.pm_fail(vcpu_id, PMERR_INVALID_HWND) };
        // A WE program's message parameters whole (ADR-0188 addendum 2).
        self.win_send_msg(vcpu_id, item, msg, super::we_exec::mparam(3, mp1), super::we_exec::mparam(4, mp2))
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::vm_backend::mock::MockVcpu;
    use super::super::pm_win::tests::{TEST_CODEPAGE, write_stack};
    use super::*;
    use super::super::res_templates::{ctl_data_at, DlgItem, DI_OFF_PRESPARAMS, DLGTITEM_SIZE, DT_HEADER_SIZE, NO_OFFSET};

    /// The `DLGTEMPLATE` Open Watcom `wrc` builds for the About dialog of
    /// `samples/pm_menu_dlg_test/pm_menu_dlg_test.rc` (copied from its .res).
    pub(in crate::loader) const ABOUT_DIALOG: &[u8] = &[
        0xa7, 0x00, 0x00, 0x00, 0x52, 0x03, 0x0e, 0x00, 0x01, 0x00, 0xff, 0xff, 0x00, 0x00,
        // DLGTITEM 0: the dialog (WC_FRAME), 2 children
        0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x01, 0x00, 0x19, 0x00, 0x68, 0x00,
        0x80, 0x00, 0x00, 0x94, 0x28, 0x00, 0x28, 0x00, 0xb4, 0x00, 0x50, 0x00,
        0x65, 0x00, 0xff, 0xff, 0x82, 0x00,
        // DLGTITEM 1: LTEXT
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x05, 0x00, 0x1d, 0x00, 0x86, 0x00,
        0x01, 0x00, 0x00, 0x80, 0x0a, 0x00, 0x2d, 0x00, 0xa0, 0x00, 0x0e, 0x00,
        0x2d, 0x01, 0xff, 0xff, 0xff, 0xff,
        // DLGTITEM 2: DEFPUSHBUTTON
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x03, 0x00, 0x02, 0x00, 0xa4, 0x00,
        0x00, 0x04, 0x02, 0x80, 0x3c, 0x00, 0x0a, 0x00, 0x32, 0x00, 0x0e, 0x00,
        0x01, 0x00, 0xff, 0xff, 0xff, 0xff,
        // String pool: title, frame control data, label, button text
        b'A', b'b', b'o', b'u', b't', b' ', b'P', b'M', b' ', b'M', b'e', b'n', b'u', b'/',
        b'D', b'i', b'a', b'l', b'o', b'g', b' ', b'T', b'e', b's', b't', 0x00,
        0x03, 0x00, 0x00, 0x00,
        b'W', b'a', b'r', b'p', b'i', b'n', b'e', b' ', b'P', b'M', b' ', b'M', b'e', b'n',
        b'u', b' ', b'&', b' ', b'D', b'i', b'a', b'l', b'o', b'g', b' ', b'T', b'e', b's',
        b't', 0x00, b'O', b'K', 0x00,
    ];

    #[test]
    fn parses_the_wrc_about_dialog() {
        assert_eq!(ABOUT_DIALOG.len(), 0xa7);
        let t = parse_dlg_template(ABOUT_DIALOG, 437).expect("valid template");
        assert_eq!(t.dialog.text, "About PM Menu/Dialog Test");
        assert_eq!((t.dialog.x, t.dialog.y, t.dialog.cx, t.dialog.cy), (40, 40, 180, 80));
        assert_eq!(t.dialog.id, 101);
        assert_eq!(t.frame_flags, FCF_TITLEBAR | FCF_SYSMENU | FCF_DLGBORDER,
                   "control data flags plus FS_DLGBORDER");
        assert_eq!(t.focus, None);
        assert_eq!(t.items.len(), 2);
        let (label, ok) = (&t.items[0], &t.items[1]);
        assert_eq!((label.class_name.as_str(), label.text.as_str(), label.id), ("WC_STATIC", "Warpine PM Menu & Dialog Test", 301));
        assert_eq!((label.x, label.y, label.cx, label.cy), (10, 45, 160, 14));
        assert_eq!(label.style, WS_VISIBLE | SS_TEXT);
        assert_eq!((ok.class_name.as_str(), ok.text.as_str(), ok.id), ("WC_BUTTON", "OK", 1));
        assert_eq!(ok.style, WS_VISIBLE | WS_TABSTOP | BS_DEFAULT);
        assert_eq!((ok.parent, label.parent), (None, None));
    }

    #[test]
    fn items_carry_their_presparams() {
        use super::super::pm_presparam::PP_FOREGROUNDCOLOR;
        let mut t = ABOUT_DIALOG.to_vec();
        let at = t.len() as u16;
        // PRESPARAMS { cb = 12, PARAM { PP_FOREGROUNDCOLOR, 4, red } }
        for v in [12u32, PP_FOREGROUNDCOLOR, 4, 0x00FF_0000] {
            t.extend_from_slice(&v.to_le_bytes());
        }
        let label_pp = DT_HEADER_SIZE + DLGTITEM_SIZE + DI_OFF_PRESPARAMS;
        t[label_pp..label_pp + 2].copy_from_slice(&at.to_le_bytes());
        // The button's offset points past the end: no parameters.
        let button_pp = DT_HEADER_SIZE + 2 * DLGTITEM_SIZE + DI_OFF_PRESPARAMS;
        t[button_pp..button_pp + 2].copy_from_slice(&0x7000u16.to_le_bytes());
        let parsed = parse_dlg_template(&t, 437).unwrap();
        assert_eq!(parsed.items[0].pres_params, vec![(PP_FOREGROUNDCOLOR, 0x00FF_0000u32.to_le_bytes().to_vec())]);
        assert!(parsed.items[1].pres_params.is_empty());
        assert!(parsed.dialog.pres_params.is_empty(), "NO_OFFSET");
    }

    #[test]
    fn nested_items_keep_their_parent_and_focus_index() {
        let mut t = ABOUT_DIALOG.to_vec();
        // The label (item 1) now owns the button (item 2); the dialog has one child.
        t[14 + 2] = 1;
        t[14 + 30 + 2] = 1;
        // iItemFocus = 2: the button.
        t[10] = 2;
        t[11] = 0;
        let t = parse_dlg_template(&t, 437).unwrap();
        assert_eq!(t.items.len(), 2);
        assert_eq!(t.items[1].parent, Some(0));
        assert_eq!(t.focus, Some(1));
    }

    #[test]
    fn malformed_templates_do_not_panic() {
        assert!(parse_dlg_template(&[], 437).is_none());
        assert!(parse_dlg_template(&ABOUT_DIALOG[..40], 437).is_none(), "shorter than header + dialog");
        // All zero: the item offset 0 points into the header; no children.
        let t = parse_dlg_template(&[0u8; 64], 437).unwrap();
        assert!(t.items.is_empty());
        // More children claimed than the data holds: stop at the end.
        let mut t = ABOUT_DIALOG.to_vec();
        t[14 + 2] = 0xFF;
        t[14 + 3] = 0xFF;
        let parsed = parse_dlg_template(&t, 437).unwrap();
        assert!(parsed.items.len() <= t.len() / DLGTITEM_SIZE);
        // Offsets past the end give empty strings.
        let mut t = ABOUT_DIALOG.to_vec();
        t[14 + 10] = 0xF0;
        t[14 + 11] = 0x7F;
        assert_eq!(parse_dlg_template(&t, 437).unwrap().dialog.text, "");
        // An item offset beyond the data.
        let mut t = ABOUT_DIALOG.to_vec();
        t[6] = 0xF0;
        assert!(parse_dlg_template(&t, 437).is_none());
    }

    #[test]
    fn template_texts_use_the_template_codepage() {
        // "OK" replaced by 0x82 0xA0 (Shift-JIS 'あ') with the codepage set to 932.
        let mut t = ABOUT_DIALOG.to_vec();
        let ok = t.len() - 3;
        t[ok] = 0x82;
        t[ok + 1] = 0xA0;
        t[4] = (932u16 & 0xFF) as u8;
        t[5] = (932u16 >> 8) as u8;
        assert_eq!(parse_dlg_template(&t, 437).unwrap().items[1].text, "あ");
        // Codepage 0: the caller's codepage is used.
        t[4] = 0;
        t[5] = 0;
        assert_eq!(parse_dlg_template(&t, 932).unwrap().items[1].text, "あ");
    }

    #[test]
    fn accel_table_parsing_reads_the_count_first() {
        // cAccel = 2, codepage 850, then two entries; a third would be past the end.
        let data = [2, 0, 0x52, 0x03,
                    0x11, 0x00, b'd', 0x00, 0x10, 0x00,
                    0x02, 0x00, 0x22, 0x00, 0x11, 0x00];
        assert_eq!(parse_accel_table(&data), vec![
            AccelEntry { flags: AF_CHAR | AF_CONTROL, key: b'd' as u16, cmd: 0x10 },
            AccelEntry { flags: AF_VIRTUALKEY, key: VK_F3 as u16, cmd: 0x11 },
        ]);
        let mut short = data.to_vec();
        short[0] = 3;
        assert_eq!(parse_accel_table(&short).len(), 2, "entries past the end are dropped");
        assert!(parse_accel_table(&[]).is_empty());
    }

    fn key(fs: u32, chr: u32, vk: u32, scan: u32) -> (u32, u32) {
        (fs | (1 << WM_CHAR_REPEAT_SHIFT) | (scan << WM_CHAR_SCANCODE_SHIFT), chr | (vk << WM_CHAR_VKEY_SHIFT))
    }

    #[test]
    fn accelerators_match_keys_and_modifiers() {
        let ctrl_d = AccelEntry { flags: AF_CHAR | AF_CONTROL, key: b'd' as u16, cmd: 1 };
        let f3 = AccelEntry { flags: AF_VIRTUALKEY, key: VK_F3 as u16, cmd: 2 };
        let plain_x = AccelEntry { flags: AF_CHAR, key: b'x' as u16, cmd: 3 };
        let scan = AccelEntry { flags: AF_SCANCODE | AF_SHIFT, key: 0x1F, cmd: 4 };

        let (m1, m2) = key(KC_CHAR | KC_CTRL | KC_SCANCODE, b'd' as u32, 0, 0x20);
        assert!(accel_matches(&ctrl_d, m1, m2));
        let (m1, m2) = key(KC_CHAR | KC_CTRL | KC_SHIFT | KC_SCANCODE, b'D' as u32, 0, 0x20);
        assert!(accel_matches(&ctrl_d, m1, m2), "chords compare without case");
        let (m1, m2) = key(KC_CHAR | KC_SCANCODE, b'd' as u32, 0, 0x20);
        assert!(!accel_matches(&ctrl_d, m1, m2), "Ctrl must be held");
        let (m1, m2) = key(KC_CHAR | KC_CTRL | KC_KEYUP, b'd' as u32, 0, 0x20);
        assert!(!accel_matches(&ctrl_d, m1, m2), "key releases never match");

        let (m1, m2) = key(KC_VIRTUALKEY | KC_SCANCODE, 0, VK_F3, 0x3D);
        assert!(accel_matches(&f3, m1, m2));
        let (m1, m2) = key(KC_VIRTUALKEY | KC_SHIFT | KC_SCANCODE, 0, VK_F3, 0x3D);
        assert!(!accel_matches(&f3, m1, m2), "Shift+F3 is another key");
        let (m1, m2) = key(KC_VIRTUALKEY | KC_ALT | KC_SCANCODE, 0, VK_F3, 0x3D);
        assert!(!accel_matches(&f3, m1, m2), "Alt+F3 is another key");

        let (m1, m2) = key(KC_CHAR, b'x' as u32, 0, 0);
        assert!(accel_matches(&plain_x, m1, m2));
        let (m1, m2) = key(KC_CHAR, b'X' as u32, 0, 0);
        assert!(!accel_matches(&plain_x, m1, m2), "a plain character is case-sensitive");

        let (m1, m2) = key(KC_SCANCODE | KC_SHIFT | KC_CHAR, b'S' as u32, 0, 0x1F);
        assert!(accel_matches(&scan, m1, m2));
        let (m1, m2) = key(KC_SCANCODE | KC_CHAR, b's' as u32, 0, 0x1F);
        assert!(!accel_matches(&scan, m1, m2));
    }

    #[test]
    fn system_accelerators_close_restore_minimize_maximize() {
        let (m1, m2) = key(KC_VIRTUALKEY | KC_ALT | KC_SCANCODE, 0, VK_F4, 0x3E);
        let hit = SYSTEM_ACCELS.iter().find(|e| accel_matches(e, m1, m2)).expect("Alt+F4");
        assert_eq!(accel_message(hit), (WM_SYSCOMMAND, SC_CLOSE, CMDSRC_ACCELERATOR));
        for (vk, scan, sc) in [(VK_F5, 0x3F, SC_RESTORE), (VK_F7, 0x41, SC_MOVE), (VK_F8, 0x42, SC_SIZE),
                               (VK_F9, 0x43, SC_MINIMIZE), (VK_F10, 0x44, SC_MAXIMIZE),
                               (VK_F11, 0x57, SC_HIDE), (VK_SPACE, 0x39, SC_SYSMENU)] {
            let (m1, m2) = key(KC_VIRTUALKEY | KC_ALT | KC_SCANCODE, 0, vk, scan);
            let hit = SYSTEM_ACCELS.iter().find(|e| accel_matches(e, m1, m2)).expect("Alt+Fn");
            assert_eq!(accel_message(hit), (WM_SYSCOMMAND, sc, CMDSRC_ACCELERATOR));
            let (m1, m2) = key(KC_VIRTUALKEY | KC_SCANCODE, 0, vk, scan);
            if vk != VK_F10 {
                assert!(!SYSTEM_ACCELS.iter().any(|e| accel_matches(e, m1, m2)), "without Alt: no accelerator");
            }
        }
        // F10 alone: the menu bar; F1: help; Shift+F10 stays the context menu key.
        let (m1, m2) = key(KC_VIRTUALKEY | KC_SCANCODE, 0, VK_F10, 0x44);
        let hit = SYSTEM_ACCELS.iter().find(|e| accel_matches(e, m1, m2)).expect("F10");
        assert_eq!(accel_message(hit), (WM_SYSCOMMAND, SC_APPMENU, CMDSRC_ACCELERATOR));
        let (m1, m2) = key(KC_VIRTUALKEY | KC_SHIFT | KC_SCANCODE, 0, VK_F10, 0x44);
        assert!(!SYSTEM_ACCELS.iter().any(|e| accel_matches(e, m1, m2)), "Shift+F10");
        let (m1, m2) = key(KC_VIRTUALKEY | KC_SCANCODE, 0, VK_F1, 0x3B);
        let hit = SYSTEM_ACCELS.iter().find(|e| accel_matches(e, m1, m2)).expect("F1");
        assert_eq!(accel_message(hit).0, WM_HELP);
        // Shift+Esc opens the system menu; Esc alone is left to the window.
        let (m1, m2) = key(KC_VIRTUALKEY | KC_SHIFT | KC_SCANCODE, 0, VK_ESC, 0x01);
        let hit = SYSTEM_ACCELS.iter().find(|e| accel_matches(e, m1, m2)).expect("Shift+Esc");
        assert_eq!(accel_message(hit), (WM_SYSCOMMAND, SC_SYSMENU, CMDSRC_ACCELERATOR));
        let (m1, m2) = key(KC_VIRTUALKEY | KC_SCANCODE, 0, VK_ESC, 0x01);
        assert!(!SYSTEM_ACCELS.iter().any(|e| accel_matches(e, m1, m2)));
        let plain = AccelEntry { flags: AF_CHAR, key: b'q' as u16, cmd: 7 };
        assert_eq!(accel_message(&plain), (WM_COMMAND, 7, CMDSRC_ACCELERATOR));
        let help = AccelEntry { flags: AF_VIRTUALKEY | AF_HELP, key: VK_F1 as u16, cmd: 9 };
        assert_eq!(accel_message(&help).0, WM_HELP);
        assert_eq!(command_mp2(CMDSRC_PUSHBUTTON, true), CMDSRC_PUSHBUTTON | 0x1_0000);
    }

    // ── Dialog behaviour on a live window manager ──────────────────────────

    use crate::loader::pm_types::WindowManager;

    const ID_ENTRY: u16 = 10;
    const ID_LIST: u16 = 11;
    const ID_LABEL: u16 = 12;
    const ID_CHECK: u16 = 13;

    struct Dlg {
        loader: Loader,
        hmq: u32,
        dlg: u32,
        entry: u32,
        list: u32,
        ok: u32,
        cancel: u32,
        check: u32,
        focus_at_start: u32,
    }

    fn item(class: &str, text: &str, (x, y, cx, cy): (i16, i16, i16, i16), id: u16, style: u32) -> DlgItem {
        DlgItem { class_name: class.into(), text: text.into(), x, y, cx, cy, id, style: WS_VISIBLE | style, parent: None,
                  pres_params: Vec::new(), ctl_data: Vec::new(), offsets: Default::default() }
    }

    /// A dialog with a label, an entry field, a list box, a check box and
    /// OK (default) / Cancel buttons; every control but the label and the
    /// check box is a tab stop.
    fn dialog() -> Dlg {
        let loader = Loader::new_mock();
        let hmq = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(0, hmq);
            hmq
        };
        let t = DlgTemplate {
            dialog: item("WC_FRAME", "Test", (10, 10, 200, 120), 100, FS_DLGBORDER),
            frame_flags: FCF_TITLEBAR | FCF_DLGBORDER,
            focus: None,
            items: vec![
                item("WC_STATIC", "Name:", (4, 100, 40, 10), ID_LABEL, SS_TEXT),
                item("WC_ENTRYFIELD", "", (50, 100, 100, 10), ID_ENTRY, WS_TABSTOP),
                item("WC_LISTBOX", "", (4, 40, 100, 50), ID_LIST, WS_TABSTOP),
                item("WC_BUTTON", "Check", (110, 40, 60, 10), ID_CHECK, BS_CHECKBOX),
                item("WC_BUTTON", "OK", (4, 4, 40, 14), DID_OK as u16, WS_TABSTOP | BS_DEFAULT),
                item("WC_BUTTON", "Cancel", (50, 4, 40, 14), DID_CANCEL as u16, WS_TABSTOP),
            ],
        };
        let (dlg, _, focus_at_start) = loader.create_dialog(0, HWND_DESKTOP, 0, 0x1234, Some(t));
        let id = |i: u16| loader.shared.window_mgr.lock_or_recover().find_child_by_id(dlg, i as u32).unwrap();
        let (entry, list, ok, cancel, check) =
            (id(ID_ENTRY), id(ID_LIST), id(DID_OK as u16), id(DID_CANCEL as u16), id(ID_CHECK));
        loader.shared.window_mgr.lock_or_recover().get_mq(hmq).unwrap().lock_or_recover().messages.clear();
        Dlg { loader, hmq, dlg, entry, list, ok, cancel, check, focus_at_start }
    }

    /// A dialog's title bar is an FID_TITLEBAR window after its items
    /// (ADR-0142), showing the dialog's text; WM_UPDATEFRAME without it
    /// drops the title bar's chrome.
    #[test]
    fn a_dialog_has_its_title_bar_window() {
        let d = dialog();
        let title = {
            let wm = d.loader.shared.window_mgr.lock_or_recover();
            let kids = &wm.get_window(d.dlg).unwrap().children;
            let title = wm.find_child_by_id(d.dlg, FID_TITLEBAR).expect("a title bar window");
            assert_eq!(kids.last(), Some(&title), "after the template's items");
            assert_eq!(wm.text_window(title), d.dlg, "its text is the dialog's");
            title
        };
        d.loader.shared.window_mgr.lock_or_recover().destroy_window(title);
        d.loader.def_dlg_proc(d.dlg, WM_UPDATEFRAME, FCF_TITLEBAR, 0);
        assert_eq!(d.loader.shared.window_mgr.lock_or_recover().get_window(d.dlg).unwrap().frame_flags & FCF_TITLEBAR, 0);
    }

    /// Combination boxes and spin buttons in a template get their parts; the
    /// focus and the tab order go to their entry fields.
    #[test]
    fn templates_with_combination_boxes_and_spin_buttons() {
        let loader = Loader::new_mock();
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(0, hmq);
        }
        let t = DlgTemplate {
            dialog: item("WC_FRAME", "Test", (10, 10, 200, 120), 100, FS_DLGBORDER),
            frame_flags: FCF_TITLEBAR | FCF_DLGBORDER,
            focus: Some(0),
            items: vec![
                item("WC_COMBOBOX", "", (4, 40, 100, 70), 1, WS_TABSTOP | CBS_DROPDOWN),
                item("WC_SPINBUTTON", "", (110, 90, 60, 12), 2, WS_TABSTOP | SPBS_MASTER),
            ],
        };
        let (dlg, _, focus) = loader.create_dialog(0, HWND_DESKTOP, 0, 0x1234, Some(t));
        let wm = loader.shared.window_mgr.lock_or_recover();
        let combo = wm.find_child_by_id(dlg, 1).unwrap();
        let spin = wm.find_child_by_id(dlg, 2).unwrap();
        let entry = wm.find_child_by_id(combo, CBID_EDIT).expect("the combination box's field");
        assert!(wm.find_child_by_id(combo, CBID_LIST).is_some());
        let field = wm.text_window(spin);
        assert_ne!(field, spin, "the spin button's field");
        assert_eq!(focus, entry, "the template's focus item gives the focus to its field");
        assert_eq!(wm.tab_stops(dlg), vec![entry, field]);
    }

    /// A dialog item's control data is kept (bounded by its cbSize, the
    /// template's end and MAX_DLG_CTL_DATA).
    #[test]
    fn control_data_of_items_is_kept_and_bounded() {
        let mut data = vec![0xEEu8; 4];
        data.extend_from_slice(&12u32.to_le_bytes());
        data.extend_from_slice(&[6, 0, 40, 0, 3, 0, 0, 0, 0xAA, 0xBB]);
        assert_eq!(ctl_data_at(&data, 4), data[4..16].to_vec());
        assert_eq!(ctl_data_at(&data, NO_OFFSET), Vec::<u8>::new());
        assert_eq!(ctl_data_at(&data, 200), Vec::<u8>::new(), "past the template");
        data[4..8].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        assert_eq!(ctl_data_at(&data, 4).len(), data.len() - 4, "cut at the template's end");
        let big = [&[0xFF; 4][..], &[0u8; MAX_DLG_CTL_DATA + 200][..]].concat();
        assert_eq!(ctl_data_at(&big, 0).len(), MAX_DLG_CTL_DATA);
    }

    /// A WC_MENU item of a template is a menu ("#Menu") built from the
    /// menu template in its control data, as WinCreateWindow makes one.
    #[test]
    fn a_wc_menu_item_is_a_menu_from_its_control_data() {
        let loader = Loader::new_mock();
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(0, hmq);
        }
        let mut mt = Vec::new();
        mt.extend_from_slice(&0u32.to_le_bytes());
        mt.extend_from_slice(&[0x52, 0x03, 10, 0]);
        mt.extend_from_slice(&1u16.to_le_bytes());
        mt.extend_from_slice(&[MIS_TEXT as u8, 0, 0, 0, 7, 0]);
        mt.extend_from_slice(b"~Go\0");
        let cb = mt.len() as u32;
        mt[..4].copy_from_slice(&cb.to_le_bytes());
        let mut menu = item("WC_MENU", "", (0, 0, 100, 10), FID_MENU as u16, 0);
        menu.ctl_data = mt;
        let t = DlgTemplate {
            dialog: item("WC_FRAME", "Test", (10, 10, 200, 120), 100, FS_DLGBORDER),
            frame_flags: FCF_TITLEBAR | FCF_DLGBORDER,
            focus: None,
            items: vec![menu],
        };
        let (dlg, _, _) = loader.create_dialog(0, HWND_DESKTOP, 0, 0x1234, Some(t));
        let wm = loader.shared.window_mgr.lock_or_recover();
        let w = wm.get_window(wm.find_child_by_id(dlg, FID_MENU).unwrap()).unwrap();
        assert_eq!(w.class_name, "#Menu");
        assert_eq!(w.menu_items.len(), 1);
        assert_eq!((w.menu_items[0].id, w.menu_items[0].text.as_str()), (7, "~Go"));
    }

    /// Sliders and value sets in a template get their state from the
    /// item's control data, and take the focus.
    #[test]
    fn templates_with_sliders_and_value_sets() {
        let loader = Loader::new_mock();
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(0, hmq);
        }
        let mut slider = item("WC_SLIDER", "", (4, 60, 150, 30), 1, WS_TABSTOP);
        slider.ctl_data = [&12u32.to_le_bytes()[..], &[7, 0, 10, 0, 2, 0, 0, 0]].concat();
        let mut vs = item("WC_VALUESET", "", (4, 4, 100, 40), 2, WS_TABSTOP | VS_RGB);
        vs.ctl_data = [&8u32.to_le_bytes()[..], &[2, 0, 5, 0]].concat();
        let t = DlgTemplate {
            dialog: item("WC_FRAME", "Test", (10, 10, 200, 120), 100, FS_DLGBORDER),
            frame_flags: FCF_TITLEBAR | FCF_DLGBORDER,
            focus: None,
            items: vec![slider, vs],
        };
        let (dlg, _, focus) = loader.create_dialog(0, HWND_DESKTOP, 0, 0x1234, Some(t));
        let wm = loader.shared.window_mgr.lock_or_recover();
        let (s, v) = (wm.find_child_by_id(dlg, 1).unwrap(), wm.find_child_by_id(dlg, 2).unwrap());
        let scales = wm.get_window(s).unwrap().slider.as_ref().unwrap().scales;
        assert_eq!((scales[0].increments, scales[0].spacing, scales[1].increments), (7, 10, 2));
        let vset = wm.get_window(v).unwrap().valueset.as_ref().unwrap();
        assert_eq!((vset.rows, vset.cols), (2, 5));
        assert_eq!(focus, s, "the first tab stop");
        assert_eq!(wm.tab_stops(dlg), vec![s, v]);
    }

    #[test]
    fn the_first_focus_control_notifies_its_owner_after_wm_initdlg() {
        let d = dialog();
        assert_eq!(d.focus_at_start, d.entry);
        d.loader.queue_dialog_start(d.dlg, d.hmq, d.focus_at_start, 0x55);
        let msgs: Vec<_> = d.take_messages().into_iter().map(|m| (m.hwnd, m.msg, m.mp1, m.mp2)).collect();
        assert_eq!(msgs, [(d.dlg, WM_INITDLG, d.entry, 0x55), (d.dlg, WM_PAINT, 0, 0),
                          (d.dlg, WM_CONTROL, (EN_SETFOCUS << 16) | ID_ENTRY as u32, d.entry),
                          (d.dlg, super::super::pm_focus::WM_FOCUSCHANGE, 0, 1), (d.dlg, WM_ACTIVATE, 1, d.dlg)]);
        // Without a focus control there is no notification.
        d.loader.queue_dialog_start(d.dlg, d.hmq, 0, 0);
        assert_eq!(d.take_messages().len(), 2);
    }

    impl Dlg {
        fn wm(&self) -> crate::loader::mutex_ext::OrderedGuard<'_, WindowManager> { self.loader.shared.window_mgr.lock_or_recover() }
        fn focus(&self) -> u32 { self.wm().focus_hwnd() }
        fn take_messages(&self) -> Vec<OS2Message> {
            let mq = self.wm().get_mq(self.hmq).unwrap();
            let mut mq = mq.lock_or_recover();
            mq.messages.drain(..).collect()
        }
        fn send(&self, hwnd: u32, msg: u32, mp1: u32, mp2: u32) -> u32 {
            match self.loader.dispatch_builtin_control(hwnd, msg, mp1, mp2) {
                ApiResult::Normal(v) => v,
                _ => panic!("built-in controls answer synchronously"),
            }
        }
        fn vkey(&self, hwnd: u32, vk: u32, extra: u32) -> u32 {
            let (m1, m2) = key(KC_VIRTUALKEY | KC_SCANCODE | extra, 0, vk, 0);
            match self.loader.def_dlg_proc(hwnd, WM_CHAR, m1, m2) {
                ApiResult::Normal(v) => v,
                _ => unreachable!(),
            }
        }
        fn dismissed(&self) -> Option<u32> {
            self.wm().get_window(self.dlg).filter(|w| w.dialog_dismissed).map(|w| w.dialog_result)
        }
    }

    fn command(msgs: &[OS2Message]) -> Option<(u32, u32, u32)> {
        msgs.iter().find(|m| m.msg == WM_COMMAND).map(|m| (m.hwnd, m.mp1, m.mp2))
    }

    #[test]
    fn a_new_dialog_is_active_and_focuses_its_first_tab_stop() {
        let d = dialog();
        assert_eq!(d.wm().focused_hwnd(), d.dlg);
        assert_eq!(d.focus_at_start, d.entry);
        assert_eq!(d.focus(), d.entry);
        let wm = d.wm();
        assert_eq!(wm.tab_stops(d.dlg), vec![d.entry, d.list, d.ok, d.cancel]);
        assert_eq!(wm.default_button(d.dlg), Some(d.ok));
        // Controls belong to the dialog: it is their frame and their owner.
        assert_eq!(wm.find_frame_for_hwnd(d.entry), d.dlg);
        assert_eq!(wm.notify_target(d.ok), d.dlg);
        assert_eq!(wm.key_target(), d.entry);
    }

    #[test]
    fn template_focus_overrides_the_first_tab_stop() {
        let loader = Loader::new_mock();
        let mut t = parse_dlg_template(ABOUT_DIALOG, 437).unwrap();
        t.focus = Some(0); // the label cannot take the focus
        let (_, _, focus) = loader.create_dialog(0, HWND_DESKTOP, 0, 0, Some(t.clone()));
        let parent = focus_parent(&loader, focus);
        let ok = loader.shared.window_mgr.lock_or_recover().find_child_by_id(parent, 1).unwrap();
        assert_eq!(focus, ok, "falls back to the first tab stop");
        t.items[0].style |= WS_TABSTOP;
        t.items[0].class_name = "WC_ENTRYFIELD".into();
        t.focus = Some(0);
        let (dlg, _, focus) = loader.create_dialog(0, HWND_DESKTOP, 0, 0, Some(t));
        assert_eq!(focus, loader.shared.window_mgr.lock_or_recover().find_child_by_id(dlg, 301).unwrap());
    }

    fn focus_parent(loader: &Loader, h: u32) -> u32 {
        loader.shared.window_mgr.lock_or_recover().get_window(h).unwrap().parent
    }

    #[test]
    fn tab_and_backtab_cycle_through_the_tab_stops() {
        let d = dialog();
        for expected in [d.list, d.ok, d.cancel, d.entry] {
            assert_eq!(d.vkey(d.dlg, VK_TAB, 0), 1);
            assert_eq!(d.focus(), expected);
        }
        d.vkey(d.dlg, VK_BACKTAB, 0);
        assert_eq!(d.focus(), d.cancel);
        d.vkey(d.dlg, VK_TAB, KC_SHIFT);
        assert_eq!(d.focus(), d.ok, "Shift+Tab also goes back");
        // Releases and other keys are not dialog keys.
        assert_eq!(d.vkey(d.dlg, VK_TAB, KC_KEYUP), 0);
        assert_eq!(d.vkey(d.dlg, VK_F2, 0), 0);
        assert_eq!(d.focus(), d.ok);
    }

    #[test]
    fn keys_an_entry_field_does_not_use_reach_the_dialog() {
        let d = dialog();
        let (m1, m2) = key(KC_VIRTUALKEY | KC_CHAR | KC_SCANCODE, b'\t' as u32, VK_TAB, 0x0F);
        d.send(d.entry, WM_CHAR, m1, m2);
        let (m1, m2) = key(KC_VIRTUALKEY | KC_CHAR | KC_SCANCODE, b'\r' as u32, VK_NEWLINE, 0x1C);
        d.send(d.entry, WM_CHAR, m1, m2);
        let forwarded: Vec<_> = d.take_messages().into_iter().filter(|m| m.msg == WM_CHAR).collect();
        assert_eq!(forwarded.len(), 2);
        assert!(forwarded.iter().all(|m| m.hwnd == d.dlg));
    }

    #[test]
    fn enter_presses_the_focused_or_the_default_push_button() {
        let d = dialog();
        d.vkey(d.dlg, VK_NEWLINE, 0);
        assert_eq!(command(&d.take_messages()),
                   Some((d.dlg, DID_OK, command_mp2(CMDSRC_PUSHBUTTON, false))), "default button");
        d.loader.set_focus_window(d.cancel);
        d.vkey(d.dlg, VK_ENTER, 0);
        assert_eq!(command(&d.take_messages()).map(|c| c.1), Some(DID_CANCEL), "focused push button");
        // Without a default button Enter does nothing.
        d.loader.set_focus_window(d.entry);
        d.wm().get_window_mut(d.ok).unwrap().style &= !BS_DEFAULT;
        assert_eq!(d.vkey(d.dlg, VK_NEWLINE, 0), 0);
        assert!(command(&d.take_messages()).is_none());
    }

    /// Round nine P3: a subclassed button the dialog's keys press (Enter,
    /// the default button, a mnemonic) is sent BM_CLICK through its
    /// procedure, not clicked behind it; nothing is posted meanwhile.
    #[test]
    fn a_dialogs_keys_press_a_subclassed_button_through_its_procedure() {
        const SUBCLASS: u32 = 0x5600;
        let d = dialog();
        d.wm().get_window_mut(d.ok).unwrap().pfn_wp = SUBCLASS;
        let (m1, m2) = key(KC_VIRTUALKEY | KC_SCANCODE, 0, VK_NEWLINE, 0);
        let ApiResult::CallChain(c) = d.loader.def_dlg_proc(d.dlg, WM_CHAR, m1, m2) else { panic!("a chain") };
        assert_eq!(c.steps.iter().cloned().collect::<Vec<_>>(), vec![CallStep::send(SUBCLASS, d.ok, BM_CLICK, 1, 0)]);
        assert_eq!(c.then, ChainThen::Return(1));
        assert!(command(&d.take_messages()).is_none(), "the subclass's procedure clicks it");
        // A mnemonic: Alt+C presses the Cancel button, subclassed too.
        d.wm().get_window_mut(d.cancel).unwrap().text = "~Cancel".into();
        d.wm().get_window_mut(d.cancel).unwrap().pfn_wp = SUBCLASS;
        let (m1, m2) = key(KC_CHAR | KC_ALT, 'c' as u32, 0, 0);
        let ApiResult::CallChain(c) = d.loader.def_dlg_proc(d.dlg, WM_CHAR, m1, m2) else { panic!("a chain") };
        assert_eq!(c.steps.iter().cloned().collect::<Vec<_>>(), vec![CallStep::send(SUBCLASS, d.cancel, BM_CLICK, 1, 0)]);
        // Warpine's own button is still clicked at once.
        d.wm().get_window_mut(d.ok).unwrap().pfn_wp = 0;
        d.loader.set_focus_window(d.entry);
        assert_eq!(d.vkey(d.dlg, VK_NEWLINE, 0), 1);
        assert_eq!(command(&d.take_messages()).map(|c| c.1), Some(DID_OK));
    }

    #[test]
    fn escape_cancels() {
        let d = dialog();
        assert_eq!(d.vkey(d.dlg, VK_ESC, 0), 1);
        assert_eq!(command(&d.take_messages()), Some((d.dlg, DID_CANCEL, command_mp2(CMDSRC_PUSHBUTTON, false))));
    }

    /// A dialog takes a menu bar (WinLoadMenu with it as frame, then
    /// WM_UPDATEFRAME(FCF_MENU)) through its default processing, and
    /// answers WM_MENUSELECT TRUE, so a chosen item posts its command.
    #[test]
    fn default_processing_shows_a_dialog_menu() {
        let d = dialog();
        let menu = {
            let mut wm = d.loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.get_window(d.dlg).unwrap().hmq;
            let menu = wm.create_window("#Menu".to_string(), d.dlg, hmq);
            wm.get_window_mut(menu).unwrap().id = FID_MENU;
            menu
        };
        assert!(matches!(d.loader.def_dlg_proc(d.dlg, WM_UPDATEFRAME, FCF_MENU, 0), ApiResult::Normal(1)));
        assert_eq!(d.loader.shared.window_mgr.lock_or_recover().get_window(d.dlg).unwrap().menu_hwnd, menu,
                   "the FID_MENU child is its menu bar");
        assert!(matches!(d.loader.def_dlg_proc(d.dlg, WM_MENUSELECT, 7 | 1 << 16, menu), ApiResult::Normal(1)));
        // SC_APPMENU (F10) does nothing to a menu bar without items, and
        // does not end the dialog.
        d.loader.def_dlg_proc(d.dlg, WM_SYSCOMMAND, SC_APPMENU, CMDSRC_ACCELERATOR);
        assert_eq!(d.dismissed(), None);
    }

    #[test]
    fn default_processing_ends_the_dialog() {
        let d = dialog();
        d.loader.def_dlg_proc(d.dlg, WM_COMMAND, 42, 0);
        assert_eq!(d.dismissed(), Some(42), "any command ends the dialog with its value");
        let d = dialog();
        d.loader.def_dlg_proc(d.dlg, WM_SYSCOMMAND, SC_CLOSE, CMDSRC_ACCELERATOR);
        assert_eq!(d.dismissed(), None);
        let msgs = d.take_messages();
        assert!(msgs.iter().any(|m| m.hwnd == d.dlg && m.msg == WM_CLOSE), "SC_CLOSE asks to close");
        d.loader.def_dlg_proc(d.dlg, WM_CLOSE, 0, 0);
        assert_eq!(d.dismissed(), Some(DID_CANCEL));
        // A dismissed dialog gives back the focus and the active window.
        d.wm().close_dialog(d.dlg);
        assert_eq!(d.focus(), 0);
        assert_ne!(d.wm().focused_hwnd(), d.dlg);
    }

    fn at(x: i32, y: i32) -> u32 {
        (x as u32 & 0xFFFF) | ((y as u32 & 0xFFFF) << 16)
    }

    #[test]
    fn a_push_button_clicks_when_released_over_itself() {
        let d = dialog();
        let (cx, cy) = d.wm().get_window(d.cancel).map(|w| (w.cx, w.cy)).unwrap();
        d.send(d.cancel, WM_BUTTON1DOWN, at(5, 5), 0);
        assert_eq!(d.wm().pressed_control, d.cancel);
        assert_eq!(d.focus(), d.cancel, "a click takes the focus");
        assert!(command(&d.take_messages()).is_none(), "nothing happens on the press");
        d.send(d.cancel, WM_BUTTON1UP, at(5, 5), 0);
        assert_eq!(d.wm().pressed_control, 0);
        assert_eq!(command(&d.take_messages()),
                   Some((d.dlg, DID_CANCEL, command_mp2(CMDSRC_PUSHBUTTON, true))));

        // Released outside: it pops up without a click.
        d.send(d.cancel, WM_BUTTON1DOWN, at(5, 5), 0);
        d.send(d.cancel, WM_BUTTON1UP, at(cx + 3, cy / 2), 0);
        assert_eq!(d.wm().pressed_control, 0);
        assert!(command(&d.take_messages()).is_none());
        // A release without a press does nothing.
        d.send(d.ok, WM_BUTTON1UP, at(5, 5), 0);
        assert!(command(&d.take_messages()).is_none());
    }

    #[test]
    fn space_clicks_the_focused_button_and_other_keys_go_to_the_dialog() {
        let d = dialog();
        let (m1, m2) = key(KC_VIRTUALKEY | KC_SCANCODE, 0, VK_SPACE, 0x39);
        assert_eq!(d.send(d.ok, WM_CHAR, m1, m2), 1);
        let (m1, m2) = key(KC_CHAR, b' ' as u32, 0, 0);
        assert_eq!(d.send(d.ok, WM_CHAR, m1, m2), 1, "the typed space is swallowed");
        let (m1, m2) = key(KC_VIRTUALKEY | KC_SCANCODE | KC_KEYUP, 0, VK_SPACE, 0x39);
        d.send(d.ok, WM_CHAR, m1, m2);
        let msgs = d.take_messages();
        assert_eq!(msgs.iter().filter(|m| m.msg == WM_COMMAND).count(), 1, "one click per press");
        assert_eq!(command(&msgs), Some((d.dlg, DID_OK, command_mp2(CMDSRC_PUSHBUTTON, false))));
        let (m1, m2) = key(KC_VIRTUALKEY | KC_SCANCODE, 0, VK_ESC, 0x01);
        assert_eq!(d.send(d.ok, WM_CHAR, m1, m2), 0);
        assert!(d.take_messages().iter().any(|m| m.hwnd == d.dlg && m.msg == WM_CHAR));
    }

    #[test]
    fn other_buttons_notify_bn_clicked_and_disabled_buttons_ignore_clicks() {
        let d = dialog();
        d.send(d.check, WM_BUTTON1DOWN, at(2, 2), 0);
        d.send(d.check, WM_BUTTON1UP, at(2, 2), 0);
        let msgs = d.take_messages();
        let ctl = msgs.iter().find(|m| m.msg == WM_CONTROL && m.mp1 >> 16 == BN_CLICKED).expect("WM_CONTROL");
        assert_eq!((ctl.hwnd, ctl.mp1, ctl.mp2), (d.dlg, (BN_CLICKED << 16) | ID_CHECK as u32, d.check));

        d.wm().get_window_mut(d.ok).unwrap().style |= WS_DISABLED;
        assert_eq!(d.send(d.ok, WM_BUTTON1DOWN, at(2, 2), 0), 0);
        assert_eq!(d.wm().pressed_control, 0);
        d.loader.click_button(d.ok, false);
        assert!(d.take_messages().is_empty());
        assert_eq!(d.wm().default_button(d.dlg), None, "a disabled default button is skipped");
    }

    #[test]
    fn dialog_controls_are_hit_and_drawn_inside_the_border() {
        let d = dialog();
        let wm = d.wm();
        let bw = frame_border_width(FCF_DLGBORDER);
        let ok = wm.get_window(d.ok).unwrap();
        let (x, y, cx, cy) = wm.get_abs_rect_in_frame(d.ok);
        assert_eq!((x, y, cx, cy), (ok.x - bw, ok.y, ok.cx, ok.cy), "surface starts inside the border");
        assert_eq!(wm.get_abs_rect_in_frame(d.dlg).0, 0);
        // control_at takes surface coordinates.
        assert_eq!(wm.control_at(d.dlg, x + 1, y + 1), Some((d.ok, 1, 1)));
        assert_eq!(wm.control_at(d.dlg, 0, 0), None);
        // Static text is transparent to the pointer.
        let (lx, ly, _, _) = wm.get_abs_rect_in_frame(wm.find_child_by_id(d.dlg, ID_LABEL as u32).unwrap());
        assert_eq!(wm.control_at(d.dlg, lx + 1, ly + 1), None);
    }

    /// An embedded dialog with `FCF_SYSMENU` has a system-menu button at
    /// the left of its title bar and Close at the right (ADR-0069
    /// addendum): button 1 on the first opens its system menu below it
    /// (Move and Close usable, the rest greyed, no Window list), on the
    /// second posts `WM_SYSCOMMAND(SC_CLOSE)`; `SC_SYSMENU` from the
    /// keyboard opens it with Move highlighted. Without `FCF_SYSMENU`
    /// neither button is there.
    #[test]
    fn an_embedded_dialogs_title_bar_has_a_system_menu_and_close() {
        use crate::gui::GUIMessage;
        assert!(title_buttons(FCF_TITLEBAR, (0, 0, 200, 120)).is_empty());
        assert!(title_buttons(FCF_SYSMENU, (0, 0, 200, 120)).is_empty(), "no title bar, no buttons");
        let b = title_buttons(FCF_TITLEBAR | FCF_SYSMENU | FCF_DLGBORDER, (0, 0, 200, 120));
        let bw = frame_border_width(FCF_DLGBORDER);
        assert_eq!(b[0], (TitleButton::SysMenu, (bw + SYSMENU_ICON_X, 103, bw + SYSMENU_ICON_X + CHROME_BTN_W - 1, 117)));
        assert_eq!(b[1].0, TitleButton::Close);
        assert_eq!(b[1].1.2, 199 - bw - CHROME_BTN_MARGIN);

        let loader = Loader::new_mock();
        let (tx, rx) = crate::gui::create_gui_channel();
        let (client, hmq) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            wm.gui_tx = Some(tx);
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(0, hmq);
            let frame = wm.create_window("App".into(), HWND_DESKTOP, hmq);
            let client = wm.create_window("App".into(), frame, hmq);
            wm.frame_to_client.insert(frame, client);
            for h in [frame, client] {
                let w = wm.get_window_mut(h).unwrap();
                (w.cx, w.cy, w.visible) = (300, 200, true);
            }
            let f = wm.get_window_mut(frame).unwrap();
            (f.x, f.y) = (100, 50);
            (client, hmq)
        };
        let mut t = parse_dlg_template(ABOUT_DIALOG, 437).unwrap();
        t.frame_flags = FCF_TITLEBAR | FCF_SYSMENU;
        t.items.clear();
        let (dlg, _, _) = loader.create_dialog(0, client, client, 0, Some(t));
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let w = wm.get_window_mut(dlg).unwrap();
            (w.x, w.y, w.cx, w.cy, w.visible) = (10, 10, 200, 120, true);
        }
        let pt = |x: i32, y: i32| (x as u32 & 0xFFFF) | ((y as u32 & 0xFFFF) << 16);
        let popup = || rx.try_iter().find_map(|m| match m { GUIMessage::PopupMenu(r) => Some(r), _ => None });
        // Button 1 on the system-menu button: the menu, below the title bar.
        assert!(matches!(loader.def_dlg_proc(dlg, WM_BUTTON1DOWN, pt(SYSMENU_ICON_X + 2, 110), 0), ApiResult::Normal(1)));
        let r = popup().expect("the system menu");
        let (dx, dy) = { let wm = loader.shared.window_mgr.lock_or_recover(); let (x, y, _, _) = wm.get_abs_rect_in_frame(dlg); (x, y) };
        assert_eq!((r.owner, r.menu, r.drops_down, r.button_down, r.item), (dlg, 0, true, true, None));
        assert_eq!((r.x, r.y), (100 + dx + SYSMENU_ICON_X, 50 + dy + 120 - chrome_title_height()));
        let usable: Vec<u32> = r.items.iter().filter(|i| i.style & MIS_SEPARATOR == 0 && i.attr & MIA_DISABLED == 0)
            .map(|i| u32::from(i.id)).collect();
        assert_eq!(usable, [SC_MOVE, SC_CLOSE]);
        assert!(r.items.iter().all(|i| i.style & MIS_SEPARATOR != 0 || i.style & MIS_SYSCOMMAND != 0));
        assert!(!r.items.iter().any(|i| u32::from(i.id) == SC_TASKMANAGER), "no Window list");
        assert_eq!(loader.shared.window_mgr.lock_or_recover().dialog_drag, None, "not a drag");
        // From the keyboard: Move highlighted.
        loader.def_dlg_proc(dlg, WM_SYSCOMMAND, SC_SYSMENU, CMDSRC_ACCELERATOR);
        let r = popup().expect("the system menu from the keyboard");
        assert_eq!((r.item, r.button_down), (Some(SC_MOVE), false));
        // Button 1 on Close: WM_SYSCOMMAND(SC_CLOSE) posted to the dialog.
        loader.shared.window_mgr.lock_or_recover().get_mq(hmq).unwrap().lock_or_recover().messages.clear();
        loader.def_dlg_proc(dlg, WM_BUTTON1DOWN, pt(200 - CHROME_BTN_MARGIN - 4, 110), 0);
        let posted: Vec<(u32, u32, u32)> = loader.shared.window_mgr.lock_or_recover().get_mq(hmq).unwrap()
            .lock_or_recover().messages.iter().map(|m| (m.hwnd, m.msg, m.mp1)).collect();
        assert_eq!(posted, [(dlg, WM_SYSCOMMAND, SC_CLOSE)]);
        // The rest of the title bar still drags it.
        loader.def_dlg_proc(dlg, WM_BUTTON1DOWN, pt(100, 110), 0);
        assert_eq!(loader.shared.window_mgr.lock_or_recover().dialog_drag.map(|d| d.0), Some(dlg));
    }

    /// An embedded dialog's title bar moves it with the pointer and, after
    /// `SC_MOVE`, with the keyboard (ADR-0069 addenda).
    #[test]
    fn an_embedded_dialogs_title_bar_moves_it() {
        let loader = Loader::new_mock();
        let client = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(0, hmq);
            let frame = wm.create_window("App".into(), HWND_DESKTOP, hmq);
            let client = wm.create_window("App".into(), frame, hmq);
            wm.frame_to_client.insert(frame, client);
            for h in [frame, client] {
                let w = wm.get_window_mut(h).unwrap();
                (w.cx, w.cy, w.visible) = (300, 200, true);
            }
            client
        };
        let mut t = parse_dlg_template(ABOUT_DIALOG, 437).unwrap();
        t.frame_flags = FCF_TITLEBAR;
        t.items.clear();
        let (dlg, _, _) = loader.create_dialog(0, client, client, 0, Some(t));
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let w = wm.get_window_mut(dlg).unwrap();
            (w.x, w.y, w.cx, w.cy, w.visible) = (10, 10, 200, 120, true);
        }
        let pt = |x: i32, y: i32| (x as u32 & 0xFFFF) | ((y as u32 & 0xFFFF) << 16);
        let pos = || { let wm = loader.shared.window_mgr.lock_or_recover(); let w = wm.get_window(dlg).unwrap(); (w.x, w.y) };
        // Below the title bar: not taken.
        assert!(!loader.embedded_title_drag(dlg, WM_BUTTON1DOWN, pt(20, 50)));
        // On it: held, the pointer captured; the dialog follows it.
        assert!(matches!(loader.def_dlg_proc(dlg, WM_BUTTON1DOWN, pt(20, 115), 0), ApiResult::Normal(1)));
        assert_eq!(loader.shared.window_mgr.lock_or_recover().capture.hwnd(), dlg);
        loader.def_dlg_proc(dlg, WM_MOUSEMOVE, pt(50, 105), 0);
        assert_eq!(pos(), (40, 0), "30 right, 10 down");
        // Not past the parent's right edge: its title bar stays in reach.
        loader.def_dlg_proc(dlg, WM_MOUSEMOVE, pt(900, 115), 0);
        assert_eq!(pos().0, 300 - chrome_title_height());
        loader.def_dlg_proc(dlg, WM_BUTTON1UP, pt(20, 115), 0);
        {
            let wm = loader.shared.window_mgr.lock_or_recover();
            assert_eq!((wm.capture.hwnd(), wm.dialog_drag), (0, None), "let go");
        }
        // SC_MOVE: a keyboard move. The dialog takes the focus; the arrows
        // move it a step, Esc puts it back, Enter keeps where it is.
        use super::super::track::FRAME_TRACK_STEP as STEP;
        loader.shared.window_mgr.lock_or_recover().start_focus(client);
        loader.set_window_pos(dlg, 0, 50, 30, 0, 0, SWP_MOVE);
        let key = |vk: u32| loader.def_dlg_proc(dlg, WM_CHAR, KC_VIRTUALKEY, vk << WM_CHAR_VKEY_SHIFT);
        loader.def_dlg_proc(dlg, WM_SYSCOMMAND, SC_MOVE, 0);
        assert_eq!(loader.shared.window_mgr.lock_or_recover().focus_hwnd(), dlg);
        assert!(matches!(key(VK_RIGHT), ApiResult::Normal(1)));
        key(VK_UP);
        assert_eq!(pos(), (50 + STEP, 30 + STEP));
        key(VK_ESC);
        assert_eq!(pos(), (50, 30), "Esc: back where it was");
        assert_eq!(loader.shared.window_mgr.lock_or_recover().focus_hwnd(), client, "the focus returns");
        loader.def_dlg_proc(dlg, WM_SYSCOMMAND, SC_MOVE, 0);
        key(VK_LEFT);
        key(VK_DOWN);
        key(VK_ENTER);
        assert_eq!(pos(), (50 - STEP, 30 - STEP), "Enter: kept");
        assert!(!matches!(key(VK_LEFT), ApiResult::Normal(1)) || pos() == (50 - STEP, 30 - STEP), "over");
        assert_eq!(loader.shared.window_mgr.lock_or_recover().dialog_key_move, None);
    }

    #[test]
    fn an_embedded_dialog_draws_its_own_chrome() {
        let pels = |frame_flags: u32| {
            let loader = Loader::new_mock();
            let (frame, client) = {
                let mut wm = loader.shared.window_mgr.lock_or_recover();
                let hmq = wm.create_mq(437);
                wm.tid_to_hmq.insert(0, hmq);
                let frame = wm.create_window("App".into(), HWND_DESKTOP, hmq);
                let client = wm.create_window("App".into(), frame, hmq);
                wm.frame_to_client.insert(frame, client);
                for h in [frame, client] {
                    let w = wm.get_window_mut(h).unwrap();
                    (w.cx, w.cy, w.visible) = (300, 200, true);
                }
                (frame, client)
            };
            let mut t = parse_dlg_template(ABOUT_DIALOG, 437).unwrap();
            t.frame_flags = frame_flags;
            // The face and chrome only: the template's label would cover them.
            t.items.clear();
            let (dlg, _, _) = loader.create_dialog(0, client, client, 0, Some(t));
            {
                let mut wm = loader.shared.window_mgr.lock_or_recover();
                let w = wm.get_window_mut(dlg).unwrap();
                (w.x, w.y, w.cx, w.cy, w.visible) = (10, 10, 200, 120, true);
            }
            loader.dispatch_builtin_control(dlg, WM_PAINT, 0, 0);
            let s = loader.shared.window_mgr.lock_or_recover().frame_surface(frame).unwrap();
            let s = s.lock_or_recover();
            // Left border (outer, inner ring), the title bar near its right
            // end, its hairline, and the face below it.
            [(10, 40), (11, 40), (200, 125), (200, 110), (200, 100)].map(|(x, y)| s.pel(x, y).unwrap())
        };
        assert_eq!(pels(FCF_TITLEBAR | FCF_DLGBORDER),
                   [CHROME_SHADOW_COLOR, CHROME_FACE_COLOR, CHROME_TITLE_INACTIVE, CHROME_SHADOW_COLOR,
                    super::super::CONTROL_FACE_COLOR]);
        assert_eq!(pels(0), [super::super::CONTROL_FACE_COLOR; 5], "no chrome asked for, none drawn");
    }

    /// A dialog whose parent is a client is embedded in it (ADR-0042): it
    /// draws into the client's frame, its controls are found there by the
    /// pointer but are not the client's own (they paint with the dialog).
    #[test]
    fn a_dialog_in_a_client_is_embedded() {
        let loader = Loader::new_mock();
        let (frame, client) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(0, hmq);
            let frame = wm.create_window("App".into(), HWND_DESKTOP, hmq);
            let client = wm.create_window("App".into(), frame, hmq);
            wm.frame_to_client.insert(frame, client);
            (frame, client)
        };
        let t = parse_dlg_template(ABOUT_DIALOG, 437).unwrap();
        let (dlg, _, focus) = loader.create_dialog(0, client, client, 0, Some(t.clone()));
        assert_eq!(focus, 0, "an embedded dialog takes no focus when created");
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            wm.get_window_mut(dlg).unwrap().visible = true;
            let ok = *wm.get_window(dlg).unwrap().children.iter()
                .find(|&&h| wm.get_window(h).is_some_and(|w| w.class_name == "WC_BUTTON")).expect("a button");
            assert!(wm.is_embedded_dialog(dlg) && !wm.is_frame(dlg) && wm.in_dialog(ok));
            assert_eq!(wm.find_frame_for_hwnd(ok), frame, "drawn into the client's frame");
            assert_eq!(wm.find_frame_for_hwnd(dlg), frame);
            assert_eq!(wm.find_frame_for_hwnd(frame), frame, "parent is the desktop pseudo window");
            assert!(wm.builtin_control_descendants(client).is_empty(), "the dialog's controls are not the client's");
            assert_eq!(wm.embedded_dialogs(client), vec![dlg]);
            assert!(wm.hit_controls(client).contains(&ok), "but the pointer finds them");
            assert_eq!(wm.control_root(dlg), None, "no frame of its own");
            // The OK button lies at its place inside the dialog.
            let (dx, dy, _, _) = wm.get_abs_rect_in_frame(dlg);
            let (bx, by, _, _) = wm.get_abs_rect_in_frame(ok);
            let b = wm.get_window(ok).unwrap();
            assert_eq!((bx, by), (dx + b.x, dy + b.y));
            assert_eq!(wm.control_at(frame, bx + 1, by + 1).map(|h| h.0), Some(ok));
            // A click beside the button lands on the dialog itself.
            let d = wm.get_window(dlg).unwrap();
            let (ix, iy) = (dx + d.cx - 1, dy + d.cy - 1);
            if wm.control_at(frame, ix, iy).is_none() {
                assert_eq!(wm.embedded_dialog_at(client, ix, iy), Some((dlg, d.cx - 1, d.cy - 1)));
            }
        }
        // On the desktop, the same template is a frame of its own.
        let (top, _, top_ok) = loader.create_dialog(0, HWND_DESKTOP, client, 0, Some(t));
        let wm = loader.shared.window_mgr.lock_or_recover();
        assert!(wm.is_frame(top) && !wm.is_embedded_dialog(top));
        assert_eq!(wm.find_frame_for_hwnd(top_ok), top);
        assert_eq!(wm.control_root(top), Some(top));
    }

    #[test]
    fn accelerators_translate_through_frame_queue_and_system_tables() {
        let loader = Loader::new_mock();
        let (frame, client) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            let frame = wm.create_window("App".into(), HWND_DESKTOP, hmq);
            let client = wm.create_window("App".into(), frame, hmq);
            wm.frame_to_client.insert(frame, client);
            let t = wm.add_accel_table(vec![AccelEntry { flags: AF_VIRTUALKEY, key: VK_F3 as u16, cmd: 300 }]);
            wm.set_window_accel(frame, t);
            let q = wm.add_accel_table(vec![AccelEntry { flags: AF_CHAR | AF_CONTROL, key: b'n' as u16, cmd: 301 }]);
            wm.set_queue_accel(hmq, q);
            (frame, client)
        };
        let (m1, m2) = key(KC_VIRTUALKEY | KC_SCANCODE, 0, VK_F3, 0x3D);
        let t = loader.translate_accelerator(client, m1, m2).expect("frame table");
        assert_eq!((t.hwnd, t.msg, t.mp1, t.mp2), (client, WM_COMMAND, 300, CMDSRC_ACCELERATOR));
        let (m1, m2) = key(KC_CHAR | KC_CTRL, b'n' as u32, 0, 0x31);
        assert_eq!(loader.translate_accelerator(frame, m1, m2).map(|t| t.mp1), Some(301), "queue table");
        let (m1, m2) = key(KC_VIRTUALKEY | KC_ALT | KC_SCANCODE, 0, VK_F4, 0x3E);
        let t = loader.translate_accelerator(client, m1, m2).expect("system table");
        assert_eq!((t.hwnd, t.msg, t.mp1), (client, WM_SYSCOMMAND, SC_CLOSE));
        let (m1, m2) = key(KC_VIRTUALKEY | KC_SCANCODE, 0, VK_F5, 0x3F);
        assert!(loader.translate_accelerator(client, m1, m2).is_none());

        // Queued keystrokes become the command; other messages are left alone.
        let (m1, m2) = key(KC_VIRTUALKEY | KC_SCANCODE, 0, VK_F3, 0x3D);
        let mut msg = OS2Message { hwnd: client, msg: WM_CHAR, mp1: m1, mp2: m2, time: 0, x: 0, y: 0, wide: None };
        loader.translate_queued_accelerator(&mut msg);
        assert_eq!((msg.msg, msg.mp1), (WM_COMMAND, 300));
        let mut paint = OS2Message { hwnd: client, msg: WM_PAINT, mp1: m1, mp2: m2, time: 0, x: 0, y: 0, wide: None };
        loader.translate_queued_accelerator(&mut paint);
        assert_eq!(paint.msg, WM_PAINT);
    }

    #[test]
    fn mnemonics_are_the_character_after_the_tilde() {
        assert_eq!(mnemonic("~OK"), Some('O'));
        assert_eq!(mnemonic("E~xit"), Some('x'));
        assert_eq!(mnemonic("No mnemonic"), None);
        assert_eq!(mnemonic("trailing~"), None);
        assert_eq!(mnemonic("~~literal"), None);
        assert_eq!(mnemonic_label("E~xit"), ("Exit".to_string(), Some(1)));
        assert_eq!(mnemonic_label("~Name:"), ("Name:".to_string(), Some(0)));
        assert_eq!(mnemonic_label("plain"), ("plain".to_string(), None));
        assert_eq!(mnemonic_label("a~"), ("a~".to_string(), None));
        assert_eq!(mnemonic_label("日~本"), ("日本".to_string(), Some(1)));
    }

    fn chr(d: &Dlg, ch: char, extra: u32) -> u32 {
        let (m1, m2) = key(KC_CHAR | extra, ch as u32, 0, 0);
        match d.loader.def_dlg_proc(d.dlg, WM_CHAR, m1, m2) {
            ApiResult::Normal(v) => v,
            _ => unreachable!(),
        }
    }

    #[test]
    fn mnemonics_focus_the_labelled_field_or_click_the_button() {
        let d = dialog();
        {
            let mut wm = d.wm();
            let label = wm.find_child_by_id(d.dlg, ID_LABEL as u32).unwrap();
            wm.get_window_mut(label).unwrap().text = "~Name:".into();
            wm.get_window_mut(d.cancel).unwrap().text = "~Cancel".into();
        }
        d.loader.set_focus_window(d.ok);
        assert_eq!(chr(&d, 'n', KC_ALT), 1);
        assert_eq!(d.focus(), d.entry, "a label passes the focus to the next control");
        assert_eq!(chr(&d, 'C', 0), 1, "plain letters too, without case");
        assert_eq!(command(&d.take_messages()), Some((d.dlg, DID_CANCEL, command_mp2(CMDSRC_PUSHBUTTON, false))));
        assert_eq!(d.focus(), d.cancel, "the button pressed by its mnemonic has the focus");
        assert_eq!(chr(&d, 'z', KC_ALT), 0, "no control has it");
        assert_eq!(chr(&d, 'c', KC_CTRL), 0, "Ctrl chords are not mnemonics");
        let (m1, m2) = key(KC_CHAR | KC_KEYUP, b'c' as u32, 0, 0);
        assert!(matches!(d.loader.def_dlg_proc(d.dlg, WM_CHAR, m1, m2), ApiResult::Normal(0)));
        assert!(d.take_messages().is_empty());
        // A disabled dialog, which owns a modal one, uses no key.
        d.wm().get_window_mut(d.dlg).unwrap().style |= WS_DISABLED;
        assert_eq!((chr(&d, 'c', 0), d.vkey(d.dlg, VK_NEWLINE, 0), d.vkey(d.dlg, VK_ESC, 0)), (0, 0, 0));
        assert!(d.take_messages().is_empty());
        d.wm().get_window_mut(d.dlg).unwrap().style &= !WS_DISABLED;
        // A disabled control's mnemonic is not taken.
        d.wm().get_window_mut(d.cancel).unwrap().style |= WS_DISABLED;
        assert_eq!(chr(&d, 'c', 0), 0);
    }

    #[test]
    fn arrow_keys_move_within_a_group() {
        let d = dialog();
        // OK starts a group that holds OK and Cancel; the controls before it
        // form the first group.
        d.wm().get_window_mut(d.ok).unwrap().style |= WS_GROUP;
        d.loader.set_focus_window(d.ok);
        assert_eq!(d.vkey(d.dlg, VK_RIGHT, 0), 1);
        assert_eq!(d.focus(), d.cancel);
        d.vkey(d.dlg, VK_DOWN, 0);
        assert_eq!(d.focus(), d.ok, "wraps within the group");
        d.vkey(d.dlg, VK_LEFT, 0);
        assert_eq!(d.focus(), d.cancel);
        d.vkey(d.dlg, VK_UP, 0);
        assert_eq!(d.focus(), d.ok);
        // First group: entry, list, check box (the label cannot take the focus).
        d.loader.set_focus_window(d.check);
        d.vkey(d.dlg, VK_DOWN, 0);
        assert_eq!(d.focus(), d.entry, "never into the next group");
        d.vkey(d.dlg, VK_UP, 0);
        assert_eq!(d.focus(), d.check);
        // Alone in a group: the key is not used.
        d.wm().get_window_mut(d.cancel).unwrap().style |= WS_GROUP;
        d.loader.set_focus_window(d.ok);
        assert_eq!(d.vkey(d.dlg, VK_RIGHT, 0), 0);
        assert_eq!(d.focus(), d.ok);
    }

    /// A dialog with an entry field, a group of three auto-radio buttons
    /// (the last with `BS_NOCURSORSELECT`), a group label, a plain radio
    /// button group of two and OK; returns the dialog and its controls.
    fn radio_dialog() -> (Loader, u32, [u32; 7]) {
        let loader = Loader::new_mock();
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(0, hmq);
        }
        let auto = BS_AUTORADIOBUTTON;
        let t = DlgTemplate {
            dialog: item("WC_FRAME", "Radio", (10, 10, 200, 120), 100, FS_DLGBORDER),
            frame_flags: FCF_TITLEBAR | FCF_DLGBORDER,
            focus: None,
            items: vec![
                item("WC_ENTRYFIELD", "", (4, 100, 100, 10), 20, WS_TABSTOP | WS_GROUP),
                item("WC_BUTTON", "~Red", (4, 80, 60, 10), 21, auto | WS_GROUP),
                item("WC_BUTTON", "Green", (4, 70, 60, 10), 22, auto),
                item("WC_BUTTON", "Blue", (4, 60, 60, 10), 23, auto | BS_NOCURSORSELECT),
                item("WC_STATIC", "Size", (80, 80, 40, 10), 24, SS_TEXT | WS_GROUP),
                item("WC_BUTTON", "Small", (80, 70, 60, 10), 25, BS_RADIOBUTTON),
                item("WC_BUTTON", "Large", (80, 60, 60, 10), 26, BS_RADIOBUTTON),
                item("WC_BUTTON", "OK", (4, 4, 40, 14), DID_OK as u16, WS_TABSTOP | WS_GROUP | BS_DEFAULT),
            ],
        };
        let (dlg, _, _) = loader.create_dialog(0, HWND_DESKTOP, 0, 0, Some(t));
        let ids = [20, 21, 22, 23, 25, 26, DID_OK];
        let h = ids.map(|i| loader.shared.window_mgr.lock_or_recover().find_child_by_id(dlg, i).unwrap());
        (loader, dlg, h)
    }

    fn checks(loader: &Loader, hs: &[u32]) -> Vec<u32> {
        let wm = loader.shared.window_mgr.lock_or_recover();
        hs.iter().map(|&h| wm.button_check(h)).collect()
    }

    fn dlg_vkey(loader: &Loader, dlg: u32, vk: u32) -> u32 {
        let (m1, m2) = key(KC_VIRTUALKEY | KC_SCANCODE, 0, vk, 0);
        match loader.def_dlg_proc(dlg, WM_CHAR, m1, m2) {
            ApiResult::Normal(v) => v,
            _ => unreachable!(),
        }
    }

    #[test]
    fn built_in_controls_answer_dialog_codes() {
        assert_eq!(dialog_code("WC_ENTRYFIELD", 0), DLGC_ENTRYFIELD);
        assert_eq!(dialog_code("WC_BUTTON", BS_PUSHBUTTON | BS_DEFAULT), DLGC_BUTTON | DLGC_PUSHBUTTON | DLGC_DEFAULT);
        assert_eq!(dialog_code("WC_BUTTON", BS_AUTOCHECKBOX), DLGC_BUTTON | DLGC_CHECKBOX);
        assert_eq!(dialog_code("WC_BUTTON", BS_RADIOBUTTON), DLGC_BUTTON | DLGC_RADIOBUTTON);
        assert_eq!(dialog_code("WC_STATIC", 0), DLGC_STATIC);
        assert_eq!(dialog_code("WC_MLE", 0), DLGC_MLE);
        assert_eq!((dialog_code("WC_SCROLLBAR", 0), dialog_code("WC_MENU", 0)), (DLGC_SCROLLBAR, DLGC_MENU));
        assert_eq!(dialog_code("MyClass", 0), 0);
        // Through the built-in path, as WinSendMsg reaches them.
        let (loader, dlg, [_, red, ..]) = radio_dialog();
        let send = |h: u32, msg: u32, mp1: u32| match loader.dispatch_builtin_control(h, msg, mp1, 0) {
            ApiResult::Normal(v) => v,
            other => panic!("{other:?}"),
        };
        assert_eq!(send(red, WM_QUERYDLGCODE, 0), DLGC_BUTTON | DLGC_RADIOBUTTON);
        assert_eq!(send(red, WM_MATCHMNEMONIC, u32::from(b'r')), 1, "~Red, any case");
        assert_eq!(send(red, WM_MATCHMNEMONIC, u32::from(b'g')), 0);
        let _ = dlg;
    }

    /// Controls of the application's own classes take part in Tab, and a
    /// mnemonic no built-in control has is asked of them
    /// (WM_MATCHMNEMONIC, a chain stopping at the first TRUE).
    #[test]
    fn application_controls_take_tab_and_mnemonics() {
        let loader = Loader::new_mock();
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(0, hmq);
            wm.register_class("Dial".into(), 0x7000, 0);
        }
        let t = DlgTemplate {
            dialog: item("WC_FRAME", "Mine", (10, 10, 200, 120), 100, FS_DLGBORDER),
            frame_flags: FCF_TITLEBAR | FCF_DLGBORDER,
            focus: None,
            items: vec![
                item("WC_ENTRYFIELD", "", (4, 100, 100, 10), 20, WS_TABSTOP),
                item("Dial", "", (4, 80, 40, 10), 21, WS_TABSTOP),
                item("Dial", "", (50, 80, 40, 10), 22, WS_TABSTOP),
                item("WC_BUTTON", "~OK", (4, 4, 40, 14), DID_OK as u16, WS_TABSTOP | BS_DEFAULT),
            ],
        };
        let (dlg, _, _) = loader.create_dialog(0, HWND_DESKTOP, 0, 0, Some(t));
        let h = |id: u32| loader.shared.window_mgr.lock_or_recover().find_child_by_id(dlg, id).unwrap();
        let (entry, d1, d2, ok) = (h(20), h(21), h(22), h(DID_OK));
        assert_eq!(loader.shared.window_mgr.lock_or_recover().tab_stops(dlg), vec![entry, d1, d2, ok]);
        loader.set_focus_window(entry);
        assert_eq!(dlg_vkey(&loader, dlg, VK_TAB), 1);
        assert_eq!(loader.shared.window_mgr.lock_or_recover().focus_hwnd(), d1, "Tab reaches the application's control");
        // A mnemonic of a built-in control needs no chain.
        let (m1, m2) = key(KC_CHAR, u32::from(b'o'), 0, 0);
        assert!(matches!(loader.def_dlg_proc(dlg, WM_CHAR, m1, m2), ApiResult::Normal(1)));
        // 'z': asked of the two Dial controls, in order, stopping at TRUE.
        let (m1, m2) = key(KC_CHAR, u32::from(b'z'), 0, 0);
        let ApiResult::CallChain(mut chain) = loader.def_dlg_proc(dlg, WM_CHAR, m1, m2) else { panic!("a chain") };
        let asked: Vec<(u32, u32, u32)> = chain.steps.iter().map(|s| match s {
            CallStep::Guest { args, stop_on_true, .. } => { assert!(stop_on_true); (args[0], args[1], args[2]) }
            other => panic!("{other:?}"),
        }).collect();
        assert_eq!(asked, vec![(d1, WM_MATCHMNEMONIC, u32::from(b'z')), (d2, WM_MATCHMNEMONIC, u32::from(b'z'))]);
        // As the vCPU makes each call: the step's window is the one called.
        chain.steps.pop_front();
        chain.calling = d1;
        chain.returned(0, true);
        chain.steps.pop_front();
        chain.calling = d2;
        chain.returned(1, true);
        assert_eq!(loader.finish_chain(&chain), super::super::pm_hook::ChainEnd::Return(1));
        assert_eq!(loader.shared.window_mgr.lock_or_recover().focus_hwnd(), d2, "the one that said TRUE");
    }

    #[test]
    fn arrow_keys_check_auto_radio_buttons_as_they_move_and_wrap() {
        let (loader, dlg, [_, red, green, blue, ..]) = radio_dialog();
        let focus = || loader.shared.window_mgr.lock_or_recover().focus_hwnd();
        loader.set_focus_window(red);
        assert_eq!(dlg_vkey(&loader, dlg, VK_DOWN), 1);
        assert_eq!(focus(), green);
        assert_eq!(checks(&loader, &[red, green, blue]), [0, 1, 0], "the cursor selects");
        dlg_vkey(&loader, dlg, VK_DOWN);
        assert_eq!(focus(), blue);
        assert_eq!(checks(&loader, &[red, green, blue]), [0, 1, 0], "BS_NOCURSORSELECT: focus only");
        dlg_vkey(&loader, dlg, VK_RIGHT);
        assert_eq!(focus(), red, "wraps around within the group");
        assert_eq!(checks(&loader, &[red, green, blue]), [1, 0, 0]);
        dlg_vkey(&loader, dlg, VK_UP);
        assert_eq!(focus(), blue, "and backwards");
        assert_eq!(checks(&loader, &[red, green, blue]), [1, 0, 0]);
        // The owner hears of each selection.
        let mq = {
            let wm = loader.shared.window_mgr.lock_or_recover();
            wm.get_mq(wm.tid_to_hmq[&0]).unwrap()
        };
        let clicked: Vec<u32> = mq.lock_or_recover().messages.iter()
            .filter(|m| m.msg == WM_CONTROL && m.mp1 >> 16 == BN_CLICKED).map(|m| m.mp1 & 0xFFFF).collect();
        assert_eq!(clicked, [22, 21]);
    }

    #[test]
    fn arrow_keys_only_move_the_focus_over_plain_radio_buttons() {
        let (loader, dlg, [_, _, _, _, small, large, _]) = radio_dialog();
        loader.set_focus_window(small);
        dlg_vkey(&loader, dlg, VK_DOWN);
        assert_eq!(loader.shared.window_mgr.lock_or_recover().focus_hwnd(), large,
                   "the static label is not in the enumeration");
        assert_eq!(checks(&loader, &[small, large]), [0, 0]);
    }

    #[test]
    fn tab_enters_a_radio_group_on_its_checked_button() {
        let (loader, dlg, [entry, red, green, blue, small, large, ok]) = radio_dialog();
        let focus = || loader.shared.window_mgr.lock_or_recover().focus_hwnd();
        // No button checked: the group has no tab stop.
        assert_eq!(loader.shared.window_mgr.lock_or_recover().tab_stops(dlg), vec![entry, ok]);
        loader.dispatch_builtin_control(green, BM_SETCHECK, 1, 0);
        loader.dispatch_builtin_control(large, BM_SETCHECK, 1, 0);
        assert_eq!(loader.shared.window_mgr.lock_or_recover().tab_stops(dlg), vec![entry, green, large, ok]);
        loader.set_focus_window(entry);
        dlg_vkey(&loader, dlg, VK_TAB);
        assert_eq!(focus(), green);
        // A click moves the check, and the tab stop with it.
        loader.click_button(blue, true);
        loader.set_focus_window(entry);
        dlg_vkey(&loader, dlg, VK_TAB);
        assert_eq!(focus(), blue);
        dlg_vkey(&loader, dlg, VK_TAB);
        assert_eq!(focus(), large);
        assert_eq!(checks(&loader, &[red, green, blue, small]), [0, 0, 1, 0]);
    }

    #[test]
    fn labels_hide_the_tilde_and_underline_the_mnemonic() {
        use crate::gui::surface::DrawOp;
        let d = dialog();
        let label = d.wm().find_child_by_id(d.dlg, ID_LABEL as u32).unwrap();
        d.wm().get_window_mut(label).unwrap().text = "~Name:".into();
        let surface = d.wm().frame_surface(d.dlg).unwrap();
        surface.lock_or_recover().record = Some(Vec::new());
        d.loader.dispatch_builtin_control(label, WM_PAINT, 0, 0);
        let ops = surface.lock_or_recover().record.take().unwrap();
        let (tx, ty) = ops.iter().find_map(|o| match o {
            DrawOp::Text { x, y, text, .. } if text == "Name:" => Some((*x, *y)),
            _ => None,
        }).expect("the label without its tilde");
        let w = crate::gui::font::text_width("N", crate::gui::font::FontSpec::system());
        assert!(ops.iter().any(|o| matches!(o,
            DrawOp::Box { x1, y1, x2, y2, fill: true, .. }
                if *x1 == tx && *x2 == tx + w - 1 && *y1 == *y2 && *y1 > ty)),
            "a one-pel underline below N: {ops:?}");
    }

    #[test]
    fn a_modal_dialog_disables_its_owner_and_is_destroyed_when_it_ends() {
        let loader = Loader::new_mock();
        let (frame, client) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(0, hmq);
            let frame = wm.create_window("App".into(), HWND_DESKTOP, hmq);
            let client = wm.create_window("App".into(), frame, hmq);
            wm.frame_to_client.insert(frame, client);
            wm.z_push_top(frame);
            (frame, client)
        };
        let t = parse_dlg_template(ABOUT_DIALOG, 437).unwrap();
        let (dlg, _, ok) = loader.create_dialog(0, HWND_DESKTOP, client, 0, Some(t.clone()));
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        wm.begin_modal_dialog(dlg, true);
        assert!(wm.frame_disabled(frame), "the owner's frame is disabled");
        assert!(!wm.frame_disabled(dlg));
        wm.get_window_mut(dlg).unwrap().dialog_dismissed = true;
        wm.get_window_mut(dlg).unwrap().dialog_result = 7;
        assert_eq!(wm.finish_modal_dialog(dlg), 7);
        assert!(!wm.frame_disabled(frame), "enabled again");
        assert!(!wm.is_window(dlg) && !wm.is_window(ok), "WinDlgBox destroys the dialog");
        assert_eq!(wm.focused_hwnd(), frame, "the owner is active again");
        drop(wm);

        // WinProcessDlg: the dialog stays; an owner that was already
        // disabled stays disabled.
        let (dlg, _, _) = loader.create_dialog(0, HWND_DESKTOP, client, 0, Some(t));
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        wm.get_window_mut(frame).unwrap().style |= WS_DISABLED;
        wm.begin_modal_dialog(dlg, false);
        assert_eq!(wm.finish_modal_dialog(dlg), DID_CANCEL, "ended without being dismissed");
        assert!(wm.is_window(dlg));
        assert!(wm.frame_disabled(frame));
        assert_eq!(wm.finish_modal_dialog(0xDEAD), DID_CANCEL);
    }

    /// WinProcessDlg of another thread's dialog does not run (api_abuse:
    /// its loop read that thread's queue and took its WM_QUIT).
    #[test]
    fn a_dialog_runs_on_its_own_thread() {
        let loader = Loader::new_mock();
        let dlg = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            for tid in [0, 1] {
                let hmq = wm.create_mq(437);
                wm.tid_to_hmq.insert(tid, hmq);
            }
            let hmq = wm.tid_to_hmq[&0];
            let dlg = wm.create_window(WindowManager::DIALOG_CLASS.into(), HWND_DESKTOP, hmq);
            wm.get_window_mut(dlg).unwrap().pfn_wp = 0x2000;
            dlg
        };
        assert!(matches!(loader.win_process_dlg(1, dlg), ApiResult::Normal(DID_CANCEL)));
        assert!(matches!(loader.win_process_dlg(0, dlg), ApiResult::DlgRunLoop { .. }));
    }

    /// WinDismissDlg (729) must set dialog_dismissed and dialog_result on the window.
    #[test]
    fn test_win_dismiss_dlg_sets_flag() {
        use super::super::mutex_ext::MutexExt;
        let loader = Loader::new_mock();
        let hwnd = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(TEST_CODEPAGE);
            wm.tid_to_hmq.insert(0, hmq);
            wm.create_window("#Dialog".to_string(), 0, hmq)
        };
        let mut vcpu = MockVcpu::new();
        let esp: u32 = 0x1000;
        vcpu.regs.rsp = esp as u64;
        write_stack(&loader, esp, &[hwnd, 42]);
        let result = loader.handle_pmwin_call(&mut vcpu, 0, 729); // WinDismissDlg
        assert!(matches!(result, ApiResult::Normal(1)));
        let wm = loader.shared.window_mgr.lock_or_recover();
        let win = wm.get_window(hwnd).unwrap();
        assert!(win.dialog_dismissed, "dialog_dismissed should be true");
        assert_eq!(win.dialog_result, 42, "dialog_result should be 42");
    }

    /// DLGTEMPLATE geometry is in dialog units; the created dialog and its
    /// children must be scaled to pixels.
    #[test]
    fn test_create_dialog_scales_dialog_units_to_pixels() {
        use super::super::mutex_ext::MutexExt;
        use super::super::res_templates::{DlgItem, DlgTemplate};
        let loader = Loader::new_mock();
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(TEST_CODEPAGE);
            wm.tid_to_hmq.insert(0, hmq);
        }
        use super::super::constants::{dlg_units_to_px_x as dx, dlg_units_to_px_y as dy,
                                      HWND_DESKTOP, FCF_TITLEBAR, FCF_DLGBORDER, WS_VISIBLE};
        let item = |class: &str, text: &str, x, y, cx, cy, id| DlgItem {
            class_name: class.to_string(), text: text.to_string(),
            x, y, cx, cy, id, style: WS_VISIBLE, parent: None, pres_params: Vec::new(), ctl_data: Vec::new(),
            offsets: Default::default(),
        };
        let template = DlgTemplate {
            dialog: item("WC_FRAME", "About", 40, 40, 180, 80, 101),
            frame_flags: FCF_TITLEBAR | FCF_DLGBORDER,
            focus: None,
            items: vec![item("WC_BUTTON", "OK", 70, 10, 40, 14, 1)],
        };
        let (hwnd_dlg, _, _) = loader.create_dialog(0, HWND_DESKTOP, 0, 0, Some(template.clone()));
        // One horizontal unit is 1/4 of the system font's average character
        // width, one vertical unit 1/8 of its 16-px line height (= 2 px).
        let avg_w = crate::gui::font::metrics(crate::gui::font::FontSpec::system()).avg_char_width;
        assert_eq!(dx(4), avg_w);
        assert_eq!(dy(8), 16);
        assert!(dx(180) > 180 && dx(180) < 360, "dialogs are scaled, but no longer by a fixed 8-px cell");
        {
            let wm = loader.shared.window_mgr.lock_or_recover();
            let dlg = wm.get_window(hwnd_dlg).unwrap();
            // Parent is the desktop: template position is desktop-relative.
            assert_eq!((dlg.x, dlg.y, dlg.cx, dlg.cy), (dx(40), dy(40), dx(180), dy(80)));
            assert_eq!(dlg.frame_flags & (FCF_TITLEBAR | FCF_DLGBORDER), FCF_TITLEBAR | FCF_DLGBORDER,
                       "dialogs use the standard compositor chrome");
            let child = wm.get_window(dlg.children[0]).unwrap();
            assert_eq!((child.x, child.y, child.cx, child.cy), (dx(70), dy(10), dx(40), dy(14)));
        }

        // The newest dialog on the desktop is the active window until it
        // is removed.
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            assert_eq!(wm.focused_hwnd(), hwnd_dlg);
            wm.z_remove(hwnd_dlg);
            assert_ne!(wm.focused_hwnd(), hwnd_dlg);
        }

        // Parent is a window: the dialog is embedded in it (ADR-0042), its
        // template position relative to that window, and it takes no
        // activation or Z-order place.
        let client = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let frame = wm.create_window("F".to_string(), 0, 0);
            let client = wm.create_window("C".to_string(), frame, 0);
            wm.frame_to_client.insert(frame, client);
            let f = wm.get_window_mut(frame).unwrap();
            f.x = 300; f.y = 200;
            client
        };
        let active = loader.shared.window_mgr.lock_or_recover().focused_hwnd();
        let (hwnd_dlg, _, focus) = loader.create_dialog(0, client, client, 0, Some(template));
        let wm = loader.shared.window_mgr.lock_or_recover();
        let dlg = wm.get_window(hwnd_dlg).unwrap();
        assert_eq!((dlg.x, dlg.y), (dx(40), dy(40)));
        assert!(wm.is_embedded_dialog(hwnd_dlg));
        assert!(!wm.z_order.contains(&hwnd_dlg));
        assert_eq!(wm.focused_hwnd(), active);
        assert_eq!(focus, 0);
    }

    /// WinSendDlgItemMsg (903) routes to a child control's built-in handler.
    #[test]
    fn test_win_send_dlg_item_msg_routes_to_child() {
        use super::super::mutex_ext::MutexExt;
        use super::super::constants::LM_INSERTITEM;
        let loader = Loader::new_mock();
        let (dlg_hwnd, _list_hwnd) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(TEST_CODEPAGE);
            wm.tid_to_hmq.insert(0, hmq);
            let dlg = wm.create_window("#Dialog".to_string(), 0, hmq);
            let list = wm.create_window("WC_LISTBOX".to_string(), dlg, hmq);
            wm.get_window_mut(list).unwrap().id = 101;
            (dlg, list)
        };
        // Write "ItemA\0" into guest RAM at 0x3000
        let text_ptr: u32 = 0x3000;
        for (i, &b) in b"ItemA\0".iter().enumerate() {
            loader.guest_write::<u8>(text_ptr + i as u32, b).unwrap();
        }
        let mut vcpu = MockVcpu::new();
        let esp: u32 = 0x1000;
        vcpu.regs.rsp = esp as u64;
        // WinSendDlgItemMsg(dlg, id=101, LM_INSERTITEM, LIT_END, text_ptr)
        write_stack(&loader, esp, &[dlg_hwnd, 101, LM_INSERTITEM, 0xFFFF_FFFF, text_ptr]);
        let result = loader.handle_pmwin_call(&mut vcpu, 0, 903);
        // Should return index 0 (first inserted item)
        assert!(matches!(result, ApiResult::Normal(0)), "Expected index 0, got {:?}", result);
    }
}
