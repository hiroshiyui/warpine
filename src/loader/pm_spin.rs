// SPDX-License-Identifier: GPL-3.0-or-later

//! Spin buttons (`WC_SPINBUTTON`, `<pmstddlg.h>`): a spin field — the
//! built-in entry field of `pm_controls.rs`, a child of the spin button —
//! and, for a master (`SPBS_MASTER`), up and down arrows right of it.
//!
//! The values are a numeric range (`SPBM_SETLIMITS`) or an array of strings
//! (`SPBM_SETARRAY`); the current value is a number or an array index
//! (`SPBM_SETCURRENTVALUE`). Spinning (`SPBM_SPINUP` / `SPBM_SPINDOWN`, the
//! arrows, Up / Down in the field) moves through them and wraps round at the
//! ends (unverified: the references do not say what happens at a limit),
//! from what the field holds, typed or not.
//! `SPBM_QUERYVALUE` reads the field back: a number in range or an item of
//! the array (compared without case — unverified) is valid and, with
//! `SPBQ_UPDATEIFVALID` / `SPBQ_ALWAYSUPDATE`, becomes the current value;
//! `SPBQ_ALWAYSUPDATE` puts the last valid value back into a field holding
//! something invalid, and takes the nearer limit for a number out of range.
//!
//! A servant (`SPBS_SERVANT`, no arrows) joins a master with
//! `SPBM_SETMASTER`; the master's arrows spin the member of the group that
//! last had the focus (the master itself at first). `SPBM_SETMASTER(NULLHANDLE)`
//! stops a spin button spinning on its own: it still sends its
//! notifications, and the application sets its values.
//!
//! Styles: `SPBS_NUMERICONLY` (the field takes digits and, first, a minus
//! sign), `SPBS_READONLY`, `SPBS_JUSTLEFT` / `JUSTRIGHT` / `JUSTCENTER`
//! (the field's `ES_LEFT` / `ES_RIGHT` / `ES_CENTER`), `SPBS_PADWITHZEROS`
//! (numbers padded with zeros to the text limit, `SPBM_SETTEXTLIMIT`, at
//! most 11 characters),
//! `SPBS_FASTSPIN` (a held arrow steps twice as far every two seconds: "the
//! speed doubles every two seconds"). `SPBS_NOBORDER`: its field has no
//! border (`pm_fieldtext.rs`).
//!
//! Notifications (`WM_CONTROL` to the owner, from the spin button):
//! `SPBN_UPARROW` / `SPBN_DOWNARROW` when an arrow is pressed or Up / Down
//! typed and `SPBN_ENDSPIN` when it is let go (from the master, mp2 = the
//! member spun), `SPBN_CHANGE` when the field's text changes (mp2 = the spin
//! button), `SPBN_SETFOCUS` (mp2 = the spin button) and `SPBN_KILLFOCUS`
//! (mp2 = NULLHANDLE).

use super::constants::*;
use super::pm_types::WindowManager;
use super::{ApiResult, Loader, MutexExt, Painter, CONTROL_TEXT_COLOR};

pub(super) const CLASS_SPINBUTTON: &str = "WC_SPINBUTTON";

/// Width of a master's arrows.
pub(super) const SPIN_ARROW_W: i32 = 16;
/// The most `SPBM_SETARRAY`'s strings take together, in bytes with their
/// NULs (the PM Reference: "if the data exceeds 64KB").
const MAX_SPIN_DATA: usize = 64 * 1024;
/// The most characters of a spin field, and what it starts with
/// (`SPBM_SETTEXTLIMIT`).
const MAX_SPIN_TEXT: u32 = 255;
/// The most characters `SPBS_PADWITHZEROS` pads a number to: what a LONG
/// may need.
const MAX_PADDED: usize = 11;
/// `SPBCDATA` before its pointer: cbSize, ulTextLimit, lLowerLimit,
/// lUpperLimit, idMasterSpb.
const SPBCDATA_FIELDS_SIZE: usize = 20;
/// `SPBS_FASTSPIN`: the milliseconds a held arrow's step takes to double.
const FAST_SPIN_DOUBLES_MS: u32 = 2000;
/// The most often it doubles: past every number there is.
const FAST_SPIN_MAX_DOUBLES: u32 = 32;

/// The step of an arrow held for `repeats` repeats, the first after `first`
/// and each other after `rate` milliseconds, with `SPBS_FASTSPIN`.
fn fast_step(repeats: u32, first: u32, rate: u32) -> i64 {
    let held = repeats.saturating_sub(1).saturating_mul(rate).saturating_add(first);
    1 << (held / FAST_SPIN_DOUBLES_MS).min(FAST_SPIN_MAX_DOUBLES)
}

/// The values of a spin button.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum SpinValues {
    /// No values yet: nothing to spin.
    #[default]
    None,
    /// The numbers `low..=high`.
    Range { low: i32, high: i32 },
    /// An array of strings, spun by index.
    Array(Vec<String>),
}

/// An arrow of a master.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arrow {
    Up,
    Down,
}

/// A spin button's values and state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SpinState {
    /// The spin field (an entry field).
    pub entry: u32,
    pub values: SpinValues,
    /// The current number or array index.
    pub current: i32,
    /// The master of a servant (`SPBM_SETMASTER`); 0 for none.
    pub master: u32,
    /// Spins by itself (cleared by `SPBM_SETMASTER(NULLHANDLE)`).
    pub auto: bool,
    /// The member of a master's group that last had the focus.
    pub selected: u32,
    /// The arrow held down with the pointer.
    pub held: Option<Arrow>,
    /// How often the held arrow repeated.
    pub repeats: u32,
}

impl SpinState {
    /// The text of value `v` (a number or an index) with `pad` digits.
    fn text_of(&self, v: i32, pad: usize) -> Option<String> {
        match &self.values {
            SpinValues::None => None,
            SpinValues::Range { .. } if pad > 0 => Some(if v < 0 {
                format!("-{:0width$}", v.unsigned_abs(), width = pad.saturating_sub(1))
            } else {
                format!("{v:0pad$}")
            }),
            SpinValues::Range { .. } => Some(v.to_string()),
            SpinValues::Array(items) => usize::try_from(v).ok().and_then(|i| items.get(i).cloned()),
        }
    }

    /// The value `text` stands for, if it is valid.
    pub fn parse(&self, text: &str) -> Option<i32> {
        match &self.values {
            SpinValues::None => None,
            SpinValues::Range { low, high } => text.trim().parse::<i32>().ok().filter(|v| (*low..=*high).contains(v)),
            SpinValues::Array(items) => {
                let t = text.trim().to_lowercase();
                items.iter().position(|s| s.to_lowercase() == t).map(|i| i as i32)
            }
        }
    }

    /// The value the field's `text` stands for: the current one while it
    /// shows it (an array may hold a string twice), else [`Self::parse`]'s.
    fn standing(&self, text: &str) -> Option<i32> {
        let same = |s: &str| s.trim().to_lowercase() == text.trim().to_lowercase();
        if matches!(&self.values, SpinValues::Array(_)) && self.text_of(self.current, 0).is_some_and(|s| same(&s)) {
            return Some(self.current);
        }
        self.parse(text)
    }

    /// The limit nearest to `text`, a number outside the range.
    fn nearest_limit(&self, text: &str) -> Option<i32> {
        let SpinValues::Range { low, high } = self.values else { return None };
        let v = text.trim().parse::<i128>().ok()?;
        (v < i128::from(low)).then_some(low).or((v > i128::from(high)).then_some(high))
    }

    /// `current` moved `steps` up (negative: down), wrapping round.
    pub fn spun(&self, steps: i64) -> Option<i32> {
        let (low, high) = match &self.values {
            SpinValues::None => return None,
            SpinValues::Range { low, high } => (*low as i64, *high as i64),
            SpinValues::Array(items) if items.is_empty() => return None,
            SpinValues::Array(items) => (0, items.len() as i64 - 1),
        };
        let span = high - low + 1;
        Some((low + (self.current as i64 - low + steps).rem_euclid(span)) as i32)
    }

    /// The longest step of an arrow: half way round. (A step of as many
    /// values as there are would stand still.)
    fn longest_step(&self) -> i64 {
        let values = match &self.values {
            SpinValues::None => 0,
            SpinValues::Range { low, high } => i64::from(*high) - i64::from(*low) + 1,
            SpinValues::Array(items) => items.len() as i64,
        };
        (values / 2).max(1)
    }

    /// `v` pulled into the values' range.
    fn clamped(&self, v: i32) -> i32 {
        match &self.values {
            SpinValues::None => v,
            SpinValues::Range { low, high } => v.clamp(*low, *high),
            SpinValues::Array(items) => v.clamp(0, items.len().saturating_sub(1) as i32),
        }
    }

    /// Whether `v` is one of the values.
    fn holds(&self, v: i32) -> bool {
        match &self.values {
            SpinValues::None => false,
            SpinValues::Range { low, high } => (*low..=*high).contains(&v),
            SpinValues::Array(items) => usize::try_from(v).is_ok_and(|i| i < items.len()),
        }
    }
}

/// Where the parts of a spin button `cx` × `cy` of `style` go, relative to
/// it: `(field, up arrow, down arrow)` as `(x, y, cx, cy)`; the arrows are
/// empty for a servant.
pub(super) fn spin_layout(style: u32, cx: i32, cy: i32) -> [(i32, i32, i32, i32); 3] {
    let aw = if style & SPBS_MASTER != 0 { SPIN_ARROW_W.min(cx.max(0)) } else { 0 };
    let half = cy / 2;
    [(0, 0, cx - aw, cy), (cx - aw, half, aw, cy - half), (cx - aw, 0, aw, half)]
}

/// The entry field style for a spin button of `style`.
fn field_style(style: u32) -> u32 {
    let just = match style & SPBS_JUSTCENTER {
        SPBS_JUSTRIGHT => ES_RIGHT,
        SPBS_JUSTCENTER => ES_CENTER,
        _ => ES_LEFT,
    };
    WS_VISIBLE | (style & (WS_TABSTOP | WS_DISABLED)) | just | if style & SPBS_READONLY != 0 { ES_READONLY } else { 0 }
}

impl WindowManager {
    /// The text spin button `hwnd` shows for value `v`, with leading zeros
    /// where its style asks for them.
    fn spin_text(&self, hwnd: u32, v: i32) -> Option<String> {
        let s = self.spin_state(hwnd)?;
        let pad = if self.get_window(hwnd)?.style & SPBS_PADWITHZEROS == 0 { 0 }
            else { self.get_window(s.entry).map_or(0, |w| w.text_limit.min(MAX_PADDED)) };
        s.text_of(v, pad)
    }

    /// The control data `ctl` (`SPBCDATA`) of new spin button `hwnd`: its
    /// text limit, limits and master, each where it gives one. A control
    /// being made tells its owner of no change.
    pub(super) fn set_spin_data(&mut self, hwnd: u32, ctl: &[u8]) {
        let long = |at: usize| ctl.get(at..at + 4).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
        let Some(entry) = self.spin_state(hwnd).map(|s| s.entry) else { return };
        if (long(0) as usize) < SPBCDATA_FIELDS_SIZE || ctl.len() < SPBCDATA_FIELDS_SIZE { return; }
        let (limit, low, high, id) = (long(4), long(8) as i32, long(12) as i32, long(16));
        if (1..=MAX_SPIN_TEXT).contains(&limit) && let Some(e) = self.get_window_mut(entry) { e.text_limit = limit as usize; }
        if low < high {
            let typed = self.get_window(entry).map(|e| e.text.clone()).unwrap_or_default();
            let mut current = 0;
            if let Some(s) = self.spin_state_mut(hwnd) {
                s.values = SpinValues::Range { low, high };
                s.current = s.parse(&typed).or_else(|| s.nearest_limit(&typed)).unwrap_or_else(|| s.clamped(s.current));
                current = s.current;
            }
            let shown = self.spin_text(hwnd, current);
            if let (Some(text), Some(e)) = (shown, self.get_window_mut(entry)) {
                let n = text.chars().count();
                (e.text, e.edit_anchor, e.edit_caret) = (text, n, n);
            }
        }
        let parent = self.get_window(hwnd).map_or(0, |w| w.parent);
        let siblings = self.get_window(parent).map(|p| p.children.clone()).unwrap_or_default();
        let master = siblings.into_iter()
            .find(|&c| id != 0 && c != hwnd && self.is_spin(c) && self.get_window(c).is_some_and(|w| w.id == id));
        if let Some(master) = master && let Some(s) = self.spin_state_mut(hwnd) {
            (s.master, s.auto) = (master, true);
        }
    }

    /// Whether `hwnd` is a spin button.
    pub fn is_spin(&self, hwnd: u32) -> bool {
        self.get_window(hwnd).is_some_and(|w| w.class_name == CLASS_SPINBUTTON)
    }

    /// The spin button whose field `hwnd` is.
    pub fn spin_of(&self, hwnd: u32) -> Option<u32> {
        let parent = self.get_window(hwnd)?.parent;
        let s = self.get_window(parent)?.spin.as_ref()?;
        (s.entry == hwnd).then_some(parent)
    }

    /// Create the spin field of new spin button `hwnd` and place it.
    pub fn build_spin(&mut self, hwnd: u32) {
        let Some((style, hmq, id, has)) = self.get_window(hwnd).map(|w| (w.style, w.hmq, w.id, w.spin.is_some()))
        else { return };
        if has { return; }
        let entry = self.create_window("WC_ENTRYFIELD".into(), hwnd, hmq);
        if let Some(w) = self.get_window_mut(entry) {
            (w.id, w.style, w.owner, w.visible) = (id, field_style(style), hwnd, true);
            w.text_limit = MAX_SPIN_TEXT as usize;
        }
        if let Some(w) = self.get_window_mut(hwnd) {
            w.spin = Some(Box::new(SpinState { entry, auto: true, selected: hwnd, ..Default::default() }));
        }
        self.layout_spin(hwnd);
    }

    /// Place the field of spin button `hwnd` for its size.
    pub fn layout_spin(&mut self, hwnd: u32) {
        let Some((style, cx, cy, entry)) = self.get_window(hwnd)
            .and_then(|w| Some((w.style, w.cx, w.cy, w.spin.as_ref()?.entry))) else { return };
        let [(x, y, fcx, fcy), ..] = spin_layout(style, cx, cy);
        if let Some(w) = self.get_window_mut(entry) {
            (w.x, w.y, w.cx, w.cy) = (x, y, fcx, fcy);
        }
    }

    fn spin_state(&self, hwnd: u32) -> Option<&SpinState> {
        self.get_window(hwnd)?.spin.as_deref()
    }

    fn spin_state_mut(&mut self, hwnd: u32) -> Option<&mut SpinState> {
        self.get_window_mut(hwnd)?.spin.as_deref_mut()
    }

    /// The master of spin button `hwnd` while it lives, else itself.
    fn spin_master(&self, hwnd: u32) -> u32 {
        let master = self.spin_state(hwnd).map_or(0, |s| s.master);
        if master != 0 && self.is_spin(master) { master } else { hwnd }
    }
}

/// Signed position of a mouse message's mp1.
fn mouse_pos(mp1: u32) -> (i32, i32) {
    ((mp1 & 0xFFFF) as i16 as i32, (mp1 >> 16) as i16 as i32)
}

impl Loader {
    /// Messages to spin button `hwnd`; `None` for those it leaves to the
    /// generic handling.
    pub(super) fn spin_message(&self, hwnd: u32, msg: u32, mp1: u32, mp2: u32) -> Option<ApiResult> {
        let (style, cx, cy) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let w = wm.get_window(hwnd)?;
            w.spin.as_ref()?;
            (w.style, w.cx, w.cy)
        };
        let ok = |b: bool| ApiResult::Normal(b as u32);
        Some(match msg {
            WM_BUTTON1DOWN | WM_BUTTON1DBLCLK => ok(self.spin_press(hwnd, style, (cx, cy), mouse_pos(mp1))),
            WM_MOUSEMOVE => {
                let mut wm = self.shared.window_mgr.lock_or_recover();
                if wm.pressed_control == hwnd {
                    wm.drag_pointer = mouse_pos(mp1);
                }
                ok(true)
            }
            WM_BUTTON1UP => ok(self.spin_release(hwnd)),
            WM_TIMER if mp1 == TID_SCROLL => ok(self.spin_repeat(hwnd, style, (cx, cy))),
            WM_CONTROL => {
                self.spin_child_notify(hwnd, mp1 >> 16);
                ApiResult::Normal(0)
            }
            WM_CHAR => ok(self.spin_char(hwnd, mp1, mp2)),
            SPBM_SETLIMITS | SPBM_OVERRIDESETLIMITS => {
                let (high, low) = (mp1 as i32, mp2 as i32);
                if high < low {
                    return Some(ok(false));
                }
                let keep = msg == SPBM_OVERRIDESETLIMITS;
                self.spin_set_values(hwnd, SpinValues::Range { low, high }, keep);
                ok(true)
            }
            SPBM_QUERYLIMITS => {
                let range = match self.shared.window_mgr.lock_or_recover().spin_state(hwnd).map(|s| s.values.clone()) {
                    Some(SpinValues::Range { low, high }) => Some((high, low)),
                    _ => None,
                };
                let Some((high, low)) = range else { return Some(ok(false)) };
                let (p_high, p_low) = (super::we_exec::message_pointer(1, mp1), super::we_exec::message_pointer(2, mp2));
                // Both checked before either is written (ADR-0193 rule 6).
                if [p_high, p_low].iter().any(|&p| !p.is_null() && !self.output_ok_at(p, 4)) { return Some(ok(false)); }
                let w1 = p_high.is_null() || self.write_at::<i32>(p_high, high).is_some();
                let w2 = p_low.is_null() || self.write_at::<i32>(p_low, low).is_some();
                ok(w1 && w2)
            }
            SPBM_SETARRAY => {
                let count = (mp2 & 0xFFFF) as usize;
                // The array at the program's width: pointers of 4 bytes, a
                // WE program's of 8, it and its strings where they lie.
                let array = super::we_exec::message_pointer(1, mp1);
                if array.is_null() || count == 0 {
                    return Some(ok(false));
                }
                let cp = self.window_codepage(hwnd);
                let step: u64 = if self.is_we() { 8 } else { 4 };
                let mut items = Vec::new();
                let mut data = 0;
                for i in 0..count as u64 {
                    let Some(s) = self.ptr_at(array, step * i).and_then(|p| self.given_text(p, cp)) else { return Some(ok(false)) };
                    data += super::codepage::cp_encode(&s, cp).len() + 1;
                    if data > MAX_SPIN_DATA { return Some(ok(false)); }
                    items.push(s);
                }
                self.spin_set_values(hwnd, SpinValues::Array(items), false);
                ok(true)
            }
            SPBM_SETCURRENTVALUE => {
                let v = mp1 as i32;
                let holds = self.shared.window_mgr.lock_or_recover().spin_state(hwnd).is_some_and(|s| s.holds(v));
                if holds {
                    self.spin_set_current(hwnd, v);
                }
                ok(holds)
            }
            SPBM_QUERYVALUE => ok(self.spin_query_value(hwnd, mp1, mp2)),
            SPBM_SPINUP | SPBM_SPINDOWN => {
                let n = mp1 as i64;
                ok(self.spin_by(hwnd, if msg == SPBM_SPINUP { n } else { -n }))
            }
            SPBM_SETTEXTLIMIT if mp1 & 0xFFFF > MAX_SPIN_TEXT => ok(false),
            SPBM_SETTEXTLIMIT => {
                let entry = self.shared.window_mgr.lock_or_recover().spin_state(hwnd).map_or(0, |s| s.entry);
                if let Some(w) = self.shared.window_mgr.lock_or_recover().get_window_mut(entry) {
                    // (0, which would take nothing, is the default.)
                    w.text_limit = if mp1 & 0xFFFF == 0 { MAX_SPIN_TEXT } else { mp1 & 0xFFFF } as usize;
                }
                self.spin_show_current(hwnd);
                ok(true)
            }
            SPBM_SETMASTER => {
                let mut wm = self.shared.window_mgr.lock_or_recover();
                let valid = mp1 == 0 || wm.is_spin(mp1);
                if valid && let Some(s) = wm.spin_state_mut(hwnd) {
                    s.master = mp1;
                    s.auto = mp1 != 0;
                }
                ok(valid)
            }
            _ => return None,
        })
    }

    /// New values for spin button `hwnd`; the current value is the field's
    /// when it holds one, else pulled into range. With `keep` the current
    /// value and the field stay as they are.
    fn spin_set_values(&self, hwnd: u32, values: SpinValues, keep: bool) {
        let cur = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let Some(entry) = wm.spin_state(hwnd).map(|s| s.entry) else { return };
            let text = wm.get_window(entry).map(|w| w.text.clone()).unwrap_or_default();
            let Some(s) = wm.spin_state_mut(hwnd) else { return };
            s.values = values;
            if keep {
                return;
            }
            s.parse(&text).or_else(|| s.nearest_limit(&text)).unwrap_or_else(|| s.clamped(s.current))
        };
        self.spin_set_current(hwnd, cur);
    }

    /// Make `v` the current value of spin button `hwnd` and show it.
    fn spin_set_current(&self, hwnd: u32, v: i32) {
        if let Some(s) = self.shared.window_mgr.lock_or_recover().spin_state_mut(hwnd) {
            s.current = v;
        }
        self.spin_show_current(hwnd);
    }

    /// Put the current value of spin button `hwnd` into its field; the
    /// owner is told `SPBN_CHANGE` when the text changed.
    /// A subclassed field gets it through its subclass (round thirteen P2,
    /// `show_field_text`).
    fn spin_show_current(&self, hwnd: u32) {
        let (entry, text) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let Some((entry, current)) = wm.spin_state(hwnd).map(|s| (s.entry, s.current)) else { return };
            let Some(text) = wm.spin_text(hwnd, current) else { return };
            if wm.get_window(entry).is_none_or(|e| e.text == text) { return; }
            (entry, text)
        };
        self.show_field_text(super::pm_dialog::FieldText { entry, text, control: hwnd, code: SPBN_CHANGE, select_all: false });
    }

    /// Spin `hwnd` `steps` values on (negative: back), from what its field
    /// holds: one that spins by itself takes a typed value first, the
    /// nearer limit for a number out of range (the PM Reference: it "sends
    /// itself an SPBM_QUERYVALUE message with SPBQ_ALWAYSUPDATE"). FALSE
    /// when there is nothing to spin.
    fn spin_by(&self, hwnd: u32, steps: i64) -> bool {
        let next = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let text = wm.spin_state(hwnd).and_then(|s| wm.get_window(s.entry)).map(|w| w.text.clone()).unwrap_or_default();
            wm.spin_state_mut(hwnd).and_then(|s| {
                if s.auto && let Some(v) = s.standing(&text).or_else(|| s.nearest_limit(&text)) { s.current = v; }
                s.spun(steps)
            })
        };
        match next {
            Some(v) => { self.spin_set_current(hwnd, v); true }
            None => false,
        }
    }

    /// `SPBM_QUERYVALUE`: mp1 = storage (a LONG when the buffer size is 0,
    /// else a buffer), mp2 = MPFROM2SHORT(buffer size, `SPBQ_*`).
    fn spin_query_value(&self, hwnd: u32, storage: u32, mp2: u32) -> bool {
        let size = (mp2 & 0xFFFF) as usize;
        let mode = mp2 >> 16;
        let (valid, current, shows, text) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let Some(s) = wm.spin_state(hwnd) else { return false };
            let typed = wm.get_window(s.entry).map(|w| w.text.clone()).unwrap_or_default();
            let valid = s.standing(&typed);
            let current = match mode {
                SPBQ_DONOTUPDATE => s.current,
                // Out of range: the nearer limit, and still FALSE.
                SPBQ_ALWAYSUPDATE => valid.or_else(|| s.nearest_limit(&typed)).unwrap_or(s.current),
                _ => valid.unwrap_or(s.current),
            };
            // The field shows the value it stands for (or the last valid one).
            let shows = mode != SPBQ_DONOTUPDATE && (valid.is_some() || mode == SPBQ_ALWAYSUPDATE);
            let text = if shows { wm.spin_text(hwnd, current).unwrap_or(typed) } else { typed };
            (valid, current, shows, text)
        };
        // Where the program has its storage (round thirty-four).
        let storage = super::we_exec::message_pointer(1, storage);
        if !storage.is_null() {
            // An answer the storage cannot take is FALSE, and changes
            // nothing (ADR-0193 rule 6).
            let written = if size == 0 {
                self.write_at::<i32>(storage, current)
            } else {
                let mut bytes = super::codepage::cp_encode(&text, self.window_codepage(hwnd));
                let cp = self.window_codepage(hwnd);
                bytes.truncate(super::codepage::whole_characters(&bytes[..bytes.len().min(size - 1)], cp));
                bytes.push(0);
                self.write_bytes_at(storage, &bytes)
            };
            if written.is_none() { return false; }
        }
        if mode != SPBQ_DONOTUPDATE && let Some(s) = self.shared.window_mgr.lock_or_recover().spin_state_mut(hwnd) {
            s.current = current;
        }
        if shows { self.spin_show_current(hwnd); }
        valid.is_some()
    }

    /// The member of `master`'s group its arrows spin.
    fn spin_target(&self, master: u32) -> u32 {
        let wm = self.shared.window_mgr.lock_or_recover();
        let sel = wm.spin_state(master).map_or(master, |s| s.selected);
        let member = sel == master || wm.spin_state(sel).is_some_and(|s| s.master == master);
        if member { sel } else { master }
    }

    /// An arrow of `master` (or Up / Down in a field) spins `target` one
    /// step (`step` values) and tells `master`'s owner.
    fn spin_arrow(&self, master: u32, target: u32, arrow: Arrow, step: i64) {
        let auto = self.shared.window_mgr.lock_or_recover().spin_state(target).is_some_and(|s| s.auto);
        if auto {
            self.spin_by(target, if arrow == Arrow::Up { step } else { -step });
        }
        let code = if arrow == Arrow::Up { SPBN_UPARROW } else { SPBN_DOWNARROW };
        self.shared.window_mgr.lock_or_recover().notify_owner(master, code, target);
    }

    /// The arrow of a master `size` big at `(x, y)`.
    fn arrow_at(style: u32, (cx, cy): (i32, i32), (x, y): (i32, i32)) -> Option<Arrow> {
        let [_, up, down] = spin_layout(style, cx, cy);
        let inside = |(ax, ay, aw, ah): (i32, i32, i32, i32)| x >= ax && x < ax + aw && y >= ay && y < ay + ah;
        if up.2 > 0 && inside(up) { Some(Arrow::Up) } else if down.2 > 0 && inside(down) { Some(Arrow::Down) } else { None }
    }

    /// Button 1 pressed on spin button `hwnd`: an arrow spins at once and
    /// repeats while held (`WM_TIMER(TID_SCROLL)`).
    fn spin_press(&self, hwnd: u32, style: u32, size: (i32, i32), at: (i32, i32)) -> bool {
        if style & WS_DISABLED != 0 {
            return false;
        }
        let Some(arrow) = Self::arrow_at(style, size, at) else { return false };
        let entry = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            wm.pressed_control = hwnd;
            wm.drag_pointer = at;
            let Some(s) = wm.spin_state_mut(hwnd) else { return false };
            s.held = Some(arrow);
            s.repeats = 0;
            s.entry
        };
        // The focus stays in (or goes to) a field of the group.
        let target = self.spin_target(hwnd);
        let focus = self.shared.window_mgr.lock_or_recover().focus_hwnd();
        let (in_a_field, auto) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            (wm.spin_of(focus).is_some(), wm.spin_state(hwnd).is_some_and(|s| s.auto))
        };
        // (Not of one the program spins, SPBM_SETMASTER(NULLHANDLE).)
        if !in_a_field && auto {
            self.set_focus_window(entry);
        }
        self.repaint_control(hwnd);
        self.spin_arrow(hwnd, target, arrow, 1);
        true
    }

    /// Button 1 released: the held arrow comes up, `SPBN_ENDSPIN`.
    fn spin_release(&self, hwnd: u32) -> bool {
        let held = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            if wm.pressed_control == hwnd {
                wm.pressed_control = 0;
            }
            wm.spin_state_mut(hwnd).and_then(|s| s.held.take())
        };
        if held.is_none() {
            return false;
        }
        self.repaint_control(hwnd);
        let target = self.spin_target(hwnd);
        self.shared.window_mgr.lock_or_recover().notify_owner(hwnd, SPBN_ENDSPIN, target);
        true
    }

    /// `WM_TIMER(TID_SCROLL)`: a held arrow repeats while the pointer is on
    /// it, faster and faster with `SPBS_FASTSPIN`.
    fn spin_repeat(&self, hwnd: u32, style: u32, size: (i32, i32)) -> bool {
        let (held, at, step) = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            if wm.pressed_control != hwnd { return false; }
            let at = wm.drag_pointer;
            let Some(s) = wm.spin_state_mut(hwnd) else { return false };
            let Some(held) = s.held else { return false };
            s.repeats = s.repeats.saturating_add(1);
            let repeats = s.repeats;
            (held, at, if style & SPBS_FASTSPIN != 0 { fast_step(repeats, wm.first_scroll_rate_ms, wm.scroll_rate_ms) } else { 1 })
        };
        if Self::arrow_at(style, size, at) != Some(held) {
            return false;
        }
        let target = self.spin_target(hwnd);
        let most = self.shared.window_mgr.lock_or_recover().spin_state(target).map_or(1, SpinState::longest_step);
        self.spin_arrow(hwnd, target, held, step.min(most));
        true
    }

    /// A key the spin field passed on: Up / Down spin (through the master
    /// of a servant); others go on to the owner.
    fn spin_char(&self, hwnd: u32, mp1: u32, mp2: u32) -> bool {
        let fs = mp1 & 0xFFFF;
        let vk = if fs & KC_VIRTUALKEY != 0 { mp2 >> WM_CHAR_VKEY_SHIFT } else { 0 };
        let arrow = match vk {
            VK_UP if fs & KC_ALT == 0 => Some(Arrow::Up),
            VK_DOWN if fs & KC_ALT == 0 => Some(Arrow::Down),
            _ => None,
        };
        let Some(arrow) = arrow else {
            let owner = self.shared.window_mgr.lock_or_recover().notify_target(hwnd);
            if owner != 0 && owner != hwnd {
                self.post_control_message(owner, WM_CHAR, mp1, mp2);
            }
            return false;
        };
        let master = self.shared.window_mgr.lock_or_recover().spin_master(hwnd);
        if fs & KC_KEYUP != 0 {
            self.shared.window_mgr.lock_or_recover().notify_owner(master, SPBN_ENDSPIN, hwnd);
        } else {
            self.spin_arrow(master, hwnd, arrow, 1);
        }
        true
    }

    /// `WM_CONTROL(code)` from the field of spin button `hwnd`.
    fn spin_child_notify(&self, hwnd: u32, code: u32) {
        match code {
            EN_CHANGE => self.shared.window_mgr.lock_or_recover().notify_owner(hwnd, SPBN_CHANGE, hwnd),
            EN_SETFOCUS => {
                let mut wm = self.shared.window_mgr.lock_or_recover();
                let master = wm.spin_master(hwnd);
                if let Some(m) = wm.spin_state_mut(master) {
                    m.selected = hwnd;
                }
                wm.notify_owner(hwnd, SPBN_SETFOCUS, hwnd);
            }
            EN_KILLFOCUS => self.shared.window_mgr.lock_or_recover().notify_owner(hwnd, SPBN_KILLFOCUS, 0),
            _ => {}
        }
    }

    /// What of `text`, pasted by its user, field `field` takes: the first
    /// line's digits in the field of a `SPBS_NUMERICONLY` spin button, with
    /// the minus sign they begin with at its start; everything elsewhere.
    pub(super) fn spin_takes(&self, field: u32, text: &str) -> String {
        let wm = self.shared.window_mgr.lock_or_recover();
        let numeric = wm.spin_of(field).and_then(|s| wm.get_window(s)).is_some_and(|w| w.style & SPBS_NUMERICONLY != 0);
        if !numeric { return text.to_string(); }
        let line = text.split(['\r', '\n']).next().unwrap_or("").trim_start();
        let at_start = wm.get_window(field).is_some_and(|w| w.edit_caret.min(w.edit_anchor) == 0);
        let sign = if at_start && line.starts_with('-') { "-" } else { "" };
        sign.chars().chain(line.chars().filter(char::is_ascii_digit)).collect()
    }

    /// `WinCreateWindow`'s control data `pctl` (`SPBCDATA`) for a spin
    /// button: its text limit, limits and master, each where it gives one.
    pub(super) fn init_spin(&self, hwnd: u32, pctl: super::guest_ptr::GuestPtr) {
        if pctl.is_null() || !self.shared.window_mgr.lock_or_recover().is_spin(hwnd) { return; }
        let Some(ctl) = self.read_bytes_at(pctl, SPBCDATA_FIELDS_SIZE) else { return };
        self.shared.window_mgr.lock_or_recover().set_spin_data(hwnd, &ctl);
    }

    /// Whether the field of a `SPBS_NUMERICONLY` spin button refuses the
    /// typed character in `WM_CHAR` (mp1, mp2): only digits, and a minus
    /// sign at the start, are taken.
    pub(super) fn spin_refuses_char(&self, field: u32, mp1: u32, mp2: u32) -> bool {
        let ch = (mp2 & 0xFFFF) as u8 as char;
        // (The space bar is a virtual key too; Enter and Tab give no
        // character that shows.)
        if mp1 & KC_CHAR == 0 || mp1 & (KC_CTRL | KC_ALT) != 0 || ch.is_ascii_control() {
            return false;
        }
        let wm = self.shared.window_mgr.lock_or_recover();
        let Some(spin) = wm.spin_of(field) else { return false };
        if wm.get_window(spin).is_none_or(|w| w.style & SPBS_NUMERICONLY == 0) {
            return false;
        }
        let caret_at_start = wm.get_window(field).is_some_and(|w| w.edit_caret.min(w.edit_anchor) == 0);
        !(ch.is_ascii_digit() || (ch == '-' && caret_at_start))
    }

    /// WC_SPINBUTTON: a master's up and down arrows (pressed while held).
    pub(super) fn paint_spin(&self, p: &Painter, hwnd: u32, (x, y, cx, cy): (i32, i32, i32, i32)) {
        let Some((style, held)) = self.shared.window_mgr.lock_or_recover().get_window(hwnd)
            .and_then(|w| Some((w.style, w.spin.as_ref()?.held))) else { return };
        let [_, up, down] = spin_layout(style, cx, cy);
        let color = if style & WS_DISABLED != 0 { p.disabled_fg } else { CONTROL_TEXT_COLOR };
        // A picture the spin button shows (ADR-0208, round nine P6): under
        // its arrows' faces, not hidden by them.
        let picture = self.wallpaper_of(hwnd, false).is_some();
        for (arrow, (ax, ay, aw, ah)) in [(Arrow::Up, up), (Arrow::Down, down)] {
            if aw <= 0 || ah <= 0 { continue; }
            let rect = (x + ax, y + ay, aw - 1, ah - 1);
            if picture {
                self.fill_background(p, hwnd, (rect.0, rect.1, rect.0 + rect.2, rect.1 + rect.3), p.face_color(), false);
                super::raised_box_over_picture(p, rect, p.face_color(), held == Some(arrow));
            } else {
                super::raised_box(p, rect, p.face_color(), held == Some(arrow));
            }
            super::pm_scrollbar::draw_arrow(p, (x + ax, y + ay, aw, ah), true, arrow == Arrow::Up, color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::pm_types::OS2Message;

    struct Fx {
        loader: Loader,
        hmq: u32,
        client: u32,
    }

    fn fixture() -> Fx {
        let loader = Loader::new_mock();
        let (hmq, client) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(0, hmq);
            wm.register_class("App".into(), 0x5000, 0);
            let frame = wm.create_window("App".into(), HWND_DESKTOP, hmq);
            let client = wm.create_window("App".into(), frame, hmq);
            wm.frame_to_client.insert(frame, client);
            for h in [frame, client] {
                let w = wm.get_window_mut(h).unwrap();
                (w.cx, w.cy, w.visible) = (400, 300, true);
            }
            (hmq, client)
        };
        Fx { loader, hmq, client }
    }

    impl Fx {
        fn spin(&self, style: u32, id: u32) -> (u32, u32) {
            let mut wm = self.loader.shared.window_mgr.lock_or_recover();
            let h = wm.create_window(CLASS_SPINBUTTON.into(), self.client, self.hmq);
            let w = wm.get_window_mut(h).unwrap();
            (w.x, w.y, w.cx, w.cy) = (10, 10 + 40 * id as i32, 100, 24);
            (w.style, w.id, w.owner, w.visible) = (style | WS_VISIBLE, id, self.client, true);
            wm.build_spin(h);
            let e = wm.get_window(h).unwrap().spin.as_ref().unwrap().entry;
            (h, e)
        }
        fn send(&self, hwnd: u32, msg: u32, mp1: u32, mp2: u32) -> u32 {
            match self.loader.dispatch_builtin_control(hwnd, msg, mp1, mp2) {
                ApiResult::Normal(v) => v,
                other => panic!("unexpected {other:?}"),
            }
        }
        fn text(&self, hwnd: u32) -> String {
            let wm = self.loader.shared.window_mgr.lock_or_recover();
            wm.get_window(wm.text_window(hwnd)).unwrap().text.clone()
        }
        fn set_text(&self, hwnd: u32, t: &str) {
            let mut wm = self.loader.shared.window_mgr.lock_or_recover();
            let e = wm.text_window(hwnd);
            wm.get_window_mut(e).unwrap().text = t.into();
        }
        fn query(&self, hwnd: u32, mode: u32) -> (u32, i32) {
            let at = 0x0008_0000;
            let ok = self.send(hwnd, SPBM_QUERYVALUE, at, mode << 16);
            (ok, self.loader.guest_read::<i32>(at).unwrap())
        }
        fn notes(&self) -> Vec<(u32, u32, u32)> {
            let mut wm = self.loader.shared.window_mgr.lock_or_recover();
            wm.defer_notices(crate::loader::threads::MAIN_VCPU_ID);
            let mq = wm.get_mq(self.hmq).unwrap();
            drop(wm);
            let msgs: Vec<OS2Message> = mq.lock_or_recover().messages.drain(..).collect();
            msgs.into_iter().filter(|m| m.msg == WM_CONTROL && m.hwnd == self.client)
                .map(|m| (m.mp1 & 0xFFFF, m.mp1 >> 16, m.mp2)).collect()
        }
    }

    fn pos(x: i32, y: i32) -> u32 { (x as u32 & 0xFFFF) | ((y as u32 & 0xFFFF) << 16) }

    /// Round thirteen P2: a spin button whose field the program subclassed
    /// gives it its value as WM_SETWINDOWPARAMS through the subclass, a
    /// call chain returning the message's own result; the owner is told
    /// SPBN_CHANGE once the chain has ended, not before. Outside a call of
    /// the window's thread, and in a chain's built-in step, it is set at once.
    /// ADR-0215 stage 2: an input method composes in a spin button's field,
    /// not in one that takes digits only.
    #[test]
    fn a_numeric_field_takes_digits_for_the_input_method() {
        use crate::desktop::proto::InputType;
        for (style, takes) in [(SPBS_MASTER, InputType::Text), (SPBS_MASTER | SPBS_NUMERICONLY, InputType::Digits)] {
            let fx = fixture();
            let (_, field) = fx.spin(style, 1);
            let mut wm = fx.loader.shared.window_mgr.lock_or_recover();
            wm.start_focus(field);
            assert_eq!(wm.input_type(), Some(takes));
        }
    }

    #[test]
    fn a_subclassed_field_gets_the_value_through_its_subclass() {
        use crate::loader::pm_hook::{CallStep, ChainThen, ParamsAsk};
        const SUBCLASS: u32 = 0x0002_0000;
        let fx = fixture();
        let (s, e) = fx.spin(0, 1);
        fx.send(s, SPBM_SETLIMITS, 9, 0);
        fx.notes();
        fx.loader.shared.window_mgr.lock_or_recover().get_window_mut(e).unwrap().pfn_wp = SUBCLASS;
        // No call of the window's thread: at once, as before.
        fx.send(s, SPBM_SETCURRENTVALUE, 3, 0);
        assert_eq!(fx.text(s), "3");
        assert_eq!(fx.notes(), vec![(1, SPBN_CHANGE, s)]);

        crate::loader::interrupt::begin_call(crate::loader::threads::MAIN_TID, false);
        let r = fx.loader.dispatch_builtin_control(s, SPBM_SETCURRENTVALUE, 7, 0);
        let ApiResult::CallChain(chain) = r else { panic!("a chain, got {r:?}") };
        let CallStep::Guest { proc_addr, args, .. } = &chain.steps[0] else { panic!("a guest step") };
        assert_eq!((*proc_addr, args[0], args[1]), (SUBCLASS, e, WM_SETWINDOWPARAMS));
        let block = args[2];
        assert_eq!(fx.loader.guest_read::<u32>(block + 4), Some(1), "cchText");
        let psz = fx.loader.guest_read::<u32>(block + 8).unwrap();
        assert_eq!(fx.loader.read_guest_string(psz), "7");
        assert_eq!(fx.text(s), "3", "left to the subclass");
        assert!(fx.notes().is_empty(), "the owner is told after");
        let ChainThen::WindowParams { ask: ParamsAsk::Field { result, .. }, .. } = chain.then else { panic!("{:?}", chain.then) };
        assert_eq!(result, 1, "SPBM_SETCURRENTVALUE's TRUE");
        // The subclass passes it on: the built-in field takes it; the end
        // settles it and tells the owner.
        fx.loader.dispatch_builtin_at_once(e, WM_SETWINDOWPARAMS, block, 0);
        let ChainThen::WindowParams { block, ask } = chain.then else { unreachable!() };
        assert_eq!(fx.loader.window_params_done(0, block, ask, 1), 1);
        assert_eq!(fx.text(s), "7");
        assert_eq!(fx.notes(), vec![(1, SPBN_CHANGE, s)]);
        // A chain's built-in step sets it at once.
        let r = fx.loader.dispatch_builtin_at_once(s, SPBM_SETCURRENTVALUE, 2, 0);
        assert!(matches!(r, ApiResult::Normal(1)), "{r:?}");
        assert_eq!(fx.text(s), "2");
        crate::loader::interrupt::end_call();
    }

    #[test]
    fn values_spin_round_and_parse() {
        let s = SpinState { values: SpinValues::Range { low: -2, high: 3 }, current: 3, ..Default::default() };
        assert_eq!(s.spun(1), Some(-2), "wraps at the upper limit");
        assert_eq!(s.spun(-6), Some(3));
        assert_eq!(s.parse(" 2 "), Some(2));
        assert_eq!(s.parse("4"), None);
        assert_eq!(s.text_of(-2, 3), Some("-02".into()));
        assert_eq!(s.text_of(7, 3), Some("007".into()));
        let a = SpinState { values: SpinValues::Array(vec!["Mon".into(), "Tue".into()]), ..Default::default() };
        assert_eq!(a.spun(-1), Some(1));
        assert_eq!(a.parse("tue"), Some(1));
        assert_eq!(SpinState::default().spun(1), None, "nothing to spin");
    }

    #[test]
    fn the_layout_gives_a_master_arrows_and_a_servant_none() {
        let [field, up, down] = spin_layout(SPBS_MASTER, 100, 24);
        assert_eq!(field, (0, 0, 100 - SPIN_ARROW_W, 24));
        assert_eq!((up.1, up.3, down.1, down.3), (12, 12, 0, 12));
        let [field, up, _] = spin_layout(0, 100, 24);
        assert_eq!((field.2, up.2), (100, 0));
    }

    #[test]
    fn limits_current_value_and_spinning() {
        let fx = fixture();
        let (spin, _) = fx.spin(SPBS_MASTER | SPBS_NUMERICONLY, 1);
        assert_eq!(fx.send(spin, SPBM_SPINUP, 1, 0), 0, "no data yet");
        assert_eq!(fx.send(spin, SPBM_SETLIMITS, 1, 5), 0, "upper below lower");
        assert_eq!(fx.send(spin, SPBM_SETLIMITS, 10, 1), 1);
        assert_eq!(fx.text(spin), "1", "the current value moved to the nearest limit");
        assert_eq!(fx.send(spin, SPBM_SETCURRENTVALUE, 9, 0), 1);
        assert_eq!(fx.send(spin, SPBM_SETCURRENTVALUE, 11, 0), 0);
        assert_eq!(fx.send(spin, SPBM_SPINUP, 2, 0), 1);
        assert_eq!(fx.text(spin), "1", "9 + 2 wraps round to 1");
        assert_eq!(fx.send(spin, SPBM_SPINDOWN, 1, 0), 1);
        assert_eq!(fx.query(spin, SPBQ_UPDATEIFVALID), (1, 10));
        let lim = 0x0008_0100;
        assert_eq!(fx.send(spin, SPBM_QUERYLIMITS, lim, lim + 4), 1);
        assert_eq!((fx.loader.guest_read::<i32>(lim), fx.loader.guest_read::<i32>(lim.wrapping_add(4))), (Some(10), Some(1)));
        assert!(fx.notes().iter().any(|n| n.1 == SPBN_CHANGE), "SPBN_CHANGE on a new value");
    }

    #[test]
    fn query_value_validates_the_field_and_updates_as_asked() {
        let fx = fixture();
        let (spin, _) = fx.spin(SPBS_MASTER, 1);
        fx.send(spin, SPBM_SETLIMITS, 100, 0);
        fx.send(spin, SPBM_SETCURRENTVALUE, 5, 0);
        fx.set_text(spin, "42");
        assert_eq!(fx.query(spin, SPBQ_DONOTUPDATE), (1, 5), "valid, but not taken");
        assert_eq!(fx.query(spin, SPBQ_UPDATEIFVALID), (1, 42));
        fx.set_text(spin, "abc");
        assert_eq!(fx.query(spin, SPBQ_UPDATEIFVALID), (0, 42));
        assert_eq!(fx.text(spin), "abc", "left as typed");
        assert_eq!(fx.query(spin, SPBQ_ALWAYSUPDATE), (0, 42));
        assert_eq!(fx.text(spin), "42", "reset to the last valid value");
        // A string buffer.
        let at = 0x0008_0200;
        assert_eq!(fx.send(spin, SPBM_QUERYVALUE, at, 8 | (SPBQ_DONOTUPDATE << 16)), 1);
        assert_eq!(fx.loader.guest_read_bytes(at, 3).unwrap(), b"42\0");
    }

    /// A WE program's array (round thirty-four): pointers of 8 bytes,
    /// the array and its strings below 4 GB and in the reservation area.
    #[test]
    fn a_we_programs_array_has_pointers_of_8_bytes() {
        use crate::loader::guest_ptr::GuestPtr;
        let fx = fixture();
        let l = &fx.loader;
        l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let mut far = 0u64;
        assert_eq!(l.ext_alloc_mem(0x2000, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { far = v; true }), NO_ERROR);
        let (spin, _) = fx.spin(SPBS_MASTER | SPBS_READONLY, 1);
        for (arr, strs) in [(0x0008_0000u64, 0x0008_0100u64), (far, far + 0x1000), (0x0008_0000, far + 0x1800)] {
            for (i, t) in ["Mon", "Tue", "Wed"].iter().enumerate() {
                let p = strs + 16 * i as u64;
                l.write_bytes_at(GuestPtr::wide(p), format!("{t}\0").as_bytes()).unwrap();
                l.write_bytes_at(GuestPtr::wide(arr + 8 * i as u64), &p.to_le_bytes()).unwrap();
            }
            assert_eq!(l.with_builtin_mparams(arr, 3, |mp1, mp2| fx.send(spin, SPBM_SETARRAY, mp1, mp2)), Some(1), "{arr:#x}");
            assert_eq!(fx.text(spin), "Mon");
            fx.send(spin, SPBM_SPINDOWN, 1, 0);
            assert_eq!(fx.text(spin), "Wed", "{arr:#x}: the third 8-byte pointer");
            fx.send(spin, SPBM_SPINDOWN, 1, 0);
            assert_eq!(fx.text(spin), "Tue");
            // Strings read for the call's length take no stand-in (code
            // review of round thirty-four: each took a step for good).
            assert_eq!(l.shared.we_aliases.lock_or_recover().made(), 0);
            // The value's text and its index, asked into the same place.
            let out = strs + 0x80;
            assert_eq!(l.with_builtin_mparams(out, 16 | (SPBQ_DONOTUPDATE << 16) as u64, |mp1, mp2| fx.send(spin, SPBM_QUERYVALUE, mp1, mp2)), Some(1));
            assert_eq!(l.read_bytes_at(GuestPtr::wide(out), 4).unwrap(), b"Tue\0");
            assert_eq!(l.with_builtin_mparams(out, (SPBQ_DONOTUPDATE << 16) as u64, |mp1, mp2| fx.send(spin, SPBM_QUERYVALUE, mp1, mp2)), Some(1));
            assert_eq!(l.read_bytes_at(GuestPtr::wide(out), 4).unwrap(), 1i32.to_le_bytes());
            // Back at the first item for the next place.
            fx.send(spin, SPBM_SPINDOWN, 1, 0);
        }
    }

    #[test]
    fn an_array_spins_by_index() {
        let fx = fixture();
        let (spin, _) = fx.spin(SPBS_MASTER | SPBS_READONLY, 1);
        let (arr, strs) = (0x0008_0000u32, 0x0008_0100u32);
        for (i, t) in ["Mon", "Tue", "Wed"].iter().enumerate() {
            let p = strs + 16 * i as u32;
            fx.loader.guest_write_bytes(p, format!("{t}\0").as_bytes()).unwrap();
            fx.loader.guest_write::<u32>(arr + 4 * i as u32, p).unwrap();
        }
        assert_eq!(fx.send(spin, SPBM_SETARRAY, arr, 0), 0, "no items");
        assert_eq!(fx.send(spin, SPBM_SETARRAY, arr, 3), 1);
        assert_eq!(fx.text(spin), "Mon");
        fx.send(spin, SPBM_SPINDOWN, 1, 0);
        assert_eq!(fx.text(spin), "Wed", "wraps to the last item");
        assert_eq!(fx.query(spin, SPBQ_UPDATEIFVALID), (1, 2));
        let field = fx.loader.shared.window_mgr.lock_or_recover().text_window(spin);
        let style = fx.loader.shared.window_mgr.lock_or_recover().get_window(field).unwrap().style;
        assert!(style & ES_READONLY != 0, "SPBS_READONLY");
    }

    #[test]
    fn arrows_spin_repeat_while_held_and_notify() {
        let fx = fixture();
        let (spin, _) = fx.spin(SPBS_MASTER, 1);
        fx.send(spin, SPBM_SETLIMITS, 50, 0);
        fx.notes();
        // The up arrow: top half of the right edge.
        fx.send(spin, WM_BUTTON1DOWN, pos(95, 18), 0);
        assert_eq!(fx.text(spin), "1");
        assert_eq!(fx.loader.shared.window_mgr.lock_or_recover().post_drag_scroll(), Some(spin));
        fx.send(spin, WM_TIMER, TID_SCROLL, 0);
        fx.send(spin, WM_TIMER, TID_SCROLL, 0);
        assert_eq!(fx.text(spin), "3");
        // Off the arrow: no repeat.
        fx.send(spin, WM_MOUSEMOVE, pos(10, 10), 0);
        fx.send(spin, WM_TIMER, TID_SCROLL, 0);
        assert_eq!(fx.text(spin), "3");
        fx.send(spin, WM_BUTTON1UP, pos(10, 10), 0);
        let notes = fx.notes();
        assert!(notes.contains(&(1, SPBN_UPARROW, spin)));
        assert_eq!(notes.last().map(|n| n.1), Some(SPBN_ENDSPIN));
        fx.send(spin, WM_BUTTON1DOWN, pos(95, 3), 0);
        assert_eq!(fx.text(spin), "2", "the down arrow");
    }

    /// `SPBS_FASTSPIN`: "the speed doubles every two seconds".
    #[test]
    fn a_fast_spin_doubles_every_two_seconds() {
        assert_eq!([1, 17, 18, 37, 38, 58].map(|n| fast_step(n, 300, 100)), [1, 1, 2, 2, 4, 8].map(i64::from));
        assert_eq!(fast_step(u32::MAX, 300, 100), 1 << FAST_SPIN_MAX_DOUBLES);
        let fx = fixture();
        let (spin, _) = fx.spin(SPBS_MASTER | SPBS_FASTSPIN, 1);
        fx.send(spin, SPBM_SETLIMITS, 1000, 0);
        fx.send(spin, WM_BUTTON1DOWN, pos(95, 18), 0);
        fx.loader.shared.window_mgr.lock_or_recover().spin_state_mut(spin).unwrap().repeats = 100_000;
        (1..3).for_each(|_| { fx.send(spin, WM_TIMER, TID_SCROLL, 0); });
        assert_ne!(fx.text(spin), "3", "further than one at a time");
        // However long it is held, it never stands still.
        fx.send(spin, SPBM_SETLIMITS, 255, 0);
        for repeats in [170, 100_000] {
            fx.loader.shared.window_mgr.lock_or_recover().spin_state_mut(spin).unwrap().repeats = repeats;
            let before = fx.text(spin);
            fx.send(spin, WM_TIMER, TID_SCROLL, 0);
            assert_ne!(fx.text(spin), before, "after {repeats}");
        }
    }

    /// `SPBS_NOBORDER`: "suppresses drawing a border".
    #[test]
    fn a_spin_button_without_a_border() {
        let fx = fixture();
        let border = |style: u32| {
            let (_, field) = fx.spin(SPBS_MASTER | style, 1);
            fx.loader.shared.window_mgr.lock_or_recover().has_field_border(field)
        };
        assert_eq!((border(0), border(SPBS_NOBORDER)), (true, false));
    }

    #[test]
    fn up_and_down_keys_spin_and_numeric_only_refuses_letters() {
        let fx = fixture();
        let (spin, field) = fx.spin(SPBS_MASTER | SPBS_NUMERICONLY, 1);
        fx.send(spin, SPBM_SETLIMITS, 9, 0);
        fx.send(field, WM_CHAR, KC_VIRTUALKEY, VK_UP << WM_CHAR_VKEY_SHIFT);
        // The field passes Up to the spin button.
        let mq = fx.loader.shared.window_mgr.lock_or_recover().get_mq(fx.hmq).unwrap();
        let passed: Vec<OS2Message> = mq.lock_or_recover().messages.drain(..).filter(|m| m.hwnd == spin).collect();
        for m in passed { fx.send(m.hwnd, m.msg, m.mp1, m.mp2); }
        assert_eq!(fx.text(spin), "1");
        assert!(fx.loader.spin_refuses_char(field, KC_CHAR, b'x' as u32));
        assert!(!fx.loader.spin_refuses_char(field, KC_CHAR, b'7' as u32));
        let (other, other_field) = fx.spin(SPBS_MASTER, 2);
        let _ = other;
        assert!(!fx.loader.spin_refuses_char(other_field, KC_CHAR, b'x' as u32));
    }

    #[test]
    fn a_master_spins_the_servant_that_had_the_focus() {
        let fx = fixture();
        let (master, mfield) = fx.spin(SPBS_MASTER, 1);
        let (servant, sfield) = fx.spin(0, 2);
        for s in [master, servant] { fx.send(s, SPBM_SETLIMITS, 59, 0); }
        assert_eq!(fx.send(servant, SPBM_SETMASTER, master, 0), 1);
        fx.loader.set_focus_window(sfield);
        // The focus notifications reach the spin buttons.
        let mq = fx.loader.shared.window_mgr.lock_or_recover().get_mq(fx.hmq).unwrap();
        let msgs: Vec<OS2Message> = mq.lock_or_recover().messages.drain(..).collect();
        for m in msgs.iter().filter(|m| m.hwnd == servant || m.hwnd == master) {
            fx.send(m.hwnd, m.msg, m.mp1, m.mp2);
        }
        fx.send(master, WM_BUTTON1DOWN, pos(95, 18), 0);
        assert_eq!((fx.text(master), fx.text(servant)), ("0".into(), "1".into()));
        let notes = fx.notes();
        assert!(notes.contains(&(1, SPBN_UPARROW, servant)), "{notes:?}");
        assert!(notes.contains(&(2, SPBN_SETFOCUS, servant)), "{notes:?}");
        // SPBM_SETMASTER(NULLHANDLE): notifications only.
        fx.send(servant, SPBM_SETMASTER, 0, 0);
        fx.send(servant, WM_CHAR, KC_VIRTUALKEY, VK_UP << WM_CHAR_VKEY_SHIFT);
        assert_eq!(fx.text(servant), "1");
        let _ = mfield;
    }

    /// PM Reference, `SPBM_SETMASTER`: a spin button sends itself
    /// SPBM_QUERYVALUE with SPBQ_ALWAYSUPDATE before it spins, which takes
    /// the nearer limit for a number out of range.
    #[test]
    fn it_spins_from_what_was_typed() {
        let fx = fixture();
        let (h, _) = fx.spin(SPBS_MASTER, 7);
        fx.send(h, SPBM_SETLIMITS, 100, 0);
        fx.set_text(h, "50");
        assert_eq!((fx.send(h, SPBM_SPINUP, 1, 0), fx.text(h).as_str()), (1, "51"));
        fx.set_text(h, "7000000000");
        assert_eq!((fx.send(h, SPBM_SPINDOWN, 1, 0), fx.text(h).as_str()), (1, "99"));
        fx.set_text(h, "-5");
        assert_eq!((fx.query(h, SPBQ_ALWAYSUPDATE), fx.text(h).as_str()), ((0, 0), "0"), "FALSE all the same");
        fx.set_text(h, "abc");
        assert_eq!((fx.query(h, SPBQ_ALWAYSUPDATE).0, fx.text(h).as_str()), (0, "0"), "the last valid value");
        // One the program spins keeps to its own value.
        fx.send(h, SPBM_SETCURRENTVALUE, 10, 0);
        fx.send(h, SPBM_SETMASTER, 0, 0);
        fx.set_text(h, "50");
        assert_eq!((fx.send(h, SPBM_SPINUP, 1, 0), fx.text(h).as_str()), (1, "11"));
    }

    /// An array that holds a string twice is spun through, long strings are
    /// kept whole, and one that cannot be read refuses all.
    #[test]
    fn an_array_is_taken_whole_or_not_at_all() {
        let fx = fixture();
        let (h, _) = fx.spin(SPBS_MASTER, 7);
        let long = "x".repeat(1000);
        fx.loader.guest_write_bytes(0x9_1000, b"a\0b\0").unwrap();
        fx.loader.guest_write_bytes(0x9_2000, format!("{long}\0").as_bytes()).unwrap();
        let array = |ptrs: [u32; 4]| {
            fx.loader.guest_write_bytes(0x9_0000, &ptrs.map(u32::to_le_bytes).concat()).unwrap();
            fx.send(h, SPBM_SETARRAY, 0x9_0000, 4)
        };
        assert_eq!(array([0x9_1000, 0x9_1002, 0x9_1000, 0x9_2000]), 1);
        let walked = [(); 4].map(|_| { fx.send(h, SPBM_SPINUP, 1, 0); fx.query(h, SPBQ_UPDATEIFVALID).1 });
        assert_eq!(walked, [1, 2, 3, 0]);
        fx.send(h, SPBM_SETCURRENTVALUE, 3, 0);
        assert_eq!(fx.text(h), long);
        assert_eq!(array([0x9_1000, 0xE000_0000, 0x9_1000, 0x9_1000]), 0);
        assert_eq!(fx.text(h), long, "unchanged");
        // More than 64 KB of strings.
        fx.loader.guest_write_bytes(0x9_2000, format!("{}\0", "y".repeat(4000)).as_bytes()).unwrap();
        fx.loader.guest_write_bytes(0x9_0000, &[0x9_2000u32; 17].map(u32::to_le_bytes).concat()).unwrap();
        assert_eq!((fx.send(h, SPBM_SETARRAY, 0x9_0000, 16), fx.send(h, SPBM_SETARRAY, 0x9_0000, 17)), (1, 0));
    }

    #[test]
    fn text_limits_padding_and_pasted_text_keep_to_the_pages() {
        let fx = fixture();
        let (h, e) = fx.spin(SPBS_MASTER | SPBS_NUMERICONLY | SPBS_PADWITHZEROS, 7);
        fx.send(h, SPBM_SETLIMITS, 100, -100i32 as u32);
        fx.send(h, SPBM_SETCURRENTVALUE, 5, 0);
        assert_eq!(fx.text(h), "00000000005", "11 characters at most");
        assert_eq!((fx.send(h, SPBM_SETTEXTLIMIT, 256, 0), fx.send(h, SPBM_SETTEXTLIMIT, 3, 0)), (0, 1));
        assert_eq!(fx.text(h), "005");
        assert_eq!(fx.loader.spin_takes(e, "1b-2"), "12", "a minus sign only at the start");
        assert_eq!(fx.loader.spin_takes(e, "-12\r\n34"), "12", "the first line, not at the field's start");
        fx.loader.dispatch_builtin_control(e, EM_SETSEL, 0x00FF_0000, 0);
        assert_eq!(fx.loader.spin_takes(e, " -12\n34"), "-12");
        // The space bar is a key and a character.
        let space = |mp1: u32, ch: u32| fx.loader.spin_refuses_char(e, mp1, ch);
        assert!(space(KC_CHAR | KC_VIRTUALKEY | KC_SCANCODE, (VK_SPACE << WM_CHAR_VKEY_SHIFT) | 0x20));
        assert!(!space(KC_CHAR | KC_VIRTUALKEY | KC_SCANCODE, (VK_NEWLINE << WM_CHAR_VKEY_SHIFT) | 13), "Enter goes on");
        // A value that cannot be given changes nothing.
        fx.loader.shared.window_mgr.lock_or_recover().get_window_mut(e).unwrap().text = "7".into();
        assert_eq!(fx.send(h, SPBM_QUERYVALUE, 0xE000_0000, SPBQ_ALWAYSUPDATE << 16), 0);
        assert_eq!((fx.text(h).as_str(), fx.query(h, SPBQ_DONOTUPDATE).1), ("7", 5));
        // Both limits' places are checked before either is written.
        fx.loader.guest_write_bytes(0x9_0000, &[7; 4]).unwrap();
        assert_eq!(fx.send(h, SPBM_QUERYLIMITS, 0x9_0000, 0xE000_0000), 0);
        assert_eq!(fx.loader.guest_read::<[u8; 4]>(0x9_0000), Some([7; 4]));
    }

    /// `SPBCDATA`, and a master that is gone.
    #[test]
    fn control_data_joins_a_master_which_may_go() {
        let fx = fixture();
        let (master, _) = fx.spin(SPBS_MASTER, 70);
        let (h, e) = fx.spin(0, 71);
        let data = [24, 5, 1, 9, 70].map(u32::to_le_bytes).concat();
        fx.loader.guest_write_bytes(0x9_0000, &data).unwrap();
        fx.loader.init_spin(h, crate::loader::guest_ptr::GuestPtr::narrow(0x9_0000));
        assert_eq!((fx.text(h).as_str(), fx.query(h, SPBQ_DONOTUPDATE)), ("1", (1, 1)));
        {
            let wm = fx.loader.shared.window_mgr.lock_or_recover();
            assert_eq!((wm.get_window(e).unwrap().text_limit, wm.spin_master(h)), (5, master));
        }
        fx.notes();
        fx.loader.shared.window_mgr.lock_or_recover().destroy_window(master);
        fx.loader.dispatch_builtin_control(h, WM_CHAR, KC_VIRTUALKEY | KC_SCANCODE, VK_UP << WM_CHAR_VKEY_SHIFT);
        assert!(fx.notes().iter().any(|n| (n.0, n.1) == (71, SPBN_UPARROW)), "its own owner hears");
    }

    #[test]
    fn a_fields_text_stands_as_the_style_says() {
        let fx = fixture();
        for (style, field) in [(SPBS_JUSTLEFT, ES_LEFT), (SPBS_JUSTRIGHT, ES_RIGHT), (SPBS_JUSTCENTER, ES_CENTER)] {
            let (_, e) = fx.spin(SPBS_MASTER | style, 7);
            let got = fx.loader.shared.window_mgr.lock_or_recover().get_window(e).unwrap().style;
            assert_eq!(got & (ES_RIGHT | ES_CENTER), field, "{style:#x}");
        }
    }

    /// WinEnableWindow: the parts look disabled with the whole.
    #[test]
    fn the_parts_are_disabled_with_their_spin_button() {
        let fx = fixture();
        let (h, e) = fx.spin(SPBS_MASTER, 7);
        for on in [false, true] {
            fx.loader.win_enable_window(0, h, on);
            let style = fx.loader.shared.window_mgr.lock_or_recover().get_window(e).unwrap().style;
            assert_eq!(style & WS_DISABLED == 0, on);
        }
    }
}
