// SPDX-License-Identifier: GPL-3.0-or-later

//! `WinMessageBox` as a PM dialog.
//!
//! The message box is an ordinary modal dialog built in memory: one
//! `WC_STATIC` per line of text and a row of push buttons, run by the same
//! modal loop as `WinDlgBox` (`ApiResult::DlgRunLoop`). It has no dialog
//! procedure; its messages go to `WinDefDlgProc` (see
//! [`Loader::procless_dialog_message`]), so a push button's `WM_COMMAND`
//! ends it with the button's `MBID_*` value. Other windows keep running
//! while it is open, and only its owner's frame is disabled.
//!
//! An `MB_ICON*` style puts a pictogram left of the text (painted with the
//! dialog face, [`Loader::paint_message_box_icon`]); `MB_HELP` adds a Help
//! push button (`BS_HELP`) whose `WM_HELP` goes to the box and leaves it
//! open; Close from the title bar ends the box with `MBID_CANCEL` whatever
//! its buttons.
//!
//! `WinMessageBox2` builds the same box from an `MB2INFO`: its own button
//! texts and ids (the one with `BS_DEFAULT` is the default), an application
//! icon (`MB_CUSTOMICON` with `hIcon`), and `MB_NONMODAL`: the box is then
//! not modal — the call returns its window handle at once and nothing is
//! disabled — and its owner (`hwndNotify`, else the owner) gets
//! `WM_MSGBOXINIT` when it shows and `WM_MSGBOXDISMISS` with the button's
//! id when a button ends it; the box is then hidden, and destroying it is
//! the owner's business (PM Reference, `WinMessageBox2`, `WM_MSGBOXINIT`,
//! `WM_MSGBOXDISMISS`).
//!
//! `MB_MOVEABLE` gives a box its system menu and lets it be moved; without
//! it the box keeps its title bar but has no system menu and stays where it
//! is (PM Reference: "Dialog is moveable", with a system menu of Move,
//! Close and the window list). `MB_SYSTEMMODAL` disables, besides the
//! owner, every other top-level frame of the process while the box is
//! open (unverified: the Reference says only "system modal").
//!
//! The Help button's `WM_HELP` calls the queue's `HK_HELP` hooks with
//! `HLPM_WINDOW` and the box's `idWindow` as topic and subtopic (the
//! Reference: idWindow "is passed to the HK_HELP hook if the WM_HELP
//! message is received by the message-box window"; which arguments is
//! unverified), then, unless a hook took it, the Help Manager looks the id
//! up as a field of its active window's subtable (ADR-0143 addendum).
//!
//! The layout — sizes, margins, where the text wraps — and the pictograms
//! are Warpine's own. TODO(unverified): what a non-modal `WinMessageBox2`
//! returns (Warpine: the box's handle; the reference has the owner keep
//! "the window handle returned by this function"); that `WM_MSGBOXINIT` /
//! `WM_MSGBOXDISMISS` are posted, not sent; that a box without
//! `MB_MOVEABLE` keeps its title bar.

use log::info;

use super::guest_ptr::GuestPtr;
use super::constants::*;
use super::pm_edit::EditBuffer;
use super::{ApiResult, Loader, MutexExt, Painter};
use crate::gui::surface::DrawOp;
use crate::texts::{self, Text};

/// Margin around the text and the buttons inside the dialog border.
const MSGBOX_MARGIN: i32 = 12;
/// Widest line of text before it wraps.
const MSGBOX_TEXT_MAX_W: i32 = 400;
/// Narrowest content area (text or buttons).
const MSGBOX_MIN_CONTENT_W: i32 = 200;
/// Push-button size and the gap between buttons.
const MSGBOX_BUTTON_W: i32 = 80;
const MSGBOX_BUTTON_H: i32 = 26;
const MSGBOX_BUTTON_GAP: i32 = 8;
/// Width and height of the icon pictogram, and the gap between it and the
/// text.
pub const MSGBOX_ICON_SIZE: i32 = 32;
const MSGBOX_ICON_GAP: i32 = 12;
/// Mask of the button-set value in `flStyle` (`MB_OK` ... `MB_ENTERCANCEL`).
const MB_BUTTON_SET_MASK: u32 = 0x000F;
/// Mask of the icon choice in `flStyle` (`MB_ICONQUESTION` ... `MB_CUSTOMICON`).
const MB_ICON_MASK: u32 = 0x00F0;
/// Mask and shift of the default-button choice (`MB_DEFBUTTON1/2/3`).
const MB_DEFBUTTON_MASK: u32 = 0x0300;
const MB_DEFBUTTON_SHIFT: u32 = 8;
/// Room left and right of a button's label.
const MSGBOX_BUTTON_PAD: i32 = 12;
/// Most buttons a `WinMessageBox2` may ask for (TODO(unverified): the
/// reference gives no limit).
pub const MAX_MB2_BUTTONS: u32 = 16;
/// The flags `WinMessageBox2`'s `flStyle` may hold; others fail with
/// `PMERR_INVALID_FLAG`.
pub const MB2_STYLE_FLAGS: u32 = MB_ICON_MASK | MB_SYSTEMMODAL | MB_MOVEABLE | MB_NONMODAL;

/// What a message box holds besides its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoxSpec {
    /// The box's style: `MB_MOVEABLE`, `MB_NONMODAL` matter here.
    pub style: u32,
    /// The pictogram (`SPTR_ICON*`), or 0.
    pub icon: u32,
    /// An application icon (a pointer handle) instead; 0 = none.
    pub hicon: u32,
    /// Each button: the value it returns and its label.
    pub buttons: Vec<(u32, String)>,
    /// Index of the default button.
    pub default: usize,
    /// The box's window identity (passed to the help hook).
    pub id_window: u32,
    /// Where a non-modal box's notifications go.
    pub notify: u32,
}

impl BoxSpec {
    /// The box `WinMessageBox` shows for `style`.
    pub fn from_style(style: u32, id_window: u32) -> BoxSpec {
        let buttons: Vec<(u32, String)> = buttons(style).into_iter().map(|(id, l)| (id, l.shown().to_string())).collect();
        let default = default_button(style, buttons.len());
        BoxSpec { style: style & !MB_NONMODAL, icon: icon(style), hicon: 0, buttons, default, id_window, notify: 0 }
    }
}

/// The buttons of a message box with style `style`, left to right: the
/// `MBID_*` value each returns and its label. `MB_HELP` adds Help last
/// (`MBID_HELP`; it sends `WM_HELP` instead of ending the box).
pub fn buttons(style: u32) -> Vec<(u32, Text)> {
    let set: &[(u32, Text)] = match style & MB_BUTTON_SET_MASK {
        MB_OKCANCEL => &[(MBID_OK, texts::OK), (MBID_CANCEL, texts::CANCEL)],
        MB_RETRYCANCEL => &[(MBID_RETRY, texts::RETRY), (MBID_CANCEL, texts::CANCEL)],
        MB_ABORTRETRYIGNORE => &[(MBID_ABORT, texts::ABORT), (MBID_RETRY, texts::RETRY), (MBID_IGNORE, texts::IGNORE)],
        MB_YESNO => &[(MBID_YES, texts::YES), (MBID_NO, texts::NO)],
        MB_YESNOCANCEL => &[(MBID_YES, texts::YES), (MBID_NO, texts::NO), (MBID_CANCEL, texts::CANCEL)],
        MB_CANCEL => &[(MBID_CANCEL, texts::CANCEL)],
        MB_ENTER => &[(MBID_ENTER, texts::ENTER)],
        MB_ENTERCANCEL => &[(MBID_ENTER, texts::ENTER), (MBID_CANCEL, texts::CANCEL)],
        // MB_OK and values outside the documented set.
        _ => &[(MBID_OK, texts::OK)],
    };
    let mut v = set.to_vec();
    if style & MB_HELP != 0 {
        v.push((MBID_HELP, texts::HELP));
    }
    v
}

/// Index of the default button (`MB_DEFBUTTON1/2/3`) among `count`
/// buttons; a choice past the last button falls back to the first.
pub fn default_button(style: u32, count: usize) -> usize {
    let i = ((style & MB_DEFBUTTON_MASK) >> MB_DEFBUTTON_SHIFT) as usize;
    if i < count { i } else { 0 }
}

/// The icon a message box with style `style` shows, as the system pointer
/// of that icon (`SPTR_ICON*`); 0 for `MB_NOICON`, `MB_CUSTOMICON` (no
/// application icon reaches `WinMessageBox`) and undocumented values.
pub fn icon(style: u32) -> u32 {
    match style & MB_ICON_MASK {
        MB_ICONHAND => SPTR_ICONERROR,
        MB_ICONASTERISK => SPTR_ICONINFORMATION,
        MB_ICONEXCLAMATION => SPTR_ICONWARNING,
        MB_ICONQUESTION => SPTR_ICONQUESTION,
        _ => 0,
    }
}

/// Bottom-left corner of the icon in a message box `cy` high (dialog
/// coordinates, border included): the top-left corner of the content.
pub fn icon_origin(cy: i32) -> (i32, i32) {
    let border = CHROME_BORDER_W;
    (border + MSGBOX_MARGIN, cy - chrome_title_height() - border - MSGBOX_MARGIN - MSGBOX_ICON_SIZE)
}

/// Where everything goes in a message box. Coordinates are PM's: relative
/// to the dialog's bottom-left corner, border included, y up.
#[derive(Debug, PartialEq, Eq)]
pub struct Layout {
    pub cx: i32,
    pub cy: i32,
    /// The icon (`SPTR_ICON*`) and its bottom-left corner;
    /// `MSGBOX_ICON_SIZE` square.
    pub icon: Option<(u32, i32, i32)>,
    /// Each line of text and the bottom-left of its row.
    pub rows: Vec<(String, i32, i32)>,
    /// Each button: `(id, label, x, y, width)`; `MSGBOX_BUTTON_H` high,
    /// at least `MSGBOX_BUTTON_W` wide (wider for a long label).
    pub buttons: Vec<(u32, String, i32, i32, i32)>,
}

/// Lay out a message box with `text`, the icon and the buttons of `style`,
/// text measured with `measure` in rows `line_h` high. The text breaks at
/// its line breaks and wraps at word boundaries past `MSGBOX_TEXT_MAX_W`;
/// at most `max_rows` rows are kept (the rest is cut). An icon goes in the
/// top-left corner with the text to its right, centred against it when
/// shorter. Buttons are centred below.
#[cfg(test)]
pub fn layout(text: &str, style: u32, measure: impl Fn(&str) -> i32 + Copy + 'static,
              line_h: i32, max_rows: usize) -> Layout {
    layout_spec(text, &BoxSpec::from_style(style, 0), measure, line_h, max_rows)
}

/// [`layout`] for the buttons and icon of `spec`.
pub fn layout_spec(text: &str, spec: &BoxSpec, measure: impl Fn(&str) -> i32 + Copy + 'static,
                   line_h: i32, max_rows: usize) -> Layout {
    let mut buf = EditBuffer::new(text, 0, true);
    buf.set_wrap(MSGBOX_TEXT_MAX_W, measure);
    let lines: Vec<String> = buf.lines().into_iter().take(max_rows.max(1))
        .map(|r| buf.slice(r).trim_end().to_string()).collect();
    let text_w = lines.iter().map(|l| measure(l)).max().unwrap_or(0);
    let widths: Vec<i32> = spec.buttons.iter()
        .map(|(_, l)| (measure(&super::pm_types::menu_label(l)) + 2 * MSGBOX_BUTTON_PAD).max(MSGBOX_BUTTON_W))
        .collect();
    let n = widths.len() as i32;
    let buttons_w = widths.iter().sum::<i32>() + (n - 1).max(0) * MSGBOX_BUTTON_GAP;
    let border = CHROME_BORDER_W;
    // A custom icon is laid out as a pictogram is.
    let sptr = if spec.hicon != 0 { u32::MAX } else { spec.icon };
    let icon_w = if sptr != 0 { MSGBOX_ICON_SIZE + MSGBOX_ICON_GAP } else { 0 };
    let content_w = (icon_w + text_w).max(buttons_w).max(MSGBOX_MIN_CONTENT_W);
    let cx = content_w + 2 * (MSGBOX_MARGIN + border);
    let text_bottom = border + 2 * MSGBOX_MARGIN + MSGBOX_BUTTON_H;
    let text_h = lines.len() as i32 * line_h;
    let content_h = if sptr != 0 { text_h.max(MSGBOX_ICON_SIZE) } else { text_h };
    let cy = text_bottom + content_h + MSGBOX_MARGIN + chrome_title_height() + border;
    let text_top = text_bottom + content_h - (content_h - text_h) / 2;
    let text_x = border + MSGBOX_MARGIN + icon_w;
    let rows = lines.into_iter().enumerate()
        .map(|(i, l)| (l, text_x, text_top - (i as i32 + 1) * line_h))
        .collect();
    let icon = (sptr != 0).then(|| {
        let (x, y) = icon_origin(cy);
        (sptr, x, y)
    });
    let mut x = (cx - buttons_w) / 2;
    let buttons = spec.buttons.iter().zip(&widths)
        .map(|((id, label), &w)| {
            let b = (*id, label.clone(), x, border + MSGBOX_MARGIN, w);
            x += w + MSGBOX_BUTTON_GAP;
            b
        })
        .collect();
    Layout { cx, cy, icon, rows, buttons }
}

/// An RGBA image `w` × `h` (top row first) as `MSGBOX_ICON_SIZE`² icon
/// pels: centred, cut to the square, transparent below half alpha.
#[cfg(test)]
pub fn image_icon_pels(w: u32, h: u32, rgba: &[u8]) -> Vec<Option<u32>> {
    let n = MSGBOX_ICON_SIZE;
    let (ox, oy) = ((w as i32 - n) / 2, (h as i32 - n) / 2);
    (0..n * n).map(|i| {
        let (x, y) = (i % n + ox, i / n + oy);
        if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 { return None; }
        let at = ((y as u32 * w + x as u32) * 4) as usize;
        let p = rgba.get(at..at + 4)?;
        (p[3] >= 0x80).then(|| (p[0] as u32) << 16 | (p[1] as u32) << 8 | p[2] as u32)
    }).collect()
}

/// The `MSGBOX_ICON_SIZE`² pels of system icon `sptr` (`SPTR_ICON*` and
/// the object icons `SPTR_APPICON`, `SPTR_FILE`, `SPTR_FOLDER`,
/// `SPTR_MULTFILE`, `SPTR_PROGRAM`), top row first; `None` = transparent.
/// `None` overall for anything else. They are Warpine's own icons, from the
/// assets pack (ADR-0141, `crate::gui::assets`).
pub fn icon_pels(sptr: u32) -> Option<Vec<Option<u32>>> {
    const _: () = assert!(crate::gui::assets::ICON_SIZE == MSGBOX_ICON_SIZE as u32);
    crate::gui::assets::icon(sptr).map(<[Option<u32>]>::to_vec)
}

impl Loader {
    /// WinMessageBox: create the message box as a modal dialog owned by
    /// `owner`, centred on the desktop, with the focus on its default button,
    /// and run it (`ApiResult::DlgRunLoop`; the result is the `MBID_*` of
    /// the button pressed). `MBID_ERROR` when the thread has no message
    /// queue.
    #[cfg(test)]
    pub(super) fn message_box(&self, vcpu_id: u32, owner: u32, caption: String, text: &str,
                              style: u32) -> ApiResult {
        self.message_box_spec(vcpu_id, owner, caption, text, BoxSpec::from_style(style, 0))
    }

    /// The box of `spec` (see [`Self::message_box`]); a non-modal one
    /// returns its handle at once.
    pub(super) fn message_box_spec(&self, vcpu_id: u32, owner: u32, caption: String, text: &str,
                                   spec: BoxSpec) -> ApiResult {
        let nonmodal = spec.style & MB_NONMODAL != 0;
        let line_h = super::CONTROL_LINE_H;
        let (dw, dh) = desktop_size();
        let max_rows = ((dh as i32 - 2 * MSGBOX_BUTTON_H - chrome_title_height()) / line_h).max(1) as usize;
        // The text is drawn in the CJK face of the thread's queue codepage
        // (the box's controls belong to that queue); measure it in the same.
        let face = super::pm_controls::system_font(self.thread_codepage(vcpu_id));
        let lay = layout_spec(text, &spec, super::pm_controls::measure_in(face), line_h, max_rows);
        let (hwnd_dlg, hmq, focus) = {
            let Some(mut wm) = self.checked_hwnd(vcpu_id, owner, true) else {
                return ApiResult::Normal(MBID_ERROR);
            };
            let Some(hmq) = wm.thread_queue(vcpu_id) else {
                drop(wm);
                self.pm_error(vcpu_id, PMERR_NO_MSG_QUEUE);
                return ApiResult::Normal(MBID_ERROR);
            };
            let h = wm.create_window(super::pm_types::WindowManager::DIALOG_CLASS.to_string(), HWND_DESKTOP, hmq);
            if let Some(w) = wm.get_window_mut(h) {
                w.owner = owner;
                w.visible = true;
                w.text = caption;
                let moveable = spec.style & MB_MOVEABLE != 0;
                w.frame_flags = FCF_TITLEBAR | FCF_DLGBORDER | if moveable { FCF_SYSMENU } else { 0 };
                w.immovable = !moveable;
                w.id = spec.id_window;
                w.cx = lay.cx;
                w.cy = lay.cy;
                w.x = (dw as i32 - lay.cx) / 2;
                w.y = (dh as i32 - lay.cy) / 2;
                w.msgbox_icon = if spec.hicon != 0 { 0 } else { lay.icon.map_or(0, |i| i.0) };
                w.msgbox_hicon = spec.hicon;
                w.msgbox_notify = if nonmodal { if spec.notify != 0 { spec.notify } else { owner } } else { 0 };
                w.message_box = true;
            }
            let add = |wm: &mut super::pm_types::WindowManager, class: &str, text: &str,
                           (x, y, cx, cy): (i32, i32, i32, i32), id: u32, style: u32| {
                let c = wm.create_window(class.to_string(), h, hmq);
                if let Some(w) = wm.get_window_mut(c) {
                    (w.x, w.y, w.cx, w.cy) = (x, y, cx, cy);
                    w.text = text.to_string();
                    w.id = id;
                    w.style = style | WS_VISIBLE;
                    w.visible = true;
                    w.owner = h;
                }
                c
            };
            for (line, x, y) in &lay.rows {
                // From the row's left edge to the right margin.
                let text_w = lay.cx - CHROME_BORDER_W - MSGBOX_MARGIN - x;
                // Static text has no id of its own (-1, as in templates).
                add(&mut wm, "WC_STATIC", line, (*x, *y, text_w, line_h), 0xFFFF, SS_TEXT);
            }
            let default = spec.default;
            let mut focus = 0;
            for (i, (id, label, x, y, bw)) in lay.buttons.iter().enumerate() {
                let (id, x, y) = (*id, *x, *y);
                let mut bstyle = BS_PUSHBUTTON | WS_TABSTOP;
                if i == 0 { bstyle |= WS_GROUP; }
                if i == default { bstyle |= BS_DEFAULT; }
                // Help sends WM_HELP to the box instead of a command.
                if id == MBID_HELP { bstyle |= BS_HELP; }
                let b = add(&mut wm, "WC_BUTTON", label, (x, y, *bw, MSGBOX_BUTTON_H), id, bstyle);
                if i == default { focus = b; }
            }
            wm.z_push_top(h);
            if !nonmodal && spec.style & MB_SYSTEMMODAL != 0 { wm.begin_system_modal_box(h); }
            wm.put_active(h);
            wm.focus_new_dialog(focus);
            if !nonmodal {
                wm.begin_modal_dialog(h, true);
            }
            (h, hmq, focus)
        };
        self.queue_dialog_start(hwnd_dlg, hmq, focus, 0);
        if nonmodal {
            let notify = self.shared.window_mgr.lock_or_recover().get_window(hwnd_dlg).map_or(0, |w| w.msgbox_notify);
            if notify != 0 {
                self.post_to_window(notify, WM_MSGBOXINIT, hwnd_dlg, spec.id_window);
            }
            return ApiResult::Normal(hwnd_dlg);
        }
        ApiResult::DlgRunLoop { dlg_proc: 0, hwnd_dlg, hmq }
    }

    /// WinMessageBox2: read the `MB2INFO` at `info` and show its box.
    /// `MBID_ERROR` with `PMERR_INVALID_FLAG` for an unknown `flStyle` bit,
    /// `PMERR_PARAMETER_OUT_OF_RANGE` for no buttons, more than
    /// [`MAX_MB2_BUTTONS`] or a `cb` too small for them (TODO(unverified):
    /// the reference names only `PMERR_INVALID_FLAG` and
    /// `PMERR_INVALID_HWND`), `PMERR_INVALID_HWND` for an owner that is no
    /// window. A NULL title shows "Error", as documented.
    pub(super) fn win_message_box2(&self, vcpu_id: u32, owner: u32, text_ptr: GuestPtr, title_ptr: GuestPtr,
                                   id_window: u32, info: GuestPtr) -> ApiResult {
        let err = |code| { self.pm_error(vcpu_id, code); ApiResult::Normal(MBID_ERROR) };
        let read = |off: u32| self.u32_at(info, u64::from(off));
        let (Some(cb), Some(hicon), Some(count), Some(style), Some(notify)) = (read(0), read(MB2INFO_HICON),
            read(MB2INFO_CBUTTONS), read(MB2INFO_FLSTYLE), read(MB2INFO_HWNDNOTIFY)) else {
            return err(PMERR_PARAMETER_OUT_OF_RANGE);
        };
        if style & !MB2_STYLE_FLAGS != 0 {
            return err(PMERR_INVALID_FLAG);
        }
        if count == 0 || count > MAX_MB2_BUTTONS || cb < MB2INFO_MB2D + count * MB2D_SIZE {
            return err(PMERR_PARAMETER_OUT_OF_RANGE);
        }
        if owner != 0 && owner != HWND_DESKTOP && !self.shared.window_mgr.lock_or_recover().is_window(owner) {
            return err(PMERR_INVALID_HWND);
        }
        if !self.pm_check_text(vcpu_id, text_ptr) || !self.pm_check_text(vcpu_id, title_ptr) { return ApiResult::Normal(MBID_ERROR); }
        let cp = self.thread_codepage(vcpu_id);
        let mut buttons = Vec::new();
        let mut default = None;
        for i in 0..count {
            let Some((b, bytes)) = info.checked_add(u64::from(MB2INFO_MB2D + i * MB2D_SIZE))
                .and_then(|b| Some((b, self.read_bytes_at(b, MAX_MBDTEXT as usize + 1)?))) else {
                return err(PMERR_PARAMETER_OUT_OF_RANGE);
            };
            let end = bytes.iter().position(|&c| c == 0).unwrap_or(bytes.len());
            let label = super::codepage::cp_decode(&bytes[..end], cp);
            let (Some(idb), Some(bs)) = (self.u32_at(b, u64::from(MB2D_IDBUTTON)), self.u32_at(b, u64::from(MB2D_FLSTYLE)))
                else { return err(PMERR_PARAMETER_OUT_OF_RANGE) };
            if bs & BS_DEFAULT != 0 { default = default.or(Some(i as usize)); }
            buttons.push((idb, label));
        }
        let custom = style & MB_ICON_MASK == MB_CUSTOMICON;
        let spec = BoxSpec {
            style, icon: if custom { 0 } else { icon(style) }, hicon: if custom { hicon } else { 0 },
            buttons, default: default.unwrap_or(0), id_window, notify,
        };
        let text = self.string_cp_at(text_ptr, cp);
        let title = self.box_title(title_ptr, cp);
        if self.shared.window_mgr.lock_or_recover().gui_tx.is_none() {
            // A program without a PM desktop: the default button at once.
            return ApiResult::Normal(spec.buttons[spec.default].0);
        }
        self.message_box_spec(vcpu_id, owner, title, &text, spec)
    }

    /// A message box's title at `title`; "Error", as documented, for NULL.
    fn box_title(&self, title: GuestPtr, cp: u32) -> String {
        if title.is_null() { "Error".to_string() } else { self.string_cp_at(title, cp) }
    }

    /// A non-modal box `hwnd` ends with `id`: closed as any dialog, the
    /// activation and the focus given back, but not destroyed; its owner told
    /// (`WM_MSGBOXDISMISS`). Returns false for a modal box.
    fn dismiss_nonmodal_box(&self, hwnd: u32, id: u32) -> bool {
        let (notify, focus) = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let notify = wm.get_window(hwnd).map_or(0, |w| w.msgbox_notify);
            if notify == 0 { return false; }
            wm.close_dialog(hwnd);
            wm.give_focus_back();
            wm.mark_all_dirty();
            (notify, wm.focus_hwnd())
        };
        self.repaint_control(focus);
        self.post_to_window(notify, WM_MSGBOXDISMISS, hwnd, id);
        true
    }

    /// Paint a message box's icon (`OS2Window::msgbox_icon`) onto the face
    /// of dialog `dlg`, whose painter is `d`; nothing for other dialogs.
    pub(super) fn paint_message_box_icon(&self, d: &Painter, dlg: u32) {
        let (sptr, hicon, cy, border) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let Some(w) = wm.get_window(dlg) else { return };
            (w.msgbox_icon, w.msgbox_hicon, w.cy, frame_border_width(w.frame_flags))
        };
        let pels = if hicon != 0 { self.custom_icon_argb(hicon) } else { crate::gui::assets::icon_argb(sptr).map(<[u32]>::to_vec) };
        let Some(pels) = pels else { return };
        let (x, y) = icon_origin(cy);
        let n = MSGBOX_ICON_SIZE as usize;
        // The blit takes the bottom row first; the icon's alpha is kept.
        let argb = pels.chunks(n).rev().flatten().copied().collect();
        // The surface starts inside the left border (as the controls do).
        // A system icon's larger render, for a surface at a scale (HiDPI step 5).
        let hi = if hicon != 0 { self.pointer_host_image(hicon) } else { crate::gui::assets::icon_host_image(sptr) };
        d.op(DrawOp::BlitAlpha { x: x - border, y, w: n as u32, h: n as u32, argb, hi });
    }

    /// The larger render of pointer `hptr` when it is a system icon's
    /// picture of the message box's size (HiDPI step 5).
    fn pointer_host_image(&self, hptr: u32) -> Option<std::sync::Arc<crate::gui::surface::HostImage>> {
        use crate::gui::pointer::PointerShape;
        match self.shared.pointers.lock_or_recover().shape(hptr)? {
            PointerShape::System(_) => crate::gui::assets::icon_host_image(
                hptr.checked_sub(super::pm_pointer::PointerManager::system_handle(0))?),
            PointerShape::Image(img) => img.hi.clone()
                .filter(|_| (img.width, img.height) == (MSGBOX_ICON_SIZE as u32, MSGBOX_ICON_SIZE as u32)),
        }
    }

    /// The `MSGBOX_ICON_SIZE`² pels of pointer `hptr` as a message-box
    /// icon: a system icon's pictogram, or a loaded pointer's image centred
    /// (cut to the square), transparent where its alpha is below half.
    fn custom_icon_argb(&self, hptr: u32) -> Option<Vec<u32>> {
        use crate::gui::pointer::PointerShape;
        let shape = self.shared.pointers.lock_or_recover().shape(hptr)?;
        let img = match shape {
            PointerShape::System(_) => {
                let sptr = hptr.checked_sub(super::pm_pointer::PointerManager::system_handle(0))?;
                return crate::gui::assets::icon_argb(sptr).map(<[u32]>::to_vec);
            }
            PointerShape::Image(img) => img,
        };
        // Centred, cut to the square, with its alpha.
        let n = MSGBOX_ICON_SIZE;
        let (ox, oy) = ((img.width as i32 - n) / 2, (img.height as i32 - n) / 2);
        Some((0..n * n).map(|i| {
            let (x, y) = (i % n + ox, i / n + oy);
            if x < 0 || y < 0 || x >= img.width as i32 || y >= img.height as i32 { return 0; }
            let at = ((y as u32 * img.width + x as u32) * 4) as usize;
            img.rgba.get(at..at + 4).map_or(0, |p| (p[3] as u32) << 24 | (p[0] as u32) << 16 | (p[1] as u32) << 8 | p[2] as u32)
        }).collect())
    }

    #[cfg(test)]
    fn custom_icon_pels(&self, hptr: u32) -> Option<Vec<Option<u32>>> {
        use crate::gui::pointer::PointerShape;
        let shape = self.shared.pointers.lock_or_recover().shape(hptr)?;
        let img = match shape {
            PointerShape::System(_) => return icon_pels(hptr.checked_sub(super::pm_pointer::PointerManager::system_handle(0))?),
            PointerShape::Image(img) => img,
        };
        Some(image_icon_pels(img.width, img.height, &img.rgba))
    }

    /// A message for a dialog without a dialog procedure (a message box):
    /// `WinDefDlgProc`, except that
    /// - a command ends it only when one of its controls has that id (a push
    ///   button), so Esc (`WM_COMMAND(DID_CANCEL)`) ends a message box only
    ///   when it has a Cancel button (TODO(unverified): what PM does on Esc
    ///   in a box without one);
    /// - closing it (`WM_CLOSE`: the close button, the system menu's Close,
    ///   Alt+F4) ends it with `MBID_CANCEL` whether or not it has a Cancel
    ///   button, as documented for `WinMessageBox`;
    /// - `WM_HELP` (its Help button) leaves it open and goes on to the parent
    ///   unless that is the desktop, as the default window procedure does —
    ///   and a message box's parent is the desktop.
    pub(super) fn procless_dialog_message(&self, hwnd: u32, msg: u32, mp1: u32, mp2: u32) -> ApiResult {
        match msg {
            WM_COMMAND => {
                let id = mp1 & 0xFFFF;
                let known = self.shared.window_mgr.lock_or_recover().find_child_by_id(hwnd, id).is_some();
                if known && !self.dismiss_nonmodal_box(hwnd, id) {
                    self.dismiss_dialog(hwnd, id);
                }
                ApiResult::Normal(0)
            }
            WM_CLOSE => {
                if !self.dismiss_nonmodal_box(hwnd, MBID_CANCEL) {
                    self.dismiss_dialog(hwnd, MBID_CANCEL);
                }
                ApiResult::Normal(0)
            }
            WM_HELP => {
                let (parent, is_box, id) = self.shared.window_mgr.lock_or_recover().get_window(hwnd)
                    .map_or((0, false, 0), |w| (w.parent, w.message_box, w.id));
                if is_box {
                    let tid = super::interrupt::current_vcpu().unwrap_or(0);
                    return self.help_hook_call(tid, hwnd, super::pm_hook::HLPM_WINDOW, id, id);
                }
                if parent != 0 && parent != HWND_DESKTOP {
                    // TODO(unverified): PM sends it; Warpine posts it.
                    self.post_to_window(parent, WM_HELP, mp1, mp2);
                }
                ApiResult::Normal(0)
            }
            _ => self.def_dlg_proc(hwnd, msg, mp1, mp2),
        }
    }
}

impl Loader {
    /// WinMessageBox: a modal PM dialog (pm_msgbox.rs) run by the dialog loop;
    /// other windows keep running. A program without a PM desktop (a text-mode
    /// program) gets its default button's value at once.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn win_message_box(&self, vcpu_id: u32, hwnd_parent: u32, hwnd_owner: u32, psz_text_ptr: GuestPtr,
                       psz_caption_ptr: GuestPtr, id_window: u32, style: u32) -> ApiResult {
        // A parent or owner that is no window: MBID_ERROR
        // (PMERR_INVALID_HWND; round three's PMWIN table).
        // check only: keeps the error order; the owner is checked again
        // under the lock the box is made under (message_box_spec).
        if !self.pm_check_hwnd(vcpu_id, hwnd_parent, true) || !self.pm_check_hwnd(vcpu_id, hwnd_owner, true) {
            return ApiResult::Normal(MBID_ERROR);
        }
        if !super::pm_flags::is_message_box_style(style) {
            self.pm_error(vcpu_id, PMERR_INVALID_FLAG);
            return ApiResult::Normal(MBID_ERROR);
        }
        if !self.pm_check_text(vcpu_id, psz_text_ptr) || !self.pm_check_text(vcpu_id, psz_caption_ptr) { return ApiResult::Normal(MBID_ERROR); }

        let cp      = self.thread_codepage(vcpu_id);
        let text    = self.string_cp_at(psz_text_ptr, cp);
        let caption = self.box_title(psz_caption_ptr, cp);
        info!("  [VCPU {}] WinMessageBox '{}' : '{}'", vcpu_id, caption, text);
        let has_desktop = self.shared.window_mgr.lock_or_recover().gui_tx.is_some();
        let spec = BoxSpec::from_style(style, id_window);
        if !has_desktop {
            return ApiResult::Normal(spec.buttons[spec.default].0);
        }
        self.message_box_spec(vcpu_id, hwnd_owner, caption, &text, spec)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every character 10 px wide.
    fn mono(s: &str) -> i32 {
        s.chars().count() as i32 * 10
    }

    #[test]
    fn button_sets_follow_the_style() {
        let ids = |style| buttons(style).iter().map(|b| b.0).collect::<Vec<_>>();
        assert_eq!(ids(MB_OK), [MBID_OK]);
        assert_eq!(ids(MB_OKCANCEL | MB_ICONHAND), [MBID_OK, MBID_CANCEL]);
        assert_eq!(ids(MB_ABORTRETRYIGNORE), [MBID_ABORT, MBID_RETRY, MBID_IGNORE]);
        assert_eq!(ids(MB_RETRYCANCEL | MB_ICONEXCLAMATION), [MBID_RETRY, MBID_CANCEL], "icon bits do not matter");
        assert_eq!(ids(MB_YESNO), [MBID_YES, MBID_NO]);
        assert_eq!(ids(MB_CANCEL), [MBID_CANCEL]);
        assert_eq!(ids(MB_ENTER), [MBID_ENTER]);
        assert_eq!(ids(MB_YESNOCANCEL | MB_DEFBUTTON2), [MBID_YES, MBID_NO, MBID_CANCEL]);
        assert_eq!(ids(MB_ENTERCANCEL), [MBID_ENTER, MBID_CANCEL]);
        assert_eq!(ids(0x000F), [MBID_OK], "an undocumented set falls back to OK");
    }

    #[test]
    fn mb_help_adds_a_help_button_last() {
        assert_eq!(buttons(MB_OK | MB_HELP), [(MBID_OK, texts::OK), (MBID_HELP, texts::HELP)]);
        assert_eq!(buttons(MB_YESNOCANCEL | MB_HELP).last(), Some(&(MBID_HELP, texts::HELP)));
        assert_eq!(buttons(MB_YESNOCANCEL | MB_HELP).len(), 4);
        // MB_DEFBUTTON counts it like the other buttons.
        assert_eq!(default_button(MB_OK | MB_HELP | MB_DEFBUTTON2, 2), 1);
    }

    #[test]
    fn the_default_button_is_chosen_by_mb_defbutton() {
        assert_eq!(default_button(MB_YESNOCANCEL, 3), 0);
        assert_eq!(default_button(MB_YESNOCANCEL | MB_DEFBUTTON2, 3), 1);
        assert_eq!(default_button(MB_YESNOCANCEL | MB_DEFBUTTON3, 3), 2);
        assert_eq!(default_button(MB_OK | MB_DEFBUTTON3, 1), 0, "past the last button");
    }

    #[test]
    fn icons_follow_the_style_and_its_aliases() {
        // The aliases of <pmwin.h>.
        assert_eq!((MB_ERROR, MB_CRITICAL, MB_CUACRITICAL), (MB_ICONHAND, MB_ICONHAND, MB_ICONHAND));
        assert_eq!((MB_WARNING, MB_CUAWARNING), (MB_ICONEXCLAMATION, MB_ICONEXCLAMATION));
        assert_eq!((MB_INFORMATION, MB_QUERY), (MB_ICONASTERISK, MB_ICONQUESTION));
        assert_eq!(MB_CUANOTIFICATION, MB_NOICON);

        assert_eq!(icon(MB_OK | MB_ERROR), SPTR_ICONERROR);
        assert_eq!(icon(MB_YESNO | MB_ICONHAND | MB_DEFBUTTON2 | MB_HELP), SPTR_ICONERROR);
        assert_eq!(icon(MB_INFORMATION), SPTR_ICONINFORMATION);
        assert_eq!(icon(MB_ICONASTERISK), SPTR_ICONINFORMATION);
        assert_eq!(icon(MB_WARNING), SPTR_ICONWARNING);
        assert_eq!(icon(MB_ICONEXCLAMATION), SPTR_ICONWARNING);
        assert_eq!(icon(MB_QUERY), SPTR_ICONQUESTION);
        assert_eq!(icon(MB_NOICON | MB_OKCANCEL), 0);
        assert_eq!(icon(MB_CUSTOMICON), 0, "no application icon in WinMessageBox");
        assert_eq!(icon(0x0050), 0, "undocumented");
    }

    #[test]
    fn short_text_gets_the_minimum_width_and_centred_buttons() {
        let lay = layout("Saved.", MB_YESNO, mono, 16, 50);
        let border = CHROME_BORDER_W;
        assert_eq!(lay.icon, None);
        assert_eq!(lay.cx, MSGBOX_MIN_CONTENT_W + 2 * (MSGBOX_MARGIN + border));
        assert_eq!(lay.rows, vec![("Saved.".to_string(), border + MSGBOX_MARGIN,
                                   border + 2 * MSGBOX_MARGIN + MSGBOX_BUTTON_H)]);
        let (yes, no) = (&lay.buttons[0], &lay.buttons[1]);
        assert_eq!((yes.0, no.0), (MBID_YES, MBID_NO));
        assert_eq!(no.2 - yes.2, MSGBOX_BUTTON_W + MSGBOX_BUTTON_GAP);
        let right_gap = lay.cx - (no.2 + MSGBOX_BUTTON_W);
        assert!((yes.2 - right_gap).abs() <= 1, "centred: {yes:?} {right_gap}");
        assert_eq!(yes.3, border + MSGBOX_MARGIN);
        // Title bar, text, buttons and margins stack up to the height.
        assert_eq!(lay.cy, border + 3 * MSGBOX_MARGIN + MSGBOX_BUTTON_H + 16 + chrome_title_height() + border);
    }

    #[test]
    fn an_icon_goes_top_left_with_the_text_right_of_it() {
        let border = CHROME_BORDER_W;
        let plain = layout("Disk full.", MB_OK, mono, 16, 50);
        let lay = layout("Disk full.", MB_OK | MB_ERROR, mono, 16, 50);
        let (sptr, ix, iy) = lay.icon.unwrap();
        assert_eq!(sptr, SPTR_ICONERROR);
        assert_eq!((ix, iy), icon_origin(lay.cy));
        assert_eq!(ix, border + MSGBOX_MARGIN);
        // The icon's top is a margin below the title bar.
        assert_eq!(iy + MSGBOX_ICON_SIZE, lay.cy - chrome_title_height() - border - MSGBOX_MARGIN);
        // and a margin above the buttons.
        assert_eq!(iy, lay.buttons[0].3 + MSGBOX_BUTTON_H + MSGBOX_MARGIN);
        // One row, taller with the icon, centred against it.
        assert_eq!(lay.cy - plain.cy, MSGBOX_ICON_SIZE - 16);
        let (_, tx, ty) = &lay.rows[0];
        assert_eq!(*tx, ix + MSGBOX_ICON_SIZE + MSGBOX_ICON_GAP);
        assert_eq!(*ty, iy + (MSGBOX_ICON_SIZE - 16) / 2);

        // Long text: the icon widens the box and the rows start at its top.
        let long = "word ".repeat(30);
        let lay = layout(&format!("{long}\n{long}"), MB_OK | MB_WARNING, mono, 16, 50);
        let widest = lay.rows.iter().map(|r| mono(&r.0)).max().unwrap();
        assert_eq!(lay.cx, MSGBOX_ICON_SIZE + MSGBOX_ICON_GAP + widest + 2 * (MSGBOX_MARGIN + border));
        let (_, _, iy) = lay.icon.unwrap();
        assert_eq!(lay.rows[0].2 + 16, iy + MSGBOX_ICON_SIZE, "first row level with the icon's top");
        assert!(lay.rows.iter().all(|r| r.1 == border + MSGBOX_MARGIN + MSGBOX_ICON_SIZE + MSGBOX_ICON_GAP));
    }

    /// The message-box and object icons come from the assets pack; other
    /// pointers have none.
    #[test]
    fn icons_come_from_the_assets_pack() {
        for sptr in [SPTR_ICONERROR, SPTR_ICONINFORMATION, SPTR_ICONWARNING, SPTR_ICONQUESTION,
                     SPTR_FILE, SPTR_FOLDER, SPTR_MULTFILE, SPTR_PROGRAM, SPTR_APPICON] {
            let pels = icon_pels(sptr).expect("an icon");
            assert_eq!(pels.len(), (MSGBOX_ICON_SIZE * MSGBOX_ICON_SIZE) as usize);
            assert_eq!(Some(&pels[..]), crate::gui::assets::icon(sptr));
        }
        assert_eq!(icon_pels(0), None);
        assert_eq!(icon_pels(SPTR_ARROW), None);
    }

    #[test]
    fn long_text_wraps_and_line_breaks_start_new_rows() {
        let long = "word ".repeat(30);
        let lay = layout(&format!("First line\n{long}"), MB_OK, mono, 16, 50);
        let texts: Vec<&str> = lay.rows.iter().map(|r| r.0.as_str()).collect();
        assert_eq!(texts[0], "First line");
        assert!(texts.len() >= 4, "{texts:?}");
        assert!(texts.iter().all(|t| mono(t) <= MSGBOX_TEXT_MAX_W), "{texts:?}");
        let widest = texts.iter().map(|t| mono(t)).max().unwrap();
        assert_eq!(lay.cx, widest + 2 * (MSGBOX_MARGIN + CHROME_BORDER_W), "as wide as the widest row");
        // Rows run downwards from the top, 16 px apart.
        assert!(lay.rows.windows(2).all(|w| w[0].2 - w[1].2 == 16));
        // Too many rows are cut.
        assert_eq!(layout(&"x\n".repeat(100), MB_OK, mono, 16, 5).rows.len(), 5);
    }

    /// A loader with a message queue on thread 0 and an owner frame.
    fn with_owner() -> (Loader, u32) {
        let loader = Loader::new_mock();
        let frame = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(0, hmq);
            let frame = wm.create_window("App".into(), 0, hmq);
            let client = wm.create_window("App".into(), frame, hmq);
            wm.frame_to_client.insert(frame, client);
            wm.z_push_top(frame);
            frame
        };
        (loader, frame)
    }

    fn open(loader: &Loader, owner: u32, style: u32) -> u32 {
        match loader.message_box(0, owner, "Title".into(), "Really?", style) {
            ApiResult::DlgRunLoop { hwnd_dlg, .. } => hwnd_dlg,
            other => panic!("expected the dialog loop, got {other:?}"),
        }
    }

    fn result(loader: &Loader, dlg: u32) -> (bool, u32) {
        loader.shared.window_mgr.lock_or_recover().get_window(dlg)
            .map(|w| (w.dialog_dismissed, w.dialog_result)).unwrap()
    }

    /// Messages waiting in thread 0's queue, removed.
    fn take_messages(loader: &Loader) -> Vec<(u32, u32, u32, u32)> {
        let wm = loader.shared.window_mgr.lock_or_recover();
        let mq = wm.get_mq(wm.thread_queue(0).unwrap()).unwrap();
        let mut mq = mq.lock_or_recover();
        mq.messages.drain(..).map(|m| (m.hwnd, m.msg, m.mp1, m.mp2)).collect()
    }

    #[test]
    fn a_message_box_is_a_modal_dialog_with_its_buttons() {
        let (loader, frame) = with_owner();
        let dlg = open(&loader, frame, MB_YESNOCANCEL | MB_DEFBUTTON2);
        let wm = loader.shared.window_mgr.lock_or_recover();
        let d = wm.get_window(dlg).unwrap();
        assert_eq!((d.class_name.as_str(), d.text.as_str(), d.pfn_wp), ("#Dialog", "Title", 0));
        assert_eq!(d.msgbox_icon, 0, "no icon");
        assert_eq!(wm.focused_hwnd(), dlg, "the active window");
        let no = wm.find_child_by_id(dlg, MBID_NO).unwrap();
        assert_eq!(wm.focus_hwnd(), no, "the focus is on the default button");
        assert_ne!(wm.get_window(no).unwrap().style & BS_DEFAULT, 0);
        assert!(wm.find_child_by_id(dlg, MBID_YES).is_some() && wm.find_child_by_id(dlg, MBID_CANCEL).is_some());
        assert!(wm.find_child_by_id(dlg, MBID_HELP).is_none(), "no Help without MB_HELP");
        assert_ne!(wm.get_window(frame).unwrap().style & WS_DISABLED, 0, "the owner is disabled");
        let label = d.children.iter().filter_map(|&c| wm.get_window(c))
            .find(|w| w.class_name == "WC_STATIC").map(|w| w.text.clone());
        assert_eq!(label.as_deref(), Some("Really?"));
    }

    /// MB_SYSTEMMODAL keeps input from the process's other frames too,
    /// without disabling them, until it ends; its Help calls the HK_HELP hooks with
    /// HLPM_WINDOW and the box's id.
    #[test]
    fn a_system_modal_box_keeps_input_from_every_frame_and_its_help_calls_the_hook() {
        let (loader, frame) = with_owner();
        let other = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.thread_queue(0).unwrap();
            let other = wm.create_window("App".into(), HWND_DESKTOP, hmq);
            let client = wm.create_window("App".into(), other, hmq);
            wm.frame_to_client.insert(other, client);
            wm.get_window_mut(other).unwrap().visible = true;
            other
        };
        let dlg = open(&loader, frame, MB_OK | MB_HELP | MB_SYSTEMMODAL);
        let disabled = |h: u32| loader.shared.window_mgr.lock_or_recover().get_window(h).unwrap().style & WS_DISABLED != 0;
        let inert = |h: u32| loader.shared.window_mgr.lock_or_recover().frame_inert(h);
        assert!(disabled(frame) && !disabled(other), "the owner only");
        assert!(inert(frame) && inert(other) && !inert(dlg));
        assert!(!disabled(dlg));
        // Help: the hook with HLPM_WINDOW and the box's id.
        loader.win_set_hook(0, super::super::pm_hook::HMQ_CURRENT, super::super::pm_hook::HK_HELP, 0x7000);
        let ApiResult::CallChain(c) = loader.procless_dialog_message(dlg, WM_HELP, 0, 0) else { panic!("the hook") };
        let Some(super::super::pm_hook::CallStep::Guest { proc_addr: 0x7000, args, .. }) = c.steps.front() else { panic!() };
        assert_eq!(args[1..4], [super::super::pm_hook::HLPM_WINDOW as u32, 0, 0]);
        loader.procless_dialog_message(dlg, WM_COMMAND, MBID_OK, 0);
        loader.shared.window_mgr.lock_or_recover().finish_modal_dialog(dlg);
        assert!(!inert(frame) && !inert(other), "as before");
    }

    /// Round six: a system-modal box is told to the GUI thread (and so to
    /// the desktop server, which gives this program the session's input
    /// while it is drawn), and its end too; an application-modal one is
    /// not.
    #[test]
    fn a_system_modal_box_is_told_to_the_desktop() {
        use crate::gui::{create_gui_channel, GUIMessage};
        let (loader, frame) = with_owner();
        let (tx, rx) = create_gui_channel();
        loader.shared.window_mgr.lock_or_recover().gui_tx = Some(tx);
        let told = || rx.try_iter().filter_map(|m| match m { GUIMessage::SystemModal { frame, .. } => Some(frame), _ => None }).collect::<Vec<_>>();
        let plain = open(&loader, frame, MB_OK);
        loader.procless_dialog_message(plain, WM_COMMAND, MBID_OK, 0);
        loader.shared.window_mgr.lock_or_recover().finish_modal_dialog(plain);
        assert!(told().is_empty(), "an application-modal box stays the program's");
        let dlg = open(&loader, frame, MB_OK | MB_SYSTEMMODAL);
        assert_eq!(told(), vec![dlg]);
        loader.procless_dialog_message(dlg, WM_COMMAND, MBID_OK, 0);
        loader.shared.window_mgr.lock_or_recover().finish_modal_dialog(dlg);
        assert_eq!(told(), vec![0], "its end");
        assert_eq!(loader.shared.window_mgr.lock_or_recover().system_modal_window(), 0);
    }

    #[test]
    fn button_commands_end_it_and_esc_cancels_only_with_a_cancel_button() {
        let (loader, frame) = with_owner();
        let dlg = open(&loader, frame, MB_YESNO);
        loader.procless_dialog_message(dlg, WM_COMMAND, DID_CANCEL, 0);
        loader.procless_dialog_message(dlg, WM_COMMAND, MBID_OK, 0);
        assert!(!result(&loader, dlg).0, "no Cancel or OK button: still open");
        loader.procless_dialog_message(dlg, WM_COMMAND, MBID_NO, 0);
        assert_eq!(result(&loader, dlg), (true, MBID_NO));
        assert_eq!(loader.shared.window_mgr.lock_or_recover().finish_modal_dialog(dlg), MBID_NO);
        let wm = loader.shared.window_mgr.lock_or_recover();
        assert!(!wm.is_window(dlg), "destroyed when it ends");
        assert_eq!(wm.get_window(frame).unwrap().style & WS_DISABLED, 0, "the owner is enabled again");
        drop(wm);

        let dlg = open(&loader, frame, MB_OKCANCEL);
        loader.procless_dialog_message(dlg, WM_COMMAND, DID_CANCEL, 0);
        assert_eq!(result(&loader, dlg), (true, MBID_CANCEL), "Esc is Cancel");
    }

    #[test]
    fn close_ends_it_with_mbid_cancel_whatever_its_buttons() {
        let (loader, frame) = with_owner();
        for style in [MB_YESNO, MB_OK | MB_HELP, MB_ENTER, MB_OKCANCEL] {
            let dlg = open(&loader, frame, style);
            loader.procless_dialog_message(dlg, WM_CLOSE, 0, 0);
            assert_eq!(result(&loader, dlg), (true, MBID_CANCEL), "style {style:#x}");
            loader.shared.window_mgr.lock_or_recover().finish_modal_dialog(dlg);
        }
        // The close button / system-menu Close arrive as WM_SYSCOMMAND(SC_CLOSE),
        // which becomes WM_CLOSE.
        let dlg = open(&loader, frame, MB_YESNO);
        take_messages(&loader);
        loader.procless_dialog_message(dlg, WM_SYSCOMMAND, SC_CLOSE, 0);
        let msgs = take_messages(&loader);
        assert!(msgs.iter().any(|m| (m.0, m.1) == (dlg, WM_CLOSE)), "{msgs:?}");
        loader.procless_dialog_message(dlg, WM_CLOSE, 0, 0);
        assert_eq!(result(&loader, dlg), (true, MBID_CANCEL));
    }

    #[test]
    fn the_help_button_sends_wm_help_to_the_box_which_stays_open() {
        let (loader, frame) = with_owner();
        let dlg = open(&loader, frame, MB_YESNO | MB_HELP);
        let help = {
            let wm = loader.shared.window_mgr.lock_or_recover();
            let help = wm.find_child_by_id(dlg, MBID_HELP).expect("a Help button");
            let w = wm.get_window(help).unwrap();
            assert_eq!((w.text.as_str(), w.class_name.as_str()), ("Help", "WC_BUTTON"));
            assert_eq!(w.style & BS_PRIMARYSTYLES, BS_PUSHBUTTON);
            assert_ne!(w.style & BS_HELP, 0);
            assert_eq!(w.style & BS_DEFAULT, 0, "not the default button");
            help
        };
        take_messages(&loader);
        loader.click_button(help, true);
        let msgs = take_messages(&loader);
        assert_eq!(msgs, [(dlg, WM_HELP, MBID_HELP, (1 << 16) | CMDSRC_PUSHBUTTON)],
                   "WM_HELP to the box with the button id, pushed with the pointer");
        assert!(matches!(loader.procless_dialog_message(dlg, WM_HELP, MBID_HELP, CMDSRC_PUSHBUTTON),
                         ApiResult::Normal(0)));
        assert!(!result(&loader, dlg).0, "still open");
        assert!(take_messages(&loader).is_empty(), "the desktop parent gets nothing");
        // The other buttons still end it.
        loader.procless_dialog_message(dlg, WM_COMMAND, MBID_YES, 0);
        assert_eq!(result(&loader, dlg), (true, MBID_YES));
    }

    #[test]
    fn the_icon_is_painted_left_of_the_text() {
        let (loader, frame) = with_owner();
        let dlg = open(&loader, frame, MB_OK | MB_ERROR);
        let (cy, label_x) = {
            let wm = loader.shared.window_mgr.lock_or_recover();
            let d = wm.get_window(dlg).unwrap();
            assert_eq!(d.msgbox_icon, SPTR_ICONERROR);
            let label = d.children.iter().filter_map(|&c| wm.get_window(c))
                .find(|w| w.class_name == "WC_STATIC").unwrap();
            (d.cy, label.x)
        };
        let (ix, iy) = icon_origin(cy);
        assert!(label_x >= ix + MSGBOX_ICON_SIZE, "the text is right of the icon");
        loader.dispatch_builtin_control(dlg, WM_PAINT, 0, 0);
        let surface = loader.shared.window_mgr.lock_or_recover().frame_surface(dlg).unwrap();
        let s = surface.lock_or_recover();
        let sx = ix - CHROME_BORDER_W;
        let pels = icon_pels(SPTR_ICONERROR).unwrap();
        let n = MSGBOX_ICON_SIZE;
        for (x, y) in [(16, 16), (22, 10), (10, 22), (16, 6)] {
            // Top-row-first pel (x, y) is PM y = iy + n - 1 - y.
            assert_eq!(s.pel(sx + x, iy + n - 1 - y), pels[(y * n + x) as usize], "pel ({x}, {y})");
        }
        assert_eq!(s.pel(sx, iy + n - 1), Some(super::super::CONTROL_FACE_COLOR),
                   "a transparent corner shows the face");
    }

    #[test]
    fn without_a_message_queue_it_fails() {
        let loader = Loader::new_mock();
        assert!(matches!(loader.message_box(0, 0, String::new(), "x", MB_OK),
                         ApiResult::Normal(MBID_ERROR)));
        assert_eq!(loader.shared.pm_errors.take(0) & 0xFFFF, PMERR_NO_MSG_QUEUE);
    }

    #[test]
    fn only_a_moveable_box_has_a_system_menu_and_moves() {
        let (loader, frame) = with_owner();
        for (style, moveable) in [(MB_OK, false), (MB_OK | MB_MOVEABLE, true)] {
            let dlg = open(&loader, frame, style);
            let wm = loader.shared.window_mgr.lock_or_recover();
            let d = wm.get_window(dlg).unwrap();
            assert_eq!((d.frame_flags & FCF_SYSMENU != 0, d.immovable), (moveable, !moveable), "{style:#x}");
            drop(wm);
            loader.procless_dialog_message(dlg, WM_CLOSE, 0, 0);
            loader.shared.window_mgr.lock_or_recover().finish_modal_dialog(dlg);
        }
    }

    /// An MB2INFO at `at` with `buttons` (label, id, flStyle).
    fn write_mb2info(loader: &Loader, at: u32, style: u32, hicon: u32, notify: u32, buttons: &[(&str, u32, u32)]) {
        let mut b = Vec::new();
        let cb = MB2INFO_MB2D + buttons.len() as u32 * MB2D_SIZE;
        for v in [cb, hicon, buttons.len() as u32, style, notify] { b.extend_from_slice(&v.to_le_bytes()); }
        for (label, id, bs) in buttons {
            let mut text = [0u8; 72];
            text[..label.len()].copy_from_slice(label.as_bytes());
            b.extend_from_slice(&text);
            b.extend_from_slice(&id.to_le_bytes());
            b.extend_from_slice(&bs.to_le_bytes());
        }
        loader.guest_write_bytes(at, &b).unwrap();
    }

    const INFO: u32 = 0x0010_0000;

    fn with_desktop(loader: &Loader) -> crate::gui::GUIReceiver {
        let (tx, rx) = crate::gui::create_gui_channel();
        loader.shared.window_mgr.lock_or_recover().gui_tx = Some(tx);
        rx
    }

    #[test]
    fn message_box2_shows_its_own_buttons_and_icon() {
        let (loader, frame) = with_owner();
        let _gui = with_desktop(&loader);
        let hicon = super::super::pm_pointer::PointerManager::system_handle(SPTR_ICONWARNING);
        write_mb2info(&loader, INFO, MB_CUSTOMICON | MB_MOVEABLE, hicon, 0,
                      &[("~Keep", 501, 0), ("A much longer label than usual", 502, BS_DEFAULT)]);
        let dlg = match loader.win_message_box2(0, frame, GuestPtr::narrow(0), GuestPtr::narrow(0), 77, GuestPtr::narrow(INFO)) {
            ApiResult::DlgRunLoop { hwnd_dlg, .. } => hwnd_dlg,
            other => panic!("expected the dialog loop, got {other:?}"),
        };
        let wm = loader.shared.window_mgr.lock_or_recover();
        let d = wm.get_window(dlg).unwrap();
        assert_eq!((d.text.as_str(), d.id, d.msgbox_hicon, d.msgbox_icon), ("Error", 77, hicon, 0),
                   "a NULL title shows Error; the identity; the custom icon");
        let keep = wm.get_window(wm.find_child_by_id(dlg, 501).unwrap()).unwrap();
        let long = wm.get_window(wm.find_child_by_id(dlg, 502).unwrap()).unwrap();
        assert_eq!(keep.text, "~Keep");
        assert!(long.cx > keep.cx, "a long label widens its button");
        assert_ne!(long.style & BS_DEFAULT, 0);
        assert_eq!(wm.focus_hwnd(), wm.find_child_by_id(dlg, 502).unwrap());
        drop(wm);
        assert_eq!(loader.custom_icon_pels(hicon), icon_pels(SPTR_ICONWARNING));
        loader.procless_dialog_message(dlg, WM_COMMAND, 501, 0);
        assert_eq!(result(&loader, dlg), (true, 501));
    }

    #[test]
    fn a_nonmodal_box_returns_at_once_and_tells_its_owner() {
        let (loader, frame) = with_owner();
        let _gui = with_desktop(&loader);
        let client = loader.shared.window_mgr.lock_or_recover().frame_to_client[&frame];
        write_mb2info(&loader, INFO, MB_NONMODAL, 0, client, &[("OK", 1, 0)]);
        take_messages(&loader);
        let dlg = match loader.win_message_box2(0, frame, GuestPtr::narrow(0), GuestPtr::narrow(0), 9, GuestPtr::narrow(INFO)) {
            ApiResult::Normal(h) => h,
            other => panic!("expected the handle, got {other:?}"),
        };
        assert!(loader.shared.window_mgr.lock_or_recover().is_window(dlg));
        assert_eq!(loader.shared.window_mgr.lock_or_recover().get_window(frame).unwrap().style & WS_DISABLED, 0,
                   "the owner stays enabled");
        let msgs = take_messages(&loader);
        assert!(msgs.contains(&(client, WM_MSGBOXINIT, dlg, 9)), "{msgs:?}");
        loader.procless_dialog_message(dlg, WM_COMMAND, 1, 0);
        let wm = loader.shared.window_mgr.lock_or_recover();
        assert!(wm.is_window(dlg) && !wm.get_window(dlg).unwrap().visible, "hidden, left to the owner to destroy");
        assert_eq!(wm.focused_hwnd(), frame, "the owner is active again");
        assert!(!wm.is_same_or_descendant(wm.focus_hwnd(), dlg), "no focus in what is gone");
        drop(wm);
        assert!(take_messages(&loader).contains(&(client, WM_MSGBOXDISMISS, dlg, 1)));
    }

    /// The first button with BS_DEFAULT is the default, the first of all too.
    #[test]
    fn message_box2_takes_the_first_default_button() {
        let (loader, frame) = with_owner();
        for (first, want) in [(BS_DEFAULT, 1), (0, 2)] {
            write_mb2info(&loader, INFO, 0, 0, 0, &[("A", 1, first), ("B", 2, BS_DEFAULT), ("C", 3, BS_DEFAULT)]);
            // (Without a desktop: the default button at once.)
            let r = loader.win_message_box2(0, frame, GuestPtr::narrow(0), GuestPtr::narrow(0), 0, GuestPtr::narrow(INFO));
            assert!(matches!(r, ApiResult::Normal(v) if v == want), "{r:?}");
        }
    }

    /// WinMessageBox: idWindow for the help hook, "Error" for no title, the
    /// default button's value where no box can be shown.
    #[test]
    fn a_plain_message_box_has_an_identity_and_a_title() {
        let (loader, frame) = with_owner();
        let null = || GuestPtr::narrow(0);
        let r = loader.win_message_box(0, HWND_DESKTOP, frame, null(), null(), 77, MB_YESNO | MB_DEFBUTTON2);
        assert!(matches!(r, ApiResult::Normal(MBID_NO)), "{r:?}");
        let _gui = with_desktop(&loader);
        let r = loader.win_message_box(0, HWND_DESKTOP, frame, null(), null(), 77, MB_OK);
        let ApiResult::DlgRunLoop { hwnd_dlg, .. } = r else { panic!("{r:?}") };
        let wm = loader.shared.window_mgr.lock_or_recover();
        let w = wm.get_window(hwnd_dlg).unwrap();
        assert_eq!((w.id, w.text.as_str()), (77, "Error"));
    }

    #[test]
    fn message_box2_refuses_bad_infos() {
        let (loader, frame) = with_owner();
        let _gui = with_desktop(&loader);
        for (style, buttons, code) in [
            (0x0001, vec![("OK", 1, 0)], PMERR_INVALID_FLAG),
            (0, vec![], PMERR_PARAMETER_OUT_OF_RANGE),
        ] {
            write_mb2info(&loader, INFO, style, 0, 0, &buttons);
            assert!(matches!(loader.win_message_box2(0, frame, GuestPtr::narrow(0), GuestPtr::narrow(0), 0, GuestPtr::narrow(INFO)), ApiResult::Normal(MBID_ERROR)));
            assert_eq!(loader.shared.pm_errors.take(0) & 0xFFFF, code);
        }
        write_mb2info(&loader, INFO, 0, 0, 0, &[("OK", 1, 0)]);
        assert!(matches!(loader.win_message_box2(0, 0xDEAD, GuestPtr::narrow(0), GuestPtr::narrow(0), 0, GuestPtr::narrow(INFO)), ApiResult::Normal(MBID_ERROR)));
        assert_eq!(loader.shared.pm_errors.take(0) & 0xFFFF, PMERR_INVALID_HWND);
    }

    #[test]
    fn a_pointer_image_becomes_icon_pels() {
        // 2 x 2: red opaque, green transparent, blue opaque, white half.
        let rgba = [255, 0, 0, 255, 0, 255, 0, 0, 0, 0, 255, 255, 255, 255, 255, 128];
        let pels = image_icon_pels(2, 2, &rgba);
        let n = MSGBOX_ICON_SIZE as usize;
        let at = |x: usize, y: usize| pels[y * n + x];
        // Centred: the image's (0, 0) is at (15, 15).
        assert_eq!((at(15, 15), at(16, 15), at(15, 16), at(16, 16)),
                   (Some(0xFF0000), None, Some(0x0000FF), Some(0xFFFFFF)));
        assert_eq!(at(0, 0), None);
    }
}
