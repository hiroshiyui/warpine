// SPDX-License-Identifier: GPL-3.0-or-later

//! Check boxes and radio buttons: their check state (`BM_SETCHECK`,
//! `BM_QUERYCHECK`, `BM_QUERYCHECKINDEX`), what the auto styles do when the
//! user selects them, radio-button groups, and their painting. Also the
//! messages every button answers: `BM_CLICK`, `BM_SETHILITE` /
//! `BM_QUERYHILITE` and `BM_SETDEFAULT` (PM Reference, "Button Control
//! Window Processing").
//!
//! A group is a run of sibling windows from one `WS_GROUP` window up to the
//! next (the first sibling starts the first group). Radio buttons keep the
//! group's tab stop on the checked button: `BM_SETCHECK` sets `WS_TABSTOP`
//! on a radio button it checks and clears it on one it unchecks.

use super::constants::*;
use super::guest_ptr::GuestPtr;
use super::pm_types::WindowManager;
use super::{control_label, ApiResult, Loader, MutexExt, Painter,
            CONTROL_EMPHASIS_COLOR, CONTROL_LINE_H, CONTROL_PRESSED_COLOR,
            CONTROL_TEXT_COLOR};
use crate::gui::surface::{DrawOp, Mix};

/// Check states (`BM_SETCHECK` mp1, `BM_QUERYCHECK` result).
pub(super) const CHECK_OFF: u32 = 0;
pub(super) const CHECK_ON: u32 = 1;
pub(super) const CHECK_INDETERMINATE: u32 = 2;

/// `BM_QUERYCHECKINDEX` when no radio button of the group is checked.
const NO_CHECK_INDEX: u32 = -1i32 as u32;

/// `OS2Window::control_state` key of a button pressed by the second press
/// of a double click.
pub(super) const PRESSED_TWICE_KEY: i32 = super::pm_menubar::PRIVATE_KEY_BASE - 21;

/// Side of the check box square and diameter of the radio button circle.
pub(super) const INDICATOR_SIZE: i32 = 13;
/// Gap between the indicator and the label.
const INDICATOR_GAP: i32 = 5;
/// Radius of the dot in a checked radio button.
const RADIO_DOT_RADIUS: i32 = 3;
/// Inset of the indeterminate mark inside the check box square.
const INDETERMINATE_INSET: i32 = 3;
/// Colour of the indeterminate mark: half-way grey, unlike the black tick.
const INDETERMINATE_COLOR: u32 = 0x0060_6060;
/// Gap between the label and the focus mark around it.
const FOCUS_MARK_GAP: i32 = 2;
/// Dash pattern of the focus mark around a check box or radio button label
/// and around the cursor item of a focused list box.
pub(super) const FOCUS_MARK_STYLE: u16 = 0xCCCC;

/// The kind of button (`BS_PUSHBUTTON`, `BS_CHECKBOX`, ...) in `style`.
fn kind(style: u32) -> u32 {
    style & BS_PRIMARYSTYLES
}

/// Whether a button of `style` has a check state: the check boxes, radio
/// buttons and three-state buttons.
pub(super) fn has_check_state(style: u32) -> bool {
    matches!(kind(style), BS_CHECKBOX | BS_AUTOCHECKBOX | BS_RADIOBUTTON
        | BS_AUTORADIOBUTTON | BS_3STATE | BS_AUTO3STATE)
}

/// Whether a button of `style` is a push button: `BS_PUSHBUTTON`, or a
/// notebook's `BS_NOTEBOOKBUTTON`, which acts as one.
pub(crate) fn is_push_kind(style: u32) -> bool {
    matches!(kind(style), BS_PUSHBUTTON | BS_NOTEBOOKBUTTON)
}

/// The picture style of a push button of `style` (`BS_ICON`, `BS_MINIICON`
/// or `BS_BITMAP`, the first set in that order), else `None`: the PM
/// Reference gives these to push buttons only.
pub(crate) fn picture_kind(style: u32) -> Option<u32> {
    if !is_push_kind(style) { return None; }
    [BS_ICON, BS_MINIICON, BS_BITMAP].into_iter().find(|&k| style & k != 0)
}

/// `BTNCDATA.hImage` from a button's control data `ctl` (`cb`, two
/// states, then the handle, packed to 2); 0 when it is too short or its
/// `cb` says so.
pub(super) fn btncdata_image(ctl: &[u8]) -> u32 {
    let field = |at: usize, n: usize| ctl.get(at..at + n);
    let cb = field(0, 2).map_or(0, |b| u32::from(u16::from_le_bytes([b[0], b[1]])));
    if cb < BTNCDATA_SIZE { return 0; }
    field(BTNCDATA_HIMAGE as usize, 4).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// Whether a button of `style` can be the default button (`BM_SETDEFAULT`):
/// a push button or a user button.
pub(super) fn can_be_default(style: u32) -> bool {
    is_push_kind(style) || kind(style) == BS_USERBUTTON
}

/// Whether a button of `style` is a radio button (plain or auto).
pub(super) fn is_radio(style: u32) -> bool {
    matches!(kind(style), BS_RADIOBUTTON | BS_AUTORADIOBUTTON)
}

/// Whether the arrow keys check an auto-radio button of `style` when they
/// move the focus onto it (not with `BS_NOCURSORSELECT`).
pub(super) fn cursor_selects(style: u32) -> bool {
    kind(style) == BS_AUTORADIOBUTTON && style & BS_NOCURSORSELECT == 0
}

/// Whether the owner of a button of `style` hears of a double click as
/// one (`BN_DBLCLICKED`, for its second click). The boxes that change with
/// each click are clicked twice instead (Warpine's own, unverified: the
/// reference names no style).
pub(super) fn hears_double_clicks(style: u32) -> bool {
    is_radio(style) || kind(style) == BS_USERBUTTON
}

/// The state an auto check box or auto three-state button takes when the
/// user selects it in `state`: a check box toggles, a three-state button
/// goes unchecked → checked → indeterminate → unchecked. `None` for every
/// other kind.
pub(super) fn toggled(style: u32, state: u32) -> Option<u32> {
    match kind(style) {
        BS_AUTOCHECKBOX => Some(if state == CHECK_OFF { CHECK_ON } else { CHECK_OFF }),
        BS_AUTO3STATE => Some(match state {
            CHECK_OFF => CHECK_ON,
            CHECK_ON => CHECK_INDETERMINATE,
            _ => CHECK_OFF,
        }),
        _ => None,
    }
}

/// `BM_SETCHECK` mp1 as a state of a button of `style`: 0 unchecked, 2
/// indeterminate for one of three states, anything else checked.
fn check_state_from(style: u32, mp1: u32) -> u32 {
    match mp1 & 0xFFFF {
        0 => CHECK_OFF,
        2 if !matches!(kind(style), BS_CHECKBOX | BS_AUTOCHECKBOX | BS_RADIOBUTTON | BS_AUTORADIOBUTTON) => CHECK_INDETERMINATE,
        _ => CHECK_ON,
    }
}

impl WindowManager {
    /// A picture push button (`BS_ICON`, `BS_MINIICON`, `BS_BITMAP`) takes
    /// its picture from its control data's `BTNCDATA.hImage`; other
    /// windows are left alone.
    pub fn build_picture_button(&mut self, hwnd: u32, ctl: &[u8]) {
        let Some(w) = self.get_window_mut(hwnd) else { return };
        if w.class_name == "WC_BUTTON" && picture_kind(w.style).is_some() {
            w.picture = btncdata_image(ctl);
        }
    }

    /// The style of `hwnd` if it is a `WC_BUTTON` with a check state.
    fn check_button_style(&self, hwnd: u32) -> Option<u32> {
        self.get_window(hwnd)
            .filter(|w| w.class_name == "WC_BUTTON" && has_check_state(w.style))
            .map(|w| w.style)
    }

    /// The style of `hwnd` if `BM_SETCHECK` gives it a state: a button with a
    /// check state, or a user button, which is painted for it.
    fn settable_button_style(&self, hwnd: u32) -> Option<u32> {
        self.get_window(hwnd)
            .filter(|w| w.class_name == "WC_BUTTON" && (has_check_state(w.style) || kind(w.style) == BS_USERBUTTON))
            .map(|w| w.style)
    }

    /// The siblings in the group of `hwnd` (itself included), in order.
    pub fn button_group(&self, hwnd: u32) -> Vec<u32> {
        let Some(parent) = self.get_window(hwnd).map(|w| w.parent) else { return Vec::new() };
        let siblings: Vec<u32> = match self.get_window(parent) {
            Some(p) => p.children.clone(),
            None => return vec![hwnd],
        };
        let Some(at) = siblings.iter().position(|&h| h == hwnd) else { return vec![hwnd] };
        let starts_group = |h: &u32| self.get_window(*h).is_some_and(|w| w.style & WS_GROUP != 0);
        let start = siblings[..=at].iter().rposition(starts_group).unwrap_or(0);
        let end = siblings[at + 1..].iter().position(starts_group).map_or(siblings.len(), |i| at + 1 + i);
        siblings[start..end].to_vec()
    }

    /// The radio buttons in the group of `hwnd`, in order.
    pub fn radio_group(&self, hwnd: u32) -> Vec<u32> {
        self.button_group(hwnd).into_iter()
            .filter(|&h| self.check_button_style(h).is_some_and(is_radio))
            .collect()
    }

    /// `BM_SETCHECK`: give check box / radio button `hwnd` check `state`;
    /// a radio button becomes its group's tab stop when checked and stops
    /// being one when not. Returns the previous state, `None` (nothing
    /// changed) when `hwnd` has no check state.
    pub fn set_button_check(&mut self, hwnd: u32, state: u32) -> Option<u32> {
        let style = self.settable_button_style(hwnd)?;
        let w = self.get_window_mut(hwnd)?;
        let old = std::mem::replace(&mut w.check_state, state);
        if is_radio(style) {
            if state == CHECK_OFF { w.style &= !WS_TABSTOP } else { w.style |= WS_TABSTOP }
        }
        Some(old)
    }

    /// `BM_QUERYCHECK`: the check state of `hwnd`, 0 for a button without one.
    pub fn button_check(&self, hwnd: u32) -> u32 {
        if self.check_button_style(hwnd).is_none() { return CHECK_OFF; }
        self.get_window(hwnd).map_or(CHECK_OFF, |w| w.check_state)
    }

    /// `BM_QUERYCHECKINDEX`: the zero-based index of the checked radio
    /// button among the radio buttons of the group of `hwnd`; `None` when
    /// none is checked or `hwnd` is not a radio button.
    pub fn checked_radio_index(&self, hwnd: u32) -> Option<usize> {
        if !self.check_button_style(hwnd).is_some_and(is_radio) { return None; }
        self.radio_group(hwnd).iter().position(|&h| self.button_check(h) != CHECK_OFF)
    }

    /// Whether button `hwnd` is drawn highlighted (pressed): highlighted by
    /// `BM_SETHILITE` / a `BM_CLICK` down-click, or held down with the mouse.
    pub fn button_highlighted(&self, hwnd: u32) -> bool {
        self.get_window(hwnd).is_some_and(|w| w.class_name == "WC_BUTTON" && w.hilite)
            || self.pressed_control == hwnd
    }

    /// `BM_SETHILITE`: highlight button `hwnd` or not. Returns the previous
    /// highlight state, `None` when `hwnd` is not a button.
    pub fn set_button_hilite(&mut self, hwnd: u32, on: bool) -> Option<bool> {
        let old = self.button_highlighted(hwnd);
        let w = self.get_window_mut(hwnd).filter(|w| w.class_name == "WC_BUTTON")?;
        w.hilite = on;
        Some(old)
    }

    /// `BM_QUERYHILITE`: whether push button `hwnd` is highlighted; FALSE
    /// for every other style, as the PM Reference documents.
    pub fn push_button_hilite(&self, hwnd: u32) -> bool {
        self.is_push_button(hwnd) && self.button_highlighted(hwnd)
    }

    /// `BM_SETDEFAULT`: give push / user button `hwnd` the default style
    /// (`BS_DEFAULT`) or take it away. FALSE (nothing changed) for any other
    /// window.
    pub fn set_button_default(&mut self, hwnd: u32, on: bool) -> bool {
        match self.get_window_mut(hwnd) {
            Some(w) if w.class_name == "WC_BUTTON" && can_be_default(w.style) => {
                if on { w.style |= BS_DEFAULT } else { w.style &= !BS_DEFAULT }
                true
            }
            _ => false,
        }
    }

    /// The user selected button `hwnd` (a click, Space, a mnemonic, or an
    /// arrow key onto an auto-radio button): an auto check box toggles, an
    /// auto three-state button cycles, an auto-radio button is checked and
    /// the other auto-radio buttons of its group unchecked. Other buttons
    /// keep their state. Returns the buttons whose state changed.
    pub fn select_button(&mut self, hwnd: u32) -> Vec<u32> {
        let changes = self.selection_changes(hwnd);
        for &(h, state) in &changes { self.set_button_check(h, state); }
        changes.into_iter().map(|(h, _)| h).collect()
    }

    /// What selecting button `hwnd` changes, as `(button, its new
    /// state)`: an auto check box's or three-state button's next state,
    /// or an auto radio button checked and the other auto radio buttons
    /// of its group cleared; buttons already in that state left out.
    pub fn selection_changes(&self, hwnd: u32) -> Vec<(u32, u32)> {
        let Some(style) = self.check_button_style(hwnd) else { return Vec::new() };
        let mut changes = Vec::new();
        if let Some(state) = toggled(style, self.button_check(hwnd)) {
            changes.push((hwnd, state));
        } else if kind(style) == BS_AUTORADIOBUTTON {
            for h in self.radio_group(hwnd) {
                let state = if h == hwnd {
                    CHECK_ON
                } else if self.check_button_style(h).is_some_and(|s| kind(s) == BS_AUTORADIOBUTTON) {
                    CHECK_OFF
                } else {
                    continue;
                };
                if self.button_check(h) != state { changes.push((h, state)); }
            }
        }
        changes
    }
}

impl Loader {
    /// `WinCreateWindow`'s control data `pctl` for a picture push button:
    /// its `BTNCDATA` read and its picture kept ([`WindowManager::build_picture_button`]).
    pub(super) fn init_picture_button(&self, hwnd: u32, pctl: GuestPtr) {
        if pctl.is_null() { return; }
        let wanted = self.shared.window_mgr.lock_or_recover().get_window(hwnd)
            .is_some_and(|w| w.class_name == "WC_BUTTON" && picture_kind(w.style).is_some());
        if !wanted { return; }
        let ctl = self.read_bytes_at(pctl, BTNCDATA_SIZE as usize).unwrap_or_default();
        self.shared.window_mgr.lock_or_recover().build_picture_button(hwnd, &ctl);
    }

    /// `BM_SETCHECK` / `BM_QUERYCHECK` / `BM_QUERYCHECKINDEX` / `BM_CLICK` /
    /// `BM_SETHILITE` / `BM_QUERYHILITE` / `BM_SETDEFAULT` sent to button
    /// `hwnd`. Only the low word of mp1 counts (a USHORT in the reference).
    pub(super) fn button_message(&self, hwnd: u32, msg: u32, mp1: u32) -> ApiResult {
        let flag = mp1 & 0xFFFF != 0;
        match msg {
            BM_CLICK => self.bm_click(hwnd, flag),
            BM_SETHILITE => {
                let old = self.shared.window_mgr.lock_or_recover().set_button_hilite(hwnd, flag);
                if old.is_some_and(|old| old != flag) {
                    self.repaint_control(hwnd);
                }
                ApiResult::Normal(old.unwrap_or(false) as u32)
            }
            BM_QUERYHILITE => ApiResult::Normal(
                self.shared.window_mgr.lock_or_recover().push_button_hilite(hwnd) as u32),
            BM_SETDEFAULT => {
                let done = self.shared.window_mgr.lock_or_recover().set_button_default(hwnd, flag);
                if done {
                    self.repaint_control(hwnd);
                }
                ApiResult::Normal(done as u32)
            }
            BM_SETCHECK => {
                let old = {
                    let mut wm = self.shared.window_mgr.lock_or_recover();
                    let style = wm.get_window(hwnd).map_or(0, |w| w.style);
                    wm.set_button_check(hwnd, check_state_from(style, mp1))
                };
                if old.is_some() {
                    self.repaint_control(hwnd);
                }
                ApiResult::Normal(old.unwrap_or(CHECK_OFF))
            }
            BM_AUTOSIZE => {
                let notebooks = self.shared.window_mgr.lock_or_recover().get_window(hwnd)
                    .is_some_and(|w| kind(w.style) == BS_NOTEBOOKBUTTON);
                ApiResult::Normal((notebooks && self.fit_control(hwnd, true, true)) as u32)
            }
            BM_QUERYCHECK => ApiResult::Normal(self.shared.window_mgr.lock_or_recover().button_check(hwnd)),
            BM_QUERYCHECKINDEX => ApiResult::Normal(self.shared.window_mgr.lock_or_recover()
                .checked_radio_index(hwnd).map_or(NO_CHECK_INDEX, |i| i as u32)),
            _ => ApiResult::Normal(0),
        }
    }

    /// The picture push button `hwnd` of `style` shows, and the label with
    /// it: `picture` (`BTNCDATA.hImage`), or the one its `text` names as
    /// `"#300"` or `"#300\tLabel"`. `None` for a button showing its text.
    pub(super) fn button_picture<'t>(&self, hwnd: u32, style: u32, picture: u32, text: &'t str) -> Option<(u32, u32, &'t str)> {
        let of = picture_kind(style)?;
        if picture != 0 { return Some((of, picture, text)); }
        let (name, label) = text.split_once('\t').unwrap_or((text, ""));
        let id = super::pm_static::resource_id(name)?;
        let res = if of == BS_BITMAP { crate::lx::header::RT_BITMAP } else { crate::lx::header::RT_POINTER };
        let picture = self.named_picture(res, self.picture_module(hwnd), id)?;
        Some((of, picture, label))
    }

    /// The width and height button `hwnd`'s contents take: its label, its
    /// picture, a check box's or radio button's indicator (Warpine's own
    /// margins).
    pub(super) fn button_contents_size(&self, hwnd: u32) -> Option<(i32, i32)> {
        let (style, picture, text, font) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let w = wm.get_window(hwnd)?;
            (w.style, w.picture, w.text.clone(), self.control_face(&wm, hwnd))
        };
        let label_w = |s: &str| crate::gui::font::text_width(&super::pm_dialog::mnemonic_label(s).0, font);
        if has_check_state(style) {
            return Some((INDICATOR_SIZE + INDICATOR_GAP + label_w(&text) + FOCUS_MARK_GAP, CONTROL_LINE_H.max(INDICATOR_SIZE)));
        }
        let margins = 2 * super::pm_controls::BUTTON_IMAGE_INSET;
        if let Some((of, picture, label)) = self.button_picture(hwnd, style, picture, &text) {
            let (w, h) = match of {
                BS_MINIICON => (crate::gui::assets::MINI_ICON_SIZE as i32, crate::gui::assets::MINI_ICON_SIZE as i32),
                BS_ICON => (super::pm_msgbox::MSGBOX_ICON_SIZE, super::pm_msgbox::MSGBOX_ICON_SIZE),
                _ => self.shown_picture(super::pm_static::StaticKind::Bitmap, picture).map_or((0, 0), |p| p.size()),
            };
            let (tw, th) = if style & BS_TEXT != 0 { (label_w(label), CONTROL_LINE_H) } else { (0, 0) };
            return Some((w.max(tw) + margins, h + th + margins));
        }
        Some((label_w(&text) + 2 * margins, CONTROL_LINE_H + margins))
    }

    /// `BM_CLICK`: act as if the operator clicked button `hwnd`. The
    /// up-click (`up`) is the click itself — the button is no longer
    /// highlighted and does what a click does (`click_button`: the auto
    /// styles' state change, then `WM_COMMAND` / `WM_SYSCOMMAND` / `WM_HELP`
    /// or `WM_CONTROL(BN_CLICKED)`, with `fPointer` FALSE). The reference
    /// names the other value only "the default downclick action";
    /// Warpine takes that to be what pressing a button does before its
    /// release: it is drawn highlighted and nothing is sent (unverified).
    /// A disabled button ignores both, as it ignores clicks (unverified).
    pub(super) fn bm_click(&self, hwnd: u32, up: bool) -> ApiResult {
        let enabled = self.shared.window_mgr.lock_or_recover().get_window(hwnd)
            .is_some_and(|w| w.class_name == "WC_BUTTON" && w.style & WS_DISABLED == 0);
        if !enabled {
            return ApiResult::Normal(0);
        }
        let old = self.shared.window_mgr.lock_or_recover().set_button_hilite(hwnd, !up);
        if old.is_some_and(|old| old == up) {
            self.repaint_control(hwnd);
        }
        if up {
            return self.click_button_result(hwnd, false, 0);
        }
        ApiResult::Normal(0)
    }

    /// The user selected button `hwnd`: apply the auto styles' state change
    /// and repaint the buttons that changed.
    pub(super) fn select_button(&self, hwnd: u32) {
        let changed = self.shared.window_mgr.lock_or_recover().select_button(hwnd);
        for h in changed {
            self.repaint_control(h);
        }
    }

    /// [`Self::select_button`], but a subclassed button whose state the
    /// selection changes is left as it is and returned, as
    /// `(its procedure, button, new state)`, to be sent `BM_SETCHECK`
    /// through its subclass (round nine follow-ups).
    pub(super) fn select_button_through_subclasses(&self, hwnd: u32) -> Vec<(u32, u32, u32)> {
        let (direct, sends) = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let mut direct = Vec::new();
            let mut sends = Vec::new();
            for (h, state) in wm.selection_changes(hwnd) {
                match wm.subclass_proc(h) {
                    Some(pfn) => sends.push((pfn, h, state)),
                    None => {
                        wm.set_button_check(h, state);
                        direct.push(h);
                    }
                }
            }
            (direct, sends)
        };
        for h in direct {
            self.repaint_control(h);
        }
        sends
    }

    /// A check box or radio button: its indicator — a square with a tick
    /// when checked and a grey square inside when indeterminate, or a
    /// circle with a dot when checked — left of its label, both centred
    /// vertically, on the background of its parent. The indicator is shaded
    /// while the button is held down or highlighted (`BM_SETHILITE`; the PM
    /// Reference does not say how a highlighted check box looks, so this is
    /// Warpine's own); a dashed mark surrounds the label
    /// while the button has the focus.
    pub(super) fn paint_check_button(&self, p: &Painter, hwnd: u32,
                                     (x, y, cx, cy): (i32, i32, i32, i32), text: &str) {
        let (style, state, pressed, focused) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let Some(w) = wm.get_window(hwnd) else { return };
            (w.style, w.check_state, wm.button_highlighted(hwnd), wm.focus_hwnd() == hwnd)
        };
        self.fill_background(p, hwnd, (x, y, x + cx, y + cy), self.control_background(hwnd), false);
        let (ix, iy) = (x, y + (cy - INDICATOR_SIZE) / 2);
        draw_indicator(p, (ix, iy), is_radio(style), state, pressed);
        let lx = ix + INDICATOR_SIZE + INDICATOR_GAP;
        let ly = y + (cy - CONTROL_LINE_H) / 2;
        // A disabled label is stippled over what lies behind the button.
        let label = Painter { text_bg: Some(self.control_background(hwnd)), ..Painter::new(self, p.frame, hwnd) };
        let w = control_label(&label, lx, ly, text, x + cx - lx);
        if focused {
            let g = FOCUS_MARK_GAP;
            focus_mark(p, (lx - g, ly, lx + w + g - 1, ly + CONTROL_LINE_H - 1), CONTROL_EMPHASIS_COLOR);
        }
    }
}

/// A check box's or `radio` button's indicator with its bottom left at
/// `(ix, iy)`, in check `state`, shaded while `pressed`.
pub(super) fn draw_indicator(p: &Painter, (ix, iy): (i32, i32), radio: bool, state: u32, pressed: bool) {
    // Raised in the button face, as OS/2 Warp 3 draws them (ADR-0149
    // addendum): a dark outline, lit at the top left inside it and
    // shadowed at the bottom right.
    let face = if pressed { CONTROL_PRESSED_COLOR } else { p.face_color() };
    let (dark, light) = (p.sys_color(SYSCLR_BUTTONDARK), p.sys_color(SYSCLR_BUTTONLIGHT));
    if radio {
        let r = INDICATOR_SIZE / 2;
        let (ox, oy) = (ix + r, iy + r);
        // Anti-aliased discs (ADR-0140 addendum): the outline, the
        // light moved up and left, the face moved down and right, so a
        // lit arc shows at the top left and a two-pel shadow at the
        // bottom right (y grows upwards).
        super::smooth_disc(p, (ox, oy), r as f32, dark);
        let (fx, fy) = (ox as f32 + 0.5, oy as f32 + 0.5);
        let disc = |dx: f32, dy: f32, rr: f32, color| super::smooth(p,
            crate::gui::surface::SmoothShape::Disc { cx: fx + dx, cy: fy + dy, r: rr }, color);
        disc(-0.5, 0.5, r as f32 - 0.5, light);
        disc(0.5, -0.5, r as f32 - 1.5, face);
        if state != CHECK_OFF {
            super::smooth_disc(p, (ox, oy), RADIO_DOT_RADIUS as f32, CONTROL_TEXT_COLOR);
        }
    } else {
        let last = INDICATOR_SIZE - 1;
        p.fill((ix, iy, ix + last, iy + last), face);
        p.op(DrawOp::Box { x1: ix, y1: iy, x2: ix + last, y2: iy + last,
                           color: dark, fill: false, mix: Mix::Overpaint });
        // The inner ring; its top-right and bottom-left corners stay
        // in the face, as in Warp 3.
        let (l, r, b, t) = (ix + 1, ix + last - 1, iy + 1, iy + last - 1);
        line(p, (l, t), (r - 1, t), light, crate::gui::surface::SOLID_LINE);
        line(p, (l, b + 1), (l, t), light, crate::gui::surface::SOLID_LINE);
        line(p, (l + 1, b), (r, b), dark, crate::gui::surface::SOLID_LINE);
        line(p, (r, b), (r, t - 1), dark, crate::gui::surface::SOLID_LINE);
        match state {
            CHECK_OFF => {}
            CHECK_ON => {
                // A smooth tick two pels thick: down from the left, up
                // to the right.
                use crate::gui::surface::SmoothShape::Stroke;
                let (fx, fy) = (ix as f32 + 0.5, iy as f32 + 1.0);
                for (a, b) in [((3.0, 6.0), (5.0, 4.0)), ((5.0, 4.0), (9.0, 8.0))] {
                    super::smooth(p, Stroke { x1: fx + a.0, y1: fy + a.1, x2: fx + b.0, y2: fy + b.1, width: 2.0 },
                                  CONTROL_TEXT_COLOR);
                }
            }
            _ => {
                let i = INDETERMINATE_INSET;
                p.fill((ix + i, iy + i, ix + last - i, iy + last - i), INDETERMINATE_COLOR);
            }
        }
    }
}

/// The dashed focus mark: a rectangle with corners `(x1, y1)` and
/// `(x2, y2)` (inclusive) in `color`, drawn with [`FOCUS_MARK_STYLE`].
pub(super) fn focus_mark(p: &Painter, (x1, y1, x2, y2): (i32, i32, i32, i32), color: u32) {
    // Held to WCAG 1.4.11's 3:1 over a chosen background (ADR-0208).
    let color = p.readable_mark((x1.min(x2), y1.min(y2), (x2 - x1).abs() + 1, (y2 - y1).abs() + 1), color);
    for (a, b) in [((x1, y1), (x2, y1)), ((x2, y1), (x2, y2)), ((x2, y2), (x1, y2)), ((x1, y2), (x1, y1))] {
        line(p, a, b, color, FOCUS_MARK_STYLE);
    }
}

fn line(p: &Painter, (x1, y1): (i32, i32), (x2, y2): (i32, i32), color: u32, style: u16) {
    p.op(DrawOp::Line { x1, y1, x2, y2, color, mix: Mix::Overpaint, style });
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::pm_types::OS2Message;

    #[test]
    fn styles_with_a_check_state() {
        for k in [BS_CHECKBOX, BS_AUTOCHECKBOX, BS_RADIOBUTTON, BS_AUTORADIOBUTTON, BS_3STATE, BS_AUTO3STATE] {
            assert!(has_check_state(k | WS_TABSTOP), "{k}");
        }
        assert!(!has_check_state(BS_PUSHBUTTON | BS_DEFAULT));
        assert!(!has_check_state(7)); // BS_USERBUTTON
        assert!(is_radio(BS_RADIOBUTTON) && is_radio(BS_AUTORADIOBUTTON | BS_NOCURSORSELECT));
        assert!(!is_radio(BS_AUTOCHECKBOX));
        assert_eq!(kind(BS_AUTORADIOBUTTON | BS_NOCURSORSELECT | WS_TABSTOP), BS_AUTORADIOBUTTON & BS_PRIMARYSTYLES);
        assert!(cursor_selects(BS_AUTORADIOBUTTON));
        assert!(!cursor_selects(BS_AUTORADIOBUTTON | BS_NOCURSORSELECT));
        assert!(!cursor_selects(BS_RADIOBUTTON), "only auto-radio buttons");
    }

    #[test]
    fn auto_check_boxes_toggle_and_three_state_buttons_cycle() {
        assert_eq!(toggled(BS_AUTOCHECKBOX, 0), Some(1));
        assert_eq!(toggled(BS_AUTOCHECKBOX, 1), Some(0));
        assert_eq!(toggled(BS_AUTOCHECKBOX, 2), Some(0));
        assert_eq!(toggled(BS_AUTO3STATE, 0), Some(1));
        assert_eq!(toggled(BS_AUTO3STATE, 1), Some(2));
        assert_eq!(toggled(BS_AUTO3STATE, 2), Some(0));
        for k in [BS_CHECKBOX, BS_3STATE, BS_RADIOBUTTON, BS_AUTORADIOBUTTON, BS_PUSHBUTTON] {
            assert_eq!(toggled(k, 0), None, "{k}");
        }
        assert_eq!(check_state_from(BS_3STATE, 0), 0);
        assert_eq!(check_state_from(BS_3STATE, 2), 2);
        assert_eq!(check_state_from(BS_3STATE, 1), 1);
        assert_eq!(check_state_from(BS_3STATE, 0x7), 1);
        assert_eq!(check_state_from(BS_3STATE, 0x1_0000), 0, "only the low word counts");
    }


    /// A client window with, in order: check box (WS_GROUP), auto check box,
    /// 3-state, auto 3-state, then a group of auto-radio, plain radio,
    /// auto-radio, and a push button starting the last group.
    struct Buttons {
        loader: Loader,
        hmq: u32,
        client: u32,
        check: u32,
        auto_check: u32,
        three: u32,
        auto_three: u32,
        radio_a: u32,
        radio_plain: u32,
        radio_b: u32,
        push: u32,
    }

    fn buttons() -> Buttons {
        let loader = Loader::new_mock();
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        let hmq = wm.create_mq(437);
        wm.tid_to_hmq.insert(0, hmq);
        let frame = wm.create_window("App".into(), HWND_DESKTOP, hmq);
        let client = wm.create_window("App".into(), frame, hmq);
        wm.frame_to_client.insert(frame, client);
        let mut id = 10;
        let mut button = |wm: &mut WindowManager, style: u32| {
            let h = wm.create_window("WC_BUTTON".into(), client, hmq);
            let w = wm.get_window_mut(h).unwrap();
            w.style = WS_VISIBLE | style;
            w.id = id;
            w.visible = true;
            id += 1;
            h
        };
        let check = button(&mut wm, BS_CHECKBOX | WS_GROUP);
        let auto_check = button(&mut wm, BS_AUTOCHECKBOX);
        let three = button(&mut wm, BS_3STATE);
        let auto_three = button(&mut wm, BS_AUTO3STATE);
        let radio_a = button(&mut wm, BS_AUTORADIOBUTTON | WS_GROUP);
        let radio_plain = button(&mut wm, BS_RADIOBUTTON);
        let radio_b = button(&mut wm, BS_AUTORADIOBUTTON);
        let push = button(&mut wm, BS_PUSHBUTTON | WS_GROUP | WS_TABSTOP);
        drop(wm);
        Buttons { loader, hmq, client, check, auto_check, three, auto_three, radio_a, radio_plain, radio_b, push }
    }

    impl Buttons {
        fn send(&self, hwnd: u32, msg: u32, mp1: u32) -> u32 {
            match self.loader.dispatch_builtin_control(hwnd, msg, mp1, 0) {
                ApiResult::Normal(v) => v,
                _ => panic!("built-in controls answer synchronously"),
            }
        }
        fn state(&self, hwnd: u32) -> u32 { self.send(hwnd, BM_QUERYCHECK, 0) }
        fn style(&self, hwnd: u32) -> u32 {
            self.loader.shared.window_mgr.lock_or_recover().get_window(hwnd).unwrap().style
        }
        fn take_messages(&self) -> Vec<OS2Message> {
            let wm = self.loader.shared.window_mgr.lock_or_recover();
            let mq = wm.get_mq(self.hmq).unwrap();
            let mut mq = mq.lock_or_recover();
            mq.messages.drain(..).collect()
        }
        fn clicked(&self) -> Vec<u32> {
            self.take_messages().into_iter()
                .filter(|m| m.msg == WM_CONTROL && m.mp1 >> 16 == BN_CLICKED)
                .map(|m| m.mp2).collect()
        }
    }

    #[test]
    fn bm_setcheck_returns_the_old_state_and_bm_querycheck_reads_it() {
        let b = buttons();
        assert_eq!(b.send(b.check, BM_SETCHECK, 1), 0);
        assert_eq!(b.state(b.check), 1);
        assert_eq!(b.send(b.check, BM_SETCHECK, 0), 1);
        assert_eq!(b.state(b.check), 0);
        assert_eq!(b.send(b.three, BM_SETCHECK, 2), 0);
        assert_eq!(b.state(b.three), 2, "indeterminate");
        assert_eq!(b.send(b.auto_three, BM_SETCHECK, 1), 0);
        assert_eq!(b.send(b.auto_three, BM_SETCHECK, 2), 1);
        // Push buttons have no check state.
        assert_eq!(b.send(b.push, BM_SETCHECK, 1), 0);
        assert_eq!(b.state(b.push), 0);
        // BM_SETCHECK does not notify the owner.
        assert!(b.clicked().is_empty());
    }

    #[test]
    fn bm_setcheck_keeps_the_tab_stop_on_the_checked_radio_button() {
        let b = buttons();
        assert_eq!(b.style(b.radio_b) & WS_TABSTOP, 0);
        b.send(b.radio_b, BM_SETCHECK, 1);
        assert_ne!(b.style(b.radio_b) & WS_TABSTOP, 0, "checked: tab stop");
        b.send(b.radio_b, BM_SETCHECK, 0);
        assert_eq!(b.style(b.radio_b) & WS_TABSTOP, 0, "unchecked: none");
        // It does not uncheck the others of the group.
        b.send(b.radio_a, BM_SETCHECK, 1);
        b.send(b.radio_b, BM_SETCHECK, 1);
        assert_eq!((b.state(b.radio_a), b.state(b.radio_b)), (1, 1));
        // Check boxes keep their WS_TABSTOP as it is.
        b.send(b.check, BM_SETCHECK, 1);
        assert_eq!(b.style(b.check) & WS_TABSTOP, 0);
        assert_ne!(b.style(b.check) & WS_GROUP, 0, "other style bits stay");
    }

    #[test]
    fn bm_querycheckindex_counts_the_radio_buttons_of_the_group() {
        let b = buttons();
        for h in [b.radio_a, b.radio_plain, b.radio_b] {
            assert_eq!(b.send(h, BM_QUERYCHECKINDEX, 0), NO_CHECK_INDEX, "none checked");
        }
        b.send(b.radio_b, BM_SETCHECK, 1);
        for h in [b.radio_a, b.radio_plain, b.radio_b] {
            assert_eq!(b.send(h, BM_QUERYCHECKINDEX, 0), 2, "any button of the group answers");
        }
        b.send(b.radio_plain, BM_SETCHECK, 1);
        assert_eq!(b.send(b.radio_a, BM_QUERYCHECKINDEX, 0), 1, "the first checked one");
        // Not a radio button: -1.
        b.send(b.check, BM_SETCHECK, 1);
        assert_eq!(b.send(b.check, BM_QUERYCHECKINDEX, 0), NO_CHECK_INDEX);
        assert_eq!(b.send(b.push, BM_QUERYCHECKINDEX, 0), NO_CHECK_INDEX);
    }

    #[test]
    fn groups_run_from_one_ws_group_sibling_to_the_next() {
        let b = buttons();
        let wm = b.loader.shared.window_mgr.lock_or_recover();
        assert_eq!(wm.button_group(b.auto_three), vec![b.check, b.auto_check, b.three, b.auto_three]);
        assert_eq!(wm.button_group(b.radio_plain), vec![b.radio_a, b.radio_plain, b.radio_b]);
        assert_eq!(wm.radio_group(b.radio_a), vec![b.radio_a, b.radio_plain, b.radio_b]);
        assert_eq!(wm.button_group(b.push), vec![b.push]);
        assert!(wm.radio_group(b.check).is_empty());
        assert_eq!(wm.button_group(b.client).len(), 1, "the client is alone under its frame");
    }

    /// A click whose state changes reach a subclassed button (round nine
    /// follow-ups): that button is sent BM_SETCHECK through its procedure,
    /// as a call chain returning the click's own result; the others change
    /// at once, and the owner is notified as before.
    #[test]
    fn clicks_set_a_subclassed_button_s_state_through_its_subclass() {
        use super::super::pm_hook::CallStep;
        const SUBCLASS: u32 = 0x0002_0000;
        let b = buttons();
        b.send(b.radio_b, BM_SETCHECK, 1);
        b.loader.shared.window_mgr.lock_or_recover().get_window_mut(b.radio_b).unwrap().pfn_wp = SUBCLASS;
        let sent = |r: ApiResult| match r {
            ApiResult::CallChain(chain) => chain.steps.iter().map(|s| match s {
                CallStep::Guest { proc_addr, args, .. } => (*proc_addr, args.clone()),
                _ => panic!("a guest step"),
            }).collect::<Vec<_>>(),
            ApiResult::Normal(_) => Vec::new(),
            _ => panic!("a chain or a value"),
        };
        // radio_a clicked by BM_CLICK: it is checked at once; radio_b, the
        // subclassed one, is cleared through its subclass.
        let steps = sent(b.loader.button_message(b.radio_a, BM_CLICK, 1));
        assert_eq!(steps, vec![(SUBCLASS, vec![b.radio_b, BM_SETCHECK, 0, 0])]);
        assert_eq!((b.state(b.radio_a), b.state(b.radio_b)), (1, 1), "radio_b is left to its subclass");
        assert_eq!(b.clicked(), vec![b.radio_a]);
        // The subclassed one clicked by Space: it is checked through its
        // subclass, radio_a cleared at once; Space's result is kept.
        b.send(b.radio_b, BM_SETCHECK, 0);
        let space = b.loader.button_char(b.radio_b, KC_VIRTUALKEY, VK_SPACE << WM_CHAR_VKEY_SHIFT);
        let ApiResult::CallChain(chain) = &space else { panic!("a chain") };
        assert!(matches!(chain.then, super::super::pm_hook::ChainThen::Return(1)));
        assert_eq!(sent(space), vec![(SUBCLASS, vec![b.radio_b, BM_SETCHECK, 1, 0])]);
        assert_eq!(b.state(b.radio_a), 0);
        assert_eq!(b.clicked(), vec![b.radio_b]);
        // A chain's built-in step changes them at once: it runs no chain.
        b.send(b.radio_b, BM_SETCHECK, 0);
        assert!(matches!(b.loader.dispatch_builtin_at_once(b.radio_b, BM_CLICK, 1, 0), ApiResult::Normal(0)));
        assert_eq!((b.state(b.radio_a), b.state(b.radio_b)), (0, 1));
        // Nothing to change through a subclass: a plain answer.
        assert!(matches!(b.loader.button_message(b.auto_check, BM_CLICK, 1), ApiResult::Normal(0)));
        assert_eq!(b.state(b.auto_check), 1);
    }

    #[test]
    fn clicks_toggle_auto_check_boxes_and_notify_the_owner() {
        let b = buttons();
        b.loader.click_button(b.auto_check, true);
        assert_eq!(b.state(b.auto_check), 1);
        assert_eq!(b.clicked(), vec![b.auto_check]);
        b.loader.click_button(b.auto_check, false);
        assert_eq!(b.state(b.auto_check), 0);
        assert_eq!(b.clicked(), vec![b.auto_check], "Space or a mnemonic too");
        // A plain check box only notifies: the owner sets the state.
        b.loader.click_button(b.check, true);
        assert_eq!(b.state(b.check), 0);
        assert_eq!(b.clicked(), vec![b.check]);
        // An auto three-state button cycles; a plain one stays.
        let cycle: Vec<u32> = (0..3).map(|_| { b.loader.click_button(b.auto_three, true); b.state(b.auto_three) }).collect();
        assert_eq!(cycle, [1, 2, 0]);
        b.loader.click_button(b.three, true);
        assert_eq!(b.state(b.three), 0);
        // A disabled one does nothing.
        b.loader.shared.window_mgr.lock_or_recover().get_window_mut(b.auto_check).unwrap().style |= WS_DISABLED;
        b.take_messages();
        b.loader.click_button(b.auto_check, true);
        assert_eq!(b.state(b.auto_check), 0);
        assert!(b.clicked().is_empty());
    }

    #[test]
    fn a_click_on_an_auto_radio_button_unchecks_the_other_auto_radio_buttons() {
        let b = buttons();
        b.send(b.radio_plain, BM_SETCHECK, 1);
        b.loader.click_button(b.radio_a, true);
        assert_eq!(b.state(b.radio_a), 1);
        assert_eq!(b.state(b.radio_plain), 1, "a plain radio button is the owner's business");
        b.loader.click_button(b.radio_b, true);
        assert_eq!((b.state(b.radio_a), b.state(b.radio_b)), (0, 1));
        assert_eq!(b.style(b.radio_a) & WS_TABSTOP, 0, "the tab stop moved");
        assert_ne!(b.style(b.radio_b) & WS_TABSTOP, 0);
        assert_eq!(b.clicked(), vec![b.radio_a, b.radio_b]);
        // Clicking the checked one again keeps it checked and notifies.
        b.loader.click_button(b.radio_b, true);
        assert_eq!(b.state(b.radio_b), 1);
        assert_eq!(b.clicked(), vec![b.radio_b]);
        // A plain radio button only notifies.
        b.send(b.radio_plain, BM_SETCHECK, 0);
        b.loader.click_button(b.radio_plain, true);
        assert_eq!(b.state(b.radio_plain), 0);
        assert_eq!(b.clicked(), vec![b.radio_plain]);
    }

    #[test]
    fn space_selects_a_focused_check_box() {
        let b = buttons();
        let (m1, m2) = (KC_VIRTUALKEY | KC_SCANCODE | (0x39 << 24), VK_SPACE << WM_CHAR_VKEY_SHIFT);
        b.send_char(b.auto_check, m1, m2);
        assert_eq!(b.state(b.auto_check), 1);
        assert_eq!(b.clicked(), vec![b.auto_check]);
    }

    impl Buttons {
        fn send_char(&self, hwnd: u32, mp1: u32, mp2: u32) {
            self.loader.dispatch_builtin_control(hwnd, WM_CHAR, mp1, mp2);
        }
    }

    /// The ops painting `hwnd`.
    fn paint_ops(b: &Buttons, hwnd: u32) -> Vec<DrawOp> {
        let frame = b.loader.shared.window_mgr.lock_or_recover().find_frame_for_hwnd(hwnd);
        let surface = b.loader.shared.window_mgr.lock_or_recover().frame_surface(frame).unwrap();
        {
            let mut wm = b.loader.shared.window_mgr.lock_or_recover();
            let w = wm.get_window_mut(hwnd).unwrap();
            (w.x, w.y, w.cx, w.cy, w.text) = (10, 10, 120, 20, "~Option".into());
        }
        surface.lock_or_recover().record = Some(Vec::new());
        b.loader.dispatch_builtin_control(hwnd, WM_PAINT, 0, 0);
        surface.lock_or_recover().record.take().unwrap()
    }

    fn text_of(ops: &[DrawOp]) -> Vec<String> {
        ops.iter().filter_map(|o| match o { DrawOp::Text { text, .. } => Some(text.clone()), _ => None }).collect()
    }

    fn has_color(ops: &[DrawOp], c: u32) -> bool {
        ops.iter().any(|o| matches!(o,
            DrawOp::Box { color, .. } | DrawOp::Line { color, .. } if *color == c))
    }

    #[test]
    fn check_boxes_paint_a_tick_or_an_indeterminate_mark() {
        let b = buttons();
        let off = paint_ops(&b, b.auto_three);
        assert_eq!(text_of(&off), ["Option"], "the label without its tilde");
        let ticks = |ops: &[DrawOp]| ops.iter().filter(|o| matches!(o,
            DrawOp::Smooth { shape: crate::gui::surface::SmoothShape::Stroke { .. }, color: CONTROL_TEXT_COLOR })).count();
        assert_eq!(ticks(&off), 0, "no tick: {off:?}");
        assert!(!has_color(&off, INDETERMINATE_COLOR));
        b.send(b.auto_three, BM_SETCHECK, 1);
        let on = paint_ops(&b, b.auto_three);
        assert_eq!(ticks(&on), 2, "a smooth tick of two strokes (ADR-0140 addendum)");
        b.send(b.auto_three, BM_SETCHECK, 2);
        let mid = paint_ops(&b, b.auto_three);
        assert!(has_color(&mid, INDETERMINATE_COLOR), "a grey square: {mid:?}");
        assert_eq!(ticks(&mid), 0);
    }

    #[test]
    fn radio_buttons_paint_a_dot_when_checked_and_a_focus_mark() {
        let b = buttons();
        use crate::gui::surface::SmoothShape::Disc;
        // Smooth discs (ADR-0140 addendum): the ring's edge, its face, the dot.
        let discs = |ops: &[DrawOp], c: u32| ops.iter().filter(|o| matches!(o,
            DrawOp::Smooth { shape: Disc { .. }, color } if *color == c)).count();
        let off = paint_ops(&b, b.radio_a);
        assert_eq!(discs(&off, CONTROL_TEXT_COLOR), 0);
        // Raised, as in OS/2 Warp 3: the dark outline (SYSCLR_BUTTONDARK),
        // the light top left (SYSCLR_BUTTONLIGHT), the face over them.
        assert_eq!(discs(&off, 0x0080_8080), 1, "the circle's edge");
        assert_eq!(discs(&off, 0x00FF_FFFF), 1, "the lit top left");
        assert_eq!(discs(&off, crate::loader::constants::WARP3_FACE), 1, "the face");
        b.send(b.radio_a, BM_SETCHECK, 1);
        let on = paint_ops(&b, b.radio_a);
        assert_eq!(discs(&on, CONTROL_TEXT_COLOR), 1, "the dot: {on:?}");
        assert!(!on.iter().any(|o| matches!(o, DrawOp::Line { style: FOCUS_MARK_STYLE, .. })));
        b.loader.shared.window_mgr.lock_or_recover().start_focus(b.radio_a);
        let focused = paint_ops(&b, b.radio_a);
        assert_eq!(focused.iter().filter(|o| matches!(o, DrawOp::Line { style: FOCUS_MARK_STYLE, .. })).count(), 4);
    }

    /// Push buttons and check boxes as OS/2 Warp 3 draws them (ADR-0149
    /// addendum): a push button's corner pels show what lies behind it;
    /// a check box is raised in the face, its inner ring's top-right and
    /// bottom-left corners left in the face.
    #[test]
    fn push_buttons_cut_their_corners_and_check_boxes_are_raised() {
        let b = buttons();
        let ops = paint_ops(&b, b.push);
        let bg = b.loader.control_background(b.push);
        let corner = |x: i32, y: i32| ops.iter().any(|o| matches!(o,
            DrawOp::Box { x1, y1, x2, y2, color, fill: true, .. } if (*x1, *y1, *x2, *y2) == (x, y, x, y) && *color == bg));
        for (x, y) in [(10, 10), (130, 10), (10, 30), (130, 30)] {
            assert!(corner(x, y), "corner ({x}, {y}) cut: {ops:?}");
        }
        let ops = paint_ops(&b, b.auto_check);
        let face = crate::loader::constants::WARP3_FACE;
        assert!(ops.iter().any(|o| matches!(o, DrawOp::Box { color, fill: true, .. } if *color == face)),
                "the indicator is in the face, not white");
        let lit = ops.iter().filter(|o| matches!(o, DrawOp::Line { color: 0x00FF_FFFF, .. })).count();
        let shaded = ops.iter().filter(|o| matches!(o, DrawOp::Line { color: 0x0080_8080, .. })).count();
        assert_eq!((lit, shaded), (2, 2), "the inner ring: lit top and left, shaded bottom and right");
    }

    /// A disabled button's label is stippled in its own colour, not grey:
    /// every other pel of its box goes back to the background.
    #[test]
    fn a_disabled_label_is_stippled() {
        let b = buttons();
        b.loader.shared.window_mgr.lock_or_recover().get_window_mut(b.auto_check).unwrap().style |= WS_DISABLED;
        let ops = paint_ops(&b, b.auto_check);
        assert!(ops.iter().any(|o| matches!(o, DrawOp::Shape { fill: Some(f), .. } if f.back_mix.is_none())),
                "the checkerboard over the label: {ops:?}");
        assert!(!ops.iter().any(|o| matches!(o, DrawOp::Text { color, .. } if *color == 0x0080_8080)), "not grey");
    }

    /// The `WM_COMMAND`s posted, as (target, id, mp2).
    fn commands(msgs: &[OS2Message]) -> Vec<(u32, u32, u32)> {
        msgs.iter().filter(|m| m.msg == WM_COMMAND).map(|m| (m.hwnd, m.mp1, m.mp2)).collect()
    }

    #[test]
    fn bm_click_up_clicks_like_the_pointer() {
        let b = buttons();
        // Auto check box: toggles and notifies, as a click would.
        assert_eq!(b.send(b.auto_check, BM_CLICK, 1), 0);
        assert_eq!(b.state(b.auto_check), 1);
        assert_eq!(b.clicked(), vec![b.auto_check]);
        // Auto-radio button: checked, the other auto-radio button unchecked.
        b.send(b.radio_a, BM_SETCHECK, 1);
        b.send(b.radio_b, BM_CLICK, 1);
        assert_eq!((b.state(b.radio_a), b.state(b.radio_b)), (0, 1));
        assert_eq!(b.clicked(), vec![b.radio_b]);
        // Plain check box: only BN_CLICKED.
        b.send(b.check, BM_CLICK, 1);
        assert_eq!(b.state(b.check), 0);
        assert_eq!(b.clicked(), vec![b.check]);
        // Push button: WM_COMMAND to the owner, CMDSRC_PUSHBUTTON, not by the pointer.
        b.send(b.push, BM_CLICK, 1);
        assert_eq!(commands(&b.take_messages()), vec![(b.client, 17, CMDSRC_PUSHBUTTON)]);
        // Only the low word of mp1 is usUp.
        b.send(b.push, BM_CLICK, 0x1_0001);
        assert_eq!(commands(&b.take_messages()).len(), 1);
    }

    #[test]
    fn bm_click_down_only_highlights() {
        let b = buttons();
        b.send(b.push, BM_CLICK, 0);
        assert!(b.take_messages().is_empty(), "a down-click sends nothing");
        assert_eq!(b.send(b.push, BM_QUERYHILITE, 0), 1, "drawn pressed");
        b.send(b.auto_check, BM_CLICK, 0x1_0000);
        assert_eq!(b.state(b.auto_check), 0, "high word ignored: still a down-click");
        assert!(b.clicked().is_empty());
        // The up-click releases it and clicks.
        b.send(b.push, BM_CLICK, 1);
        assert_eq!(b.send(b.push, BM_QUERYHILITE, 0), 0);
        assert_eq!(commands(&b.take_messages()).len(), 1);
    }

    #[test]
    fn bm_click_on_a_disabled_button_does_nothing() {
        let b = buttons();
        for h in [b.auto_check, b.push] {
            b.loader.shared.window_mgr.lock_or_recover().get_window_mut(h).unwrap().style |= WS_DISABLED;
            b.send(h, BM_CLICK, 0);
            b.send(h, BM_CLICK, 1);
        }
        assert!(b.take_messages().is_empty());
        assert_eq!(b.state(b.auto_check), 0);
        assert_eq!(b.send(b.push, BM_QUERYHILITE, 0), 0);
    }

    #[test]
    fn bm_sethilite_returns_the_old_state_and_bm_queryhilite_reads_push_buttons() {
        let b = buttons();
        assert_eq!(b.send(b.push, BM_QUERYHILITE, 0), 0);
        assert_eq!(b.send(b.push, BM_SETHILITE, 1), 0);
        assert_eq!(b.send(b.push, BM_QUERYHILITE, 0), 1);
        assert_eq!(b.send(b.push, BM_SETHILITE, 1), 1);
        assert_eq!(b.send(b.push, BM_SETHILITE, 0), 1);
        assert_eq!(b.send(b.push, BM_QUERYHILITE, 0), 0);
        // A check box keeps and reports its highlight through BM_SETHILITE,
        // but BM_QUERYHILITE answers FALSE for every style but push buttons.
        assert_eq!(b.send(b.auto_check, BM_SETHILITE, 1), 0);
        assert_eq!(b.send(b.auto_check, BM_SETHILITE, 1), 1);
        assert_eq!(b.send(b.auto_check, BM_QUERYHILITE, 0), 0);
        // A push button held down with the mouse is highlighted.
        b.loader.shared.window_mgr.lock_or_recover().pressed_control = b.push;
        assert_eq!(b.send(b.push, BM_QUERYHILITE, 0), 1);
        // No notifications.
        b.loader.shared.window_mgr.lock_or_recover().pressed_control = 0;
        assert!(b.take_messages().is_empty());
    }

    /// `BTNCDATA.hImage` (packed to 2, at offset 6) is read only when `cb`
    /// covers it; the picture styles are push buttons' alone (PM Reference).
    #[test]
    fn btncdata_gives_the_picture_of_push_buttons_only() {
        let ctl = |cb: u16, h: u32| [&cb.to_le_bytes()[..], &[0, 0, 0, 0], &h.to_le_bytes()].concat();
        assert_eq!(btncdata_image(&ctl(10, 0x1234)), 0x1234);
        assert_eq!(btncdata_image(&ctl(8, 0x1234)), 0, "cb too small");
        assert_eq!(btncdata_image(&ctl(10, 0x1234)[..8]), 0, "too short");
        assert_eq!(picture_kind(BS_PUSHBUTTON | BS_ICON), Some(BS_ICON));
        assert_eq!(picture_kind(BS_PUSHBUTTON | BS_MINIICON | BS_TEXT), Some(BS_MINIICON));
        assert_eq!(picture_kind(BS_PUSHBUTTON | BS_BITMAP), Some(BS_BITMAP));
        assert_eq!(picture_kind(BS_PUSHBUTTON), None);
        assert_eq!(picture_kind(BS_CHECKBOX | BS_ICON), None, "not a push button");
        let b = buttons();
        let mut wm = b.loader.shared.window_mgr.lock_or_recover();
        wm.get_window_mut(b.push).unwrap().style |= BS_MINIICON;
        wm.build_picture_button(b.push, &ctl(10, 77));
        wm.build_picture_button(b.check, &ctl(10, 77));
        assert_eq!((wm.get_window(b.push).unwrap().picture, wm.get_window(b.check).unwrap().picture), (77, 0));
    }

    /// PM Reference, *Button Control Styles*: a button's text names its
    /// picture ("#300"), with `BS_TEXT` its label after a tab.
    #[test]
    fn a_buttons_text_names_its_picture() {
        let b = buttons();
        let icon = super::super::pm_pointer::PointerManager::system_handle(SPTR_ICONINFORMATION);
        b.loader.shared.window_mgr.lock_or_recover().named_pictures.insert((crate::lx::header::RT_POINTER,
            super::super::managers::EXE_RESOURCE_MODULE, 300), icon);
        let of = |style: u32, text| b.loader.button_picture(b.push, style, 0, text);
        assert_eq!(of(BS_ICON, "#300"), Some((BS_ICON, icon, "")));
        assert_eq!(of(BS_MINIICON | BS_TEXT, "#300\tMy ~Button"), Some((BS_MINIICON, icon, "My ~Button")));
        assert_eq!(of(BS_ICON, "#301"), None, "no such resource: the text");
        assert_eq!(of(BS_ICON, "Text"), None);
        assert_eq!(of(0, "#300"), None, "no picture style");
        assert_eq!(b.loader.button_picture(b.push, BS_ICON | BS_TEXT, 77, "Text"), Some((BS_ICON, 77, "Text")), "BTNCDATA's");
    }

    /// PM Reference, `BM_AUTOSIZE` and `BS_AUTOSIZE`: a notebook button
    /// takes its contents' size when asked, and one of the style where it
    /// was made with -1.
    #[test]
    fn buttons_take_the_size_of_their_contents() {
        let b = buttons();
        let size = |h: u32| { let wm = b.loader.shared.window_mgr.lock_or_recover(); let w = wm.get_window(h).unwrap(); (w.cx, w.cy) };
        let set = |style: u32, cx: i32, cy: i32| {
            let mut wm = b.loader.shared.window_mgr.lock_or_recover();
            let w = wm.get_window_mut(b.push).unwrap();
            (w.style, w.cx, w.cy, w.text) = (WS_VISIBLE | style, cx, cy, "A label".into());
        };
        set(BS_PUSHBUTTON, 5, 6);
        assert_eq!((b.send(b.push, BM_AUTOSIZE, 0), size(b.push)), (0, (5, 6)), "no notebook button");
        set(BS_NOTEBOOKBUTTON, 5, 6);
        assert_eq!(b.send(b.push, BM_AUTOSIZE, 0), 1);
        let full = size(b.push);
        assert!(full.0 > crate::gui::font::text_width("A label", super::super::pm_controls::system_font(437)) && full.1 > CONTROL_LINE_H);
        for (style, asked, want) in [(BS_AUTOSIZE, (-1, 6), (full.0, 6)), (BS_AUTOSIZE, (5, -1), (5, full.1)),
                                     (BS_AUTOSIZE, (5, 6), (5, 6)), (0, (-1, -1), (0, 0))] {
            set(BS_PUSHBUTTON | style, asked.0, asked.1);
            b.loader.fit_new_control(b.push, asked);
            assert_eq!(size(b.push), want, "{style:#x} {asked:?}");
        }
    }

    /// PM Reference, `BN_DBLCLICKED`: told for the second click of a double
    /// click, for user and radio buttons; a check box is clicked twice, a
    /// push button commands twice.
    #[test]
    fn a_double_click_is_told_as_one() {
        let b = buttons();
        let user = {
            let mut wm = b.loader.shared.window_mgr.lock_or_recover();
            let h = wm.create_window("WC_BUTTON".into(), b.client, b.hmq);
            let w = wm.get_window_mut(h).unwrap();
            (w.style, w.id, w.visible) = (WS_VISIBLE | BS_USERBUTTON, 30, true);
            h
        };
        for h in [user, b.radio_plain, b.check, b.push] {
            let mut wm = b.loader.shared.window_mgr.lock_or_recover();
            let w = wm.get_window_mut(h).unwrap();
            (w.cx, w.cy) = (40, 20);
        }
        let codes = |h: u32| {
            b.take_messages();
            for msg in [WM_BUTTON1DOWN, WM_BUTTON1UP, WM_BUTTON1DBLCLK, WM_BUTTON1UP] { b.send(h, msg, 0x0005_0005); }
            b.take_messages().iter().filter(|m| matches!(m.msg, WM_CONTROL | WM_COMMAND)).map(|m| (m.msg, m.mp1 >> 16)).collect::<Vec<_>>()
        };
        assert_eq!(codes(user), [(WM_CONTROL, BN_CLICKED), (WM_CONTROL, BN_DBLCLICKED)]);
        assert_eq!(codes(b.radio_plain), [(WM_CONTROL, BN_CLICKED), (WM_CONTROL, BN_DBLCLICKED)]);
        assert_eq!(codes(b.check), [(WM_CONTROL, BN_CLICKED), (WM_CONTROL, BN_CLICKED)]);
        assert_eq!(codes(b.push), [(WM_COMMAND, 0), (WM_COMMAND, 0)]);
        // Let go outside it: no double click is left for later.
        b.send(user, WM_BUTTON1DBLCLK, 0x0005_0005);
        b.send(user, WM_BUTTON1UP, 0x0100_0100);
        b.take_messages();
        b.send(user, BM_CLICK, 1);
        assert_eq!(b.take_messages()[0].mp1 >> 16, BN_CLICKED);
        // A release sent to one button lets go of no other one.
        b.send(b.push, WM_BUTTON1DOWN, 0x0005_0005);
        assert_eq!(b.send(user, WM_BUTTON1UP, 0x0005_0005), 0);
        assert_eq!(b.loader.shared.window_mgr.lock_or_recover().pressed_control, b.push);
    }

    /// PM Reference: `BS_HELP` takes precedence over `BS_SYSCOMMAND`;
    /// `BM_SETCHECK` gives a user button a state, a button of two states no
    /// third.
    #[test]
    fn help_wins_and_check_states_follow_the_style() {
        let b = buttons();
        b.loader.shared.window_mgr.lock_or_recover().get_window_mut(b.push).unwrap().style |= BS_HELP | BS_SYSCOMMAND;
        b.send(b.push, BM_CLICK, 1);
        assert_eq!(b.take_messages().last().unwrap().msg, WM_HELP);
        b.send(b.check, BM_SETCHECK, 2);
        assert_eq!(b.state(b.check), CHECK_ON);
        b.send(b.three, BM_SETCHECK, 2);
        assert_eq!(b.state(b.three), CHECK_INDETERMINATE);
        b.loader.shared.window_mgr.lock_or_recover().get_window_mut(b.push).unwrap().style = WS_VISIBLE | BS_USERBUTTON;
        b.loader.shared.window_mgr.lock_or_recover().owner_calls.clear();
        assert_eq!((b.send(b.push, BM_SETCHECK, 1), b.send(b.push, BM_SETCHECK, 0)), (0, 1), "the old state");
        assert!(b.loader.shared.window_mgr.lock_or_recover().owner_calls.iter().any(|c|
            c.control == b.push && matches!(c.kind, super::super::pm_owner::OwnerCallKind::UserButton)), "painted by its owner");
    }

    /// A BS_MINIICON push button draws its icon (16 × 16) in place of the
    /// label; with BS_TEXT the label too; BS_NOBORDER leaves the 3-D border
    /// out.
    #[test]
    fn picture_buttons_draw_their_icon() {
        let b = buttons();
        let icon = super::super::pm_pointer::PointerManager::system_handle(SPTR_ICONINFORMATION);
        let set = |style: u32| {
            let mut wm = b.loader.shared.window_mgr.lock_or_recover();
            let w = wm.get_window_mut(b.push).unwrap();
            w.style = WS_VISIBLE | BS_PUSHBUTTON | style;
            w.picture = icon;
        };
        let blits = |ops: &[DrawOp]| ops.iter().filter_map(|o| match o {
            DrawOp::BlitAlpha { w, h, .. } => Some((*w, *h)), _ => None }).collect::<Vec<_>>();
        // A toolbar's size: the icon and its inset, a line of text below.
        let paint_ops = |b: &Buttons, hwnd: u32| {
            let ops = paint_ops(b, hwnd);
            drop(ops);
            b.loader.shared.window_mgr.lock_or_recover().get_window_mut(hwnd).unwrap().cy = 48;
            let frame = b.loader.shared.window_mgr.lock_or_recover().find_frame_for_hwnd(hwnd);
            let surface = b.loader.shared.window_mgr.lock_or_recover().frame_surface(frame).unwrap();
            surface.lock_or_recover().record = Some(Vec::new());
            b.loader.dispatch_builtin_control(hwnd, WM_PAINT, 0, 0);
            surface.lock_or_recover().record.take().unwrap()
        };
        set(BS_MINIICON);
        let ops = paint_ops(&b, b.push);
        assert_eq!(blits(&ops), vec![(16, 16)]);
        assert!(text_of(&ops).is_empty(), "the picture in place of the text");
        set(BS_MINIICON | BS_TEXT);
        let ops = paint_ops(&b, b.push);
        assert_eq!(text_of(&ops).concat(), "Option");
        let border = |ops: &[DrawOp]| ops.iter().filter(|o| matches!(o, DrawOp::Line { .. })).count();
        assert!(border(&paint_ops(&b, b.push)) > 0);
        set(BS_MINIICON | BS_NOBORDER);
        let ops = paint_ops(&b, b.push);
        assert_eq!(border(&ops), 0, "no border");
        assert_eq!(blits(&ops).len(), 1);
    }

    #[test]
    fn highlighted_buttons_paint_pressed() {
        let b = buttons();
        let pressed_fills = |ops: &[DrawOp]| ops.iter().filter(|o| matches!(o,
            DrawOp::Box { color: CONTROL_PRESSED_COLOR, fill: true, .. })).count();
        assert_eq!(pressed_fills(&paint_ops(&b, b.push)), 0);
        assert_eq!(pressed_fills(&paint_ops(&b, b.auto_check)), 0);
        b.send(b.push, BM_SETHILITE, 1);
        b.send(b.auto_check, BM_SETHILITE, 1);
        assert!(pressed_fills(&paint_ops(&b, b.push)) > 0, "the darker push-button face");
        assert_eq!(pressed_fills(&paint_ops(&b, b.auto_check)), 1, "the shaded indicator");
    }

    #[test]
    fn bm_setdefault_sets_and_clears_bs_default_on_push_buttons_only() {
        let b = buttons();
        // The default button's black outer ring (SYSCLR_BUTTONDEFAULT), as
        // OS/2 Warp 3 draws it: solid lines along the button's edge.
        let outline = |ops: &[DrawOp]| ops.iter().any(|o| matches!(o,
            DrawOp::Line { color: CONTROL_EMPHASIS_COLOR, style: crate::gui::surface::SOLID_LINE, x1: 10, .. }));
        assert!(!outline(&paint_ops(&b, b.push)));
        assert_eq!(b.send(b.push, BM_SETDEFAULT, 1), 1);
        assert_ne!(b.style(b.push) & BS_DEFAULT, 0);
        assert!(outline(&paint_ops(&b, b.push)), "the default outline");
        assert_eq!(b.send(b.push, BM_SETDEFAULT, 0), 1);
        assert_eq!(b.style(b.push) & BS_DEFAULT, 0);
        assert!(!outline(&paint_ops(&b, b.push)));
        assert_ne!(b.style(b.push) & WS_TABSTOP, 0, "other style bits stay");
        // Other styles: FALSE, nothing changes.
        assert_eq!(b.send(b.auto_check, BM_SETDEFAULT, 1), 0);
        assert_eq!(b.style(b.auto_check) & BS_DEFAULT, 0);
        // A user button can be the default one too.
        b.loader.shared.window_mgr.lock_or_recover().get_window_mut(b.check).unwrap().style = BS_USERBUTTON;
        assert_eq!(b.send(b.check, BM_SETDEFAULT, 1), 1);
        assert!(can_be_default(BS_PUSHBUTTON) && can_be_default(BS_USERBUTTON));
        assert!(!can_be_default(BS_RADIOBUTTON));
        // Not a button at all.
        let wm = &mut *b.loader.shared.window_mgr.lock_or_recover();
        assert!(!wm.set_button_default(b.client, true));
        assert_eq!(wm.set_button_hilite(b.client, true), None);
    }

    #[test]
    fn push_buttons_still_paint_as_push_buttons() {
        let b = buttons();
        let ops = paint_ops(&b, b.push);
        // A raised bevel (two rings of four lines, ADR-0140 addendum), no
        // check box or radio mark.
        assert_eq!(ops.iter().filter(|o| matches!(o, DrawOp::Line { .. })).count(), 8);
        assert_eq!(text_of(&ops), ["Option"]);
    }
}
