// SPDX-License-Identifier: GPL-3.0-or-later

//! The linear slider control (`WC_SLIDER`, `<pmstddlg.h>`): a shaft along
//! which an arm moves between a home position and the far end, two scales
//! of increments (`SLDCDATA`: increments and spacing of scale 1 and 2), tick
//! marks and texts on the primary scale, detents, optional buttons, a
//! ribbon strip — PM Reference "Slider Control Window Processing", PM Guide
//! "Slider Controls".
//!
//! Positions are pixels from the home position (`SLS_HOMELEFT` /
//! `SLS_HOMEBOTTOM`, or `SLS_HOMERIGHT` / `SLS_HOMETOP`); increment `i` of
//! the primary scale (`SLS_PRIMARYSCALE1` / `2`) lies `i × spacing` pixels
//! from home, the spacing of a scale given as 0 dividing the shaft evenly
//! ("the length of the shaft is always determined by the number of
//! increments and the spacing between increments": with a spacing the shaft
//! is as long as the increments need, without one it fills the window).
//! Scale 1 lies above a horizontal shaft and right of a vertical one, scale
//! 2 below / left (PM Guide); ticks (`SLM_SETTICKSIZE`, none until set) and
//! texts (`SLM_SETSCALETEXT`) are drawn on the primary scale.
//!
//! Messages: `SLM_SETSLIDERINFO` / `SLM_QUERYSLIDERINFO` (`SMA_*`: shaft
//! dimensions — only the breadth can be set — and position, arm dimensions,
//! arm position as pixels or as an increment), `SLM_SETTICKSIZE` /
//! `SLM_QUERYTICKSIZE` / `SLM_QUERYTICKPOS`, `SLM_SETSCALETEXT` /
//! `SLM_QUERYSCALETEXT`, `SLM_ADDDETENT` / `SLM_REMOVEDETENT` /
//! `SLM_QUERYDETENTPOS`. Notifications (`WM_CONTROL` to the owner):
//! `SLN_CHANGE` and `SLN_SLIDERTRACK` with the arm position in pixels from
//! home, `SLN_SETFOCUS` / `SLN_KILLFOCUS` with the slider (PM Reference,
//! "WM_CONTROL (in Slider Controls)").
//!
//! Input (PM Guide): dragging the arm sends `SLN_SLIDERTRACK` while it moves
//! and `SLN_CHANGE` when it is released (on the nearest increment with
//! `SLS_SNAPTOINCREMENT`, else where it was let go); a click on the shaft
//! moves the arm one increment toward the pointer, a click on a button one
//! increment in its direction, both repeating on `WM_TIMER(TID_SCROLL)`
//! while held; a click on a detent moves the arm to it. Left / Right
//! (horizontal) or Down / Up (vertical) move one increment, with Shift to
//! the next detent; Home and End go to the lowest and highest value. A
//! `SLS_READONLY` slider takes no input, has a narrow arm, no buttons and
//! no detents (those added are kept, but not drawn).
//! The focus is a black square in the middle of the arm.
//!
//! Unverified (the documents give no figures): every size below (shaft
//! breadth, arm, buttons, gaps), the colours, detents drawn on the side
//! opposite the primary scale, `SLN_CHANGE` also for `SLM_SETSLIDERINFO`,
//! and that in a slider without a spacing, whose increments lie elsewhere at
//! another size, the arm and the detents keep their part of the shaft when
//! the window is sized.
//!
//! `SLS_OWNERDRAW`: the slider paints itself, then asks its owner to draw
//! the background, shaft, ribbon strip and arm (`WM_DRAWITEM`, `idItem` =
//! `SDA_*`, `rclItem` = the part in slider coordinates) through
//! `pm_owner.rs`; TRUE keeps what the owner drew, FALSE has the slider draw
//! the part.

use super::constants::*;
use super::guest_ptr::GuestPtr;
use super::pm_types::WindowManager;
use super::{control_text, ApiResult, Loader, MutexExt, Painter, CONTROL_BORDER_COLOR,
            CONTROL_LINE_H, CONTROL_PRESSED_COLOR,
            CONTROL_TEXT_COLOR};
use crate::gui::font;

pub(super) const CLASS_SLIDER: &str = "WC_SLIDER";

/// Breadth of the shaft until `SLM_SETSLIDERINFO` sets one (unverified).
const DEFAULT_SHAFT_BREADTH: i32 = 8;
/// Length and breadth of the arm until set (unverified).
const DEFAULT_ARM_LENGTH: i32 = 10;
const DEFAULT_ARM_BREADTH: i32 = 20;
/// The narrow arm of a read-only slider (unverified).
const READONLY_ARM_LENGTH: i32 = 4;
/// Side of each square slider button (unverified).
const BUTTON_SIZE: i32 = 16;
/// Gap between the buttons and the shaft, and the shaft's ends and the
/// window's edges (unverified).
const BUTTON_GAP: i32 = 2;
const EDGE_GAP: i32 = 2;
/// Gap between the arm's side and the tick marks / detent marks, and
/// between a tick and its text (unverified).
const TICK_GAP: i32 = 1;
const TEXT_GAP: i32 = 1;
/// Length of a detent mark across the shaft, and how far beside it a click
/// still hits it (unverified).
const DETENT_MARK_LEN: i32 = 6;
const DETENT_HIT: i32 = 3;
/// Side of the focus square on the arm.
const FOCUS_MARK: i32 = 4;
/// Ribbon strip colour (unverified).
const RIBBON_COLOR: u32 = 0x0000_0080;
/// Most increments a scale keeps (Warpine's bound on hostile control data).
#[cfg(test)]
pub(super) const MAX_INCREMENTS: u16 = super::pm_records::controls::MAX_SLIDER_INCREMENTS;
/// Longest range in pixels (positions are USHORTs, notifications SHORTs).
const MAX_RANGE: i32 = 32767;
/// Largest arm or shaft dimension `SLM_SETSLIDERINFO` takes, and longest
/// tick mark (Warpine's bound).
const MAX_PART_DIM: u32 = 1024;
/// Most detents at once (Warpine's bound).
pub(super) const MAX_DETENTS: usize = 256;
/// The longest text of a slider's scale, a value set's item and a
/// notebook's tab or status line, in bytes of UTF-8 (Warpine's bound).
pub(super) const MAX_PART_TEXT: usize = 1024;

/// One scale of `SLDCDATA`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Scale {
    pub increments: u16,
    /// Pixels between increments; 0 = the shaft is divided evenly.
    pub spacing: u16,
}

/// A direction along the shaft: towards its low end (left / bottom) or
/// its high end (right / top).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    Low,
    High,
}

/// What is held with button 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Held {
    /// The arm, grabbed `grab` pels from its low end; it was at `start` (px).
    Arm { grab: i32, start: i32 },
    /// The shaft beside the arm: repeats towards `dir` while the pointer
    /// stays beyond the arm.
    Shaft(Dir),
    /// A button; `over` while the pointer is on it (drawn pressed).
    Button { dir: Dir, over: bool },
}

/// A slider's scales, arm and decorations.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SliderState {
    pub scales: [Scale; 2],
    /// Arm position: pixels from home.
    pub arm: i32,
    pub shaft_breadth: i32,
    /// `SMA_SHAFTPOSITION`: the shaft's lower-left corner; `None` = laid out.
    pub shaft_pos: Option<(i32, i32)>,
    /// `SMA_SLIDERARMDIMENSIONS`: (length, breadth); `None` = the default.
    pub arm_size: Option<(i32, i32)>,
    /// Tick lengths of the primary scale's increments.
    pub ticks: Vec<u16>,
    /// Texts of the primary scale's increments.
    pub texts: Vec<String>,
    /// Detents: (id, pixels from home).
    pub detents: Vec<(u32, i32)>,
    pub next_detent: u32,
    pub held: Option<Held>,
    /// Where the arm and the detents go once the shaft has a length: the
    /// control is too small to have one now.
    pub waiting: Option<Waiting>,
}

/// A place on the shaft that outlasts its length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShaftPlace {
    Increment(i32),
    /// So many pels of so many.
    Part(i32, i32),
}

impl ShaftPlace {
    /// The place `px` pels from home on `g`.
    fn of(g: &Geometry, px: i32) -> ShaftPlace {
        let i = g.nearest_increment(px);
        if g.increment_px(i) == px { ShaftPlace::Increment(i) } else { ShaftPlace::Part(px.clamp(0, g.range), g.range) }
    }

    /// Its pels from home on `g`.
    fn on(self, g: &Geometry) -> i32 {
        match self {
            ShaftPlace::Increment(i) => g.increment_px(i),
            ShaftPlace::Part(px, range) => (i64::from(px) * i64::from(g.range) / i64::from(range.max(1))) as i32,
        }
    }
}

/// [`SliderState::waiting`]: the arm's place, the detents' by their ids.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waiting { arm: ShaftPlace, detents: Vec<(u32, ShaftPlace)> }

impl Waiting {
    fn of(s: &SliderState, g: &Geometry) -> Waiting {
        Waiting { arm: ShaftPlace::of(g, s.arm), detents: s.detents.iter().map(|&(id, px)| (id, ShaftPlace::of(g, px))).collect() }
    }

    /// Put `s`'s arm and detents where they were, on `g`.
    fn put_back(&self, s: &mut SliderState, g: &Geometry) {
        s.arm = self.arm.on(g);
        for d in &mut s.detents {
            if let Some(&(_, at)) = self.detents.iter().find(|w| w.0 == d.0) { d.1 = at.on(g); }
        }
    }
}

/// `(scale1, scale2)` from `SLDCDATA` bytes; fields past the end of `ctl`
/// (or its `cbSize`) are 0. Increments are bounded by `MAX_SLIDER_INCREMENTS`.
/// The bytes are decoded by `pm_records` (pure, fuzzed; round five, P5).
pub fn parse_sldcdata(ctl: &[u8]) -> [Scale; 2] {
    super::pm_records::controls::parse_sldcdata_scales(ctl)
        .map(|(increments, spacing)| Scale { increments, spacing })
}

impl SliderState {
    /// A slider with `scales`, its arm at home.
    pub fn new(scales: [Scale; 2], style: u32) -> SliderState {
        let primary = scales[primary_index(style)].increments.max(1) as usize;
        SliderState {
            scales,
            shaft_breadth: DEFAULT_SHAFT_BREADTH,
            ticks: vec![0; primary],
            texts: vec![String::new(); primary],
            next_detent: 1,
            ..Default::default()
        }
    }
}

/// Index into `scales` of the primary scale of `style`.
fn primary_index(style: u32) -> usize {
    (style & SLS_PRIMARYSCALE2 != 0) as usize
}

/// Where the parts of a slider lie. `t` runs along the shaft from its low
/// end (x of a horizontal slider, y of a vertical one), `c` across it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Geometry {
    pub vertical: bool,
    pub home_high: bool,
    /// Shaft: start along, length, start across, breadth.
    pub shaft_t: i32,
    pub shaft_len: i32,
    pub shaft_c: i32,
    pub shaft_b: i32,
    /// Middle of the slider across the shaft.
    pub mid_c: i32,
    pub arm_len: i32,
    pub arm_b: i32,
    /// Pixels the arm can travel: positions run 0..=range.
    pub range: i32,
    /// Increments of the primary scale (at least 1) and their spacing (0 =
    /// even division).
    pub increments: i32,
    pub spacing: i32,
    /// The primary scale lies on the high side (above / right).
    pub scale_high: bool,
    /// Start along of the low button (the high one follows it).
    pub buttons_t: Option<i32>,
}

impl Geometry {
    /// The layout of slider `s` of `style`, `cx` × `cy`.
    pub fn new(s: &SliderState, style: u32, cx: i32, cy: i32) -> Geometry {
        let vertical = style & SLS_VERTICAL != 0;
        let read_only = style & SLS_READONLY != 0;
        let (len, breadth) = if vertical { (cy.max(0), cx.max(0)) } else { (cx.max(0), cy.max(0)) };
        let (arm_len, arm_b) = s.arm_size.unwrap_or((
            if read_only { READONLY_ARM_LENGTH } else { DEFAULT_ARM_LENGTH },
            DEFAULT_ARM_BREADTH.max(s.shaft_breadth),
        ));
        let buttons = if read_only { 0 } else { style & (SLS_BUTTONSLEFT | SLS_BUTTONSRIGHT) };
        let (low_buttons, high_buttons) = (buttons == SLS_BUTTONSLEFT, buttons == SLS_BUTTONSRIGHT);
        let button_room = 2 * BUTTON_SIZE + BUTTON_GAP;
        let start = EDGE_GAP + if low_buttons { button_room } else { 0 };
        let end = len - EDGE_GAP - if high_buttons { button_room } else { 0 };
        let scale = s.scales[primary_index(style)];
        let increments = scale.increments.max(1) as i32;
        let spacing = scale.spacing as i32;
        let range = if spacing > 0 && increments > 1 {
            ((increments - 1) as i64 * spacing as i64).min(MAX_RANGE as i64) as i32
        } else {
            (end - start - arm_len).clamp(0, MAX_RANGE)
        };
        let shaft_len = range + arm_len;
        let shaft_b = s.shaft_breadth;
        let (shaft_t, mid_c) = match s.shaft_pos {
            Some((x, y)) => {
                let (t, c) = if vertical { (y, x) } else { (x, y) };
                (t, c + shaft_b / 2)
            }
            None => (start, match style & (SLS_TOP | SLS_BOTTOM) {
                // SLS_TOP = SLS_RIGHT: the high side; SLS_BOTTOM = SLS_LEFT.
                SLS_TOP => breadth - (arm_b + 1) / 2,
                SLS_BOTTOM => arm_b / 2,
                _ => breadth / 2,
            }),
        };
        let buttons_t = if low_buttons {
            Some(shaft_t - BUTTON_GAP - 2 * BUTTON_SIZE)
        } else if high_buttons {
            Some(shaft_t + shaft_len + BUTTON_GAP)
        } else {
            None
        };
        Geometry {
            vertical, home_high: style & SLS_HOMERIGHT != 0,
            shaft_t, shaft_len, shaft_c: mid_c - shaft_b / 2, shaft_b, mid_c, arm_len, arm_b,
            range, increments, spacing, scale_high: primary_index(style) == 0, buttons_t,
        }
    }

    /// `(x, y, w, h)` in slider coordinates of the span `t0..t0+tl` along,
    /// `c0..c0+cl` across.
    pub fn rect(&self, t0: i32, tl: i32, c0: i32, cl: i32) -> (i32, i32, i32, i32) {
        if self.vertical { (c0, t0, cl, tl) } else { (t0, c0, tl, cl) }
    }

    /// The point `(t, c)` in slider coordinates.
    pub fn point(&self, t: i32, c: i32) -> (i32, i32) {
        if self.vertical { (c, t) } else { (t, c) }
    }

    /// `(t, c)` of the point `(x, y)` in slider coordinates.
    pub fn along(&self, (x, y): (i32, i32)) -> (i32, i32) {
        if self.vertical { (y, x) } else { (x, y) }
    }

    /// Where along the shaft position `px` (pixels from home) puts the
    /// arm's low end.
    pub fn arm_t(&self, px: i32) -> i32 {
        let px = px.clamp(0, self.range);
        self.shaft_t + if self.home_high { self.range - px } else { px }
    }

    /// The position (pixels from home) of an arm whose low end is at `t`.
    pub fn px_at(&self, t: i32) -> i32 {
        let off = (t - self.shaft_t).clamp(0, self.range);
        if self.home_high { self.range - off } else { off }
    }

    /// Pixels from home of increment `i` (moved into the scale).
    pub fn increment_px(&self, i: i32) -> i32 {
        let i = i.clamp(0, self.increments - 1) as i64;
        if self.increments <= 1 {
            0
        } else if self.spacing > 0 {
            (i * self.spacing as i64).min(self.range as i64) as i32
        } else {
            ((i * self.range as i64 + (self.increments as i64 - 1) / 2) / (self.increments as i64 - 1)) as i32
        }
    }

    /// The increment nearest position `px`.
    pub fn nearest_increment(&self, px: i32) -> i32 {
        (0..self.increments).min_by_key(|&i| (self.increment_px(i) - px).abs()).unwrap_or(0)
    }

    /// The nearest increment beyond `px` away from home (`away`) or towards
    /// it; `None` when there is none.
    pub fn next_increment(&self, px: i32, away: bool) -> Option<i32> {
        if away {
            (0..self.increments).map(|i| self.increment_px(i)).find(|&p| p > px)
        } else {
            (0..self.increments).rev().map(|i| self.increment_px(i)).find(|&p| p < px)
        }
    }

    /// Whether moving towards `dir` along the shaft moves away from home.
    pub fn away_from_home(&self, dir: Dir) -> bool {
        (dir == Dir::High) != self.home_high
    }

    /// Middle along of the arm at position `px` (where a tick points).
    pub fn mark_t(&self, px: i32) -> i32 {
        self.arm_t(px) + self.arm_len / 2
    }

    /// The arm at `px`: `(t, c)` of its low corner.
    pub fn arm_at(&self, px: i32) -> (i32, i32) {
        (self.arm_t(px), self.mid_c - self.arm_b / 2)
    }

    /// Across, the base of the primary scale's ticks (next to the arm),
    /// and the direction ticks grow in (+1 high, -1 low).
    pub fn tick_base(&self) -> (i32, i32) {
        if self.scale_high {
            (self.mid_c - self.arm_b / 2 + self.arm_b + TICK_GAP, 1)
        } else {
            (self.mid_c - self.arm_b / 2 - 1 - TICK_GAP, -1)
        }
    }

    /// Across, the band of the detent marks (opposite the primary scale):
    /// its low edge.
    pub fn detent_c(&self) -> i32 {
        let low = self.mid_c - self.arm_b / 2;
        if self.scale_high { low - TICK_GAP - DETENT_MARK_LEN } else { low + self.arm_b + TICK_GAP }
    }

    /// The low (`Dir::Low`) or high button: `(t, c)` of its low corner.
    pub fn button(&self, dir: Dir) -> Option<(i32, i32)> {
        let t = self.buttons_t?;
        let t = if dir == Dir::Low { t } else { t + BUTTON_SIZE };
        Some((t, self.mid_c - BUTTON_SIZE / 2))
    }
}

/// What a press at `(t, c)` hits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    Arm,
    Shaft(Dir),
    Button(Dir),
    /// The detent at this position (pixels from home).
    Detent(i32),
}

/// The part of slider `s` (geometry `g`) at `(t, c)`.
pub fn hit_test(s: &SliderState, g: &Geometry, (t, c): (i32, i32)) -> Option<Hit> {
    let inside = |(t0, c0): (i32, i32), tl: i32, cl: i32| t >= t0 && t < t0 + tl && c >= c0 && c < c0 + cl;
    for dir in [Dir::Low, Dir::High] {
        if g.button(dir).is_some_and(|b| inside(b, BUTTON_SIZE, BUTTON_SIZE)) {
            return Some(Hit::Button(dir));
        }
    }
    if inside(g.arm_at(s.arm), g.arm_len, g.arm_b) {
        return Some(Hit::Arm);
    }
    let dc = g.detent_c();
    if c >= dc && c < dc + DETENT_MARK_LEN
        && let Some(&(_, px)) = s.detents.iter().find(|(_, px)| (g.mark_t(*px) - t).abs() <= DETENT_HIT)
    {
        return Some(Hit::Detent(px));
    }
    let body_c = g.mid_c - g.arm_b / 2;
    if t >= g.shaft_t && t < g.shaft_t + g.shaft_len && c >= body_c && c < body_c + g.arm_b {
        return Some(Hit::Shaft(if t < g.arm_t(s.arm) { Dir::Low } else { Dir::High }));
    }
    None
}

/// The arm position one increment from `px` towards `dir`, if there is one.
pub fn step(g: &Geometry, px: i32, dir: Dir) -> Option<i32> {
    g.next_increment(px, g.away_from_home(dir))
}

/// The detent nearest `px` towards `dir`, if there is one.
pub fn next_detent(s: &SliderState, g: &Geometry, px: i32, dir: Dir) -> Option<i32> {
    let away = g.away_from_home(dir);
    s.detents.iter().map(|&(_, d)| d.clamp(0, g.range))
        .filter(|&d| if away { d > px } else { d < px })
        .min_by_key(|&d| (d - px).abs())
}

/// `MRFROM2SHORT(lo, hi)`.
fn two_shorts(lo: i32, hi: i32) -> u32 {
    (lo as u16 as u32) | ((hi as u16 as u32) << 16)
}

/// Signed position of a mouse message's mp1.
fn mouse_pos(mp1: u32) -> (i32, i32) {
    ((mp1 & 0xFFFF) as i16 as i32, (mp1 >> 16) as i16 as i32)
}

impl WindowManager {
    fn slider_mut(&mut self, hwnd: u32) -> Option<&mut SliderState> {
        self.get_window_mut(hwnd)?.slider.as_deref_mut()
    }

    /// Give a new slider `hwnd` its state from `SLDCDATA` bytes `ctl`.
    pub fn build_slider(&mut self, hwnd: u32, ctl: &[u8]) {
        let Some(w) = self.get_window_mut(hwnd) else { return };
        if w.class_name != CLASS_SLIDER || w.slider.is_some() {
            return;
        }
        w.slider = Some(Box::new(SliderState::new(parse_sldcdata(ctl), w.style)));
    }
}

impl Loader {
    /// Style, size and a copy of the state of slider `hwnd`.
    fn slider_info(&self, hwnd: u32) -> Option<(u32, i32, i32, SliderState)> {
        let wm = self.shared.window_mgr.lock_or_recover();
        let w = wm.get_window(hwnd)?;
        Some((w.style, w.cx, w.cy, w.slider.as_deref()?.clone()))
    }

    fn update_slider<R>(&self, hwnd: u32, f: impl FnOnce(&mut SliderState) -> R) -> Option<R> {
        self.shared.window_mgr.lock_or_recover().slider_mut(hwnd).map(f)
    }

    /// Move the arm of `hwnd` to `px` (pulled into the range); the owner is
    /// told `code` (`SLN_CHANGE` / `SLN_SLIDERTRACK`) when it moved.
    fn slider_move_to(&self, hwnd: u32, px: i32, code: u32) -> bool {
        let Some((style, cx, cy, s)) = self.slider_info(hwnd) else { return false };
        let px = px.clamp(0, Geometry::new(&s, style, cx, cy).range);
        if px == s.arm {
            return false;
        }
        self.update_slider(hwnd, |s| s.arm = px);
        self.repaint_control(hwnd);
        self.shared.window_mgr.lock_or_recover().notify_owner(hwnd, code, px as u32);
        true
    }

    /// The text a message brings a part of control `hwnd` at `p`: empty for
    /// NULL, `None` for an address the program does not have and for a text
    /// longer than [`MAX_PART_TEXT`], which is refused, not cut.
    pub(super) fn part_text(&self, hwnd: u32, p: GuestPtr) -> Option<String> {
        self.given_text(p, self.window_codepage(hwnd)).filter(|t| t.len() <= MAX_PART_TEXT)
    }

    /// The slider was `old` in size: without a spacing its range is another
    /// now, and the arm and the detents keep their part of it, also through
    /// a size that leaves no range.
    fn slider_sized(&self, hwnd: u32, old: (i32, i32)) {
        let Some((style, cx, cy, s)) = self.slider_info(hwnd) else { return };
        let (before, now) = (Geometry::new(&s, style, old.0, old.1), Geometry::new(&s, style, cx, cy));
        if before.range == now.range { return; }
        self.update_slider(hwnd, |s| {
            let waiting = s.waiting.take();
            let Some(places) = (if before.range == 0 { waiting } else { Some(Waiting::of(s, &before)) }) else { return };
            places.put_back(s, &now);
            if now.range == 0 { s.waiting = Some(places); }
        });
    }

    /// The `SLM_*` messages and the slider's input. `None` for messages
    /// left to the generic handling.
    pub(super) fn slider_message(&self, hwnd: u32, msg: u32, mp1: u32, mp2: u32) -> Option<ApiResult> {
        // The pointer passing over: nothing to look at the scales for.
        if msg == WM_MOUSEMOVE && self.shared.window_mgr.lock_or_recover().pressed_control != hwnd {
            return Some(ApiResult::Normal(0));
        }
        let (style, cx, cy, s) = self.slider_info(hwnd)?;
        let g = Geometry::new(&s, style, cx, cy);
        let ok = |b: bool| ApiResult::Normal(b as u32);
        // A refused message: its answer, with the error for WinGetLastError.
        let fail = |code: u32, answer: i32| { self.message_error(code); ApiResult::Normal(answer as u32) };
        const BAD: (u32, i32) = (PMERR_INVALID_PARAMETERS, SLDERR_INVALID_PARAMETERS);
        const RANGE: u32 = PMERR_PARAMETER_OUT_OF_RANGE;
        const FULL: u32 = PMERR_HEAP_MAX_SIZE_REACHED;
        let lo = mp1 & 0xFFFF;
        let hi = mp1 >> 16;
        Some(match msg {
            WM_BUTTON1DOWN | WM_BUTTON1DBLCLK => ok(self.slider_press(hwnd, style, &s, &g, mouse_pos(mp1))),
            WM_MOUSEMOVE => ok(self.slider_drag(hwnd, &s, &g, mouse_pos(mp1))),
            WM_BUTTON1UP => ok(self.slider_release(hwnd, style, &g)),
            // Button 2 moves the arm to the pointer and drags it from there.
            WM_BUTTON2DOWN | WM_BUTTON2DBLCLK => ok(self.slider_press2(hwnd, style, &s, &g, mouse_pos(mp1))),
            WM_BUTTON2UP => {
                let held = {
                    let mut wm = self.shared.window_mgr.lock_or_recover();
                    let held = wm.capture.hwnd() == hwnd && wm.pressed_control == hwnd;
                    if held { wm.set_capture(0); }
                    held
                };
                ok(held && self.slider_release(hwnd, style, &g))
            }
            WM_TIMER if mp1 == TID_SCROLL => ok(self.slider_repeat(hwnd, &s, &g)),
            WM_CHAR => ok(self.slider_char(hwnd, style, &s, &g, mp1, mp2)),
            WM_SIZE => {
                self.slider_sized(hwnd, ((mp1 & 0xFFFF) as i32, (mp1 >> 16) as i32));
                return None;
            }
            SLM_QUERYSLIDERINFO => ApiResult::Normal(match lo {
                SMA_SHAFTDIMENSIONS => two_shorts(g.shaft_len, g.shaft_b),
                SMA_SHAFTPOSITION => {
                    let (x, y, _, _) = g.rect(g.shaft_t, g.shaft_len, g.shaft_c, g.shaft_b);
                    two_shorts(x, y)
                }
                SMA_SLIDERARMDIMENSIONS => two_shorts(g.arm_len, g.arm_b),
                SMA_SLIDERARMPOSITION if hi == SMA_INCREMENTVALUE => match s.waiting {
                    Some(Waiting { arm: ShaftPlace::Increment(i), .. }) if g.range == 0 => i as u32,
                    _ => g.nearest_increment(s.arm) as u32,
                },
                SMA_SLIDERARMPOSITION if hi == SMA_RANGEVALUE => two_shorts(s.arm, g.range),
                _ => return Some(fail(BAD.0, BAD.1)),
            }),
            SLM_SETSLIDERINFO => {
                let set = match lo {
                    SMA_SHAFTDIMENSIONS => {
                        let b = mp2 & 0xFFFF;
                        (1..=MAX_PART_DIM).contains(&b)
                            && self.update_slider(hwnd, |s| s.shaft_breadth = b as i32).is_some()
                    }
                    SMA_SHAFTPOSITION => self.update_slider(hwnd, |s| {
                        s.shaft_pos = Some(((mp2 & 0xFFFF) as i16 as i32, (mp2 >> 16) as i16 as i32));
                    }).is_some(),
                    SMA_SLIDERARMDIMENSIONS => {
                        let (l, b) = (mp2 & 0xFFFF, mp2 >> 16);
                        (1..=MAX_PART_DIM).contains(&l) && (1..=MAX_PART_DIM).contains(&b)
                            && self.update_slider(hwnd, |s| s.arm_size = Some((l as i32, b as i32))).is_some()
                    }
                    SMA_SLIDERARMPOSITION if hi != SMA_INCREMENTVALUE && hi != SMA_RANGEVALUE => return Some(fail(BAD.0, 0)),
                    SMA_SLIDERARMPOSITION => {
                        let v = (mp2 & 0xFFFF) as i32;
                        let px = if hi == SMA_INCREMENTVALUE {
                            (v < g.increments).then(|| g.increment_px(v))
                        } else {
                            (v <= g.range).then_some(v)
                        };
                        let Some(px) = px else { return Some(fail(RANGE, 0)) };
                        // Without a length to be at, the value waits for one.
                        if g.range == 0 && hi == SMA_INCREMENTVALUE {
                            self.update_slider(hwnd, |s| {
                                let detents = s.waiting.take().map(|w| w.detents).unwrap_or_default();
                                s.waiting = Some(Waiting { arm: ShaftPlace::Increment(v), detents });
                            });
                        }
                        self.slider_move_to(hwnd, px, SLN_CHANGE);
                        return Some(ok(true));
                    }
                    _ => return Some(fail(BAD.0, 0)),
                };
                if !set { return Some(fail(RANGE, 0)); }
                self.repaint_control(hwnd);
                ok(true)
            }
            // mp1 = MPFROM2SHORT(tick or SMA_SETALLTICKS, length).
            SLM_SETTICKSIZE => {
                if hi > MAX_PART_DIM { return Some(fail(RANGE, 0)); }
                let len = hi as u16;
                let set = self.update_slider(hwnd, |s| {
                    if lo == SMA_SETALLTICKS {
                        s.ticks.iter_mut().for_each(|t| *t = len);
                        true
                    } else if let Some(t) = s.ticks.get_mut(lo as usize) {
                        *t = len;
                        true
                    } else {
                        false
                    }
                }).unwrap_or(false);
                if !set { return Some(fail(RANGE, 0)); }
                self.repaint_control(hwnd);
                ok(true)
            }
            SLM_QUERYTICKSIZE => match s.ticks.get(lo as usize) {
                Some(&t) => ApiResult::Normal(t as u32),
                None => fail(RANGE, SLDERR_INVALID_PARAMETERS),
            },
            SLM_QUERYTICKPOS => {
                // "If NULL is returned in either parameter, an error occurred."
                if lo as i32 >= g.increments {
                    return Some(fail(RANGE, 0));
                }
                let (base, _) = g.tick_base();
                let (x, y) = g.point(g.mark_t(g.increment_px(lo as i32)), base);
                ApiResult::Normal(two_shorts(x, y))
            }
            // mp1 = tick, mp2 = PSZ (NULL clears the text).
            SLM_SETSCALETEXT => {
                if lo as i32 >= g.increments {
                    return Some(fail(RANGE, 0));
                }
                let Some(text) = self.part_text(hwnd, super::we_exec::message_pointer(2, mp2)) else { return Some(fail(FULL, 0)) };
                self.update_slider(hwnd, |s| if let Some(t) = s.texts.get_mut(lo as usize) { *t = text });
                self.repaint_control(hwnd);
                ok(true)
            }
            // mp1 = MPFROM2SHORT(tick, buffer length), mp2 = buffer.
            SLM_QUERYSCALETEXT => {
                let Some(text) = s.texts.get(lo as usize) else { return Some(fail(RANGE, BAD.1)) };
                let cp = self.window_codepage(hwnd);
                let bytes = super::codepage::cp_encode(text, cp);
                // The buffer where the program has it; the whole length
                // for none (as `copy_text_out`).
                let buf = super::we_exec::message_pointer(2, mp2);
                if hi == 0 || buf.is_null() { return Some(ApiResult::Normal(bytes.len() as u32)); }
                match self.write_text_out(buf, hi as usize, &bytes, cp) {
                    Some(n) => ApiResult::Normal(n),
                    None => fail(BAD.0, BAD.1),
                }
            }
            // mp1 = pixels from home; returns the new detent's id (0: none).
            SLM_ADDDETENT => {
                let px = lo as i32;
                if px > g.range { return Some(fail(RANGE, 0)); }
                if s.detents.len() >= MAX_DETENTS { return Some(fail(FULL, 0)); }
                let id = self.update_slider(hwnd, |s| {
                    let id = s.next_detent;
                    s.next_detent = s.next_detent.wrapping_add(1).max(1);
                    s.detents.push((id, px));
                    id
                }).unwrap_or(0);
                self.repaint_control(hwnd);
                ApiResult::Normal(id)
            }
            SLM_REMOVEDETENT => {
                let removed = self.update_slider(hwnd, |s| {
                    let n = s.detents.len();
                    s.detents.retain(|&(id, _)| id != mp1);
                    s.detents.len() != n
                }).unwrap_or(false);
                if !removed { return Some(fail(BAD.0, 0)); }
                self.repaint_control(hwnd);
                ok(true)
            }
            // MRFROM2SHORT(pixels from home, scale it is on).
            SLM_QUERYDETENTPOS => match s.detents.iter().find(|&&(id, _)| id == mp1) {
                Some(&(_, px)) => {
                    let scale = if primary_index(style) == 0 { SMA_SCALE1 } else { SMA_SCALE2 };
                    ApiResult::Normal(two_shorts(px, scale as i32))
                }
                None => fail(BAD.0, BAD.1),
            },
            _ => return None,
        })
    }

    /// Copy `bytes` and a NUL into the guest buffer `buf` of `len` bytes
    /// (cut to fit); returns the bytes copied, or the whole length when
    /// `len` is 0 (the size to allocate, NUL left out).
    pub(super) fn copy_text_out(&self, bytes: &[u8], buf: u32, len: usize) -> u32 {
        if len == 0 || buf == 0 {
            return bytes.len() as u32;
        }
        let n = bytes.len().min(len - 1);
        let mut out = bytes[..n].to_vec();
        out.push(0);
        if self.guest_write_bytes(buf, &out).is_none() {
            return 0;
        }
        n as u32
    }

    /// Answer a text query whose structure (`VSTEXT`, `BOOKTEXT`: a
    /// buffer's pointer, then its length) is message parameter `k`, `low`:
    /// read at the program's width, a WE program's with an 8-byte pointer
    /// and its length after it, the structure and its buffer each where
    /// the program has them. The bytes copied, or the whole length for a
    /// buffer of no bytes; `None` when the structure cannot be read.
    pub(super) fn text_query_out(&self, (bytes, cp): (&[u8], u32), k: usize, low: u32) -> Option<u32> {
        let at = super::we_exec::message_pointer(k, low);
        let (buf, len) = if self.is_we() {
            let wide = self.read_at::<u64>(at)?;
            let len = self.u32_at(at, TEXT_QUERY_LEN_WE)?;
            (self.we_lower(wide).map_or(GuestPtr::wide(wide), GuestPtr::narrow), len)
        } else {
            (GuestPtr::narrow(self.u32_at(at, 0)?), self.u32_at(at, TEXT_QUERY_LEN)?)
        };
        if len == 0 || buf.is_null() { return Some(bytes.len() as u32); }
        Some(self.write_text_out(buf, len as usize, bytes, cp).unwrap_or(0))
    }

    /// Button 1 pressed at `at` (slider coordinates).
    fn slider_press(&self, hwnd: u32, style: u32, s: &SliderState, g: &Geometry, at: (i32, i32)) -> bool {
        if style & (WS_DISABLED | SLS_READONLY) != 0 {
            return false;
        }
        self.set_focus_window(hwnd);
        let (t, c) = g.along(at);
        let Some(hit) = hit_test(s, g, (t, c)) else { return true };
        let held = match hit {
            Hit::Arm => Held::Arm { grab: t - g.arm_t(s.arm), start: s.arm },
            Hit::Shaft(dir) => Held::Shaft(dir),
            Hit::Button(dir) => Held::Button { dir, over: true },
            Hit::Detent(px) => {
                self.slider_move_to(hwnd, px, SLN_CHANGE);
                return true;
            }
        };
        {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            wm.pressed_control = hwnd;
            wm.drag_pointer = at;
            if let Some(s) = wm.slider_mut(hwnd) {
                s.held = Some(held);
            }
        }
        match held {
            Held::Shaft(dir) | Held::Button { dir, .. } => {
                if let Some(px) = step(g, s.arm, dir) {
                    self.slider_move_to(hwnd, px, SLN_CHANGE);
                }
                self.repaint_control(hwnd);
            }
            Held::Arm { .. } => {}
        }
        true
    }

    /// Button 2 pressed at `at`: the arm's middle jumps to the pointer
    /// (`SLN_SLIDERTRACK`) and follows it until button 2 is released; the
    /// slider holds the pointer meanwhile. TODO(unverified): PM's user
    /// guides describe the button-2 drag only loosely; that the arm jumps
    /// at once is Warpine's choice.
    fn slider_press2(&self, hwnd: u32, style: u32, s: &SliderState, g: &Geometry, at: (i32, i32)) -> bool {
        if style & (WS_DISABLED | SLS_READONLY) != 0 {
            return false;
        }
        self.set_focus_window(hwnd);
        let (t, _) = g.along(at);
        {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            wm.pressed_control = hwnd;
            wm.set_capture(hwnd);
            wm.drag_pointer = at;
            if let Some(sl) = wm.slider_mut(hwnd) {
                sl.held = Some(Held::Arm { grab: 0, start: s.arm });
            }
        }
        self.slider_move_to(hwnd, g.px_at(t), SLN_SLIDERTRACK);
        true
    }

    /// The pointer moved while button 1 holds a part of the slider.
    fn slider_drag(&self, hwnd: u32, s: &SliderState, g: &Geometry, at: (i32, i32)) -> bool {
        {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            if wm.pressed_control != hwnd {
                return false;
            }
            wm.drag_pointer = at;
        }
        let (t, c) = g.along(at);
        match s.held {
            Some(Held::Arm { grab, .. }) => {
                self.slider_move_to(hwnd, g.px_at(t - grab), SLN_SLIDERTRACK);
            }
            Some(Held::Button { dir, over }) => {
                let now = hit_test(s, g, (t, c)) == Some(Hit::Button(dir));
                if now != over {
                    self.update_slider(hwnd, |s| s.held = Some(Held::Button { dir, over: now }));
                    self.repaint_control(hwnd);
                }
            }
            _ => {}
        }
        true
    }

    /// Button 1 released: a dragged arm snaps (`SLS_SNAPTOINCREMENT`) and
    /// the owner is told `SLN_CHANGE` if it moved.
    fn slider_release(&self, hwnd: u32, style: u32, g: &Geometry) -> bool {
        let (held, arm) = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            if wm.pressed_control == hwnd {
                wm.pressed_control = 0;
            }
            let Some(s) = wm.slider_mut(hwnd) else { return false };
            (s.held.take(), s.arm)
        };
        match held {
            Some(Held::Arm { start, .. }) => {
                let end = if style & SLS_SNAPTOINCREMENT != 0 {
                    g.increment_px(g.nearest_increment(arm))
                } else {
                    arm
                };
                if end != arm {
                    self.update_slider(hwnd, |s| s.arm = end);
                }
                self.repaint_control(hwnd);
                if end != start {
                    self.shared.window_mgr.lock_or_recover().notify_owner(hwnd, SLN_CHANGE, end as u32);
                }
                true
            }
            Some(_) => {
                self.repaint_control(hwnd);
                true
            }
            None => false,
        }
    }

    /// `WM_TIMER(TID_SCROLL)` while a button or the shaft is held: one more
    /// increment while the pointer stays on the button / beyond the arm.
    fn slider_repeat(&self, hwnd: u32, s: &SliderState, g: &Geometry) -> bool {
        let at = {
            let wm = self.shared.window_mgr.lock_or_recover();
            if wm.pressed_control != hwnd {
                return false;
            }
            wm.drag_pointer
        };
        let (t, c) = g.along(at);
        let dir = match s.held {
            Some(Held::Button { dir, .. }) if hit_test(s, g, (t, c)) == Some(Hit::Button(dir)) => dir,
            Some(Held::Shaft(dir)) if hit_test(s, g, (t, c)) == Some(Hit::Shaft(dir)) => dir,
            _ => return false,
        };
        match step(g, s.arm, dir) {
            Some(px) => self.slider_move_to(hwnd, px, SLN_CHANGE),
            None => false,
        }
    }

    /// A key for the slider: arrows along its axis step (Shift: to the next
    /// detent), Home / End go to the ends; other keys go to the owner.
    fn slider_char(&self, hwnd: u32, style: u32, s: &SliderState, g: &Geometry, mp1: u32, mp2: u32) -> bool {
        let fs = mp1 & 0xFFFF;
        let vk = if fs & KC_VIRTUALKEY != 0 { mp2 >> WM_CHAR_VKEY_SHIFT } else { 0 };
        let plain = fs & (KC_CTRL | KC_ALT) == 0;
        let dir = match (vk, g.vertical) {
            (VK_LEFT, false) | (VK_DOWN, true) => Some(Dir::Low),
            (VK_RIGHT, false) | (VK_UP, true) => Some(Dir::High),
            _ => None,
        };
        let usable = style & (WS_DISABLED | SLS_READONLY) == 0;
        let handled = plain && usable && (dir.is_some() || vk == VK_HOME || vk == VK_END);
        if !handled {
            let owner = self.shared.window_mgr.lock_or_recover().notify_target(hwnd);
            if owner != 0 && owner != hwnd {
                self.post_control_message(owner, WM_CHAR, mp1, mp2);
            }
            return false;
        }
        if fs & KC_KEYUP != 0 {
            return true;
        }
        let target = match dir {
            Some(dir) if fs & KC_SHIFT != 0 => next_detent(s, g, s.arm, dir),
            Some(dir) => step(g, s.arm, dir),
            None if vk == VK_HOME => Some(0),
            None => Some(g.range),
        };
        if let Some(px) = target {
            self.slider_move_to(hwnd, px, SLN_CHANGE);
        }
        true
    }

    /// The rectangle of owner-drawn part `part` (`SDA_*`) of slider `hwnd`
    /// in its own coordinates, right and top exclusive.
    pub(super) fn slider_part_rect(&self, hwnd: u32, part: u32) -> Option<(i32, i32, i32, i32)> {
        let (style, cx, cy, s) = self.slider_info(hwnd)?;
        let g = Geometry::new(&s, style, cx, cy);
        let (x, y, w, h) = match part {
            SDA_BACKGROUND => (0, 0, cx, cy),
            SDA_SLIDERSHAFT => g.rect(g.shaft_t, g.shaft_len, g.shaft_c, g.shaft_b),
            SDA_RIBBONSTRIP => {
                let (t0, t1) = ribbon_span(&g, s.arm);
                g.rect(t0, t1 - t0, g.shaft_c, g.shaft_b)
            }
            SDA_SLIDERARM => {
                let (t, c) = g.arm_at(s.arm);
                g.rect(t, g.arm_len, c, g.arm_b)
            }
            _ => return None,
        };
        Some((x, y, x + w, y + h))
    }

    /// WC_SLIDER: background, scale, buttons, shaft, ribbon strip and arm;
    /// an owner-drawn slider then asks its owner for each part.
    pub(super) fn paint_slider(&self, p: &Painter, hwnd: u32, rect: (i32, i32, i32, i32)) {
        let Some(style) = self.shared.window_mgr.lock_or_recover().get_window(hwnd).map(|w| w.style) else { return };
        for part in [SDA_BACKGROUND, SDA_SLIDERSHAFT, SDA_RIBBONSTRIP, SDA_SLIDERARM] {
            self.paint_slider_part(p, hwnd, rect, part);
        }
        if style & SLS_OWNERDRAW != 0 {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let parts: &[u32] = if style & SLS_RIBBONSTRIP != 0 {
                &[SDA_BACKGROUND, SDA_SLIDERSHAFT, SDA_RIBBONSTRIP, SDA_SLIDERARM]
            } else {
                &[SDA_BACKGROUND, SDA_SLIDERSHAFT, SDA_SLIDERARM]
            };
            for &part in parts {
                wm.queue_owner_call(super::pm_owner::OwnerCall {
                    control: hwnd, kind: super::pm_owner::OwnerCallKind::SliderPart { part },
                });
            }
        }
    }

    /// Paint part `part` (`SDA_*`) of slider `hwnd` at `(x, y, cx, cy)`;
    /// the background includes the scale, detents and buttons.
    pub(super) fn paint_slider_part(&self, p: &Painter, hwnd: u32, (x, y, _, _): (i32, i32, i32, i32), part: u32) {
        let Some((style, cx, cy, s)) = self.slider_info(hwnd) else { return };
        let (focused, colors) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            (wm.focus_hwnd() == hwnd, SliderColors::of(&wm, hwnd))
        };
        let g = Geometry::new(&s, style, cx, cy);
        // A rectangle of the slider, as inclusive corners in the surface.
        let fill = |(rx, ry, w, h): (i32, i32, i32, i32), color: u32| if w > 0 && h > 0 {
            p.fill((x + rx, y + ry, x + rx + w - 1, y + ry + h - 1), color);
        };
        let boxed = |(rx, ry, w, h): (i32, i32, i32, i32), color: u32, sunken: bool| if w > 0 && h > 0 {
            super::edged_box(p, (x + rx, y + ry, w - 1, h - 1), color, colors.edges, sunken);
        };
        match part {
            SDA_BACKGROUND => {
                if cx > 0 && cy > 0 {
                    self.fill_background(p, hwnd, (x, y, x + cx - 1, y + cy - 1), self.control_background(hwnd), false);
                }
                self.paint_slider_decorations(p, hwnd, (x, y), &s, &g, style);
            }
            SDA_SLIDERSHAFT => {
                let r = g.rect(g.shaft_t, g.shaft_len, g.shaft_c, g.shaft_b);
                boxed(r, p.field_color(), true);
            }
            SDA_RIBBONSTRIP if style & SLS_RIBBONSTRIP != 0 => {
                let (t0, t1) = ribbon_span(&g, s.arm);
                // Inside the shaft's outline.
                fill(g.rect(t0 + 1, t1 - t0 - 2, g.shaft_c + 1, g.shaft_b - 2), colors.ribbon);
            }
            SDA_SLIDERARM => {
                let (t, c) = g.arm_at(s.arm);
                let face = if matches!(s.held, Some(Held::Arm { .. })) { CONTROL_PRESSED_COLOR } else { p.face_color() };
                boxed(g.rect(t, g.arm_len, c, g.arm_b), face, false);
                if focused {
                    let (mt, mc) = (t + (g.arm_len - FOCUS_MARK) / 2, g.mid_c - FOCUS_MARK / 2);
                    fill(g.rect(mt, FOCUS_MARK, mc, FOCUS_MARK), colors.focus);
                }
            }
            _ => {}
        }
    }

    /// The parts drawn with the background: ticks and texts of the primary
    /// scale, detent marks and the buttons.
    #[allow(clippy::too_many_arguments)]
    fn paint_slider_decorations(&self, p: &Painter, hwnd: u32, (x, y): (i32, i32), s: &SliderState,
                                g: &Geometry, style: u32) {
        let fill = |(rx, ry, w, h): (i32, i32, i32, i32), color: u32| if w > 0 && h > 0 {
            p.fill((x + rx, y + ry, x + rx + w - 1, y + ry + h - 1), color);
        };
        let colors = SliderColors::of(&self.shared.window_mgr.lock_or_recover(), hwnd);
        let (base, sign) = g.tick_base();
        for i in 0..g.increments {
            let mt = g.mark_t(g.increment_px(i));
            let len = s.ticks.get(i as usize).copied().unwrap_or(0) as i32;
            if len > 0 {
                let c0 = if sign > 0 { base } else { base - len + 1 };
                fill(g.rect(mt, 1, c0, len), colors.ticks);
                // An etched tick: its light edge beside it.
                if let Some(light) = colors.ticks_light {
                    fill(g.rect(mt + 1, 1, c0, len), light);
                }
            }
            let Some(text) = s.texts.get(i as usize).filter(|t| !t.is_empty()) else { continue };
            let w = font::text_width(text, p.font());
            let out = base + sign * (len + TEXT_GAP);
            let (tx, ty) = match (g.vertical, sign > 0) {
                (false, true) => (mt - w / 2, out),
                (false, false) => (mt - w / 2, out - CONTROL_LINE_H + 1),
                (true, true) => (out, mt - CONTROL_LINE_H / 2),
                (true, false) => (out - w + 1, mt - CONTROL_LINE_H / 2),
            };
            control_text(p, x + tx, y + ty, text);
        }
        let dc = g.detent_c();
        for &(_, px) in s.detents.iter().filter(|_| style & SLS_READONLY == 0) {
            fill(g.rect(g.mark_t(px) - 1, 3, dc, DETENT_MARK_LEN), colors.detents);
        }
        let held = s.held;
        let glyph = if style & WS_DISABLED != 0 { p.disabled_fg } else { colors.arrow };
        for dir in [Dir::Low, Dir::High] {
            let Some((t, c)) = g.button(dir) else { continue };
            let pressed = held == Some(Held::Button { dir, over: true });
            let (bx, by, bw, bh) = g.rect(t, BUTTON_SIZE, c, BUTTON_SIZE);
            super::raised_box_edged(p, (x + bx, y + by, bw - 1, bh - 1), colors.button.unwrap_or_else(|| p.face_color()),
                                    pressed, colors.button_edges);
            super::pm_scrollbar::draw_arrow(p, (x + bx, y + by, bw, bh), g.vertical,
                                            // The low button points to the low end: left / down.
                                            (dir == Dir::Low) != g.vertical, glyph);
        }
    }

    /// The owner drew (`drawn`) or left (`!drawn`) part `part` of slider
    /// `hwnd`: the slider draws a part left to it, and after a background
    /// the owner drew, the scale, detents and buttons over it again.
    pub(super) fn slider_owner_done(&self, hwnd: u32, part: u32, drawn: bool) {
        let (frame, rect) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            (wm.find_frame_for_hwnd(hwnd), wm.get_abs_rect_in_frame(hwnd))
        };
        let p = Painter::new(self, frame, hwnd).clipped_to(rect);
        if !drawn {
            self.paint_slider_part(&p, hwnd, rect, part);
        } else if part == SDA_BACKGROUND
            && let Some((style, cx, cy, s)) = self.slider_info(hwnd)
        {
            let g = Geometry::new(&s, style, cx, cy);
            self.paint_slider_decorations(&p, hwnd, (rect.0, rect.1), &s, &g, style);
        }
    }
}

/// A slider's colours from presentation parameters (inherited), after the
/// PM Guide's slider table, over Warpine's defaults: the dark tick marks
/// (`PP_BORDER2DARKCOLOR`), the detents (`PP_FOREGROUNDCOLOR`, which also
/// draws the scale's text), the ribbon strip (`PP_HILITEBACKGROUNDCOLOR`),
/// the arm's focus mark (`PP_BORDERCOLOR`), the buttons' face
/// (`PP_BUTTONBACKGROUNDCOLOR`) and their arrows (`PP_ARROWCOLOR`).
struct SliderColors {
    ticks: u32,
    /// The light edge beside each tick (`PP_BORDER2LIGHTCOLOR`), if set.
    ticks_light: Option<u32>,
    /// The shaft's and arm's 3D edges, if set.
    edges: (Option<u32>, Option<u32>),
    /// The buttons' edges, if set.
    button_edges: (Option<u32>, Option<u32>),
    detents: u32,
    ribbon: u32,
    focus: u32,
    button: Option<u32>,
    arrow: u32,
}

impl SliderColors {
    fn of(wm: &WindowManager, hwnd: u32) -> SliderColors {
        use super::pm_presparam::*;
        SliderColors {
            ticks: wm.pres_color_or(hwnd, PP_BORDER2DARKCOLOR, CONTROL_TEXT_COLOR),
            ticks_light: wm.pres_color(hwnd, PP_BORDER2LIGHTCOLOR, false),
            edges: (wm.pres_color(hwnd, PP_BORDERLIGHTCOLOR, false), wm.pres_color(hwnd, PP_BORDERDARKCOLOR, false)),
            button_edges: (wm.pres_color(hwnd, PP_BUTTONBORDERLIGHTCOLOR, false),
                           wm.pres_color(hwnd, PP_BUTTONBORDERDARKCOLOR, false)),
            detents: wm.pres_color_or(hwnd, PP_FOREGROUNDCOLOR, CONTROL_BORDER_COLOR),
            ribbon: wm.pres_color_or(hwnd, PP_HILITEBACKGROUNDCOLOR, RIBBON_COLOR),
            focus: wm.pres_color_or(hwnd, PP_BORDERCOLOR, CONTROL_TEXT_COLOR),
            button: wm.pres_color(hwnd, PP_BUTTONBACKGROUNDCOLOR, false),
            arrow: wm.pres_color_or(hwnd, PP_ARROWCOLOR, CONTROL_TEXT_COLOR),
        }
    }
}

/// Along, the ribbon strip from the home end of the shaft to the middle of
/// the arm at `px`: `(start, end)`.
fn ribbon_span(g: &Geometry, px: i32) -> (i32, i32) {
    let mid = g.mark_t(px);
    if g.home_high { (mid, g.shaft_t + g.shaft_len) } else { (g.shaft_t, mid) }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Loader {
        /// What `send` answers as a call of the first thread, and the
        /// `PMERR_*` it left (0: none).
        pub(crate) fn message_failure(&self, send: impl FnOnce() -> u32) -> (u32, u32) {
            use crate::loader::{interrupt, threads};
            self.shared.pm_errors.take(threads::MAIN_VCPU_ID);
            interrupt::begin_call(threads::MAIN_TID, false);
            let answer = send();
            interrupt::begin_call(0, false);
            (answer, self.shared.pm_errors.take(threads::MAIN_VCPU_ID) & 0xFFFF)
        }
    }

    use super::super::{CONTROL_FACE_COLOR, CONTROL_FIELD_COLOR};
    use crate::loader::pm_types::OS2Message;

    fn sldcdata(inc1: u16, sp1: u16, inc2: u16, sp2: u16) -> Vec<u8> {
        let mut v = (SLDCDATA_SIZE as u32).to_le_bytes().to_vec();
        for w in [inc1, sp1, inc2, sp2] {
            v.extend_from_slice(&w.to_le_bytes());
        }
        v
    }

    fn state(inc: u16, spacing: u16, style: u32) -> SliderState {
        SliderState::new(parse_sldcdata(&sldcdata(inc, spacing, 3, 0)), style)
    }

    #[test]
    fn sldcdata_is_parsed_and_bounded() {
        assert_eq!(parse_sldcdata(&sldcdata(6, 10, 3, 0)),
                   [Scale { increments: 6, spacing: 10 }, Scale { increments: 3, spacing: 0 }]);
        assert_eq!(parse_sldcdata(&sldcdata(60000, 1, 0, 0))[0].increments, MAX_INCREMENTS);
        // A short cbSize leaves out the fields past it; no data at all is zeroes.
        let mut short = sldcdata(6, 10, 3, 4);
        short[0] = 8;
        assert_eq!(parse_sldcdata(&short), [Scale { increments: 6, spacing: 10 }, Scale::default()]);
        assert_eq!(parse_sldcdata(&[]), [Scale::default(); 2]);
        assert_eq!(parse_sldcdata(&[0xFF, 0xFF, 0xFF, 0xFF, 5]), [Scale::default(); 2], "cbSize past the data");
        // The primary scale gives the ticks.
        assert_eq!(state(6, 10, 0).ticks.len(), 6);
        assert_eq!(state(6, 10, SLS_PRIMARYSCALE2).ticks.len(), 3);
    }

    #[test]
    fn fixed_spacing_sets_the_shaft_length() {
        let s = state(6, 20, 0);
        let g = Geometry::new(&s, 0, 300, 60);
        assert_eq!(g.range, 100);
        assert_eq!(g.shaft_len, 100 + DEFAULT_ARM_LENGTH);
        assert_eq!(g.shaft_t, EDGE_GAP);
        assert_eq!(g.mid_c, 30, "centred");
        assert_eq!((0..6).map(|i| g.increment_px(i)).collect::<Vec<_>>(), vec![0, 20, 40, 60, 80, 100]);
        assert_eq!(g.nearest_increment(29), 1);
        assert_eq!(g.nearest_increment(31), 2);
        assert_eq!(g.next_increment(20, true), Some(40));
        assert_eq!(g.next_increment(25, false), Some(20));
        assert_eq!(g.next_increment(100, true), None);
        assert_eq!(g.next_increment(0, false), None);
    }

    #[test]
    fn spacing_zero_fills_the_window() {
        let s = state(5, 0, 0);
        let g = Geometry::new(&s, 0, 204, 40);
        assert_eq!(g.range, 204 - 2 * EDGE_GAP - DEFAULT_ARM_LENGTH);
        assert_eq!(g.increment_px(4), g.range);
        assert_eq!(g.increment_px(2), (g.range + 1) / 2);
        // Buttons take room at their end.
        let gb = Geometry::new(&s, SLS_BUTTONSLEFT, 204, 40);
        assert_eq!(gb.range, g.range - 2 * BUTTON_SIZE - BUTTON_GAP);
        assert_eq!(gb.button(Dir::Low), Some((EDGE_GAP, 20 - BUTTON_SIZE / 2)));
        assert_eq!(gb.shaft_t, EDGE_GAP + 2 * BUTTON_SIZE + BUTTON_GAP);
        let both = Geometry::new(&s, SLS_BUTTONSLEFT | SLS_BUTTONSRIGHT, 204, 40);
        assert_eq!(both.buttons_t, None, "conflicting button styles: none");
        assert_eq!(Geometry::new(&s, SLS_BUTTONSRIGHT | SLS_READONLY, 204, 40).buttons_t, None);
        // A window too small leaves no range.
        assert_eq!(Geometry::new(&s, 0, 5, 40).range, 0);
    }

    #[test]
    fn hostile_spacing_is_bounded() {
        let s = state(MAX_INCREMENTS, 0xFFFF, 0);
        let g = Geometry::new(&s, 0, 100, 40);
        assert_eq!(g.range, MAX_RANGE);
        assert!(g.increment_px(MAX_INCREMENTS as i32 - 1) <= MAX_RANGE);
        assert_eq!(g.increment_px(100_000), g.increment_px(MAX_INCREMENTS as i32 - 1), "clamped");
    }

    #[test]
    fn home_and_orientation_map_positions() {
        let s = state(6, 20, 0);
        let g = Geometry::new(&s, SLS_HOMERIGHT, 300, 60);
        assert_eq!(g.arm_t(0), g.shaft_t + 100, "home at the right");
        assert_eq!(g.px_at(g.shaft_t), 100);
        assert!(g.away_from_home(Dir::Low));
        assert_eq!(step(&g, 40, Dir::Low), Some(60));
        let v = Geometry::new(&s, SLS_VERTICAL, 60, 300);
        assert_eq!(v.rect(5, 10, 20, 8), (20, 5, 8, 10));
        assert_eq!(v.along((7, 9)), (9, 7));
        assert_eq!(step(&v, 40, Dir::High), Some(60), "up moves away from a bottom home");
        // Placement across.
        assert_eq!(Geometry::new(&s, SLS_TOP, 300, 60).mid_c, 60 - (DEFAULT_ARM_BREADTH + 1) / 2);
        assert_eq!(Geometry::new(&s, SLS_BOTTOM, 300, 60).mid_c, DEFAULT_ARM_BREADTH / 2);
        // Scale 1 above, scale 2 below.
        assert_eq!(g.tick_base().1, 1);
        assert_eq!(Geometry::new(&s, SLS_PRIMARYSCALE2, 300, 60).tick_base().1, -1);
    }

    /// The styles with the value 0 are what a slider is without any other,
    /// and those of a vertical one have the values of a horizontal one's.
    #[test]
    fn a_vertical_sliders_styles_mirror_a_horizontal_ones() {
        const SLS_CENTER: u32 = 0;
        const SLS_HORIZONTAL: u32 = 0;
        const SLS_HOMELEFT: u32 = 0;
        const SLS_HOMEBOTTOM: u32 = 0;
        const SLS_PRIMARYSCALE1: u32 = 0;
        const SLS_HOMETOP: u32 = SLS_HOMERIGHT;
        const SLS_LEFT: u32 = SLS_BOTTOM;
        const SLS_RIGHT: u32 = SLS_TOP;
        const SLS_BUTTONSBOTTOM: u32 = SLS_BUTTONSLEFT;
        const SLS_BUTTONSTOP: u32 = SLS_BUTTONSRIGHT;
        let s = state(6, 20, 0);
        let across = |style: u32| Geometry::new(&s, SLS_HORIZONTAL | style, 300, 60);
        let up = |style: u32| Geometry::new(&s, SLS_VERTICAL | style, 60, 300);
        let half = DEFAULT_ARM_BREADTH / 2;
        for (at, flat, upright) in [(60 / 2, SLS_CENTER, SLS_CENTER), (half, SLS_BOTTOM, SLS_LEFT), (60 - (DEFAULT_ARM_BREADTH + 1) / 2, SLS_TOP, SLS_RIGHT)] {
            assert_eq!((across(flat).mid_c, up(upright).mid_c), (at, at));
        }
        for (flat, upright, far) in [(SLS_HOMELEFT, SLS_HOMEBOTTOM, false), (SLS_HOMERIGHT, SLS_HOMETOP, true)] {
            for g in [across(flat), up(upright)] { assert_eq!(g.arm_t(0) - g.shaft_t, if far { g.range } else { 0 }); }
        }
        for (flat, upright, first) in [(SLS_BUTTONSLEFT, SLS_BUTTONSBOTTOM, true), (SLS_BUTTONSRIGHT, SLS_BUTTONSTOP, false)] {
            for g in [across(flat), up(upright)] {
                assert_eq!(g.button(Dir::Low).unwrap().0 < g.shaft_t, first);
                assert!(g.button(Dir::Low).unwrap().0 < g.button(Dir::High).unwrap().0);
            }
        }
        for g in [across(SLS_PRIMARYSCALE1), up(SLS_PRIMARYSCALE1)] { assert_eq!(g.tick_base().1, 1); }
        for g in [across(SLS_PRIMARYSCALE2), up(SLS_PRIMARYSCALE2)] { assert_eq!(g.tick_base().1, -1); }
    }

    #[test]
    fn hits_arm_shaft_buttons_and_detents() {
        let mut s = state(6, 20, 0);
        s.arm = 40;
        s.detents.push((1, 80));
        let g = Geometry::new(&s, SLS_BUTTONSRIGHT, 300, 60);
        let arm_t = g.arm_t(40);
        assert_eq!(hit_test(&s, &g, (arm_t + 1, 30)), Some(Hit::Arm));
        assert_eq!(hit_test(&s, &g, (arm_t - 5, 30)), Some(Hit::Shaft(Dir::Low)));
        assert_eq!(hit_test(&s, &g, (arm_t + g.arm_len + 5, 30)), Some(Hit::Shaft(Dir::High)));
        let (bt, bc) = g.button(Dir::High).unwrap();
        assert_eq!(hit_test(&s, &g, (bt + 1, bc + 1)), Some(Hit::Button(Dir::High)));
        assert_eq!(hit_test(&s, &g, (bt - BUTTON_SIZE + 1, bc + 1)), Some(Hit::Button(Dir::Low)));
        assert_eq!(hit_test(&s, &g, (g.mark_t(80) + 2, g.detent_c() + 1)), Some(Hit::Detent(80)));
        assert_eq!(hit_test(&s, &g, (arm_t, 1)), None, "beside the slider");
        assert_eq!(next_detent(&s, &g, 40, Dir::High), Some(80));
        assert_eq!(next_detent(&s, &g, 40, Dir::Low), None);
    }

    // ── Messages ────────────────────────────────────────────────────────────

    struct Fx {
        loader: Loader,
        hmq: u32,
        client: u32,
        slider: u32,
    }

    const ID: u32 = 50;
    const BUF: u32 = 0x3000;

    /// A 300 × 60 slider (scale 1: 6 increments 20 pels apart) at (20, 20)
    /// in a client.
    fn fixture(style: u32) -> Fx {
        let loader = Loader::new_mock();
        let (hmq, client, slider) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(0, hmq);
            let frame = wm.create_window("App".into(), HWND_DESKTOP, hmq);
            let client = wm.create_window("App".into(), frame, hmq);
            wm.frame_to_client.insert(frame, client);
            for h in [frame, client] {
                let w = wm.get_window_mut(h).unwrap();
                (w.cx, w.cy, w.visible) = (400, 300, true);
            }
            let h = wm.create_window(CLASS_SLIDER.into(), client, hmq);
            let w = wm.get_window_mut(h).unwrap();
            (w.x, w.y, w.cx, w.cy, w.style, w.id, w.owner, w.visible) =
                (20, 20, 300, 60, WS_VISIBLE | style, ID, client, true);
            wm.build_slider(h, &sldcdata(6, 20, 3, 0));
            (hmq, client, h)
        };
        Fx { loader, hmq, client, slider }
    }

    impl Fx {
        fn send(&self, msg: u32, mp1: u32, mp2: u32) -> u32 {
            match self.loader.dispatch_builtin_control(self.slider, msg, mp1, mp2) {
                ApiResult::Normal(v) => v,
                other => panic!("unexpected {other:?}"),
            }
        }
        /// The WM_CONTROL notifications queued since the last call: (code, mp2).
        fn notes(&self) -> Vec<(u32, u32)> {
            let wm = self.loader.shared.window_mgr.lock_or_recover();
            let mq = wm.get_mq(self.hmq).unwrap();
            let msgs: Vec<OS2Message> = mq.lock_or_recover().messages.drain(..).collect();
            msgs.into_iter().filter(|m| m.msg == WM_CONTROL)
                .inspect(|m| assert_eq!((m.hwnd, m.mp1 & 0xFFFF), (self.client, ID)))
                .map(|m| (m.mp1 >> 16, m.mp2)).collect()
        }
        fn geometry(&self) -> Geometry {
            let (style, cx, cy, s) = self.loader.slider_info(self.slider).unwrap();
            Geometry::new(&s, style, cx, cy)
        }
        fn at(&self, t: i32, c: i32) -> u32 {
            let (x, y) = self.geometry().point(t, c);
            (x as u32 & 0xFFFF) | ((y as u32 & 0xFFFF) << 16)
        }
        fn key(&self, vk: u32, extra: u32) -> u32 {
            self.send(WM_CHAR, KC_VIRTUALKEY | extra, vk << WM_CHAR_VKEY_SHIFT)
        }
    }

    fn info(kind: u32, attr: u32) -> u32 {
        kind | (attr << 16)
    }

    #[test]
    fn slider_info_is_set_and_queried() {
        let f = fixture(0);
        assert_eq!(f.send(SLM_QUERYSLIDERINFO, info(SMA_SHAFTDIMENSIONS, 0), 0),
                   two_shorts(100 + DEFAULT_ARM_LENGTH, DEFAULT_SHAFT_BREADTH));
        assert_eq!(f.send(SLM_QUERYSLIDERINFO, info(SMA_SLIDERARMPOSITION, SMA_RANGEVALUE), 0), two_shorts(0, 100));
        assert_eq!(f.send(SLM_SETSLIDERINFO, info(SMA_SLIDERARMPOSITION, SMA_INCREMENTVALUE), 3), 1);
        assert_eq!(f.notes(), vec![(SLN_CHANGE, 60)]);
        assert_eq!(f.send(SLM_QUERYSLIDERINFO, info(SMA_SLIDERARMPOSITION, SMA_INCREMENTVALUE), 0), 3);
        assert_eq!(f.send(SLM_SETSLIDERINFO, info(SMA_SLIDERARMPOSITION, SMA_INCREMENTVALUE), 6), 0, "no 7th increment");
        assert_eq!(f.send(SLM_SETSLIDERINFO, info(SMA_SLIDERARMPOSITION, SMA_RANGEVALUE), 33), 1);
        assert_eq!(f.send(SLM_QUERYSLIDERINFO, info(SMA_SLIDERARMPOSITION, SMA_RANGEVALUE), 0), two_shorts(33, 100));
        assert_eq!(f.send(SLM_SETSLIDERINFO, info(SMA_SLIDERARMPOSITION, SMA_RANGEVALUE), 101), 0);
        assert_eq!(f.send(SLM_SETSLIDERINFO, info(SMA_SHAFTDIMENSIONS, 0), 12), 1);
        assert_eq!(f.send(SLM_QUERYSLIDERINFO, info(SMA_SHAFTDIMENSIONS, 0), 0) >> 16, 12);
        assert_eq!(f.send(SLM_SETSLIDERINFO, info(SMA_SHAFTDIMENSIONS, 0), 0), 0, "a zero breadth");
        assert_eq!(f.send(SLM_SETSLIDERINFO, info(SMA_SLIDERARMDIMENSIONS, 0), two_shorts(14, 30)), 1);
        assert_eq!(f.send(SLM_QUERYSLIDERINFO, info(SMA_SLIDERARMDIMENSIONS, 0), 0), two_shorts(14, 30));
        assert_eq!(f.send(SLM_SETSLIDERINFO, info(SMA_SLIDERARMDIMENSIONS, 0), two_shorts(14, 60000)), 0);
        assert_eq!(f.send(SLM_SETSLIDERINFO, info(SMA_SHAFTPOSITION, 0), two_shorts(10, 5)), 1);
        assert_eq!(f.send(SLM_QUERYSLIDERINFO, info(SMA_SHAFTPOSITION, 0), 0), two_shorts(10, 5));
        assert_eq!(f.send(SLM_QUERYSLIDERINFO, info(9, 0), 0), SLDERR_INVALID_PARAMETERS as u32);
    }

    /// Each refused message leaves the error its page names.
    #[test]
    fn a_refused_message_leaves_its_error() {
        let f = fixture(0);
        let far = 0xFFFF;
        let full = { let mut t = vec![b'x'; MAX_PART_TEXT + 1]; t.push(0); t };
        f.loader.guest_write_bytes(BUF, &full).unwrap();
        for (what, msg, mp1, mp2, answer, code) in [
            ("a detent past the range", SLM_ADDDETENT, 101, 0, 0, PMERR_PARAMETER_OUT_OF_RANGE),
            ("no detent", SLM_REMOVEDETENT, 9, 0, 0, PMERR_INVALID_PARAMETERS),
            ("no detent", SLM_QUERYDETENTPOS, 9, 0, SLDERR_INVALID_PARAMETERS, PMERR_INVALID_PARAMETERS),
            ("a tick past the last", SLM_QUERYTICKPOS, 6, 0, 0, PMERR_PARAMETER_OUT_OF_RANGE),
            ("a tick past the last", SLM_QUERYTICKSIZE, 6, 0, SLDERR_INVALID_PARAMETERS, PMERR_PARAMETER_OUT_OF_RANGE),
            ("a tick past the last", SLM_SETTICKSIZE, 6, 0, 0, PMERR_PARAMETER_OUT_OF_RANGE),
            ("a tick longer than any part", SLM_SETTICKSIZE, 1 | (MAX_PART_DIM + 1) << 16, 0, 0, PMERR_PARAMETER_OUT_OF_RANGE),
            ("a tick past the last", SLM_SETSCALETEXT, 6, 0, 0, PMERR_PARAMETER_OUT_OF_RANGE),
            ("a text too long", SLM_SETSCALETEXT, 1, BUF, 0, PMERR_HEAP_MAX_SIZE_REACHED),
            ("a tick past the last", SLM_QUERYSCALETEXT, 6, 0, SLDERR_INVALID_PARAMETERS, PMERR_PARAMETER_OUT_OF_RANGE),
            ("no buffer", SLM_QUERYSCALETEXT, 1 | 8 << 16, 0xFFFF_0000, SLDERR_INVALID_PARAMETERS, PMERR_INVALID_PARAMETERS),
            ("no such part", SLM_QUERYSLIDERINFO, info(9, 0), 0, SLDERR_INVALID_PARAMETERS, PMERR_INVALID_PARAMETERS),
            ("no such unit", SLM_QUERYSLIDERINFO, info(SMA_SLIDERARMPOSITION, 2), 0, SLDERR_INVALID_PARAMETERS, PMERR_INVALID_PARAMETERS),
            ("no such unit", SLM_SETSLIDERINFO, info(SMA_SLIDERARMPOSITION, 2), 0, 0, PMERR_INVALID_PARAMETERS),
            ("no such part", SLM_SETSLIDERINFO, info(9, 0), 0, 0, PMERR_INVALID_PARAMETERS),
            ("a position past the range", SLM_SETSLIDERINFO, info(SMA_SLIDERARMPOSITION, SMA_RANGEVALUE), far, 0, PMERR_PARAMETER_OUT_OF_RANGE),
            ("no breadth", SLM_SETSLIDERINFO, info(SMA_SHAFTDIMENSIONS, 0), 0, 0, PMERR_PARAMETER_OUT_OF_RANGE),
        ] {
            assert_eq!(f.loader.message_failure(|| f.send(msg, mp1, mp2)), (answer as u32, code), "{msg:#x}: {what}");
        }
        assert_eq!(f.loader.message_failure(|| f.send(SLM_SETTICKSIZE, 1 | 5 << 16, 0)), (1, 0), "no error when all is well");
    }

    #[test]
    fn a_slider_without_a_spacing_keeps_its_value_when_sized() {
        let f = fixture(SLS_PRIMARYSCALE2);
        f.send(SLM_SETSLIDERINFO, info(SMA_SLIDERARMPOSITION, SMA_INCREMENTVALUE), 1);
        let detent = f.send(SLM_ADDDETENT, f.geometry().range as u32, 0);
        let size = |cx: i32| {
            let old = {
                let mut wm = f.loader.shared.window_mgr.lock_or_recover();
                let w = wm.get_window_mut(f.slider).unwrap();
                std::mem::replace(&mut w.cx, cx)
            };
            f.send(WM_SIZE, two_shorts(old, 60), two_shorts(cx, 60));
        };
        for cx in [120, 300] {
            size(cx);
            let g = f.geometry();
            assert_eq!(f.send(SLM_QUERYSLIDERINFO, info(SMA_SLIDERARMPOSITION, SMA_RANGEVALUE), 0), two_shorts(g.increment_px(1), g.range), "{cx}");
            assert_eq!(f.send(SLM_QUERYDETENTPOS, detent, 0) & 0xFFFF, g.range as u32, "{cx}: the detent at the end too");
        }
        // Also through a size without a shaft, where a value can be set.
        let value = || f.send(SLM_QUERYSLIDERINFO, info(SMA_SLIDERARMPOSITION, SMA_INCREMENTVALUE), 0);
        size(0);
        assert_eq!((f.geometry().range, value()), (0, 1));
        size(300);
        assert_eq!((value(), f.send(SLM_QUERYDETENTPOS, detent, 0) & 0xFFFF), (1, f.geometry().range as u32));
        size(0);
        assert_eq!((f.send(SLM_SETSLIDERINFO, info(SMA_SLIDERARMPOSITION, SMA_INCREMENTVALUE), 2), value()), (1, 2));
        size(200);
        assert_eq!((value(), f.send(SLM_QUERYDETENTPOS, detent, 0) & 0xFFFF), (2, f.geometry().range as u32));
        f.notes();
    }

    #[test]
    fn ticks_texts_and_detents() {
        let f = fixture(0);
        assert_eq!(f.send(SLM_QUERYTICKSIZE, 2, 0), 0, "no ticks until set");
        assert_eq!(f.send(SLM_SETTICKSIZE, two_shorts(SMA_SETALLTICKS as i32, 5), 0), 1);
        assert_eq!(f.send(SLM_SETTICKSIZE, two_shorts(2, 9), 0), 1);
        assert_eq!(f.send(SLM_SETTICKSIZE, two_shorts(6, 9), 0), 0, "past the last tick");
        assert_eq!(f.send(SLM_QUERYTICKSIZE, 2, 0), 9);
        assert_eq!(f.send(SLM_QUERYTICKSIZE, 0, 0), 5);
        assert_eq!(f.send(SLM_QUERYTICKSIZE, 7, 0), SLDERR_INVALID_PARAMETERS as u32);
        assert_eq!(f.send(SLM_SETTICKSIZE, two_shorts(1, 5000), 0), 0, "refused, not cut");
        assert_eq!(f.send(SLM_QUERYTICKSIZE, 1, 0), 5);
        let g = f.geometry();
        let (base, _) = g.tick_base();
        assert_eq!(f.send(SLM_QUERYTICKPOS, 1, 0), two_shorts(g.mark_t(20), base));
        // Scale texts, encoded in the queue's codepage.
        f.loader.guest_write_bytes(BUF, b"Mid\0").unwrap();
        assert_eq!(f.send(SLM_SETSCALETEXT, 3, BUF), 1);
        assert_eq!(f.send(SLM_SETSCALETEXT, 9, BUF), 0);
        assert_eq!(f.send(SLM_QUERYSCALETEXT, two_shorts(3, 0), 0), 3, "length to allocate");
        assert_eq!(f.send(SLM_QUERYSCALETEXT, two_shorts(3, 3), BUF + 0x100), 2, "cut to the buffer");
        assert_eq!(f.loader.guest_read_bytes(BUF + 0x100, 3).unwrap(), b"Mi\0");
        assert_eq!(f.send(SLM_QUERYSCALETEXT, two_shorts(9, 8), BUF), SLDERR_INVALID_PARAMETERS as u32);
        // Into a WE program's buffer in the reservation area (round
        // thirty-four), and one that is no memory.
        {
            use crate::loader::constants::{NO_ERROR, PAG_COMMIT, PAG_READ, PAG_WRITE};
            use crate::loader::guest_ptr::GuestPtr;
            let l = &f.loader;
            l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
            assert!(l.enable_we_pool());
            let mut far = 0u64;
            assert_eq!(l.ext_alloc_mem(0x4000, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { far = v; true }), NO_ERROR);
            let ask = |cb: i32, at: u64| l.with_builtin_mparams(u64::from(two_shorts(3, cb)), at, |a, b| f.send(SLM_QUERYSCALETEXT, a, b)).unwrap();
            l.write_bytes_at(GuestPtr::wide(far), &[0xEE; 8]).unwrap();
            assert_eq!(ask(3, far), 2, "cut to the buffer");
            assert_eq!(l.read_bytes_at(GuestPtr::wide(far), 4).unwrap()[2..], [0, 0xEE]);
            assert_eq!(ask(0, far), 3, "the length to allocate");
            assert_eq!(ask(8, far + 0x10_0000), SLDERR_INVALID_PARAMETERS as u32, "no memory");
        }
        // Detents.
        let d1 = f.send(SLM_ADDDETENT, 50, 0);
        let d2 = f.send(SLM_ADDDETENT, 90, 0);
        assert!(d1 != 0 && d2 != 0 && d1 != d2);
        assert_eq!(f.send(SLM_ADDDETENT, 101, 0), 0, "past the range");
        assert_eq!(f.send(SLM_QUERYDETENTPOS, d2, 0), two_shorts(90, SMA_SCALE1 as i32));
        assert_eq!(f.send(SLM_REMOVEDETENT, d2, 0), 1);
        assert_eq!(f.send(SLM_REMOVEDETENT, d2, 0), 0);
        assert_eq!(f.send(SLM_QUERYDETENTPOS, d2, 0), SLDERR_INVALID_PARAMETERS as u32);
    }

    #[test]
    fn detents_are_bounded() {
        let f = fixture(0);
        for _ in 0..MAX_DETENTS {
            assert_ne!(f.send(SLM_ADDDETENT, 10, 0), 0);
        }
        assert_eq!(f.send(SLM_ADDDETENT, 10, 0), 0);
    }

    #[test]
    fn dragging_the_arm_tracks_and_snaps() {
        let f = fixture(SLS_SNAPTOINCREMENT);
        let g = f.geometry();
        let c = g.mid_c;
        f.send(WM_BUTTON1DOWN, f.at(g.arm_t(0) + 2, c), 0);
        assert_eq!(f.loader.shared.window_mgr.lock_or_recover().pressed_control, f.slider);
        assert_eq!(f.loader.shared.window_mgr.lock_or_recover().focus_hwnd(), f.slider, "a click focuses");
        f.notes();
        f.send(WM_MOUSEMOVE, f.at(g.arm_t(0) + 2 + 47, c), 0);
        assert_eq!(f.notes(), vec![(SLN_SLIDERTRACK, 47)]);
        f.send(WM_MOUSEMOVE, f.at(g.arm_t(0) + 2 + 47, c + 30), 0);
        assert_eq!(f.notes(), vec![], "no move along, no notification");
        f.send(WM_BUTTON1UP, f.at(g.arm_t(0) + 2 + 47, c), 0);
        assert_eq!(f.notes(), vec![(SLN_CHANGE, 40)], "snapped to the nearest increment");
        assert_eq!(f.send(SLM_QUERYSLIDERINFO, info(SMA_SLIDERARMPOSITION, SMA_RANGEVALUE), 0), two_shorts(40, 100));
        assert_eq!(f.loader.shared.window_mgr.lock_or_recover().pressed_control, 0);
    }

    #[test]
    fn button_2_moves_the_arm_to_the_pointer_and_drags_it() {
        let f = fixture(0);
        let g = f.geometry();
        let c = g.mid_c;
        f.send(WM_BUTTON2DOWN, f.at(g.arm_t(30), c), 0);
        {
            let wm = f.loader.shared.window_mgr.lock_or_recover();
            assert_eq!((wm.pressed_control, wm.capture.hwnd()), (f.slider, f.slider), "held, with the pointer");
        }
        assert_eq!(f.notes(), vec![(SLN_SETFOCUS, f.slider), (SLN_SLIDERTRACK, 30)], "the arm's middle at the pointer");
        f.send(WM_MOUSEMOVE, f.at(g.arm_t(60), c), 0);
        assert_eq!(f.notes(), vec![(SLN_SLIDERTRACK, 60)]);
        f.send(WM_BUTTON2UP, f.at(g.arm_t(60), c), 0);
        assert_eq!(f.notes(), vec![(SLN_CHANGE, 60)]);
        let wm = f.loader.shared.window_mgr.lock_or_recover();
        assert_eq!((wm.pressed_control, wm.capture.hwnd()), (0, 0), "released");
    }

    #[test]
    fn without_snapping_the_arm_stays_where_released() {
        let f = fixture(0);
        let g = f.geometry();
        f.send(WM_BUTTON1DOWN, f.at(g.arm_t(0) + 2, g.mid_c), 0);
        f.send(WM_MOUSEMOVE, f.at(g.arm_t(0) + 2 + 500, g.mid_c), 0);
        f.send(WM_BUTTON1UP, 0, 0);
        assert_eq!(f.notes(), vec![(SLN_SETFOCUS, f.slider), (SLN_SLIDERTRACK, 100), (SLN_CHANGE, 100)],
                   "dragged past the end: the range's end");
    }

    #[test]
    fn shaft_and_buttons_step_and_repeat() {
        let f = fixture(SLS_BUTTONSLEFT);
        let g = f.geometry();
        // A shaft click right of the arm: one increment towards it.
        f.send(WM_BUTTON1DOWN, f.at(g.shaft_t + 90, g.mid_c), 0);
        f.notes();
        assert_eq!(f.send(SLM_QUERYSLIDERINFO, info(SMA_SLIDERARMPOSITION, SMA_RANGEVALUE), 0) & 0xFFFF,
                   g.increment_px(1) as u32);
        {
            let wm = f.loader.shared.window_mgr.lock_or_recover();
            assert_eq!(wm.post_drag_scroll(), Some(f.slider), "held: the timer repeats");
        }
        f.notes();
        f.send(WM_TIMER, TID_SCROLL, 0);
        assert_eq!(f.notes(), vec![(SLN_CHANGE, g.increment_px(2) as u32)]);
        f.send(WM_BUTTON1UP, 0, 0);
        f.send(WM_TIMER, TID_SCROLL, 0);
        assert_eq!(f.notes(), vec![], "released: no repeat");
        // The low button steps back.
        let (bt, bc) = g.button(Dir::Low).unwrap();
        f.send(WM_BUTTON1DOWN, f.at(bt + 3, bc + 3), 0);
        f.send(WM_BUTTON1UP, 0, 0);
        assert_eq!(f.notes(), vec![(SLN_CHANGE, g.increment_px(1) as u32)]);
    }

    #[test]
    fn keys_step_jump_to_detents_and_ends() {
        let f = fixture(0);
        f.send(SLM_ADDDETENT, 70, 0);
        f.notes();
        assert_eq!(f.key(VK_RIGHT, 0), 1);
        assert_eq!(f.key(VK_RIGHT, KC_KEYUP), 1, "the release is the slider's too");
        assert_eq!(f.notes(), vec![(SLN_CHANGE, 20)]);
        f.key(VK_RIGHT, KC_SHIFT);
        assert_eq!(f.notes(), vec![(SLN_CHANGE, 70)], "Shift: the next detent");
        f.key(VK_END, 0);
        f.key(VK_LEFT, 0);
        assert_eq!(f.notes(), vec![(SLN_CHANGE, 100), (SLN_CHANGE, 80)]);
        f.key(VK_HOME, 0);
        f.key(VK_LEFT, 0);
        assert_eq!(f.notes(), vec![(SLN_CHANGE, 0)], "nothing below home");
        // Up / Down are not a horizontal slider's: they go to the owner.
        assert_eq!(f.key(VK_UP, 0), 0);
        let wm = f.loader.shared.window_mgr.lock_or_recover();
        let mq = wm.get_mq(f.hmq).unwrap();
        assert!(mq.lock_or_recover().messages.iter().any(|m| m.msg == WM_CHAR && m.hwnd == f.client));
    }

    #[test]
    fn a_read_only_slider_takes_no_input() {
        let f = fixture(SLS_READONLY);
        let g = f.geometry();
        assert_eq!(g.arm_len, READONLY_ARM_LENGTH);
        f.send(WM_BUTTON1DOWN, f.at(g.shaft_t + 90, g.mid_c), 0);
        f.key(VK_RIGHT, 0);
        assert_eq!(f.notes(), vec![]);
        assert!(!f.loader.shared.window_mgr.lock_or_recover().can_take_focus(f.slider));
    }

    #[test]
    fn focus_notifications() {
        let f = fixture(0);
        f.loader.set_focus_window(f.slider);
        f.loader.set_focus_window(0);
        assert_eq!(f.notes(), vec![(SLN_SETFOCUS, f.slider), (SLN_KILLFOCUS, f.slider)]);
    }

    #[test]
    fn painting_draws_the_shaft_ribbon_and_arm() {
        let f = fixture(SLS_RIBBONSTRIP);
        f.send(SLM_SETSLIDERINFO, info(SMA_SLIDERARMPOSITION, SMA_INCREMENTVALUE), 3);
        let frame = f.loader.shared.window_mgr.lock_or_recover().find_frame_for_hwnd(f.slider);
        f.loader.shared.window_mgr.lock_or_recover().resize_surface(frame, 400, 300);
        f.send(WM_PAINT, 0, 0);
        let pel = |x: i32, y: i32| {
            let s = f.loader.shared.window_mgr.lock_or_recover().surfaces.get(&frame).unwrap().clone();
            let s = s.lock_or_recover();
            s.pel(x, y).unwrap()
        };
        let g = f.geometry();
        let (sx, sy) = (20, 20);
        assert_eq!(pel(sx + g.shaft_t + 10, sy + g.mid_c), RIBBON_COLOR, "ribbon from home");
        assert_eq!(pel(sx + g.arm_t(60) + g.arm_len + 10, sy + g.mid_c), CONTROL_FIELD_COLOR, "shaft past the arm");
        assert_eq!(pel(sx + g.arm_t(60) + 2, sy + g.mid_c + 8), CONTROL_FACE_COLOR, "the arm");
    }

    /// The ribbon strip in PP_HILITEBACKGROUNDCOLOR and the buttons' face
    /// in PP_BUTTONBACKGROUNDCOLOR (the PM Guide's slider table).
    #[test]
    fn presentation_parameters_colour_the_ribbon() {
        use super::super::pm_presparam::{PP_ARROWCOLOR, PP_HILITEBACKGROUNDCOLOR};
        let f = fixture(SLS_RIBBONSTRIP);
        f.send(SLM_SETSLIDERINFO, info(SMA_SLIDERARMPOSITION, SMA_INCREMENTVALUE), 3);
        {
            let mut wm = f.loader.shared.window_mgr.lock_or_recover();
            let w = wm.get_window_mut(f.slider).unwrap();
            w.pres_params.set(PP_HILITEBACKGROUNDCOLOR, &0x0000_C000u32.to_le_bytes());
            w.pres_params.set(PP_ARROWCOLOR, &0x00FF_0000u32.to_le_bytes());
        }
        let colors = SliderColors::of(&f.loader.shared.window_mgr.lock_or_recover(), f.slider);
        assert_eq!((colors.ribbon, colors.arrow, colors.ticks), (0x0000_C000, 0x00FF_0000, CONTROL_TEXT_COLOR));
        let frame = f.loader.shared.window_mgr.lock_or_recover().find_frame_for_hwnd(f.slider);
        f.loader.shared.window_mgr.lock_or_recover().resize_surface(frame, 400, 300);
        f.send(WM_PAINT, 0, 0);
        let s = f.loader.shared.window_mgr.lock_or_recover().surfaces.get(&frame).unwrap().clone();
        let g = f.geometry();
        assert_eq!(s.lock_or_recover().pel(20 + g.shaft_t + 10, 20 + g.mid_c).unwrap(), 0x0000_C000, "the ribbon");
    }

    /// PP_BORDERLIGHTCOLOR / PP_BORDERDARKCOLOR give the shaft a sunken
    /// edge and the arm a raised one; PP_BUTTONBORDER* the buttons' edges.
    #[test]
    fn presentation_parameters_edge_the_shaft_and_arm() {
        use super::super::pm_presparam::{PP_BORDERDARKCOLOR, PP_BORDERLIGHTCOLOR};
        let f = fixture(0);
        f.send(SLM_SETSLIDERINFO, info(SMA_SLIDERARMPOSITION, SMA_INCREMENTVALUE), 3);
        {
            let mut wm = f.loader.shared.window_mgr.lock_or_recover();
            let w = wm.get_window_mut(f.slider).unwrap();
            w.pres_params.set(PP_BORDERLIGHTCOLOR, &0x00FF_FF00u32.to_le_bytes());
            w.pres_params.set(PP_BORDERDARKCOLOR, &0x0000_00C0u32.to_le_bytes());
        }
        let frame = f.loader.shared.window_mgr.lock_or_recover().find_frame_for_hwnd(f.slider);
        f.loader.shared.window_mgr.lock_or_recover().resize_surface(frame, 400, 300);
        f.send(WM_PAINT, 0, 0);
        let s = f.loader.shared.window_mgr.lock_or_recover().surfaces.get(&frame).unwrap().clone();
        let g = f.geometry();
        let pel = |x: i32, y: i32| s.lock_or_recover().pel(x, y).unwrap();
        let (sx, sy) = (20, 20);
        let (st, sl, sc, sb) = (g.shaft_t, g.shaft_len, g.shaft_c, g.shaft_b);
        // The shaft (horizontal): its top edge dark, its bottom edge light.
        assert_eq!(pel(sx + st + sl - 4, sy + sc + sb - 1), 0x0000_00C0, "the shaft's top: dark");
        assert_eq!(pel(sx + st + sl - 4, sy + sc), 0x00FF_FF00, "the shaft's bottom: light");
        let (t, c) = g.arm_at(60);
        assert_eq!(pel(sx + t + 2, sy + c + g.arm_b - 1), 0x00FF_FF00, "the arm's top: light");
        assert_eq!(pel(sx + t + 2, sy + c), 0x0000_00C0, "the arm's bottom: dark");
    }

    #[test]
    fn an_owner_drawn_slider_queues_its_parts() {
        let f = fixture(SLS_OWNERDRAW);
        f.send(WM_PAINT, 0, 0);
        let wm = f.loader.shared.window_mgr.lock_or_recover();
        let parts: Vec<u32> = wm.owner_calls.iter().filter_map(|c| match c.kind {
            crate::loader::pm_owner::OwnerCallKind::SliderPart { part } if c.control == f.slider => Some(part),
            _ => None,
        }).collect();
        assert_eq!(parts, vec![SDA_BACKGROUND, SDA_SLIDERSHAFT, SDA_SLIDERARM]);
        drop(wm);
        let g = f.geometry();
        let (x, y, w, h) = g.rect(g.shaft_t, g.shaft_len, g.shaft_c, g.shaft_b);
        assert_eq!(f.loader.slider_part_rect(f.slider, SDA_SLIDERSHAFT), Some((x, y, x + w, y + h)));
        assert_eq!(f.loader.slider_part_rect(f.slider, SDA_BACKGROUND), Some((0, 0, 300, 60)));
        assert_eq!(f.loader.slider_part_rect(f.slider, 99), None);
    }
}
