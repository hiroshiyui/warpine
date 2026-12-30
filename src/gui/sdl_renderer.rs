// SPDX-License-Identifier: GPL-3.0-or-later

use std::sync::Arc;
use std::collections::{HashMap, HashSet};
use sdl3::event::Event;
use sdl3::keyboard::{Keycode, Mod as KeyMod, Scancode};
use log::debug;
use crate::loader::{SharedState, OS2Message, MutexExt,
    WM_CLOSE, WM_MOUSEMOVE,
    WM_BUTTON1DOWN, WM_BUTTON1UP, WM_BUTTON2DOWN, WM_BUTTON2UP, WM_BUTTON3DOWN, WM_BUTTON3UP,
    WM_BUTTON1DBLCLK, WM_BUTTON2DBLCLK, WM_BUTTON3DBLCLK,
    KC_CHAR, KC_VIRTUALKEY, KC_SCANCODE, KC_SHIFT, KC_CTRL, KC_ALT, KC_KEYUP,
    VK_BACKSPACE, VK_TAB, VK_BACKTAB, VK_NEWLINE, VK_ESC, VK_SPACE,
    VK_PAGEUP, VK_PAGEDOWN, VK_END, VK_HOME, VK_LEFT, VK_UP, VK_RIGHT, VK_DOWN,
    VK_INSERT, VK_DELETE, VK_SCRLLOCK, VK_NUMLOCK, VK_ENTER,
    VK_F1, VK_F2, VK_F3, VK_F4, VK_F5, VK_F6,
    VK_F7, VK_F8, VK_F9, VK_F10, VK_F11, VK_F12,
    VK_SHIFT, VK_CTRL, VK_ALT, VK_ALTGRAF, VK_CAPSLOCK, VK_PAUSE, VK_PRINTSCRN,
    CF_TEXT, KC_PREVDOWN, WM_CHAR_REPEAT_SHIFT, WM_CHAR_SCANCODE_SHIFT, WM_CHAR_VKEY_SHIFT,
    FCF_TITLEBAR, FCF_SYSMENU, FCF_MINBUTTON, FCF_MAXBUTTON, FCF_HIDEBUTTON,
    FCF_SIZEBORDER,
    WM_SYSCOMMAND, SC_MINIMIZE, SC_MAXIMIZE, SC_RESTORE, SC_CLOSE, SC_HIDE, SC_TASKMANAGER,
    WS_MINIMIZED, WS_MAXIMIZED, CMDSRC_MENU, CMDSRC_OTHER};
use crate::loader::constants::{
    menu_bar_height_for, title_bar_height_for, MENU_BAR_ITEM_INSET, MENU_BAR_ITEM_PAD,
    MIA_CHECKED, MIA_DISABLED, MIS_SEPARATOR, MIS_SYSCOMMAND, MIS_HELP, SC_MOVE, SC_SIZE, WM_COMMAND, WM_HELP};
#[cfg(test)]
use crate::loader::constants::MENU_DROPDOWN_ITEM_H;
use super::window_effects::{Fate, State};
use super::frame_track::{KeyTrack, TrackKey, TrackOutcome};
use super::system_menu::{can_track, frame_system_menu_items, menu_popup_items};
use crate::loader::pm_minmax::WinRect;
use super::popup_menu::{PopupAction, PopupKey, PopupMenu};
use crate::loader::{OwnerCall, OwnerCallKind};
use super::vio_window::system_menu_items;
use crate::loader::pm_types::{MenuItem, WindowManager, menu_label, menu_bar_item_width};
use crate::loader::pm_input::InputEvent;
use crate::loader::pm_menubar as menubar;
use std::time::{Duration, Instant};
use super::canvas::Canvas;
use super::damage::{Damage, Rect, blit_clipped};
use super::cursor::CursorMark;

mod frame_effects;
mod touch_press;
pub(crate) mod compositor;
use compositor::{Compositor, CompositorKind, Overlay, Scene, SceneFrame};
use super::frame_stats::FrameStats;
use super::desktop_server::FIELD_LIMIT;
use super::effects::{self, Pose};
use super::menu_fade::Fade;
use super::motion::Motion;
use super::message::{GUIMessage, GuiWake};
use super::renderer::PmRenderer;
use super::font::{self, CjkRegion, FontSpec};
use super::gui_script::{self, GuiScript};
use super::surface::{SharedSurface, Surface};

/// How often the program is looked at while the desktop server waits to
/// hear what its focused window takes (ADR-0215).
const FIELD_POLL: Duration = Duration::from_millis(1);
/// The same once the server has given the question up: the late answer only
/// tells it that the program is there again.
const FIELD_POLL_LATE: Duration = Duration::from_millis(50);

// ── VDR-A: Single-surface desktop renderer ────────────────────────────────

/// The desktop background's colour, `SYSCLR_BACKGROUND` of the session's
/// system colours (ADR-0154; Warp 3's teal by default, ADR-0149). One per
/// process: the process that draws the desktop (the desktop server, or a
/// program with its own desktop) sets it when the colours change.
static DESKTOP_BG: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(crate::loader::constants::WARP3_DESKTOP);

/// The desktop background's colour now.
pub(super) fn desktop_bg() -> u32 { DESKTOP_BG.load(std::sync::atomic::Ordering::Relaxed) }

/// Set the desktop background's colour; whether it changed (the desktop
/// is then to be drawn again).
pub(super) fn set_desktop_bg(rgb: u32) -> bool {
    DESKTOP_BG.swap(rgb & 0x00FF_FFFF, std::sync::atomic::Ordering::Relaxed) != rgb & 0x00FF_FFFF
}

// ── Event loop pacing ─────────────────────────────────────────────────────

/// Longest the loop blocks with nothing to do. Bounds how long it takes to
/// notice state changes that arrive without a wake-up, such as
/// `exit_requested` set by the guest thread.
const IDLE_WAIT: Duration = Duration::from_millis(100);
/// Half period of the caret blink until the guest sets `SV_CURSORRATE`.
const CARET_BLINK: Duration = Duration::from_millis(crate::loader::constants::CARET_BLINK_MS);
/// When the drag scroll timer (`WM_TIMER(TID_SCROLL)`) fires next: off
/// while no control is held, armed `first` after a control is first seen
/// held (`SV_FIRSTSCROLLRATE`), rearmed `rate` after each tick
/// (`SV_SCROLLRATE`). Returns the new deadline and whether a tick is due.
fn drag_scroll_step(held: bool, next: Option<Instant>, now: Instant,
                    (first, rate): (Duration, Duration)) -> (Option<Instant>, bool) {
    match (held, next) {
        (false, _) => (None, false),
        (true, None) => (Some(now + first), false),
        (true, Some(t)) if now >= t => (Some(now + rate), true),
        (true, Some(t)) => (Some(t), false),
    }
}

/// How long the GUI loop may block before it has work again.
///
/// `busy` means a composite is owed (windows are dirty or a full redraw is
/// pending): the loop then wakes for the next frame, due at `next_frame`
/// (`pacing`, ADR-0052 addendum). `timed_next` is when the next timed event
/// is due (scripted step, caret blink). Input and wake-ups end the wait
/// early.
fn wait_timeout(now: Instant, next_frame: Instant, busy: bool,
                timed_next: Option<Instant>) -> Duration {
    let mut deadline = now + IDLE_WAIT;
    if busy {
        deadline = deadline.min(next_frame);
    }
    if let Some(t) = timed_next {
        deadline = deadline.min(t);
    }
    deadline.saturating_duration_since(now)
}

// ── VDR-C: Window chrome constants ────────────────────────────────────────

use crate::loader::constants::{CHROME_BORDER_W, chrome_title_height, CHROME_TITLE_ACTIVE, CHROME_TITLE_INACTIVE,
                               CHROME_TEXT_COLOR, CHROME_FACE_COLOR, CHROME_LIGHT_COLOR, CHROME_SHADOW_COLOR,
                               CHROME_BTN_W, SYSMENU_ICON_X, CHROME_BTN_GAP, CHROME_BTN_MARGIN,
                               MINIMIZED_CY, MINIMIZED_ICON, MINIMIZED_PAD};
/// About half the VIO window list's width, to centre it (as
/// `pm_switch.rs` centres a PM program's).
const VIO_WINDOW_LIST_HALF_WIDTH: i32 = 100;
/// Resize-hit zone width at each window edge (VDR-C5).
const RESIZE_HIT_W: i32 = 6;


// ── Frame chrome ─────────────────────────────────────────────────────────────

/// Outermost dark edge and button glyphs.
const CHROME_DARK_COLOR: u32   = 0x0000_0000;
/// Vertical inset of the title-bar buttons inside the title bar.
const CHROME_BTN_INSET_Y: i32  = 2;

/// Geometry and state of one frame's chrome, in SDL screen space.
struct FrameChrome<'a> {
    x: i32,
    /// Screen y of the frame's top edge.
    top: i32,
    cx: i32,
    cy: i32,
    frame_flags: u32,
    title: &'a str,
    focused: bool,
    /// Regional face of CJK characters in the title (the frame's queue
    /// codepage).
    cjk: CjkRegion,
    /// Title-bar colours (the system colours).
    colors: ChromeColors,
    /// The title text's face (`PP_FONTNAMESIZE`, else the bold system
    /// font; `title_face`), drawn with `cjk`.
    title_face: FontSpec,
    /// `WS_MINIMIZED` / `WS_MAXIMIZED` of the frame: a minimized frame's
    /// title bar has no buttons, a maximized frame's maximize button is a
    /// restore button.
    state: u32,
    /// The frame's icon (`WM_SETICON`), drawn as its system menu and in a
    /// minimized frame's strip; `None`: the default mini-icon.
    icon: Option<&'a super::pointer::PointerImage>,
}

/// The colours of a frame's chrome: its title bar's (`SYSCLR_ACTIVETITLE` /
/// `SYSCLR_INACTIVETITLE` and their text colours) and its menus', which
/// `WinSetSysColors` changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ChromeColors {
    active: u32,
    inactive: u32,
    active_text: u32,
    inactive_text: u32,
    /// The desktop's colour and the text on it (`SYSCLR_BACKGROUND`,
    /// `SYSCLR_WINDOWTEXT`): a minimized frame's icon is drawn on it.
    desktop: u32,
    desktop_text: u32,
    menu: super::popup_menu::MenuColors,
}

impl Default for ChromeColors {
    fn default() -> Self {
        ChromeColors { active: CHROME_TITLE_ACTIVE, inactive: CHROME_TITLE_INACTIVE,
                      active_text: CHROME_TEXT_COLOR, inactive_text: crate::loader::constants::CHROME_TEXT_INACTIVE,
                      desktop: crate::loader::constants::WARP3_DESKTOP, desktop_text: 0, menu: Default::default() }
    }
}

impl ChromeColors {
    /// The title-bar colours of the system colour table.
    fn of(table: &crate::loader::pm_syscolor::SysColorTable) -> Self {
        use crate::loader::constants::{SYSCLR_ACTIVETITLE, SYSCLR_ACTIVETITLETEXT, SYSCLR_INACTIVETITLE,
                                       SYSCLR_INACTIVETITLETEXT};
        let d = ChromeColors::default();
        ChromeColors {
            active: table.get(SYSCLR_ACTIVETITLE).unwrap_or(d.active),
            inactive: table.get(SYSCLR_INACTIVETITLE).unwrap_or(d.inactive),
            active_text: table.get(SYSCLR_ACTIVETITLETEXT).unwrap_or(d.active_text),
            inactive_text: table.get(SYSCLR_INACTIVETITLETEXT).unwrap_or(d.inactive_text),
            desktop: table.get(crate::loader::constants::SYSCLR_BACKGROUND).unwrap_or(d.desktop),
            desktop_text: table.get(crate::loader::constants::SYSCLR_WINDOWTEXT).unwrap_or(d.desktop_text),
            menu: super::popup_menu::MenuColors::of(table),
        }
    }

    /// These colours with a frame's presentation parameters over them.
    fn with_pres(self, p: &crate::loader::ChromePresColors) -> Self {
        let m = self.menu;
        ChromeColors {
            active: p.active.unwrap_or(self.active),
            inactive: p.inactive.unwrap_or(self.inactive),
            active_text: p.active_text.unwrap_or(self.active_text),
            inactive_text: p.inactive_text.unwrap_or(self.inactive_text),
            desktop: self.desktop,
            desktop_text: self.desktop_text,
            menu: super::popup_menu::MenuColors {
                text: p.menu_text.unwrap_or(m.text),
                bg: p.menu_bg.unwrap_or(m.bg),
                hilite_text: p.menu_hilite_text.unwrap_or(m.hilite_text),
                hilite: p.menu_hilite_bg.unwrap_or(m.hilite),
                disabled: p.menu_disabled_text.unwrap_or(m.disabled),
                ..m
            },
        }
    }
}

/// Which pictogram a title-bar button carries.
#[derive(Clone, Copy)]
enum ButtonGlyph { Close, Maximize, Restore, Minimize, Hide, SysMenu }

/// The input method's area (round eight D4): an active VIO window's cursor
/// cell (`vio`: `Some` while one is active, its cell `None` while the
/// cursor is out of view, which leaves the area as it was), else `pm`'s
/// text caret; desktop pels from the top, and the caret's offset in it.
fn ime_area(vio: Option<Option<(i32, i32, i32, i32)>>, pm: impl FnOnce() -> Option<((i32, i32, i32, i32), i32)>)
            -> Option<((i32, i32, i32, i32), i32)> {
    match vio {
        Some(cell) => cell.map(|c| (c, 0)),
        None => pm(),
    }
}

/// The frame flags a frame in `state` is drawn and hit-tested with: a
/// minimized frame is an icon on the desktop, all title, without a
/// border, whatever its own flags.
fn display_flags(frame_flags: u32, state: u32) -> u32 {
    if state & WS_MINIMIZED != 0 { FCF_TITLEBAR } else { frame_flags }
}

/// Height of the title part of a frame in `state` with `frame_flags`: a
/// minimized frame's whole icon, else its title bar's.
fn chrome_title_h(frame_flags: u32, state: u32, title_h: i32) -> i32 {
    if state & WS_MINIMIZED != 0 { MINIMIZED_CY } else { title_bar_h(frame_flags, title_h) }
}

/// Fill `[x0,x1) × [y0,y1)` with `face` and give it a 1-pel raised bevel:
/// `light` along the top and left edges, `shadow` along the bottom and right.
#[allow(clippy::too_many_arguments)]
fn draw_raised_box(cv: &mut Canvas, x0: i32, y0: i32, x1: i32, y1: i32,
                   face: u32, light: u32, shadow: u32) {
    cv.fill_rect(x0, y0, x1, y1, face);
    cv.fill_rect(x0, y0, x1, y0 + 1, light);
    cv.fill_rect(x0, y0, x0 + 1, y1, light);
    cv.fill_rect(x0, y1 - 1, x1, y1, shadow);
    cv.fill_rect(x1 - 1, y0, x1, y1, shadow);
}

/// A 1-pel outline of `[x0,x1) × [y0,y1)` in `ink`.
fn draw_outline(cv: &mut Canvas, x0: i32, y0: i32, x1: i32, y1: i32, ink: u32) {
    cv.fill_rect(x0, y0, x1, y0 + 1, ink);
    cv.fill_rect(x0, y1 - 1, x1, y1, ink);
    cv.fill_rect(x0, y0, x0 + 1, y1, ink);
    cv.fill_rect(x1 - 1, y0, x1, y1, ink);
}

/// Draw one title-bar control in the OS/2 Warp 4 style (ADR-0140,
/// Warpine's own drawing of the public look, not IBM's bitmaps): a raised
/// button with a square pictogram — a small square to minimize or hide, a
/// large one to maximize, a small square inside a large one to restore —
/// and the system menu as a flat mini-icon. `(x, y)` is the control's
/// top-left corner; it is `CHROME_BTN_W` wide and `h` tall.
fn draw_chrome_button(cv: &mut Canvas, x: i32, y: i32, h: i32, glyph: ButtonGlyph,
                      icon: Option<&super::pointer::PointerImage>) {
    let w = CHROME_BTN_W;
    let ink = CHROME_DARK_COLOR;
    if let ButtonGlyph::SysMenu = glyph {
        if let Some(icon) = icon {
            cv.icon(x + 1, y + 1, (w - 2).min(h - 1), icon);
            return;
        }
        // A mini-icon of a window (no program icon yet: FCF_ICON is not
        // drawn): a white window with a grey title stripe, no button
        // around it.
        let (x0, y0, x1, y1) = (x + 2, y + 2, x + w - 2, y + h - 1);
        cv.fill_rect(x0, y0, x1, y1, CHROME_LIGHT_COLOR);
        draw_outline(cv, x0, y0, x1, y1, ink);
        cv.fill_rect(x0 + 1, y0 + 1, x1 - 1, y0 + 4, CHROME_SHADOW_COLOR);
        return;
    }
    draw_raised_box(cv, x, y, x + w, y + h,
                    CHROME_FACE_COLOR, CHROME_LIGHT_COLOR, CHROME_SHADOW_COLOR);
    // Pictogram box: the button interior minus a 4-px margin.
    let (gx0, gy0, gx1, gy1) = (x + 4, y + 4, x + w - 4, y + h - 4);
    let (cx, cy) = ((gx0 + gx1) / 2, (gy0 + gy1) / 2);
    match glyph {
        ButtonGlyph::Close => {
            // Two anti-aliased diagonals (ADR-0140 addendum).
            use super::surface::SmoothShape::Stroke;
            let n = (gx1 - gx0).min(gy1 - gy0) as f32;
            let (x0, y0) = (gx0 as f32 + 0.5, gy0 as f32 + 0.5);
            for (x1, x2) in [(x0, x0 + n - 1.0), (x0 + n - 1.0, x0)] {
                cv.smooth(&Stroke { x1, y1: y0, x2, y2: y0 + n - 1.0, width: 1.3 }, ink);
            }
        }
        ButtonGlyph::Maximize => draw_outline(cv, gx0, gy0, gx1, gy1, ink),
        ButtonGlyph::Restore => {
            draw_outline(cv, gx0, gy0, gx1, gy1, ink);
            draw_outline(cv, cx - 2, cy - 2, cx + 3, cy + 3, ink);
        }
        ButtonGlyph::Minimize => {
            // A small filled square: the window made small.
            cv.fill_rect(cx - 2, cy - 2, cx + 3, cy + 3, ink);
        }
        ButtonGlyph::Hide => {
            // A small hollow square: the window put away.
            draw_outline(cv, cx - 2, cy - 2, cx + 3, cy + 3, ink);
        }
        ButtonGlyph::SysMenu => unreachable!("drawn above"),
    }
}

/// Pels between the system-menu button and the title text: OS/2 Warp 3
/// starts the title there (measured from its screenshots, ADR-0149
/// addendum).
const TITLE_TEXT_GAP: i32 = 11;

/// The button left of the maximize button: the hide button for
/// `FCF_HIDEBUTTON` (`FCF_HIDEMAX` pairs it with the maximize button as
/// `FCF_MINMAX` pairs the minimize button), else the minimize button for
/// `FCF_MINBUTTON`. A frame asking for both gets the hide button; what PM
/// does then is not documented.
fn min_slot_glyph(frame_flags: u32) -> Option<ButtonGlyph> {
    if frame_flags & FCF_HIDEBUTTON != 0 {
        Some(ButtonGlyph::Hide)
    } else if frame_flags & FCF_MINBUTTON != 0 {
        Some(ButtonGlyph::Minimize)
    } else {
        None
    }
}

/// Draw a frame's title bar and border into the desktop buffer.
#[cfg(test)]
fn draw_frame_chrome(buf: &mut [u32], buf_w: usize, c: &FrameChrome) {
    let all = Rect::at(0, 0, buf_w as i32, (buf.len() / buf_w.max(1)) as i32);
    let cv = &mut Canvas::pels(buf, buf_w);
    draw_title_bar(cv, c);
    draw_frame_border(cv, c, all);
}

/// Height of a frame's title bar: `title_h`, its font's (round eight P1),
/// or 0 without `FCF_TITLEBAR`.
fn title_bar_h(frame_flags: u32, title_h: i32) -> i32 {
    if frame_flags & FCF_TITLEBAR != 0 { title_h } else { 0 }
}

/// A minimized frame on the desktop (Warpine's own look, after OS/2's
/// minimized windows shown as icons): its icon (the default mini-icon
/// without one) centred at the top on the desktop's colour, and its title
/// below, cut to the tile's width; on the title bar's colours while active.
fn draw_minimized_icon(cv: &mut Canvas, c: &FrameChrome) {
    cv.fill_rect(c.x, c.top, c.x + c.cx, c.top + MINIMIZED_CY, c.colors.desktop);
    let icon_x = c.x + (c.cx - MINIMIZED_ICON) / 2;
    let icon_y = c.top + MINIMIZED_PAD;
    match c.icon {
        Some(icon) => cv.icon(icon_x, icon_y, MINIMIZED_ICON, icon),
        // The system program icon (SPTR_PROGRAM), as a program object
        // without an icon of its own shows.
        // At a scale, its larger render (HiDPI step 5).
        None if cv.dp() != 1.0 && let Some(img) = super::assets::icon_host_image(crate::loader::constants::SPTR_PROGRAM) =>
            cv.picture(icon_x, icon_y, super::assets::ICON_SIZE as i32, &img),
        None => if let Some(pels) = super::assets::icon(crate::loader::constants::SPTR_PROGRAM) {
            let side = super::assets::ICON_SIZE as i32;
            for (i, pel) in pels.iter().enumerate() {
                if let Some(rgb) = pel {
                    cv.pel(icon_x + i as i32 % side, icon_y + i as i32 / side, *rgb);
                }
            }
        },
    }
    let face = FontSpec { cjk: c.cjk, ..FontSpec::system() };
    let (fg, bg) = if c.focused { (c.colors.active_text, Some(c.colors.active)) } else { (c.colors.desktop_text, None) };
    let text_top = icon_y + MINIMIZED_ICON + MINIMIZED_PAD;
    for (k, line) in minimized_title_lines(c.title, c.cx - 4, face).into_iter().enumerate() {
        let w = font::text_width(&line, face);
        let (text_x, top) = (c.x + (c.cx - w) / 2, text_top + k as i32 * GLYPH_H);
        if let Some(bg) = bg {
            cv.fill_rect(text_x - 2, top, text_x + w + 2, top + GLYPH_H, bg);
        }
        cv.text(text_x, top, &line, fg, face);
    }
}

/// A minimized frame's title in at most two lines `width` pels wide: the
/// words that fit on the first, the rest on the second, shortened to it
/// (a first word too long for a line is shortened alone). Warpine's own.
fn minimized_title_lines(title: &str, width: i32, face: FontSpec) -> Vec<String> {
    let title = title.trim();
    if font::text_width(title, face) <= width {
        return vec![title.to_string()];
    }
    // The longest run of whole words that fits on the first line.
    let mut cut = None;
    for (i, ch) in title.char_indices() {
        if ch == ' ' && font::text_width(&title[..i], face) <= width { cut = Some(i); }
    }
    match cut {
        Some(i) => vec![title[..i].to_string(), font::fit_text(title[i..].trim_start(), width, face).to_string()],
        None => vec![font::fit_text(title, width, face).to_string()],
    }
}

/// Draw a frame's title bar (with system-menu, minimise, maximise and close
/// buttons). Draws nothing without `FCF_TITLEBAR`.
///
/// Button positions mirror `hit_test_chrome`: the close button sits
/// `CHROME_BTN_MARGIN` from the right edge, then maximise and minimise to its
/// left with `CHROME_BTN_GAP` between them; the system menu is 3 px from the
/// left edge.
fn draw_title_bar(cv: &mut Canvas, c: &FrameChrome) {
    let title_h = chrome_title_h(c.frame_flags, c.state, title_bar_height_for(c.title_face.px));

    if title_h > 0 {
        let title_color = if c.focused { c.colors.active } else { c.colors.inactive };
        let text_color = if c.focused { c.colors.active_text } else { c.colors.inactive_text };
        cv.fill_rect(c.x, c.top, c.x + c.cx, c.top + title_h, title_color);
        // Hairline separating the title bar from the menu bar / client below.
        cv.fill_rect(c.x, c.top + title_h - 1, c.x + c.cx, c.top + title_h, CHROME_SHADOW_COLOR);

        if c.state & WS_MINIMIZED != 0 {
            draw_minimized_icon(cv, c);
            return;
        }
        let btn_y = c.top + CHROME_BTN_INSET_Y;
        let btn_h = title_h - 2 * CHROME_BTN_INSET_Y - 1;
        let mut text_left = c.x + 4;
        if c.frame_flags & FCF_SYSMENU != 0 {
            draw_chrome_button(cv, c.x + SYSMENU_ICON_X, btn_y, btn_h, ButtonGlyph::SysMenu, c.icon);
            text_left = c.x + SYSMENU_ICON_X + CHROME_BTN_W + TITLE_TEXT_GAP;
        }

        // Right-side buttons: close, then maximise and minimise when present.
        let mut btn_x = c.x + c.cx - CHROME_BTN_MARGIN - CHROME_BTN_W;
        draw_chrome_button(cv, btn_x, btn_y, btn_h, ButtonGlyph::Close, None);
        if c.frame_flags & FCF_MAXBUTTON != 0 {
            btn_x -= CHROME_BTN_W + CHROME_BTN_GAP;
            let glyph = if c.state & WS_MAXIMIZED != 0 { ButtonGlyph::Restore } else { ButtonGlyph::Maximize };
            draw_chrome_button(cv, btn_x, btn_y, btn_h, glyph, None);
        }
        if let Some(glyph) = min_slot_glyph(c.frame_flags) {
            btn_x -= CHROME_BTN_W + CHROME_BTN_GAP;
            draw_chrome_button(cv, btn_x, btn_y, btn_h, glyph, None);
        }

        // Title text at the left, after the system-menu button, as OS/2
        // Warp 3 draws it (ADR-0149 addendum; ADR-0140 had centred it),
        // clipped so it never runs under the buttons.
        let face = FontSpec { cjk: c.cjk, ..c.title_face };
        let text_y = c.top + (title_h - face.px as i32) / 2;
        let avail = btn_x - 4 - text_left;
        let title = font::fit_text(c.title, avail.max(0), face);
        cv.text(text_left, text_y, title, text_color, face);
    }
}

use crate::loader::constants::frame_border_width as frame_border_px;
use crate::loader::pm_drag as loader_drag;
use crate::loader::pm_input as loader_input;

/// Draw a frame's border, only inside `clip`. A sizing border is a raised
/// bevel; a plain or dialog border is a dark outline with a face-coloured
/// inner ring. Draws nothing for a frame without a border.
fn draw_frame_border(cv: &mut Canvas, c: &FrameChrome, clip: Rect) {
    if frame_border_px(c.frame_flags) == 0 { return; }
    let (outer_lt, outer_rb) = if c.frame_flags & FCF_SIZEBORDER != 0 {
        (CHROME_LIGHT_COLOR, CHROME_SHADOW_COLOR)
    } else {
        (CHROME_SHADOW_COLOR, CHROME_SHADOW_COLOR)
    };
    let rings = [(outer_lt, outer_rb), (CHROME_FACE_COLOR, CHROME_FACE_COLOR)];
    for (i, &(lt, rb)) in rings.iter().enumerate().take(CHROME_BORDER_W as usize) {
        let i = i as i32;
        let (x0, y0, x1, y1) = (c.x + i, c.top + i, c.x + c.cx - i, c.top + c.cy - i);
        cv.fill(Rect::new(x0, y0, x1, y0 + 1), clip, lt);
        cv.fill(Rect::new(x0, y0, x0 + 1, y1), clip, lt);
        cv.fill(Rect::new(x0, y1 - 1, x1, y1), clip, rb);
        cv.fill(Rect::new(x1 - 1, y0, x1, y1), clip, rb);
    }
}

/// The frame of a window the desktop server draws itself (ADR-0231), of
/// `size`, over what is in it: a dialog's, with a title and a close button,
/// in the colours of `table`.
pub(super) fn draw_window_frame(cv: &mut Canvas, size: (i32, i32), title: &str, focused: bool, table: &crate::loader::pm_syscolor::SysColorTable) {
    let frame = FrameChrome { x: 0, top: 0, cx: size.0, cy: size.1, frame_flags: FCF_TITLEBAR | crate::loader::constants::FCF_DLGBORDER, title, focused,
                              cjk: FontSpec::system().cjk, colors: ChromeColors::of(table), title_face: FontSpec::system_bold(), state: 0, icon: None };
    draw_title_bar(cv, &frame);
    draw_frame_border(cv, &frame, Rect::at(0, 0, size.0, size.1));
}

/// Line height of the PM system font (pixels).
const GLYPH_H: i32 = font::SYSTEM_FONT_PX as i32;
use super::popup_menu::{MENU_EDGE_COLOR, SUBMENU_ARROW_X, draw_submenu_arrow};
#[cfg(test)]
use super::popup_menu::{MENU_BG_COLOR, MENU_TEXT_COLOR, MENU_DISABLED_TEXT};
use crate::loader::pm_types::{pulldown_text, pulldown_w, PULLDOWN_ACCEL_GAP, PULLDOWN_CHECK_X, PULLDOWN_TEXT_X};

/// `WARPINE_HOST_DUMP=<file>`: the desktop server's CPU compositor writes
/// its host pixels there (PPM) with each dump (HiDPI, ADR-0159).
pub const HOST_DUMP_ENV: &str = "WARPINE_HOST_DUMP";

/// The most keys held at once that a program lets go when its desktop
/// server died (ADR-0224).
const MAX_HELD_KEYS: usize = 32;

/// What a PM program says on stderr when its desktop server is gone.
pub const DESKTOP_LOST_NOTICE: &str =
    "warpine: the desktop server has ended; this program's windows are gone, so it ends too";

/// Draw a frame's menu bar and, when `open_item` (1-based) is non-zero, the
/// pull-down of that top-level item, into a desktop-space pixel buffer.
///
/// `(x0, bar_top)` is the bar's top-left corner in SDL screen space and
/// `bar_w` its width. Item geometry mirrors the `#Menu` hit-testing in
/// `Loader::dispatch_builtin_control` (same insets, widths and row height).
#[cfg(test)]
fn draw_menu_chrome(buf: &mut [u32], buf_w: usize, x0: i32, bar_top: i32, bar_w: i32,
                    items: &[MenuItem], open_item: u32) {
    let colors = super::popup_menu::MenuColors::default();
    let cv = &mut Canvas::pels(buf, buf_w);
    let open_x = draw_menu_bar(cv, x0, bar_top, bar_w, items, open_item, FontSpec::system(), &colors);
    if let (Some(drop_x), Some(parent)) = (open_x, menubar::drawn_pulldown(open_item).and_then(|i| items.get(i))) {
        draw_menu_pulldown(cv, drop_x, bar_top + menu_bar_height_for(FontSpec::system().px), parent,
                           pulldown_w(parent, FontSpec::system()), menubar::drawn_row(open_item), FontSpec::system(), &colors);
    }
}

/// Draw a menu bar, highlighting the open or keyboard-selected item of
/// `open_item` (a `pm_menubar::draw_state`). Returns the x of the item
/// whose pull-down shows, where the pull-down belongs.
#[allow(clippy::too_many_arguments)]
fn draw_menu_bar(cv: &mut Canvas, x0: i32, bar_top: i32, bar_w: i32,
                 items: &[MenuItem], open_item: u32, face: FontSpec, colors: &super::popup_menu::MenuColors) -> Option<i32> {
    // As its font makes it (round eight P1).
    let bar_h = menu_bar_height_for(face.px);
    let bar_bot = bar_top + bar_h;
    cv.fill_rect(x0, bar_top, x0 + bar_w, bar_bot, colors.bg);
    cv.fill_rect(x0, bar_bot - 1, x0 + bar_w, bar_bot, MENU_EDGE_COLOR);

    let text_y = bar_top + (bar_h - face.px as i32) / 2;
    let mut item_x = x0 + MENU_BAR_ITEM_INSET;
    let mut open_x = None;
    for (i, item) in items.iter().enumerate() {
        if item.style & MIS_SEPARATOR != 0 { continue; }
        let label_w = menu_bar_item_width(&item.text, face);
        let is_open = menubar::drawn_item(open_item) == Some(i);
        if is_open {
            let item = Rect::new(item_x, bar_top, item_x + label_w, bar_bot - 1);
            for (r, c) in super::popup_menu::selection_parts(item, colors) {
                cv.fill_rect(r.x0, r.y0, r.x1, r.y1, c);
            }
            if menubar::drawn_pulldown(open_item).is_some() {
                open_x = Some(item_x);
            }
        }
        let color = if is_open { colors.hilite_text }
            else if item.attr & MIA_DISABLED != 0 { colors.disabled } else { colors.text };
        cv.text(item_x + MENU_BAR_ITEM_PAD / 2, text_y, &menu_label(&item.text), color, face);
        item_x += label_w;
    }
    open_x
}

/// The largest side of a pre-rendered chrome pixmap (title bar, menu bar,
/// pull-down): as any surface's. The guest sets a frame's width and a
/// menu's items (and owner-drawn row heights), so the pixmaps must not grow
/// with them without bound; what lies past this would not fit on a desktop.
const MAX_CHROME_DIM: i32 = super::surface::MAX_SURFACE_DIM as i32;

/// Height of the pull-down listing `parent`'s children, at most
/// [`MAX_CHROME_DIM`]: its rows, then [`MENU_BOTTOM_PAD`] pels of the
/// menu's colour and the bottom edge, as OS/2 Warp 3 closes a pull-down
/// (an empty one has none).
fn pulldown_h(parent: &MenuItem, face: FontSpec) -> i32 {
    if parent.children.is_empty() { return 0; }
    let rows = parent.children.len() as i64 * i64::from(parent.row_h(face));
    (rows + i64::from(super::popup_menu::MENU_BOTTOM_PAD) + 1).min(i64::from(MAX_CHROME_DIM)) as i32
}

/// Draw the pull-down of `parent` with its top-left corner at
/// `(drop_x, bar_bot)`, row `hilite` highlighted (keyboard menu mode); it
/// is `w` (`pulldown_w(parent, face)`) × `pulldown_h(parent, face)`.
#[allow(clippy::too_many_arguments)]
fn draw_menu_pulldown(cv: &mut Canvas, drop_x: i32, bar_bot: i32, parent: &MenuItem, w: i32,
                      hilite: Option<usize>, face: FontSpec, colors: &super::popup_menu::MenuColors) {
    let drop_h = pulldown_h(parent, face);
    let (dx1, dy1) = (drop_x + w, bar_bot + drop_h);
    cv.fill_rect(drop_x, bar_bot, dx1, dy1, MENU_EDGE_COLOR);
    cv.fill_rect(drop_x + 1, bar_bot, dx1 - 1, dy1 - 1, colors.bg);
    // Rows are the owner's measured height when it measured them
    // (WM_MEASUREITEM, pm_owner.rs); text is centred in its row.
    let row_h = parent.row_h(face);
    let text_dy = (row_h - face.px as i32) / 2;
    for (ci, child) in parent.children.iter().enumerate() {
        // Rows below the buffer do not show (a pull-down taller than
        // `MAX_CHROME_DIM` is cut off there); stop before the row's top
        // could overflow.
        let row_top = i64::from(bar_bot) + ci as i64 * i64::from(row_h);
        if row_top >= i64::from(MAX_CHROME_DIM) { break; }
        let row_top = row_top as i32;
        if child.style & MIS_SEPARATOR != 0 {
            let sep_y = row_top + row_h / 2;
            cv.fill_rect(drop_x + 2, sep_y, dx1 - 2, sep_y + 1, MENU_EDGE_COLOR);
        } else if let Some(image) = &child.image {
            // MIS_OWNERDRAW: what the owner drew (pm_owner.rs), rows top
            // down, as wide as the pull-down was when it drew.
            let w = (image.len() / row_h.max(1) as usize).max(1);
            for (r, row) in image.chunks(w).enumerate() {
                for (c, &p) in row.iter().enumerate() {
                    cv.pel(drop_x + 1 + c as i32, row_top + r as i32, p);
                }
            }
        } else {
            let lit = hilite == Some(ci);
            if lit {
                // One pel of the menu's colour between the border and the
                // selection's frame, as in OS/2 Warp 3.
                let row = Rect::new(drop_x + 2, row_top, dx1 - 2, row_top.saturating_add(row_h));
                for (r, c) in super::popup_menu::selection_parts(row, colors) {
                    cv.fill_rect(r.x0, r.y0, r.x1, r.y1, c);
                }
            }
            // A disabled item is greyed; a checked one has a mark at the
            // right (MM_SETITEMATTR, pm_menuitems.rs).
            let color = if child.attr & MIA_DISABLED != 0 { colors.disabled }
                else if lit { colors.hilite_text } else { colors.text };
            if child.attr & MIA_CHECKED != 0 {
                super::popup_menu::draw_check(cv, dx1 - PULLDOWN_CHECK_X, row_top + row_h / 2, color);
            }
            if !child.children.is_empty() {
                draw_submenu_arrow(cv, dx1 - SUBMENU_ARROW_X, row_top + row_h / 2, color);
            }
            // Text after a tab is the item's accelerator, right-aligned
            // before the check mark's place (as in pop-up menus).
            let spec = face;
            let (label, accel) = pulldown_text(&child.text);
            cv.text(drop_x + PULLDOWN_TEXT_X, row_top + text_dy, &menu_label(label), color, spec);
            if !accel.is_empty() {
                let ax = dx1 - PULLDOWN_CHECK_X - PULLDOWN_ACCEL_GAP - font::text_width(accel, spec);
                cv.text(ax, row_top + text_dy, accel, color, spec);
            }
        }
    }
}

/// A mouse button as a pop-up menu's button bit (bit 0: button 1).
fn popup_button_bit(button: sdl3::mouse::MouseButton) -> u8 {
    match button {
        sdl3::mouse::MouseButton::Left => 1,
        sdl3::mouse::MouseButton::Right => 2,
        sdl3::mouse::MouseButton::Middle => 4,
        _ => 0,
    }
}

/// The message choosing item `id` of a pop-up menu posts: `WM_SYSCOMMAND`
/// for `MIS_SYSCOMMAND`, `WM_HELP` for `MIS_HELP`, else `WM_COMMAND`.
fn menu_command_msg(styles: &HashMap<u32, u16>, id: u32) -> u32 {
    let style = styles.get(&id).copied().unwrap_or(0);
    if style & MIS_SYSCOMMAND != 0 { WM_SYSCOMMAND } else if style & MIS_HELP != 0 { WM_HELP } else { WM_COMMAND }
}

/// The scroll messages a wheel event makes: `steps` notches up (positive)
/// or down as `WM_VSCROLL` `SB_LINEUP` / `SB_LINEDOWN`, and `h_steps`
/// right (positive) or left as `WM_HSCROLL` `SB_LINERIGHT` / `SB_LINELEFT`,
/// each `lines_each` lines (round six: the horizontal wheel).
fn wheel_scrolls(steps: i32, h_steps: i32, lines_each: u32) -> Vec<(u32, u32)> {
    use crate::loader::constants::{SB_LINEDOWN, SB_LINELEFT, SB_LINERIGHT, SB_LINEUP, WM_HSCROLL, WM_VSCROLL};
    let lines = |n: i32| n.unsigned_abs() as usize * lines_each as usize;
    let v = (WM_VSCROLL, if steps > 0 { SB_LINEUP } else { SB_LINEDOWN });
    let h = (WM_HSCROLL, if h_steps > 0 { SB_LINERIGHT } else { SB_LINELEFT });
    std::iter::repeat_n(v, lines(steps)).chain(std::iter::repeat_n(h, lines(h_steps))).collect()
}

/// Queue owner call `kind` for menu window `menu` (none for 0) and wake
/// the owner's thread with `WM_NULL` to the menu: the call runs when that
/// thread has dispatched it (`pm_owner.rs`).
fn menu_owner_call(shared: &SharedState, menu: u32, kind: OwnerCallKind) {
    if menu == 0 { return; }
    let queued = {
        let mut wm = shared.window_mgr.lock_or_recover();
        wm.is_window(menu) && wm.queue_owner_call(OwnerCall { control: menu, kind })
    };
    if queued { push_msg(shared, menu, crate::loader::WM_NULL, 0, 0); }
}

/// The `MIS_*` styles of `items` and of their submenus' items, by id.
fn collect_styles(items: &[MenuItem], styles: &mut HashMap<u32, u16>) {
    for m in items {
        if m.children.is_empty() {
            styles.insert(m.id as u32, m.style);
        }
        collect_styles(&m.children, styles);
    }
}

// ── Compositor: chrome cache, frame placement, damage ─────────────────────

/// An open pull-down, pre-rendered (`w` × `h`; `pm_types::pulldown_w`).
struct Pulldown {
    /// Offset of its left edge from the menu bar's left edge.
    dx: i32,
    w: i32,
    h: i32,
    pixels: Vec<u32>,
    /// The item it lists the children of, as indices from the menu bar's
    /// items down, and its highlighted row: what draws it again at a
    /// scale ([`ChromeCache::paint_pulldown`]).
    path: Vec<usize>,
    hilite: Option<usize>,
}

/// A frame's menu bar as last rendered.
struct MenuChrome {
    items: Vec<MenuItem>,
    /// What shows: the open or highlighted item and row
    /// (`pm_menubar::draw_state`).
    open_item: u32,
    bar_w: i32,
    /// `bar_w` × the bar's height in `face` (`menu_bar_height_for`).
    bar_px: Vec<u32>,
    pulldown: Option<Pulldown>,
    /// The open cascades, level by level (`pm_menubar::Cascade`, encoded;
    /// 0 = none).
    cascade: [u32; menubar::MAX_CASCADE_DEPTH],
    /// Their pictures, level by level, each with the row it opens from
    /// (`dx` unused).
    cascade_pd: Vec<(usize, Pulldown)>,
    /// The face its items are drawn and measured in (the pull-downs'
    /// widths follow it).
    face: FontSpec,
}

/// Pre-rendered chrome of one frame: title bar, menu bar and open pull-down.
///
/// Chrome changes only when a frame's title, width, flags, focus or menu do,
/// so it is rendered into pixmaps once and copied into the desktop on each
/// composite, instead of rasterising title and menu text every time. The
/// window state is compared with the cached copy under the window-manager
/// lock without allocating; only a change copies it, and the pixmaps are
/// re-rendered after the lock is released.
struct ChromeCache {
    title: String,
    cx: i32,
    frame_flags: u32,
    /// `WS_MINIMIZED` / `WS_MAXIMIZED`.
    state: u32,
    focused: bool,
    /// Regional face of CJK text in the title and menus.
    cjk: CjkRegion,
    /// Title-bar colours.
    colors: ChromeColors,
    /// The title's and the menu's faces (presentation parameters).
    fonts: crate::loader::ChromePresFonts,
    /// The frame's icon picture (`WM_SETICON`).
    icon: Option<Arc<super::pointer::PointerImage>>,
    /// `cx` × `title_bar_h(frame_flags, self.title_h())`.
    title_px: Vec<u32>,
    menu: Option<MenuChrome>,
    /// The pixmaps do not match the fields yet.
    stale: bool,
}

impl ChromeCache {
    fn new() -> Self {
        ChromeCache { title: String::new(), cx: 0, frame_flags: 0, state: 0, focused: false, cjk: CjkRegion::Auto,
                      colors: ChromeColors::default(), icon: None, title_px: Vec::new(), menu: None, stale: true,
                      fonts: crate::loader::ChromePresFonts { title: FontSpec::system_bold(), menu: FontSpec::system() } }
    }

    /// Bring the cached state up to date; returns whether it changed (or
    /// was never rendered), in which case the frame's chrome must be redrawn.
    #[allow(clippy::too_many_arguments)]
    fn sync(&mut self, title: &str, cx: i32, frame_flags: u32, state: u32, focused: bool,
            menu: Option<(&[MenuItem], u32, [u32; menubar::MAX_CASCADE_DEPTH])>, bar_w: i32) -> bool {
        let mut changed = self.stale;
        // The pixmaps are `cx` and `bar_w` wide: bounded, whatever width
        // the guest gave its frame (a wider frame's chrome is cut off at
        // `MAX_CHROME_DIM`; `blit_clipped` copies no more than there is).
        let (cx, bar_w) = (cx.clamp(0, MAX_CHROME_DIM), bar_w.clamp(0, MAX_CHROME_DIM));
        if self.title != title {
            self.title.clear();
            self.title.push_str(title);
            changed = true;
        }
        if (self.cx, self.frame_flags, self.state, self.focused) != (cx, frame_flags, state, focused) {
            (self.cx, self.frame_flags, self.state, self.focused) = (cx, frame_flags, state, focused);
            changed = true;
        }
        match (menu, &self.menu) {
            (None, None) => {}
            (Some((items, open, cascade)), Some(m))
                if m.open_item == open && m.cascade == cascade && m.bar_w == bar_w && m.items == items => {}
            (menu, _) => {
                self.menu = menu.map(|(items, open_item, cascade)| MenuChrome {
                    items: items.to_vec(), open_item, bar_w, bar_px: Vec::new(), pulldown: None,
                    cascade, cascade_pd: Vec::new(), face: FontSpec::system_bold(),
                });
                changed = true;
            }
        }
        self.stale = changed;
        changed
    }

    /// Use `cjk` for CJK text from now on; returns whether it changed (the
    /// chrome must then be redrawn, as after [`ChromeCache::sync`]).
    fn set_cjk(&mut self, cjk: CjkRegion) -> bool {
        let changed = self.cjk != cjk;
        self.cjk = cjk;
        self.stale |= changed;
        changed
    }

    /// Show `icon` as the frame's icon from now on; returns whether it
    /// changed (the chrome must then be redrawn).
    fn set_icon(&mut self, icon: Option<&Arc<super::pointer::PointerImage>>) -> bool {
        let changed = match (&self.icon, icon) {
            (None, None) => false,
            (Some(a), Some(b)) => !Arc::ptr_eq(a, b),
            _ => true,
        };
        if changed { self.icon = icon.cloned(); }
        self.stale |= changed;
        changed
    }

    /// Draw the title and the menu in `fonts` from now on; returns whether
    /// they changed (the chrome must then be redrawn).
    fn set_fonts(&mut self, fonts: crate::loader::ChromePresFonts) -> bool {
        let changed = self.fonts != fonts;
        self.fonts = fonts;
        self.stale |= changed;
        changed
    }

    /// Draw the title bar in `colors` from now on; returns whether they
    /// changed (the chrome must then be redrawn).
    fn set_colors(&mut self, colors: ChromeColors) -> bool {
        let changed = self.colors != colors;
        self.colors = colors;
        self.stale |= changed;
        changed
    }

    /// The title bar's height with `FCF_TITLEBAR`: its font's (round eight P1).
    fn title_h(&self) -> i32 { title_bar_height_for(self.fonts.title.px) }

    /// The menu bar's height: its font's (round eight P1).
    fn menu_h(&self) -> i32 { menu_bar_height_for(self.fonts.menu.px) }

    /// The title bar's state with its top-left at `(x, top)`.
    fn frame_chrome(&self, x: i32, top: i32) -> FrameChrome<'_> {
        FrameChrome { icon: self.icon.as_deref(), colors: self.colors, title_face: self.fonts.title,
            x, top, cx: self.cx, cy: chrome_title_h(self.frame_flags, self.state, self.title_h()), frame_flags: self.frame_flags,
            title: &self.title, focused: self.focused, state: self.state, cjk: self.cjk }
    }

    /// Paint the title bar with its top-left at `(x, top)` on `cv` (pels
    /// or host pixels at a scale, HiDPI step 4).
    fn paint_title(&self, cv: &mut Canvas, x: i32, top: i32) {
        if self.cx > 0 && chrome_title_h(self.frame_flags, self.state, self.title_h()) > 0 {
            draw_title_bar(cv, &self.frame_chrome(x, top));
        }
    }

    /// Paint the menu bar with its top-left at `(x, top)` on `cv`; the x
    /// of the item whose pull-down shows, relative to `x`.
    fn paint_menu_bar(&self, cv: &mut Canvas, x: i32, top: i32) -> Option<i32> {
        let m = self.menu.as_ref().filter(|m| m.bar_w > 0)?;
        draw_menu_bar(cv, x, top, m.bar_w, &m.items, m.open_item, m.face, &self.colors.menu).map(|ox| ox - x)
    }

    /// Paint `pd` (the pull-down or one of its cascades) with its top-left
    /// at the origin of `cv`.
    fn paint_pulldown(&self, cv: &mut Canvas, pd: &Pulldown) {
        self.paint_pulldown_at(cv, pd, (0, 0));
    }

    /// Paint `pd` with its top-left at `(x, y)` on `cv`.
    fn paint_pulldown_at(&self, cv: &mut Canvas, pd: &Pulldown, (x, y): (i32, i32)) {
        let Some(m) = &self.menu else { return };
        let mut items = &m.items;
        let mut parent = None;
        for &i in &pd.path {
            let Some(item) = items.get(i) else { return };
            parent = Some(item);
            items = &item.children;
        }
        if let Some(parent) = parent {
            draw_menu_pulldown(cv, x, y, parent, pd.w, pd.hilite, m.face, &self.colors.menu);
        }
    }

    /// Re-render the pixmaps if the state changed since the last render.
    fn render(&mut self) {
        if !std::mem::take(&mut self.stale) { return; }
        let (w, th) = (self.cx.max(0) as usize, chrome_title_h(self.frame_flags, self.state, self.title_h()));
        let mut title_px = vec![0; w * th as usize];
        if !title_px.is_empty() {
            self.paint_title(&mut Canvas::pels(&mut title_px, w), 0, 0);
        }
        self.title_px = title_px;
        let menu_face = FontSpec { cjk: self.cjk, ..self.fonts.menu };
        let Some(m) = &mut self.menu else { return };
        m.face = menu_face;
        let bw = m.bar_w.max(0) as usize;
        let mut bar_px = vec![0; bw * menu_bar_height_for(menu_face.px) as usize];
        let open_x = if bw > 0 { self.paint_menu_bar(&mut Canvas::pels(&mut bar_px, bw), 0, 0) } else { None };
        let Some(m) = &mut self.menu else { return };
        m.bar_px = bar_px;
        let mut pulldowns = Vec::new();
        let open = menubar::drawn_pulldown(m.open_item).and_then(|i| m.items.get(i).map(|p| (i, p)));
        if let (Some(dx), Some((i, parent))) = (open_x, open) && pulldown_h(parent, menu_face) > 0 {
            let (w, h) = (pulldown_w(parent, menu_face), pulldown_h(parent, menu_face));
            pulldowns.push(Pulldown { dx, w, h, pixels: Vec::new(), path: vec![i], hilite: menubar::drawn_row(m.open_item) });
            // The open cascades, level by level (pm_menubar.rs).
            let mut parent = parent;
            let mut path = vec![i];
            for c in m.cascade.iter().map_while(|&v| menubar::Cascade::decode(v)) {
                let Some(sub) = parent.children.get(c.row).filter(|s| pulldown_h(s, menu_face) > 0) else { break };
                path.push(c.row);
                let (w, h) = (pulldown_w(sub, menu_face), pulldown_h(sub, menu_face));
                pulldowns.push(Pulldown { dx: 0, w, h, pixels: Vec::new(), path: path.clone(), hilite: c.hilite });
                parent = sub;
            }
        }
        for pd in &mut pulldowns {
            let mut pixels = vec![0; pd.w as usize * pd.h as usize];
            self.paint_pulldown(&mut Canvas::pels(&mut pixels, pd.w as usize), pd);
            pd.pixels = pixels;
        }
        let Some(m) = &mut self.menu else { return };
        let mut it = pulldowns.into_iter();
        m.pulldown = it.next();
        m.cascade_pd = it.map(|pd| (*pd.path.last().expect("a cascade has a row"), pd)).collect();
    }
}

/// Where the parts of one frame land on the desktop (screen coordinates).
#[derive(Debug, Clone, PartialEq)]
struct FramePlacement {
    hwnd: u32,
    frame_flags: u32,
    /// The whole frame window.
    frame: Rect,
    /// Title bar (empty without `FCF_TITLEBAR`).
    title: Rect,
    /// Menu bar (empty without a menu).
    menu_bar: Rect,
    /// Open pull-down (empty when none is open); may extend past the frame.
    pulldown: Rect,
    /// The open cascades, level by level (empty when not open).
    cascades: [Rect; menubar::MAX_CASCADE_DEPTH],
    /// How its open menus are drawn while they fade in (ADR-0216).
    fade: Fade,
    /// Client area, where the frame buffer is drawn (clamped to its size).
    client: Rect,
    /// The frame buffer fills `client`, so every pixel of `frame` is painted
    /// and frames below are hidden.
    opaque: bool,
}

impl FramePlacement {
    /// Everything the frame paints: the frame plus an open pull-down and
    /// its cascade.
    fn extent(&self) -> Rect {
        self.cascades.iter().fold(self.frame.union(&self.pulldown), |r, c| r.union(c))
    }

    /// The frame alone, its open menus left out, moved by `(dx, dy)`: how
    /// its picture for an effect is painted (ADR-0216).
    fn alone(&self, (dx, dy): (i32, i32)) -> FramePlacement {
        let to = |r: &Rect| if r.is_empty() { Rect::EMPTY } else { r.offset(dx, dy) };
        FramePlacement {
            hwnd: self.hwnd, frame_flags: self.frame_flags, opaque: self.opaque, frame: to(&self.frame),
            title: to(&self.title), menu_bar: to(&self.menu_bar), client: to(&self.client),
            pulldown: Rect::EMPTY, cascades: [Rect::EMPTY; menubar::MAX_CASCADE_DEPTH], fade: Fade::OVER,
        }
    }
}

/// Lay out a frame at OS/2 position `(x, y)` (bottom-left origin) with size
/// `cx` × `cy` on a desktop `desktop_h` pixels tall. `pulldown` is the open
/// pull-down's `(offset from the menu bar's left edge, height)`; `fb` the
/// frame buffer's size. `bars`: the title bar's height with `FCF_TITLEBAR`
/// and the menu bar's, `None` without a menu (their fonts', round eight P1).
#[allow(clippy::too_many_arguments)]
fn place_frame(hwnd: u32, x: i32, y: i32, cx: i32, cy: i32, (frame_flags, state): (u32, u32), bars: (i32, Option<i32>),
               pulldown: Option<(i32, i32, i32)>, fb: (u32, u32), desktop_h: i32) -> FramePlacement {
    let top = desktop_h - y - cy;
    let th = chrome_title_h(frame_flags, state, bars.0);
    let bw = frame_border_px(frame_flags);
    let has_menu = bars.1.is_some();
    let mh = bars.1.unwrap_or(0);
    let client = Rect::new(x + bw, top + th + mh, x + cx - bw, top + cy);
    FramePlacement {
        hwnd,
        frame_flags,
        frame: Rect::at(x, top, cx, cy),
        title: Rect::at(x, top, cx, th),
        menu_bar: if has_menu { Rect::at(x + bw, top + th, cx - 2 * bw, mh) } else { Rect::EMPTY },
        pulldown: pulldown
            .map(|(dx, w, h)| Rect::at(x + bw + dx, top + th + mh, w, h))
            .unwrap_or(Rect::EMPTY),
        cascades: [Rect::EMPTY; menubar::MAX_CASCADE_DEPTH],
        fade: Fade::OVER,
        client,
        opaque: fb.0 as i32 >= client.width() && fb.1 as i32 >= client.height(),
    }
}

/// Where the open cascades of `menu` land with the frame at `p`
/// (`pm_menubar::cascade_places`), level by level; empty without them.
fn cascade_rects(p: &FramePlacement, menu: Option<&MenuChrome>) -> [Rect; menubar::MAX_CASCADE_DEPTH] {
    let mut out = [Rect::EMPTY; menubar::MAX_CASCADE_DEPTH];
    let Some(m) = menu else { return out };
    if p.pulldown.is_empty() { return out; }
    let Some(parent) = menubar::drawn_pulldown(m.open_item).and_then(|i| m.items.get(i)) else { return out };
    let chain: Vec<menubar::Cascade> = m.cascade.iter().map_while(|&v| menubar::Cascade::decode(v)).collect();
    let at = (p.pulldown.x0 - p.frame.x0, p.pulldown.y0 - p.frame.y0);
    let places = menubar::cascade_places(parent, &chain, at, (p.frame.width(), p.frame.height()), m.face);
    for ((k, ((x, y), _)), (_, pd)) in places.into_iter().enumerate().zip(&m.cascade_pd) {
        out[k] = Rect::at(p.frame.x0 + x, p.frame.y0 + y, pd.w, pd.h);
    }
    out
}

/// Draw one frame — client content, title bar, border, menu bar and
/// pull-down, in that order — into the desktop buffer, only inside `clip`.
/// Whether frame `hwnd` in min / max `state` casts a shadow (ADR-0195):
/// every frame but a maximized or minimized one and the session's desktop
/// (`desktop`, which lies flat on the screen). The LaunchPad floats over
/// the desktop and casts one; the Task Bar does too since the ADR's
/// addendum of 2026-12-17, on the maintainer's request.
fn casts_shadow(hwnd: u32, state: u32, desktop: u32) -> bool {
    state == 0 && hwnd != desktop
}

/// With `shadows`, each open pull-down's and cascade's shadow first
/// (ADR-0195; the compositor's own drawing, never a client's picture).
fn draw_placed_frame(buf: &mut [u32], buf_w: usize, p: &FramePlacement,
                     fb: &Surface, chrome: &ChromeCache, clip: Rect, shadows: bool) {
    let blit = |buf: &mut [u32], px: &[u32], src_w: i32, at: Rect| {
        blit_clipped(buf, buf_w, px, src_w.max(1) as usize, at.x0, at.y0, at.width(), at.height(), clip);
    };
    blit(buf, &fb.buffer, fb.width as i32, p.client);
    blit(buf, &chrome.title_px, chrome.cx, p.title);
    draw_frame_border(&mut Canvas::pels(buf, buf_w), &FrameChrome { icon: None, colors: Default::default(), title_face: FontSpec::system_bold(),
        x: p.frame.x0, top: p.frame.y0, cx: p.frame.width(), cy: p.frame.height(),
        frame_flags: p.frame_flags, title: "", focused: false, state: 0, cjk: CjkRegion::Auto,
    }, clip);
    if let Some(m) = &chrome.menu {
        blit(buf, &m.bar_px, m.bar_w, p.menu_bar);
        if shadows { super::shadow::draw_menus(buf, buf_w, 1.0, (0, 0), &open_menus(p, m), clip); }
        for (pd, r, opacity) in menu_pictures(p, m) {
            match opacity {
                effects::OPAQUE => blit(buf, &pd.pixels, pd.w, r),
                _ => effects::fade(buf, buf_w, &pd.pixels, pd.w.max(1) as usize, (r.x0, r.y0), clip.intersect(&r), opacity),
            }
        }
    }
}

/// Frame `p`'s open pull-down and cascades with their pictures in `m`,
/// where they go and how opaque they are (ADR-0216).
fn menu_pictures<'a>(p: &'a FramePlacement, m: &'a MenuChrome) -> impl Iterator<Item = (&'a Pulldown, Rect, u32)> {
    m.pulldown.iter().map(|pd| (0, pd, p.pulldown))
        .chain(m.cascade_pd.iter().zip(p.cascades).enumerate().map(|(k, ((_, c), r))| (k + 1, c, r)))
        .filter(|(_, _, r)| !r.is_empty()).map(|(level, pd, r)| (pd, r, p.fade.of(level)))
}

/// Their boxes and opacities, which shade as one group (ADR-0195).
fn open_menus(p: &FramePlacement, m: &MenuChrome) -> Vec<(Rect, u32)> {
    menu_pictures(p, m).map(|(_, r, opacity)| (r, opacity)).collect()
}

/// [`draw_placed_frame`] at the scale `dp` (HiDPI steps 2b and 4, ADR-0159):
/// draw frame `p` into `host`, a picture in host pixels (rows `hw` long)
/// whose top-left is pel `origin` of `p`'s coordinates, only inside pel
/// rectangle `clip`: the client from its surface's copy in host pixels
/// (its pels enlarged without one), the text cursor's cells enlarged over
/// it, then the title bar, border, menu bar and open pull-downs painted at
/// the scale.
#[allow(clippy::too_many_arguments)]
fn draw_placed_frame_at_scale(host: &mut [u32], hw: usize, dp: f64, origin: (i32, i32), p: &FramePlacement,
                              fb: &mut Surface, chrome: &ChromeCache, cursor: Option<&CursorMark>, clip: Rect,
                              shadows: bool) {
    // The menus' shadows reach past the frame's extent (ADR-0195): a clip
    // that misses the extent still draws them (code review, round four: a
    // repaint of the shadow alone skipped it); otherwise they are drawn
    // after the frame's body, before the menus, below.
    let shade_clip = clip;
    let clip = clip.intersect(&p.extent());
    if clip.is_empty() {
        if shadows && let Some(m) = &chrome.menu {
            super::shadow::draw_menus(host, hw, dp, origin, &open_menus(p, m), shade_clip);
        }
        return;
    }
    let c0 = (p.client.x0, p.client.y0);
    let shown = p.client.intersect(&Rect::at(c0.0, c0.1, fb.width as i32, fb.height as i32)).intersect(&clip);
    if !shown.is_empty() {
        let src = shown.offset(-c0.0, -c0.1);
        let cv = &mut Canvas::at(host, hw, dp, origin);
        let hs = fb.hires_rect(src);
        match fb.hires() {
            Some(h) => cv.host_pixels((shown.x0, shown.y0), &h.buffer, h.width as usize, (hs.x0, hs.y0), shown),
            None => {
                let mut pels = Vec::new();
                compositor::copy_rect(&fb.buffer, fb.width as usize, src, &mut pels);
                cv.image(shown, &pels, shown);
            }
        }
        // The cursor's cells, enlarged from the pels with it laid over them.
        if let Some(c) = cursor {
            let cr = c.surface_rect(fb.height).offset(c0.0, c0.1).intersect(&compositor::cursor_clip(p)).intersect(&shown);
            if !cr.is_empty() {
                let mut pels = Vec::new();
                compositor::copy_rect(&fb.buffer, fb.width as usize, cr.offset(-c0.0, -c0.1), &mut pels);
                c.apply(&mut pels, cr.width() as usize, (c0.0 - cr.x0, c0.1 - cr.y0), fb.height,
                        Rect::at(0, 0, cr.width(), cr.height()));
                cv.image(cr, &pels, cr);
            }
        }
    }
    paint_part(host, hw, dp, origin, p.title, clip, effects::OPAQUE, |cv| chrome.paint_title(cv, p.title.x0, p.title.y0));
    draw_frame_border(&mut Canvas::at(host, hw, dp, origin), &FrameChrome { icon: None, colors: Default::default(),
        title_face: FontSpec::system_bold(), x: p.frame.x0, top: p.frame.y0, cx: p.frame.width(), cy: p.frame.height(),
        frame_flags: p.frame_flags, title: "", focused: false, state: 0, cjk: CjkRegion::Auto,
    }, clip.intersect(&p.frame));
    paint_part(host, hw, dp, origin, p.menu_bar, clip, effects::OPAQUE, |cv| { chrome.paint_menu_bar(cv, p.menu_bar.x0, p.menu_bar.y0); });
    if let Some(m) = &chrome.menu {
        if shadows { super::shadow::draw_menus(host, hw, dp, origin, &open_menus(p, m), shade_clip); }
        for (pd, r, opacity) in menu_pictures(p, m) {
            paint_part(host, hw, dp, origin, r, clip, opacity, |cv| chrome.paint_pulldown_at(cv, pd, (r.x0, r.y0)));
        }
    }
}

/// Paint pel rectangle `r` of a picture in host pixels at `dp` (`host`,
/// rows `hw` long, its top-left at pel `origin`) with `paint`, given a
/// canvas of `r`'s cells alone, so nothing passes its edges; only inside
/// pel rectangle `clip`, blended with `opacity`.
#[allow(clippy::too_many_arguments)]
fn paint_part(host: &mut [u32], hw: usize, dp: f64, origin: (i32, i32), r: Rect, clip: Rect, opacity: u32,
              paint: impl FnOnce(&mut Canvas)) {
    let clip = clip.intersect(&r);
    let probe = Canvas::new(&mut [], 1, dp);
    let hr = probe.host_rect(r);
    if clip.is_empty() || hr.width() > MAX_CHROME_DIM * 4 || hr.height() > MAX_CHROME_DIM * 4 { return; }
    let pw = hr.width() as usize;
    let mut part = vec![0u32; pw * hr.height() as usize];
    paint(&mut Canvas::at(&mut part, pw, dp, (r.x0, r.y0)));
    let cv = &mut Canvas::at(host, hw, dp, origin);
    match opacity {
        effects::OPAQUE => cv.host_pixels((r.x0, r.y0), &part, pw, (0, 0), clip),
        _ => cv.faded_pixels((r.x0, r.y0), &part, pw, clip, opacity),
    }
}

/// Paint `pd` (an open pull-down or cascade of `chrome`) in host pixels
/// at `dp`: `(pixels, width)`.
fn paint_pulldown_at_scale(chrome: &ChromeCache, pd: &Pulldown, dp: f64) -> (Vec<u32>, usize) {
    let probe = Canvas::new(&mut [], 1, dp);
    let (w, h) = (probe.g(pd.w).max(0) as usize, probe.g(pd.h).max(0) as usize);
    let mut pixels = vec![0u32; w * h];
    chrome.paint_pulldown(&mut Canvas::new(&mut pixels, w, dp), pd);
    (pixels, w)
}

/// Longest parent chain followed when mapping a dirty window to its frame.
const MAX_PARENT_DEPTH: usize = 64;

/// The frame in the Z-order that `hwnd` is drawn as part of: `hwnd` itself,
/// the frame of a client, or the frame above a control. `None` for windows
/// the compositor does not draw.
/// The desktop rectangles a frame that stayed in place must redraw: its
/// surface's `changes` (surface coordinates, top row first) and its text
/// cursor's cells before and after, moved to the frame's client area and
/// cut to it (the surface's pels outside it are not shown).
fn changed_on_desktop(p: &FramePlacement, changes: Vec<Rect>, cursors: [Option<&CursorMark>; 2], height: u32) -> Vec<Rect> {
    let (dx, dy) = (p.client.x0, p.client.y0);
    changes.into_iter()
        .chain(cursors.into_iter().flatten().map(|c| c.surface_rect(height)))
        .map(|r| r.offset(dx, dy).intersect(&p.client))
        .filter(|r| !r.is_empty())
        .collect()
}

fn owning_frame(wm: &WindowManager, hwnd: u32) -> Option<u32> {
    let mut h = hwnd;
    for _ in 0..MAX_PARENT_DEPTH {
        if wm.z_order.contains(&h) { return Some(h); }
        let frame = wm.client_to_frame(h);
        if frame != h && wm.z_order.contains(&frame) { return Some(frame); }
        h = wm.get_window(h)?.parent;
        if h == 0 { return None; }
    }
    None
}

/// Active window-drag state (VDR-D3).
struct DragState {
    /// HWND of the frame being dragged.
    hwnd: u32,
    /// Horizontal offset (SDL pixels) from the frame's left edge to the press point.
    anchor_x: i32,
    /// Vertical offset (SDL pixels) from the top of the frame in SDL coords to the press point.
    anchor_y_sdl: i32,
    /// The frame was minimized when pressed: released without moving,
    /// the press opens its system menu, as on OS/2's desktop (Warpine's
    /// reading, unverified; a double click still restores the frame).
    minimized: bool,
    /// The pointer moved since the press.
    moved: bool,
}

/// How long a press on a subclassed frame's chrome waits for its frame's
/// `WM_HITTEST` answer before it is carried out anyway (ADR-0058 addendum
/// 2026-12-11): a busy program's frame can still be moved and closed.
const CHROME_ANSWER_WAIT: Duration = Duration::from_secs(1);

/// A press on a subclassed frame's chrome waiting for the frame's
/// `WM_HITTEST` answer (`InputEvent::Chrome`, ADR-0058 addendum).
struct PendingChrome {
    id: u32,
    hwnd: u32,
    hit: ChromeHit,
    edge: Option<ResizeEdge>,
    state: u32,
    button: sdl3::mouse::MouseButton,
    clicks: u8,
    x: i32,
    y: i32,
    at: Instant,
    /// The button came up meanwhile: a move or size is not started late.
    released: bool,
}

/// Which edge or corner is being resized (VDR-C5).
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum ResizeEdge {
    N, S, E, W, NE, NW, SE, SW,
}

/// Active resize-drag state (VDR-C5).
struct ResizeState {
    hwnd:    u32,
    edge:    ResizeEdge,
    /// SDL cursor position at press.
    press_x: i32,
    press_y: i32,
    /// Window geometry at press time (OS/2 coords).
    orig_x: i32, orig_y: i32, orig_cx: i32, orig_cy: i32,
    /// The latest rectangle the pointer asks for, not yet applied: a live
    /// resize applies it once per frame (`apply_live_resize`).
    target: Option<(i32, i32, i32, i32)>,
}

/// How long a live resize waits for the program to repaint at the new size,
/// and a composite for a paint in progress to end, before the frame is
/// shown anyway (ADR-0052 addendum): long enough for a program that paints
/// promptly, short enough that a slow one cannot stall the screen.
const RESIZE_SYNC_TIMEOUT: Duration = Duration::from_millis(50);
/// While a live resize waits for the repaint, how often the loop looks
/// again (the program's drawing also wakes it).
const RESIZE_SYNC_POLL: Duration = Duration::from_millis(2);

/// Whether a composite still waits for a frame given a new size to be
/// repainted (`pending`) since `since`: at most [`RESIZE_SYNC_TIMEOUT`].
fn resize_holds(pending: bool, since: Instant, now: Instant) -> bool {
    pending && now.saturating_duration_since(since) < RESIZE_SYNC_TIMEOUT
}

/// A paint in progress: its presentation space and when it began.
type Paint = (u32, Instant);

/// Holds composites back while a changed frame is being painted, so a
/// half-drawn window is never shown (ADR-0052 addendum), for at most
/// [`RESIZE_SYNC_TIMEOUT`] per paint: a paint that outlasts it (a program
/// that opens a message box in `WM_PAINT`) is not waited for again, so it
/// cannot slow the program's other windows to one composite per timeout.
#[derive(Debug, Default)]
struct PaintGate {
    /// Since when composites wait.
    since: Option<Instant>,
    /// Paints already waited for in full.
    overdue: Vec<Paint>,
}

impl PaintGate {
    /// Whether the composite due at `now` waits: `painting` are the paints
    /// of changed frames, `all` every paint in progress.
    fn holds(&mut self, painting: &[Paint], all: &[Paint], now: Instant) -> bool {
        // Paints that ended are forgotten (a later one is a new paint).
        self.overdue.retain(|p| all.contains(p));
        let fresh: Vec<Paint> = painting.iter().copied().filter(|p| !self.overdue.contains(p)).collect();
        if fresh.is_empty() {
            self.since = None;
            return false;
        }
        let since = *self.since.get_or_insert(now);
        if now.saturating_duration_since(since) < RESIZE_SYNC_TIMEOUT {
            return true;
        }
        self.overdue.extend(fresh);
        self.since = None;
        false
    }

    /// Whether composites are waiting now.
    fn waiting(&self) -> bool { self.since.is_some() }
}

/// A frame as the compositor takes it from the window manager: its
/// geometry and its surface, read under the lock (`composite_and_present`).
struct Snap {
    hwnd: u32,
    x: i32,
    y: i32,
    cx: i32,
    cy: i32,
    frame_flags: u32,
    /// `WS_MINIMIZED` / `WS_MAXIMIZED`.
    state: u32,
    has_menu: bool,
    /// Its title and menu bars' heights (their fonts', round eight P1).
    title_h: i32,
    menu_h: i32,
    surface: SharedSurface,
    /// Whether it casts a shadow (ADR-0195).
    shadow: bool,
    /// Whether it may be animated (ADR-0216).
    animated: bool,
}

impl Snap {
    /// How large the effects see it.
    fn shown_as(&self) -> State {
        if self.state & WS_MINIMIZED != 0 { State::Icon } else if self.state & WS_MAXIMIZED != 0 { State::Maximized } else { State::Normal }
    }
}

/// What an open pop-up menu belongs to: where its choice goes.
enum PopupOwner {
    /// The VIO window's system menu (`vio_command`).
    Vio,
    /// A PM frame's system menu: `WM_SYSCOMMAND(SC_*)` to the frame.
    Frame(u32),
    /// A `WinPopupMenu` menu: notifications go to `owner`; `styles` holds
    /// the items' `MIS_*` styles by id (`MIS_SYSCOMMAND` / `MIS_HELP`);
    /// `menu` is the menu window (0: Warpine's own, the window list), whose
    /// owner gets `WM_MENUSELECT` / `WM_MENUEND` as owner calls.
    Menu { owner: u32, menu: u32, styles: HashMap<u32, u16> },
}

/// A keyboard move or size of a PM frame in progress (`frame_track.rs`).
struct FrameTrack {
    frame: u32,
    track: super::frame_track::KeyTrack,
    /// The client's size when tracking started (for `WM_SIZE` at the end).
    client: (i32, i32),
    /// Where the pointer was last seen during the tracking (PM
    /// coordinates), for the pointer taking it over; `None` until it moves.
    pointer: Option<(i32, i32)>,
}

/// SDL-backed Presentation Manager renderer.
///
/// VDR-A: one SDL window (the desktop); each PM frame/dialog is drawn into
/// its surface (`WindowManager::surfaces`) by the API threads.
/// `PresentBuffer` composites all visible frames onto the desktop surface using
/// window positions from `SharedState::window_mgr`.
///
/// Created on the main thread; must stay on the main thread for the duration
/// of `run_pm_loop`.
pub struct SdlRenderer {
    /// Where the desktop is shown: a window of this process, or the
    /// session's desktop server (ADR-0052).
    host: Host,
    /// Frame → pre-rendered title bar, menu bar and pull-down.
    chrome: HashMap<u32, ChromeCache>,
    /// Frame → desktop area it covered at the last composite; what must be
    /// redrawn when it moves, changes or disappears.
    placed: HashMap<u32, Rect>,
    /// The windows' effects (ADR-0216); `None` when they are off or the
    /// compositor has none.
    effects: Option<frame_effects::FrameEffects>,
    /// Whether they are to be on, while the host is asked.
    motion: Motion,
    /// Redraw and upload the whole desktop at the next composite (start-up,
    /// host window resized or exposed).
    force_full: bool,
    /// Last seen host clipboard text — used to detect changes.
    cached_clipboard: String,
    /// Whether the host clipboard has been read at least once. After that it
    /// is re-read only on SDL clipboard-update and focus-gained events.
    clipboard_synced: bool,
    /// Wait in SDL's own event wait, woken by a pushed [`WakeEvent`];
    /// false if the video driver cannot block (see `driver_can_wait`) or
    /// the event type could not be registered.
    native_wait: bool,
    /// A VIO program's text screen in a frame on the desktop (a windowed
    /// VIO session, `vio_window.rs`); `None` for PM programs.
    vio: Option<super::vio_window::VioWindow>,
    /// An open pop-up menu (a system menu or a `WinPopupMenu` menu), drawn over
    /// everything as an overlay; it takes the mouse and the keyboard.
    popup: Option<PopupMenu>,
    /// What the open pop-up menu belongs to.
    popup_owner: PopupOwner,
    /// The highlighted item of the pop-up menu last reported to its owner.
    popup_selected: Option<u32>,
    /// The items whose cascades were open at the last report.
    popup_cascades: Vec<u32>,
    /// The mouse buttons that work the pop-up menu (bit 0: button 1).
    popup_buttons: u8,
    /// The windows of the VIO window's window list, by item
    /// (`SC_WINDOWLIST_FIRST + n`).
    vio_window_list: Vec<u32>,
    /// A keyboard move or size of a PM frame (Alt+F7 / Alt+F8, system menu
    /// Move / Size); it takes the arrows, Enter and Esc.
    frame_track: Option<FrameTrack>,
    /// Desktop area the overlay covered at the last composite.
    overlay_placed: Rect,
    /// The overlay opened, closed or changed its look since then.
    overlay_changed: bool,
    /// Counts overlay changes (the layered compositor re-uploads on a change).
    overlay_generation: u64,
    /// The text an input method is composing (ADR-0197), shown at the
    /// focused control's caret when no pop-up menu is open.
    composition: Option<super::preedit::Composition>,
    /// The rest of the composition being handled, for a program that makes
    /// input method calls (im32.rs).
    compose_detail: Box<crate::desktop::proto::ComposeDetail>,
    /// Its picture as last drawn: its place (desktop pels), its pels and,
    /// at a scale, its host pixels.
    preedit_picture: Option<(Rect, Vec<u32>, Option<Vec<u32>>)>,
    /// A `WinTrackRect`'s outline on the desktop (round nine P5): where,
    /// its strips within that, and its pels.
    track_outline: Option<(Rect, Vec<Rect>, Vec<u32>)>,
    /// The PM text cursor shown on each frame at the last composite.
    cursor_marks: HashMap<u32, CursorMark>,
    /// The frame whose cursor was hidden at the last composite, being
    /// moved or sized (`tracked_frame`).
    cursor_hidden_for: Option<u32>,
    /// Ignore the next button release: its press closed a pop-up menu.
    swallow_release: bool,
    /// Shift / Ctrl / Alt as `KC_*` flags, from the last key event; mouse
    /// messages report them in `fsInp` (high word of mp2).
    key_mods: u32,
    /// MMPM/2 and DosBeep audio, played on this (main) thread.
    audio: super::audio::SdlAudio,
    /// The loop's wake-up once installed; audio commands use it.
    wake_slot: Arc<std::sync::OnceLock<Arc<GuiWake>>>,
    /// The channel's wake-up, for drivers where the loop blocks on it.
    wake: Option<Arc<GuiWake>>,
    /// Events received while waiting, handled on the next `poll_events`.
    pending_events: Vec<Event>,
    /// Presses counted into PM's single and double clicks (`SV_DBLCLKTIME`,
    /// `SV_CXDBLCLK` / `SV_CYDBLCLK`), not the host's.
    clicks: super::clicks::ClickTracker,
    /// Host files of a drop not complete yet (`DropFile` … `DropComplete`).
    dropped: Vec<String>,
    /// Loop and composite timings, logged periodically at debug level.
    stats: FrameStats,
    /// Active drag operation (VDR-D3); `None` when no drag is in progress.
    drag_state: Option<DragState>,
    /// The buttons held over windows, and the clicks, motions and chords
    /// made of them.
    gestures: super::gestures::Gestures,
    /// The key waiting for its character, and what was typed.
    typing: super::typing::Typing,
    /// The fingers on the screen of a program that draws its desktop
    /// itself, and what the one that pressed button 1 does (ADR-0240).
    touch: super::touch::Touch,
    touch_press: touch_press::TouchPress,
    /// Ctrl, Shift and Alt as the last key event left them: button 2's
    /// lazy drag gestures (ADR-0045 addendum).
    held_mods: (bool, bool, bool),
    /// Active resize operation (VDR-C5); `None` when no resize is in progress.
    resize_state: Option<ResizeState>,
    /// A chrome press waiting for its frame's `WM_HITTEST` answer.
    pending_chrome: Option<PendingChrome>,
    /// The last chrome press's id.
    chrome_id: u32,
    /// A frame given a new size, waiting for its repaint since then
    /// (`apply_resize`).
    resize_sync: Option<(u32, Instant)>,
    /// Composites held back while a paint is in progress.
    paint_gate: PaintGate,
    /// When the next composite is due, and the frame period pacing them:
    /// the desktop server's (`Welcome`) or this display's.
    next_frame: Instant,
    frame_period: Duration,
    /// The session's HiDPI scales (ADR-0159), until the first pass of the
    /// loop gives them to the window manager.
    unpublished_scale: Option<super::scale::SessionScale>,
    /// Scripted session replayed against the desktop (`WARPINE_GUI_SCRIPT`).
    script: Option<GuiScript>,
    /// A scripted session runs, here or in the desktop server: no caret
    /// blink, drag-scroll timer or pointer warps, which would depend on
    /// timing or the host pointer.
    scripted: bool,
    /// When the caret of the focused text control blinks next; `None` in a
    /// scripted session, whose captures must not depend on the blink phase.
    caret_next: Option<Instant>,
    /// When the drag scroll timer fires next (`None` while no control is
    /// held or in a scripted session).
    drag_scroll_next: Option<Instant>,
    /// The host text-input area last given to SDL (`SDL_SetTextInputArea`):
    /// screen rectangle and caret offset.
    ime_area: Option<((i32, i32, i32, i32), i32)>,
    /// Whether the server was told that a composition shows there.
    ime_composing: bool,
    /// What the host's input method was last told the focused control
    /// takes (ADR-0197 addendum 2026-12-16).
    ime_kind: crate::desktop::proto::TextKind,
    /// The buttons the desktop server says are held (a bit each) and where
    /// the pointer is, the keys held (scan and key code), and the pointer's
    /// shape it was last given: for when it dies (ADR-0224).
    remote_buttons: (u8, (i32, i32)),
    /// Those of them a finger holds.
    remote_touch: u8,
    remote_keys: Vec<(i32, u32)>,
    remote_shape: Option<Option<super::pointer::PointerShape>>,
    /// The desktop server asks what the focused window takes (ADR-0215),
    /// and whether the program was done with its input in the last pass:
    /// what it asked of this loop until then, such as a menu, is done now.
    field_ask: Option<(u32, bool, Instant)>,
    /// How long the program leaves its messages unread (ADR-0231).
    unread: crate::loader::pm_answering::Unread,
    /// The server was ending as the program started.
    session_over: bool,
}

/// Where an [`SdlRenderer`] shows the desktop.
enum Host {
    /// An SDL window of this process.
    Local(Box<LocalHost>),
    /// The session's desktop server (ADR-0052).
    Remote(Box<compositor::RemoteDesktop>),
}

/// The SDL side of a desktop in this process's own window.
struct LocalHost {
    video:       sdl3::VideoSubsystem,
    event:       sdl3::EventSubsystem,
    event_pump:  sdl3::EventPump,
    /// The desktop window and how frames are put on it.
    desktop:     Box<dyn Compositor>,
    /// Mouse capture during drags (`SetMouseCapture`).
    mouse: sdl3::mouse::MouseUtil,
    /// The host cursor showing the PM pointer (`SetPointer`).
    pointer: super::pointer::HostPointer,
}

/// The screen row of a requested pop-up menu's top: its item with the middle
/// `on_item` at `y` (from the desktop's bottom, `dh` high), the menu below
/// it, or its bottom there. `y` is any number a program gave.
fn popup_top(dh: i32, y: i32, on_item: Option<i32>, drops_down: bool, height: i32) -> i32 {
    let row = (dh - 1).saturating_sub(y);
    match on_item {
        Some(middle) => row.saturating_sub(middle),
        None if drops_down => row.saturating_add(1),
        None => row.saturating_add(1).saturating_sub(height),
    }
}

impl SdlRenderer {
    /// Create an `SdlRenderer` from an existing SDL context.
    ///
    /// Reads `WARPINE_DESKTOP_W` / `WARPINE_DESKTOP_H` env vars for the desktop
    /// size; defaults to 1024×768.
    ///
    /// `sdl` must outlive this renderer.  Typical usage:
    /// ```rust,ignore
    /// let sdl = sdl3::init().unwrap();
    /// let mut renderer = SdlRenderer::new(&sdl, &shared.audio);
    /// run_pm_loop(&mut renderer, shared, rx);
    /// ```
    /// `audio` gets its output attached here, before the guest starts, so
    /// early sounds are not lost; commands wake the loop once
    /// `install_waker` has run.
    pub fn new(sdl: &sdl3::Sdl, audio: &super::audio::AudioService) -> Self {
        let (dw, dh) = crate::loader::constants::desktop_size();
        let video      = sdl.video().expect("SDL video subsystem init failed");
        log::info!("PM window: SDL video driver {}", video.current_video_driver());
        let event      = sdl.event().expect("SDL event subsystem init failed");
        let event_pump = sdl.event_pump().expect("SDL event pump init failed");
        let real_display = driver_can_wait(video.current_video_driver());
        let kind = CompositorKind::choose(std::env::var(compositor::COMPOSITOR_ENV).ok().as_deref(), real_display);
        // The session's scale (ADR-0159), fixed before the window is made
        // at it.
        let content = video.get_primary_display().and_then(|d| d.get_content_scale()).ok();
        super::scale::set_active(super::scale::SessionScale::from_env(content));
        let desktop = compositor::create(&video, dw, dh, kind);
        // Typed characters are taken from SDL TextInput events (see
        // `build_wm_char`); SDL3 generates them per window, once started.
        video.text_input().start(desktop.window());
        // Block in SDL's own wait only where the video driver can really
        // block on input; the headless drivers have no input to wait for and
        // SDL would poll internally instead.
        let native_wait = real_display && wake_event_registered(&event);
        let script = GuiScript::from_env().inspect(|_| {
            log::info!("[GUI] GUI script active: host mouse and keyboard input is ignored");
        });
        let scripted = script.is_some();
        let host = Host::Local(Box::new(LocalHost {
            video, event, event_pump, desktop, mouse: sdl.mouse(), pointer: super::pointer::HostPointer::new(sdl.mouse()),
        }));
        Self::with_host(sdl, audio, host, native_wait, script, scripted)
    }

    /// Show a VIO program in a window on the desktop titled `title`, drawn
    /// from the VIO buffer on every pass. The frame is created now, at the
    /// size of the VIO buffer.
    pub fn attach_vio_window(&mut self, shared: &SharedState, title: &str) {
        let (cols, rows) = {
            let con = shared.console_mgr.lock_or_recover();
            (con.cols, con.rows)
        };
        let frame = {
            let mut wm = shared.window_mgr.lock_or_recover();
            let frame = wm.create_vio_frame(title, cols, rows);
            wm.add_vio_switch(shared.active_codepage.load(std::sync::atomic::Ordering::Relaxed));
            if let Some(start) = wm.start_options.take() { wm.start_vio_frame(&start); }
            frame
        };
        self.vio = Some(super::vio_window::VioWindow::new(frame));
    }

    /// Where the host's input method places its candidate window (round
    /// eight D4): the active VIO window's cursor cell, else the focused text
    /// control's caret; desktop pels from the top, and the caret's offset.
    fn ime_target(&self, shared: &SharedState) -> Option<((i32, i32, i32, i32), i32)> {
        let dh = self.desktop_size().1 as i32;
        let vio = self.vio_active(shared).then(|| self.vio.as_ref().and_then(|v| v.cursor_area(shared, dh)));
        ime_area(vio, || shared.window_mgr.lock_or_recover().text_input_area(dh))
    }

    /// Whether the active window is the VIO window, which takes the keys.
    fn vio_active(&self, shared: &SharedState) -> bool {
        self.vio.as_ref().is_some_and(|v| shared.window_mgr.lock_or_recover().focused_hwnd() == v.frame())
    }

    /// Whether the keyboard goes to the renderer itself rather than to PM:
    /// an open pop-up menu, a keyboard move or size, the active VIO window.
    fn takes_keys(&self, shared: &SharedState) -> bool {
        self.popup.is_some() || self.frame_track.is_some() || self.vio_active(shared)
    }

    /// Open the VIO window's system menu below its system-menu icon, from
    /// the keyboard (`keyboard`: the first item is highlighted) or a click.
    fn open_vio_menu(&mut self, shared: &SharedState, keyboard: bool) {
        let Some(vio) = &self.vio else { return };
        let (dw, dh) = self.desktop_size();
        let (items, x, top) = {
            let wm = shared.window_mgr.lock_or_recover();
            let Some(f) = wm.get_window(vio.frame()) else { return };
            let state = f.style & (WS_MINIMIZED | WS_MAXIMIZED);
            let items = system_menu_items(state, vio.mode(), vio.mark().is_some(),
                                          !wm.clipboard_text.is_empty());
            (items, f.x + SYSMENU_ICON_X, dh as i32 - f.y - f.cy + chrome_title_height())
        };
        let items = self.system_menu_shown(items);
        self.show_popup(PopupMenu::new(items, x, top, (dw as i32, dh as i32), keyboard), PopupOwner::Vio);
    }

    /// System menu `items` as this desktop shows them (ADR-0231).
    fn system_menu_shown(&self, items: Vec<super::popup_menu::PopupItem>) -> Vec<super::popup_menu::PopupItem> {
        match &self.host {
            // A package's own menu does not have it: it opens nothing of
            // the session's.
            Host::Remote(r) if !r.link().is_confined() => super::system_menu::with_process_manager(items),
            _ => items,
        }
    }

    /// Open `items` as a pop-up of the VIO window (the Font Size list, the
    /// Help panel) where its system menu opens, or in the middle of the
    /// desktop (`centred`: the window list); the first item highlighted.
    fn open_vio_popup(&mut self, shared: &SharedState, items: Vec<super::popup_menu::PopupItem>, centred: bool) {
        let Some(vio) = &self.vio else { return };
        let (dw, dh) = self.desktop_size();
        let (dw, dh) = (dw as i32, dh as i32);
        let (x, top) = match shared.window_mgr.lock_or_recover().get_window(vio.frame()) {
            Some(f) if !centred && f.visible => (f.x + SYSMENU_ICON_X, dh - f.y - f.cy + chrome_title_height()),
            _ => (dw / 2 - VIO_WINDOW_LIST_HALF_WIDTH, dh / 2),
        };
        self.show_popup(PopupMenu::new(items, x, top, (dw, dh), true), PopupOwner::Vio);
    }

    /// The VIO window's window list (Ctrl+Esc, system menu Window list):
    /// the switch list's visible entries — the VIO window's own among them,
    /// hidden or not — in a pop-up in the middle of the desktop; the one
    /// chosen is shown and activated (`vio_command`).
    fn open_vio_window_list(&mut self, shared: &SharedState) {
        use crate::loader::pm_switch::SC_WINDOWLIST_FIRST;
        let cp = shared.active_codepage.load(std::sync::atomic::Ordering::Relaxed);
        let entries = crate::loader::pm_switch::window_list_entries(shared, cp);
        if entries.is_empty() { return; }
        let items = entries.iter().enumerate().map(|(n, (_, title))| {
            super::popup_menu::PopupItem::new(SC_WINDOWLIST_FIRST + n as u32, title, "", true)
        }).collect();
        self.vio_window_list = entries.into_iter().map(|(h, _)| h).collect();
        self.open_vio_popup(shared, items, true);
    }

    /// Whether Ctrl+Esc is the VIO window's to take although the window is
    /// not active: it is hidden or no window of this program is active, so
    /// PM has no window to give the key to.
    fn vio_takes_window_list_key(&self, shared: &SharedState) -> bool {
        let Some(vio) = &self.vio else { return false };
        let focused = shared.window_mgr.lock_or_recover().focused_hwnd();
        focused == 0 || focused == vio.frame()
    }

    /// Show `menu`, belonging to `owner`, as the pop-up menu (replacing any
    /// open one). A keyboard move or size in progress ends where it is.
    fn show_popup(&mut self, menu: PopupMenu, owner: PopupOwner) {
        self.popup = Some(menu);
        self.popup_owner = owner;
        self.popup_buttons = 1;
        self.popup_cascades.clear();
        self.overlay_changed = true;
    }

    /// Open the system menu of PM frame `frame` below its system-menu icon,
    /// from the keyboard (`keyboard`: the first item is highlighted) or a
    /// click (`system_menu.rs`). Nothing for a frame without a system menu
    /// or a hidden one.
    fn open_frame_menu(&mut self, shared: &SharedState, frame: u32, keyboard: bool) {
        if self.vio.as_ref().is_some_and(|v| v.frame() == frame) {
            return self.open_vio_menu(shared, keyboard);
        }
        let (dw, dh) = self.desktop_size();
        let (items, x, top) = {
            let wm = shared.window_mgr.lock_or_recover();
            let Some(f) = wm.get_window(frame).filter(|f| f.visible && f.frame_flags & FCF_SYSMENU != 0)
                else { return };
            let state = f.style & (WS_MINIMIZED | WS_MAXIMIZED);
            // What the program changed in its FID_SYSMENU window shows.
            let items = frame_system_menu_items(f.frame_flags, state).into_iter().map(|mut p| {
                let attr = wm.system_menu_attr(frame, p.id);
                p.enabled &= attr & MIA_DISABLED == 0;
                p.checked |= attr & MIA_CHECKED != 0;
                p
            }).collect();
            (items, f.x + SYSMENU_ICON_X,
             dh as i32 - f.y - f.cy + wm.frame_title_h(frame))
        };
        self.end_frame_track(shared);
        let items = self.system_menu_shown(items);
        self.show_popup(PopupMenu::new(items, x, top, (dw as i32, dh as i32), keyboard), PopupOwner::Frame(frame));
    }

    /// Show the pop-up menu `req` asks for (`WinPopupMenu`): its bottom-left
    /// corner at `(x, y)`, or with item `item`'s row there
    /// (`PU_POSITIONONITEM`), kept on the desktop.
    fn open_popup_request(&mut self, req: super::message::PopupRequest) {
        let (dw, dh) = self.desktop_size();
        let (dw, dh) = (dw as i32, dh as i32);
        let items = menu_popup_items(&req.items, req.default);
        let mut styles = HashMap::new();
        collect_styles(&req.items, &mut styles);
        let face = req.face;
        // The menu's height, then where its top goes (screen rows from the top).
        let probe = PopupMenu::with_face(items.clone(), 0, 0, (dw, dh), false, face);
        let on_item = req.item.filter(|_| req.position_on_item).and_then(|id| probe.item_middle(id));
        let top = popup_top(dh, req.y, on_item, req.drops_down, probe.rect().height());
        let mut menu = PopupMenu::with_face(items, req.x, top, (dw, dh), false, face);
        if let Some(id) = req.item {
            menu.highlight(id);
        }
        if req.button1_down { menu.set_pressed(); }
        self.popup_selected = menu.selected_id();
        self.show_popup(menu, PopupOwner::Menu { owner: req.owner, menu: req.menu, styles });
        self.popup_buttons = req.buttons;
    }

    /// The composition's picture brought up to date (ADR-0197): given up when
    /// the focus moved to another window; placed at the focused text
    /// control's caret (`text_input_area`, desktop pels from the top), in the
    /// system font fitted to the caret's line; none without a caret.
    fn refresh_preedit(&mut self, shared: &SharedState, dh: i32) {
        let (focus, area, style) = {
            let mut wm = shared.window_mgr.lock_or_recover();
            wm.im_follow_focus();
            (wm.composing_window(), wm.text_input_area(dh), wm.text_input_style())
        };
        // One the program's input method calls keep (im32.rs).
        let kept_there = shared.window_mgr.lock_or_recover().im_drawn();
        // An active VIO window composes at its cursor cell (round six).
        let vio = if self.vio_active(shared) {
            self.vio.as_ref().map(|v| (v.frame(), v.cursor_area(shared, dh)))
        } else { None };
        let owner = vio.map_or(focus, |(frame, _)| frame);
        let kept = super::preedit::keep_for_focus(self.composition.clone(), owner);
        if kept != self.composition {
            self.composition = kept;
            self.overlay_changed = true;
        }
        let dp = f64::from(super::scale::active_dp());
        let draw = |c: &super::preedit::Composition, face, colors, (x, y): (i32, i32)| {
            let ((w, h), pixels) = c.render_in(face, colors, 1.0);
            let hires = (dp != 1.0).then(|| c.render_in(face, colors, dp).1);
            (Rect::at(x, y, w, h), pixels, hires)
        };
        let fitted = |face: super::font::FontSpec, line_h: i32| {
            super::font::FontSpec { px: face.px.min(line_h.clamp(1, u16::MAX as i32) as u16), ..face }
        };
        let picture = match (self.composition.as_ref().or(kept_there.as_ref()), vio, area) {
            // In the VIO cell font (IBM Plex Mono a cell high), the default
            // cell colours.
            (Some(c), Some((_, Some((x, y, _, ch)))), _) => {
                let mono = super::font::FontSpec { family: super::font::FontFamily::Mono, ..super::font::FontSpec::system() };
                Some(draw(c, fitted(mono, ch), super::preedit::VIO_COLORS, (x, y)))
            }
            (Some(_), Some((_, None)), _) => None,
            // In the control's own face and colours (its presentation
            // parameters), fitted to the caret's line.
            (Some(c), None, Some(((left, top, _, line_h), cursor))) => {
                let (face, fg, bg) = style.unwrap_or((super::font::FontSpec::system(),
                                                      super::preedit::TEXT_COLOR, super::preedit::BACKGROUND_COLOR));
                Some(draw(c, fitted(face, line_h), (fg, bg), (left + cursor, top)))
            }
            _ => None,
        };
        let same = match (&picture, &self.preedit_picture) {
            (Some((r, p, _)), Some((r0, p0, _))) => r == r0 && p == p0,
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.preedit_picture = picture;
            self.overlay_changed = true;
        }
    }

    /// Close the pop-up menu, if one is open; a `WinPopupMenu` menu's owner
    /// gets `WM_MENUEND`.
    fn close_popup(&mut self, shared: &SharedState) {
        if self.popup.take().is_some() {
            self.overlay_changed = true;
            self.popup_selected = None;
            if let PopupOwner::Menu { menu, .. } = self.popup_owner {
                let id = shared.window_mgr.lock_or_recover().get_window(menu).map_or(0, |m| m.id) as u16;
                menu_owner_call(shared, menu, OwnerCallKind::MenuEnd { id });
            }
        }
    }

    /// The pop-up menu's highlight moved: a `WinPopupMenu` menu's owner
    /// gets `WM_MENUSELECT(MPFROM2SHORT(id, FALSE), menu)`.
    fn popup_selection(&mut self, shared: &SharedState) {
        // A cascade that opened: WM_INITMENU(item, menu) to the owner, then
        // the menu's items as the owner left them (round five P6: what it
        // changed shows at once).
        let cascades = self.popup.as_ref().map(PopupMenu::open_cascade_ids).unwrap_or_default();
        if cascades != self.popup_cascades {
            if let PopupOwner::Menu { menu, .. } = &self.popup_owner {
                let mut opened = false;
                for id in cascades.iter().filter(|id| !self.popup_cascades.contains(id)) {
                    menu_owner_call(shared, *menu, OwnerCallKind::MenuInit { id: *id as u16 });
                    opened = true;
                }
                if opened { menu_owner_call(shared, *menu, OwnerCallKind::RefreshPopup); }
            }
            self.popup_cascades = cascades;
        }
        let now = self.popup.as_ref().and_then(PopupMenu::selected_id);
        if now == self.popup_selected { return; }
        self.popup_selected = now;
        if let (Some(id), PopupOwner::Menu { menu, .. }) = (now, &self.popup_owner) {
            menu_owner_call(shared, *menu, OwnerCallKind::MenuSelect { id: id as u16, post: None });
        }
    }

    /// Carry out what an input did to the pop-up menu, chosen with the
    /// mouse (`pointer`) or the keyboard. Returns whether Warpine keeps
    /// running.
    fn popup_action(&mut self, shared: &SharedState, action: PopupAction, pointer: bool) -> bool {
        match action {
            PopupAction::Stay => {
                self.overlay_changed = true;
                self.popup_selection(shared);
                true
            }
            PopupAction::Close => {
                self.close_popup(shared);
                true
            }
            PopupAction::Choose(super::system_menu::CMD_PROCESSES) => {
                self.close_popup(shared);
                if let Host::Remote(r) = &self.host { r.link().send(&crate::desktop::proto::ClientMsg::ShowProcesses, None); }
                true
            }
            PopupAction::Choose(id) => {
                // mp2 = MPFROM2SHORT(CMDSRC_MENU, fPointer).
                let mp2 = CMDSRC_MENU | (pointer as u32) << 16;
                // A WinPopupMenu menu's owner hears the choice first
                // (WM_MENUSELECT with TRUE: the command is posted when it
                // answers TRUE), then WM_MENUEND.
                if let PopupOwner::Menu { menu, styles, .. } = &self.popup_owner
                    && *menu != 0 && shared.window_mgr.lock_or_recover().is_window(*menu) {
                    let msg = menu_command_msg(styles, id);
                    menu_owner_call(shared, *menu, OwnerCallKind::MenuSelect { id: id as u16, post: Some((msg, id, mp2)) });
                    self.close_popup(shared);
                    self.popup_owner = PopupOwner::Vio;
                    return true;
                }
                self.close_popup(shared);
                match std::mem::replace(&mut self.popup_owner, PopupOwner::Vio) {
                    PopupOwner::Vio => return self.vio_command(shared, id),
                    // The frame's client (or the dialog) may handle the
                    // command itself; WinDefWindowProc carries it out.
                    PopupOwner::Frame(frame) => push_msg(shared, frame, WM_SYSCOMMAND, id, mp2),
                    PopupOwner::Menu { owner, styles, .. } => push_msg(shared, owner, menu_command_msg(&styles, id), id, mp2),
                }
                true
            }
        }
    }

    /// A key while a pop-up menu is open: it works the menu (Alt+Space and
    /// Shift+Esc close it). Returns whether Warpine keeps running.
    fn popup_key(&mut self, shared: &SharedState, kc: Keycode, keymod: KeyMod) -> bool {
        let Some(popup) = self.popup.as_mut() else { return true };
        let key = match kc {
            _ if is_system_menu_key(kc, keymod) => Some(PopupKey::Esc),
            Keycode::Up => Some(PopupKey::Up),
            Keycode::Down => Some(PopupKey::Down),
            Keycode::Left => Some(PopupKey::Left),
            Keycode::Right => Some(PopupKey::Right),
            Keycode::Home => Some(PopupKey::Home),
            Keycode::End => Some(PopupKey::End),
            Keycode::Return | Keycode::KpEnter => Some(PopupKey::Enter),
            Keycode::Escape => Some(PopupKey::Esc),
            kc => char::from_u32(sdl_keycode_to_char(kc)).filter(char::is_ascii_alphanumeric).map(PopupKey::Char),
        };
        let Some(key) = key else { return true };
        let action = popup.key(key);
        self.popup_action(shared, action, false)
    }

    /// The frame being moved or sized: by a title-bar drag that has moved,
    /// a sizing-border drag, or the keyboard (Alt+F7 / Alt+F8).
    fn tracked_frame(&self) -> Option<u32> {
        self.drag_state.as_ref().filter(|d| d.moved).map(|d| d.hwnd)
            .or(self.resize_state.as_ref().map(|r| r.hwnd))
            .or(self.frame_track.as_ref().map(|f| f.frame))
    }

    /// Start a keyboard move (`size` false) or size of PM frame `frame`
    /// (`GUIMessage::TrackFrame`), if its state and sizing border allow it.
    fn start_frame_track(&mut self, shared: &SharedState, frame: u32, size: bool) {
        self.end_frame_track(shared);
        let mut wm = shared.window_mgr.lock_or_recover();
        let Some(f) = wm.get_window(frame) else { return };
        if !can_track(f.frame_flags, f.style & (WS_MINIMIZED | WS_MAXIMIZED), size) { return; }
        let orig = WinRect { x: f.x, y: f.y, cx: f.cx, cy: f.cy };
        let client = wm.get_window(wm.frame_msg_target(frame)).map_or((0, 0), |c| (c.cx, c.cy));
        // Composited again: its text cursor hides while it is tracked.
        wm.mark_dirty(frame);
        let step = super::frame_track::FRAME_TRACK_STEP;
        self.frame_track = Some(FrameTrack { frame, track: KeyTrack::new(orig, size, (step, step)), client, pointer: None });
    }

    /// Work the keyboard move or size with `key`.
    fn frame_track_key(&mut self, shared: &SharedState, key: TrackKey) {
        let Some(ft) = self.frame_track.as_mut() else { return };
        let frame = ft.frame;
        let outcome = {
            let mut wm = shared.window_mgr.lock_or_recover();
            let Some(f) = wm.get_window(frame) else {
                drop(wm);
                self.frame_track = None;
                return;
            };
            let current = WinRect { x: f.x, y: f.y, cx: f.cx, cy: f.cy };
            let outcome = ft.track.key(current, key, |cx, cy| (cx.max(MIN_RESIZE), cy.max(MIN_RESIZE)));
            match outcome {
                TrackOutcome::Continue(Some(r)) | TrackOutcome::Cancel(r) => {
                    if ft.track.size { set_frame_rect(&mut wm, frame, r); } else { wm.move_frame(frame, r.x, r.y); }
                }
                TrackOutcome::Continue(None) | TrackOutcome::Accept => {}
            }
            outcome
        };
        if !matches!(outcome, TrackOutcome::Continue(_)) {
            self.end_frame_track(shared);
        }
    }

    /// The pointer moved to `pm` (PM coordinates) during a keyboard move or
    /// size: from its second position on, the frame follows it (PM lets
    /// the mouse take the tracking over, round seven P4).
    fn frame_track_pointer(&mut self, shared: &SharedState, pm: (i32, i32)) {
        let Some(ft) = self.frame_track.as_mut() else { return };
        let Some(last) = ft.pointer.replace(pm) else { return };
        let delta = (pm.0.saturating_sub(last.0), pm.1.saturating_sub(last.1));
        let frame = ft.frame;
        let mut wm = shared.window_mgr.lock_or_recover();
        let Some(f) = wm.get_window(frame) else { return };
        let current = WinRect { x: f.x, y: f.y, cx: f.cx, cy: f.cy };
        let Some(r) = ft.track.pointer(current, delta, |cx, cy| (cx.max(MIN_RESIZE), cy.max(MIN_RESIZE))) else { return };
        if ft.track.size { set_frame_rect(&mut wm, frame, r); } else { wm.move_frame(frame, r.x, r.y); }
    }

    /// End a keyboard move or size where the frame is: the client gets
    /// `WM_SIZE` when its size changed.
    fn end_frame_track(&mut self, shared: &SharedState) {
        let Some(ft) = self.frame_track.take() else { return };
        let mut wm = shared.window_mgr.lock_or_recover();
        wm.mark_dirty(ft.frame);
        let client = wm.frame_msg_target(ft.frame);
        let now = wm.get_window(client).map_or(ft.client, |c| (c.cx, c.cy));
        if now != ft.client { wm.post_size(client, ft.client, now); }
    }

    /// Button `button` went down at screen `(x, y)` while a pop-up menu is
    /// open. Button 1 on the menu works it; any other press closes it and
    /// is otherwise ignored (Warpine's choice), except a double click on
    /// a system-menu icon, which goes on to close the window, or on a
    /// minimized frame, which restores it (`None`: handle the click as
    /// usual). Returns whether Warpine keeps running.
    fn popup_press(&mut self, shared: &SharedState, button: sdl3::mouse::MouseButton, clicks: u8,
                   x: i32, y: i32) -> Option<bool> {
        let left = button == sdl3::mouse::MouseButton::Left;
        let dh = self.desktop_size().1 as i32;
        // A double click on a minimized frame (whose first click opened
        // the menu, which may lie over it) restores the frame.
        let double = left && button_down_msg(button, clicks) == Some(WM_BUTTON1DBLCLK);
        let on_minimized = double && {
            let wm = shared.window_mgr.lock_or_recover();
            wm.z_hit_test(x, dh - 1 - y).and_then(|h| wm.get_window(h))
                .is_some_and(|f| f.style & WS_MINIMIZED != 0)
        };
        if on_minimized {
            self.close_popup(shared);
            return None;
        }
        let works = self.popup_buttons & popup_button_bit(button) != 0;
        let popup = self.popup.as_mut()?;
        if works && popup.contains(x, y) {
            let action = popup.press(x, y);
            return Some(self.popup_action(shared, action, true));
        }
        self.close_popup(shared);
        let on_icon = {
            let wm = shared.window_mgr.lock_or_recover();
            wm.z_hit_test(x, dh - 1 - y).and_then(|h| Some((h, wm.get_window(h)?))).is_some_and(|(h, f)| {
                let state = f.style & (WS_MINIMIZED | WS_MAXIMIZED);
                frame_chrome_hit(f.x, f.y, f.cx, f.cy, f.frame_flags, state, x, dh - 1 - y, wm.frame_title_h(h)) == ChromeHit::SysMenu
            })
        };
        if double && on_icon {
            return None;
        }
        self.swallow_release = true;
        Some(true)
    }

    /// Carry out system-menu command `id` (`SC_*` or a `vio_window::CMD_*`)
    /// for the VIO window. Returns whether Warpine keeps running (Close
    /// ends the program).
    fn vio_command(&mut self, shared: &SharedState, id: u32) -> bool {
        use super::vio_window::{font_size_of, CMD_COPY, CMD_COPY_ALL, CMD_FONT_SIZE, CMD_HELP, CMD_MARK, CMD_PASTE,
                                CMD_SCROLL};
        use crate::loader::pm_switch::{MAX_WINDOW_LIST_ITEMS, SC_WINDOWLIST_FIRST};
        // Commands that open another pop-up: the Font Size list, the Help
        // panel, the window list.
        match id {
            CMD_FONT_SIZE => {
                let cell = shared.window_mgr.lock_or_recover().vio_cell;
                self.open_vio_popup(shared, super::vio_window::font_size_items(cell), false);
                return true;
            }
            CMD_HELP => {
                self.open_vio_popup(shared, super::vio_window::help_items(), false);
                return true;
            }
            SC_TASKMANAGER => {
                // The session's Task Bar shows it when there is one (ADR-0192).
                if !crate::loader::pm_switch::window_list_to_taskbar(shared) { self.open_vio_window_list(shared); }
                return true;
            }
            _ if (SC_WINDOWLIST_FIRST..SC_WINDOWLIST_FIRST + MAX_WINDOW_LIST_ITEMS as u32).contains(&id) => {
                if let Some(&hwnd) = self.vio_window_list.get((id - SC_WINDOWLIST_FIRST) as usize) {
                    crate::loader::pm_switch::user_switch_to(shared, hwnd);
                }
                if let Some(vio) = self.vio.as_mut() { vio.update(shared); }
                return true;
            }
            _ => {}
        }
        let Some(vio) = self.vio.as_mut() else { return true };
        let mut copied = None;
        if let Some(cell) = font_size_of(id) {
            shared.window_mgr.lock_or_recover().set_vio_cell(cell);
        }
        match id {
            // The program is asked to end (`run_pm_loop`).
            SC_CLOSE => return false,
            SC_RESTORE | SC_MINIMIZE | SC_MAXIMIZE => {
                if let Some(op) = crate::loader::pm_minmax::syscommand_state(id) {
                    shared.window_mgr.lock_or_recover().vio_minmax(op);
                }
            }
            SC_MOVE | SC_SIZE => { vio.start_track(shared, id == SC_SIZE); }
            SC_HIDE => vio.hide(shared),
            CMD_MARK => {
                let on = !vio.marking();
                vio.set_marking(shared, on);
            }
            CMD_SCROLL => {
                let on = vio.mode() != super::vio_window::VioMode::Scroll;
                vio.set_scrolling(shared, on);
            }
            CMD_COPY => copied = vio.copy_mark(shared),
            CMD_COPY_ALL => copied = Some(vio.copy_all(shared)),
            CMD_PASTE => {
                let text = shared.window_mgr.lock_or_recover().clipboard_text.clone();
                vio.paste(shared, &text);
            }
            _ => {}
        }
        vio.update(shared);
        if let Some(text) = copied {
            self.set_clipboard_text(shared, text);
        }
        true
    }

    /// Put `text` on the PM clipboard (`CF_TEXT`) and the host clipboard,
    /// as an entry field's Copy does (`pm_controls.rs`), from this thread.
    fn set_clipboard_text(&mut self, shared: &SharedState, text: String) {
        {
            let mut wm = shared.window_mgr.lock_or_recover();
            wm.clipboard_text = text.clone();
            // A guest CF_TEXT handle no longer holds the clipboard text.
            wm.clipboard.insert(CF_TEXT, 0);
        }
        if let Err(e) = self.set_host_clipboard(shared, &text) {
            log::warn!("[GUI] cannot set the host clipboard: {e}");
        }
        self.cached_clipboard = text;
    }

    /// A key pressed while a pop-up menu is open, a PM frame is moved or
    /// sized with the keyboard, or the VIO window is active. An open menu
    /// takes the keys; a keyboard move or size takes the arrows, Enter and
    /// Esc (other keys are ignored meanwhile, Warpine's choice). Returns
    /// whether Warpine keeps running.
    fn window_key(&mut self, shared: &SharedState, kc: Keycode, sc: Scancode, keymod: KeyMod) -> bool {
        if self.popup.is_some() {
            return self.popup_key(shared, kc, keymod);
        }
        if self.frame_track.is_some() {
            if let Some(key) = track_key_of(kc) {
                self.frame_track_key(shared, key);
            }
            return true;
        }
        self.vio_key(shared, kc, sc, keymod)
    }

    /// A key pressed while the VIO window is active. A keyboard move or
    /// size takes the arrows, Enter and Esc; Alt+Space and Shift+Esc open
    /// the system menu (whether a VIO window keeps them from the program
    /// is not documented); Alt+F4 / F5 / F7 / F8 / F9 / F10 run the system
    /// command the menu shows next to its item (unverified for a VIO
    /// window); in Mark mode Esc leaves it and other keys are ignored
    /// (Warpine's choice). Every other key goes to the program. Returns
    /// whether Warpine keeps running.
    fn vio_key(&mut self, shared: &SharedState, kc: Keycode, sc: Scancode, keymod: KeyMod) -> bool {
        let alt = keymod.intersects(KeyMod::LALTMOD | KeyMod::RALTMOD);
        let ctrl = keymod.intersects(KeyMod::LCTRLMOD | KeyMod::RCTRLMOD);
        let Some(vio) = self.vio.as_mut() else { return true };
        if vio.tracking() {
            if let Some(key) = track_key_of(kc) {
                vio.track_key(shared, key);
                vio.update(shared);
            }
            return true;
        }
        if is_system_menu_key(kc, keymod) {
            self.open_vio_menu(shared, true);
            return true;
        }
        let command = match kc {
            Keycode::F4 if alt && !ctrl => Some(SC_CLOSE),
            Keycode::F5 if alt && !ctrl => Some(SC_RESTORE),
            Keycode::F7 if alt && !ctrl => Some(SC_MOVE),
            Keycode::F8 if alt && !ctrl => Some(SC_SIZE),
            Keycode::F9 if alt && !ctrl => Some(SC_MINIMIZE),
            Keycode::F10 if alt && !ctrl => Some(SC_MAXIMIZE),
            Keycode::F11 if alt && !ctrl => Some(SC_HIDE),
            Keycode::Escape if ctrl && !alt => Some(SC_TASKMANAGER),
            _ => None,
        };
        if let Some(id) = command {
            return self.vio_command(shared, id);
        }
        let Some(vio) = self.vio.as_mut() else { return true };
        let mode = vio.mode();
        if mode != super::vio_window::VioMode::Normal {
            let shift = keymod.intersects(KeyMod::LSHIFTMOD | KeyMod::RSHIFTMOD);
            match (kc, view_key_of(kc, ctrl)) {
                (Keycode::Escape, _) => {
                    vio.set_marking(shared, false);
                    vio.set_scrolling(shared, false);
                }
                (Keycode::Return | Keycode::KpEnter, _) if mode == super::vio_window::VioMode::Mark => {
                    return self.vio_command(shared, super::vio_window::CMD_COPY);
                }
                (_, Some(key)) if mode == super::vio_window::VioMode::Mark => vio.mark_key(shared, key, shift),
                (_, Some(key)) => vio.scroll_key(key),
                // Other keys are ignored in these modes (Warpine's choice).
                _ => {}
            }
            vio.update(shared);
            return true;
        }
        super::vio_keys::kbd_key_down(shared, kc, sc, keymod);
        true
    }

    /// Show the desktop through the session's desktop server (ADR-0052)
    /// over `link`: this process's frames become pictures the server
    /// composites with those of the session's other programs, and input
    /// comes from the server.
    pub fn new_remote(sdl: &sdl3::Sdl, audio: &super::audio::AudioService,
                      link: Arc<crate::desktop::client::DesktopLink>) -> Self {
        let host = Host::Remote(Box::new(compositor::RemoteDesktop::new(link)));
        // The desktop server plays a GUI script.
        let scripted = std::env::var_os(gui_script::SCRIPT_ENV).is_some();
        Self::with_host(sdl, audio, host, false, None, scripted)
    }

    /// Before the program runs: take in the session's colours, clipboard,
    /// country and work area, which the server tells it as it connects. A
    /// program that asked for them at once got the defaults (seen in CI
    /// after round fifty-six).
    pub fn hear_the_session(&mut self, shared: &Arc<SharedState>) {
        let Host::Remote(r) = &self.host else { return };
        r.link().await_greeting();
        self.session_over = !self.pump_remote(shared);
    }

    fn with_host(sdl: &sdl3::Sdl, audio: &super::audio::AudioService, host: Host,
                 native_wait: bool, script: Option<GuiScript>, scripted: bool) -> Self {
        let now = Instant::now();
        let wake_slot: Arc<std::sync::OnceLock<Arc<GuiWake>>> = Arc::default();
        let mut motion = match &host {
            Host::Local(l) if l.desktop.draws_effects() => Motion::from_env(),
            _ => Motion::Told,
        };
        let animated = motion.decided() == Some(true);
        let stepped = script.as_ref().is_some_and(GuiScript::steps_effects);
        let mut renderer = SdlRenderer {
            host,
            chrome: HashMap::new(),
            placed: HashMap::new(),
            effects: animated.then(|| frame_effects::FrameEffects::new(stepped)),
            motion,
            force_full: true,
            cached_clipboard: String::new(),
            clipboard_synced: false,
            native_wait,
            audio: {
                let mut a = super::audio::SdlAudio::new(sdl, audio);
                let slot = wake_slot.clone();
                a.attach(audio, Box::new(move || {
                    if let Some(w) = slot.get() { w.wake(); }
                }));
                a
            },
            wake_slot,
            wake: None,
            pending_events: Vec::new(),
            clicks: Default::default(),
            dropped: Vec::new(),
            stats: FrameStats::new(now),
            drag_state: None,
            gestures: Default::default(),
            typing: Default::default(),
            touch: Default::default(),
            touch_press: Default::default(),
            held_mods: (false, false, false),
            resize_state: None,
            pending_chrome: None,
            chrome_id: 0,
            resize_sync: None,
            paint_gate: PaintGate::default(),
            key_mods: 0,
            // The first frame is composited at once.
            next_frame: now,
            frame_period: super::pacing::DEFAULT_FRAME_PERIOD,
            unpublished_scale: None,
            script,
            scripted,
            caret_next: None,
            drag_scroll_next: None,
            vio: None,
            popup: None,
            popup_owner: PopupOwner::Vio,
            popup_selected: None,
            popup_cascades: Vec::new(),
            popup_buttons: 1,
            vio_window_list: Vec::new(),
            frame_track: None,
            overlay_placed: Rect::EMPTY,
            overlay_changed: false,
            overlay_generation: 0,
            composition: None,
            compose_detail: Default::default(),
            preedit_picture: None,
            track_outline: None,
            cursor_marks: HashMap::new(),
            cursor_hidden_for: None,
            swallow_release: false,
            ime_area: None,
            ime_composing: false,
            ime_kind: Default::default(),
            remote_buttons: (0, (0, 0)),
            remote_touch: 0,
            remote_keys: Vec::new(),
            remote_shape: None,
            field_ask: None,
            unread: Default::default(),
            session_over: false,
        };
        if !renderer.scripted {
            renderer.caret_next = Some(now + CARET_BLINK);
        }
        // The frame period: the desktop server's, which knows the display,
        // or this desktop's own display's (ADR-0052 addendum).
        let refresh = match &renderer.host {
            Host::Remote(r) => {
                renderer.frame_period = r.link().frame_period;
                None
            }
            Host::Local(l) => l.desktop.window().get_display().and_then(|d| d.get_mode()).ok().map(|m| m.refresh_rate),
        };
        if let Host::Local(_) = renderer.host {
            renderer.frame_period = super::pacing::frame_period(refresh);
        }
        super::pacing::set_shown_period(renderer.frame_period);
        renderer.stats.set_refresh_rate(refresh.or_else(|| Some(1.0 / renderer.frame_period.as_secs_f32())));
        // The session's HiDPI scales (ADR-0159): the desktop server's, or
        // this desktop's own display's.
        let scale = match &renderer.host {
            Host::Remote(r) => r.link().scale,
            // The scale chosen when the desktop window was made.
            Host::Local(_) => super::scale::active(),
        };
        renderer.unpublished_scale = Some(scale);
        renderer
    }

    /// The desktop's size in pels.
    fn desktop_size(&self) -> (u32, u32) {
        match &self.host {
            Host::Local(l) => l.desktop.size(),
            Host::Remote(r) => r.size(),
        }
    }

    /// The host window (or the server's) shows the desktop at `w × h` now.
    fn resize_desktop(&mut self, w: u32, h: u32) {
        match &mut self.host {
            Host::Local(l) => l.desktop.resize(w, h),
            Host::Remote(r) => r.resize(w, h),
        }
    }

    /// Whether this process may reach the session's clipboard now: always,
    /// but for a package's process (and those it started), only while one
    /// of its frames is active, as when the user copies or pastes into it
    /// (code review 2026-12-06: a package read every text the user copied
    /// elsewhere, and could set the clipboard behind the user's back).
    fn clipboard_reachable(shared: &SharedState) -> bool {
        !crate::loader::inherit::guest_read_only() || shared.window_mgr.lock_or_recover().focused_hwnd() != 0
    }

    /// Put `text` on the host clipboard (through the server, if any).
    fn set_host_clipboard(&mut self, shared: &SharedState, text: &str) -> Result<(), String> {
        if !Self::clipboard_reachable(shared) { return Err("a package's process sets it only while active".into()); }
        match &self.host {
            Host::Local(l) => l.video.clipboard().set_clipboard_text(text).map_err(|e| e.to_string()),
            Host::Remote(r) => {
                r.link().send(&crate::desktop::proto::ClientMsg::Clipboard(text.to_string()), None);
                Ok(())
            }
        }
    }

    /// The host clipboard's text (as the server last reported it, if any).
    fn host_clipboard(&self) -> Option<String> {
        match &self.host {
            Host::Local(l) => l.video.clipboard().clipboard_text().ok(),
            Host::Remote(r) => Some(r.clipboard.clone()),
        }
    }

    /// What `input` of the desktop server's leaves held, and where the
    /// pointer is.
    fn note_held(&mut self, input: &crate::desktop::proto::Input) {
        use crate::desktop::proto::Input;
        match *input {
            Input::Motion { x, y, .. } => self.remote_buttons.1 = (x, y),
            Input::Button { down, button, x, y, touch, .. } if (1..=u8::BITS as u8).contains(&button) => {
                let bit = 1 << (button - 1);
                self.remote_touch = if touch && down { self.remote_touch | bit } else { self.remote_touch & !bit };
                self.remote_buttons.0 = if down { self.remote_buttons.0 | bit } else { self.remote_buttons.0 & !bit };
                self.remote_buttons.1 = (x, y);
            }
            Input::Key { down, scancode, keycode, .. } => {
                self.remote_keys.retain(|k| k.0 != scancode);
                if down && self.remote_keys.len() < MAX_HELD_KEYS { self.remote_keys.push((scancode, keycode)); }
            }
            _ => {}
        }
    }

    /// The desktop server died and this program is on the next one, which
    /// knows only what the last left it (ADR-0224): tell it the rest. The
    /// pictures follow with the next composite.
    fn send_again(&mut self, shared: &Arc<SharedState>) {
        use crate::desktop::proto::ClientMsg;
        self.force_full = true;
        self.next_frame = Instant::now();
        // A release the last server saw never comes: keys and buttons are up.
        for (scancode, keycode) in std::mem::take(&mut self.remote_keys) {
            let up = crate::desktop::proto::Input::Key { down: false, scancode, keycode, mods: 0, repeat: false };
            if let Some(event) = super::desktop_events::to_event(&up) { self.handle_sdl_event(event, shared); }
        }
        let (x, y) = self.remote_buttons.1;
        // A finger's press the program has not heard of is none.
        if self.touch_press.forget_unheard() { self.remote_buttons.0 &= !1; }
        for button in 1..=u8::BITS as u8 {
            if self.remote_buttons.0 & 1 << (button - 1) == 0 { continue; }
            let up = crate::desktop::proto::Input::Button { down: false, button, clicks: 1, x, y, touch: self.remote_touch & 1 << (button - 1) != 0 };
            if let Some(event) = super::desktop_events::to_event(&up) {
                let event = self.pm_mouse(shared, event, true);
                self.handle_sdl_event(event, shared);
            }
        }
        (self.remote_buttons.0, self.remote_touch) = (0, 0);
        self.ime_area = None;
        // The last server's question: its answer is none to this one's.
        self.field_ask = None;
        // The text as this program has it now: one emptied is not back.
        let (captured, modal, text) = {
            let wm = shared.window_mgr.lock_or_recover();
            (wm.capture.hwnd() != 0, wm.system_modal_held(), wm.clipboard_text.clone())
        };
        let Host::Remote(r) = &self.host else { return };
        let link = r.link();
        if !crate::loader::inherit::guest_read_only() && !text.is_empty() {
            link.send(&ClientMsg::KeptClipboard(text), None);
        }
        if let Some(shape) = &self.remote_shape { link.send(&ClientMsg::Pointer(remote_pointer(shape.clone())), None); }
        link.send(&ClientMsg::TextKind(self.ime_kind), None);
        shared.window_mgr.lock_or_recover().im_new_server();
        if self.im_joined(shared) { link.send(&ClientMsg::InputMethod(crate::desktop::proto::InputWant::Join), None); }
        if captured { link.send(&ClientMsg::Capture(true), None); }
        if modal.0 != 0 { link.send(&ClientMsg::SystemModal { frame: modal.0, window: modal.1 }, None); }
    }

    /// Whether a menu or a drag takes the keys, which are no text then.
    fn takes_keys_itself(&self, shared: &SharedState) -> bool {
        self.popup.is_some() || self.frame_track.is_some() || shared.drag_channel.active()
    }

    /// The window a composition shows in now.
    fn composes_in(&self, shared: &SharedState) -> u32 {
        match &self.vio {
            Some(v) if self.vio_active(shared) => v.frame(),
            _ => shared.window_mgr.lock_or_recover().composing_window(),
        }
    }

    /// Tell the host's input method and the desktop server where the text
    /// cursor is, and whether a composition shows there, when that changed.
    fn tell_text_area(&mut self, shared: &Arc<SharedState>) {
        let area = self.ime_target(shared);
        let area = area.or(self.ime_area);
        let composing = !self.takes_keys_itself(shared) && (self.composition.as_ref().is_some_and(|c| c.hwnd == self.composes_in(shared))
            || !self.vio_active(shared) && shared.window_mgr.lock_or_recover().im_composing());
        if area.is_some() && (area != self.ime_area || composing != self.ime_composing) {
            (self.ime_area, self.ime_composing) = (area, composing);
            if let Some(((x, y, w, h), cursor)) = area {
                match &self.host {
                    Host::Local(l) => {
                        let k = super::scale::points_per_pel(super::scale::active_dp(), l.desktop.window().pixel_density());
                        let px = |v: i32| (v as f32 * k).round() as i32;
                        let rect = sdl3::rect::Rect::new(px(x), px(y), px(w.max(1)) as u32, px(h.max(1)) as u32);
                        l.video.text_input().set_rect(l.desktop.window(), rect, (cursor as f32 * k).round() as i32);
                    }
                    Host::Remote(r) => {
                        let area = crate::desktop::proto::Area::new(x, y, w.max(1), h.max(1));
                        r.link().send(&crate::desktop::proto::ClientMsg::TextArea { area, cursor, composing }, None);
                    }
                }
            }
        }
    }

    /// Answer the desktop server's question what the focused window takes
    /// (ADR-0215), once the program is done with the input before it. Right
    /// after the program's own requests were handled.
    fn answer_field(&mut self, shared: &Arc<SharedState>) {
        self.send_wants(shared);
        let (Some((id, done, asked)), Host::Remote(_)) = (self.field_ask, &self.host) else { return };
        // The keys of a menu or a drag are no text.
        let raw = self.takes_keys_itself(shared);
        let vio = if self.vio_active(shared) { self.vio.as_ref().map(|v| (v.frame(), v.mode() == super::vio_window::VioMode::Normal && !v.tracking())) } else { None };
        let (is_done, window, takes, composes) = match vio {
            _ if raw => (true, 0, None, vio.map_or_else(|| shared.window_mgr.lock_or_recover().composing_window(), |(frame, _)| frame)),
            // Its own keys, as in Mark mode.
            Some((frame, false)) => (true, 0, None, frame),
            Some((frame, true)) => {
                use crate::desktop::proto::InputType;
                use crate::loader::kbd_reading::{waits, How};
                let how = waits(shared);
                let takes = how.map(|h| match h { How::Line => InputType::Text, How::Hidden => InputType::Password, How::Keys => InputType::Raw });
                (how.is_some(), frame, takes, frame)
            }
            None => {
                let mut wm = shared.window_mgr.lock_or_recover();
                wm.im_follow_focus();
                (wm.input_done(), wm.focus_hwnd(), wm.input_type(), wm.composing_window())
            }
        };
        if !(done && is_done) {
            self.field_ask = Some((id, is_done, asked));
            return;
        }
        let queue = if vio.is_some() { None } else { shared.window_mgr.lock_or_recover().queue_codepage(window) };
        let codepage = queue.unwrap_or_else(|| shared.active_codepage.load(std::sync::atomic::Ordering::Relaxed));
        // One hidden by a menu is there still.
        let (kept_there, on) = {
            let wm = shared.window_mgr.lock_or_recover();
            (vio.is_none() && wm.im_composing(), if vio.is_none() { wm.im_switched() } else { None })
        };
        let composing = kept_there || self.composition.as_ref().is_some_and(|c| c.hwnd == composes);
        // Its place first: the input bar shows beside it as soon as text is
        // taken, and stays there. A text program may have written its prompt
        // since its window was last brought up to date.
        if let Some(vio) = self.vio.as_mut() { vio.update(shared); }
        self.tell_text_area(shared);
        let area = shared.window_mgr.lock_or_recover().area_on_desktop(window, self.desktop_size().1 as i32);
        if let Host::Remote(r) = &self.host {
            r.link().send(&crate::desktop::proto::ClientMsg::Field { id, window, takes, composing, codepage, on, area }, None);
        }
        self.field_ask = None;
    }

    /// Whether the program makes input method calls (im32.rs).
    fn im_joined(&self, shared: &SharedState) -> bool { shared.window_mgr.lock_or_recover().im32.joined() }

    /// Whether text that comes now ends a composition of such a program:
    /// one it asked for whatever has the keys, or else as the input says.
    fn is_im_result(&self, shared: &SharedState) -> bool {
        let keys_taken = self.takes_keys(shared);
        let wm = shared.window_mgr.lock_or_recover();
        wm.im_awaits_text() || !keys_taken && wm.im_ends_with_text()
    }

    /// Send the desktop server what the program's input method calls ask
    /// for (im32.rs).
    fn send_wants(&mut self, shared: &Arc<SharedState>) {
        use crate::desktop::proto::{Area, ClientMsg, InputWant};
        use crate::loader::im32::Want;
        let wants = shared.window_mgr.lock_or_recover().im32.take_wants();
        let Host::Remote(r) = &self.host else { return };
        let dh = self.desktop_size().1 as i32;
        for want in wants {
            let want = match want {
                Want::Plain(w) => w,
                Want::List { number, show, near } => InputWant::List { number, show, near: near.map(|(x, y, w, h)|
                    Area::new(x, dh.saturating_sub(y).saturating_sub(h), w, h)) },
            };
            r.link().send(&ClientMsg::InputMethod(want), None);
        }
    }

    /// Handle what the desktop server sent (ADR-0052). Input is handled like
    /// this window's own; the server hears that an event was taken once the
    /// program reads what it queued (`pm_input.rs`), or at once if nothing
    /// was queued. Returns false when the session must end (`Quit`, or the
    /// server is gone).
    fn pump_remote(&mut self, shared: &Arc<SharedState>) -> bool {
        use crate::desktop::proto::{ClientMsg, ServerMsg};
        let Host::Remote(r) = &mut self.host else { return true };
        let link = r.link().clone();
        if r.on_a_new_server() { self.send_again(shared); }
        for msg in link.take() {
            match msg {
                ServerMsg::Input { token, mut input } => {
                    self.note_held(&input);
                    if let crate::desktop::proto::Input::Compose { detail, .. } = &mut input { self.compose_detail = std::mem::take(detail); }
                    {
                        let mut wm = shared.window_mgr.lock_or_recover();
                        wm.input_tag = Some(token);
                        wm.input_tag_used = false;
                    }
                    let go_on = match super::desktop_events::to_event(&input) {
                        Some(event) => {
                            let event = self.pm_mouse(shared, event, true);
                            self.handle_sdl_event(event, shared)
                        }
                        None => {
                            if let crate::desktop::proto::Input::Drop { x, y, paths } = input {
                                let dh = self.desktop_size().1 as i32;
                                host_drop(shared, x, (dh - 1) - y, paths);
                            }
                            true
                        }
                    };
                    let mut wm = shared.window_mgr.lock_or_recover();
                    wm.input_tag = None;
                    if !std::mem::take(&mut wm.input_tag_used) {
                        wm.ack_input(token);
                    }
                    drop(wm);
                    if !go_on { return false; }
                }
                ServerMsg::Deactivate { frame, new_active, seq } => {
                    shared.window_mgr.lock_or_recover().deactivate_frame(frame, new_active, seq);
                }
                ServerMsg::Resized { width, height } => {
                    self.resize_desktop(width, height);
                    // The Workplace desktop follows (round five S2).
                    shared.window_mgr.lock_or_recover().session_resized(width, height);
                    self.force_full = true;
                }
                ServerMsg::Clipboard(text) => {
                    if let Host::Remote(r) = &mut self.host { r.clipboard = text; }
                    self.sync_host_clipboard(shared);
                }
                ServerMsg::Flush { token } => {
                    self.composite_and_present(shared);
                    link.send(&ClientMsg::FlushDone { token }, None);
                }
                ServerMsg::InputMode { engine, on, mode } => shared.window_mgr.lock_or_recover().im_said(engine, on, mode),
                ServerMsg::InputSwitch { window, on } => shared.window_mgr.lock_or_recover().im_switch(window, on),
                ServerMsg::FieldAsk { id } => self.field_ask = Some((id, false, Instant::now())),
                ServerMsg::Active { frame } => {
                    shared.window_mgr.lock_or_recover().session_active = frame;
                }
                ServerMsg::SystemModal { window } => shared.window_mgr.lock_or_recover().system_modal.session = window,
                ServerMsg::SystemModalEnded => shared.window_mgr.lock_or_recover().system_modal.let_go = true,
                // The session's work area (ADR-0192): where frames maximize.
                ServerMsg::WorkArea { x, y, width, height, taskbar } => {
                    let mut wm = shared.window_mgr.lock_or_recover();
                    wm.session_work_area = Some((x, y, width, height));
                    wm.session_taskbar = taskbar;
                }
                ServerMsg::SwitchChanged => shared.window_mgr.lock_or_recover().switch_list_changed(),
                // Another program changed the session's system colours
                // (ADR-0154): this program's windows follow.
                ServerMsg::SysColors { options, colors } => {
                    let mut wm = shared.window_mgr.lock_or_recover();
                    wm.sys_colors.set_all(&colors);
                    wm.broadcast_sys_color_change(options);
                }
                // The session's locale changed (ADR-0233): this program's
                // formats follow from its next call.
                ServerMsg::Locale { said } => if let Some(said) = crate::settings::locale_names::Said::parse(&said) { shared.set_session_locale(said) },
                // An event of one of this program's notifications on the
                // host (ADR-0171 addendum), for its window.
                ServerMsg::HostNote { hwnd, user, kind, value } => {
                    shared.window_mgr.lock_or_recover().post_wide_msg(hwnd, crate::hostbus::notifier::WM_WRPHOSTNOTE, user,
                                                                      crate::hostbus::notifier::host_note_mp2(kind, value).into());
                }
                ServerMsg::Quit => return false,
                ServerMsg::UnreadAsk => {
                    let unread = shared.window_mgr.lock_or_recover().unread_for(&mut self.unread, Instant::now());
                    link.send(&ClientMsg::Unread { ms: u32::try_from(unread.as_millis()).unwrap_or(u32::MAX) }, None);
                }
                ServerMsg::CloseWindows => {
                    // As its Close: the program is asked to end.
                    if self.vio.is_some() { return false; }
                    let frames = shared.window_mgr.lock_or_recover().closable_frames();
                    if frames.is_none() { crate::loader::signals::post_signal(shared, crate::loader::constants::XCPT_SIGNAL_KILLPROC); }
                    for frame in frames.unwrap_or_default() { push_msg(shared, frame, WM_SYSCOMMAND, SC_CLOSE, CMDSRC_MENU); }
                }
                // Calls and answers are handled by the link's reader thread.
                ServerMsg::Welcome { .. } | ServerMsg::Called { .. } | ServerMsg::Answered { .. } => {}
            }
        }
        if link.lost() {
            // The server crashed or was killed and none came after it
            // (ADR-0224): the program's windows are gone, so it ends (exit code 1), saying why
            // (ADR-0151 addendum).
            eprintln!("{DESKTOP_LOST_NOTICE}");
            return false;
        }
        true
    }

    /// Copy the host clipboard into `SharedState` so `WinQueryClipbrdData`
    /// can read it. Called at start-up and when SDL reports a clipboard
    /// change or the desktop window gains focus — not on every loop
    /// iteration, since reading it allocates and on X11 can mean a round
    /// trip to the display server.
    fn sync_host_clipboard(&mut self, shared: &Arc<SharedState>) {
        // A package's process takes the text once it is active (see
        // `clipboard_reachable`); until then it is read again each pass.
        if !Self::clipboard_reachable(shared) {
            self.clipboard_synced = false;
            return;
        }
        self.clipboard_synced = true;
        if let Some(host_text) = self.host_clipboard()
            && host_text != self.cached_clipboard {
                self.cached_clipboard = host_text.clone();
                let mut wm = shared.window_mgr.lock_or_recover();
                wm.clipboard_text = host_text;
                wm.clipboard.insert(CF_TEXT, 0); // invalidate stale guest pointer
                // Outside the serials' count (a push can arrive after this
                // process's own later set): the next open reads the text
                // again (code review of round ten).
                wm.clipboard_serials.0 = 0;
        }
    }

    /// Apply the size a live resize asks for, unless the last one is still
    /// waiting for its repaint (ADR-0052 addendum).
    fn apply_live_resize(&mut self, shared: &Arc<SharedState>) {
        if self.resize_sync.is_some() { return; }
        let Some((hwnd, rect)) = self.resize_state.as_mut().and_then(|rs| rs.target.take().map(|r| (rs.hwnd, r)))
            else { return };
        self.apply_resize(shared, hwnd, rect);
    }

    /// Give frame `hwnd` the rectangle `rect` with everything that goes
    /// with it: its menu bar and client laid out, its surface resized and
    /// `WM_SIZE` posted, so the program repaints. The frame is then shown
    /// only once it has repainted, or after [`RESIZE_SYNC_TIMEOUT`]: frame
    /// and content change together, as on Mac OS X.
    fn apply_resize(&mut self, shared: &Arc<SharedState>, hwnd: u32, rect: (i32, i32, i32, i32)) {
        let mut wm = shared.window_mgr.lock_or_recover();
        if let Some(win) = wm.get_window_mut(hwnd) {
            (win.x, win.y, win.cx, win.cy) = rect;
        }
        wm.mark_dirty(hwnd); // VDR-B4
        // Re-lay out the menu bar and client for the new frame size; the
        // surface covers the frame below its title and menu bars.
        let client = wm.frame_msg_target(hwnd);
        let old = wm.get_window(client).map_or((0, 0), |w| (w.cx, w.cy));
        let surface = wm.layout_frame(hwnd);
        wm.resize_surface(hwnd, surface.0, surface.1);
        // The client is the surface less any frame scroll bars.
        let new = wm.get_window(client).map_or(surface, |w| (w.cx, w.cy));
        // Notify the app (old and new size) so it repaints.
        if old != new { wm.post_size(client, old, new); }
        self.resize_sync = Some((hwnd, Instant::now()));
    }

    /// Redraw the damaged parts of the desktop and present them.
    ///
    /// The desktop buffer keeps its pixels between composites. Damage is
    /// worked out from the windows marked dirty since the last composite
    /// (`WindowManager::dirty`, mapped to their frames) and from frames whose
    /// on-screen extent or chrome changed; each damaged rectangle is filled
    /// with the desktop background and the frames that reach into it are
    /// drawn back-to-front, skipping frames an opaque frame above hides
    /// there. Only the damaged rectangles are uploaded to the texture.
    ///
    /// Frames are placed at their OS/2 screen position converted to SDL
    /// coordinates (`top = desktop_height - win.y - win.cy`), with the client
    /// frame buffer below the title bar and menu bar (VDR-C1, C2, E3).
    /// Whether the screen keeps its last picture for now: a resized
    /// frame waits for its repaint, or a frame is being painted.
    fn composite_held(&mut self, shared: &Arc<SharedState>) -> bool {
        // A resized frame waiting for its repaint: the screen keeps its last
        // consistent picture meanwhile (a short wait; the program's drawing
        // wakes the loop).
        if let Some((frame, since)) = self.resize_sync {
            let pending = shared.window_mgr.lock_or_recover().paint_pending(frame);
            // The frame deadline is left alone (the loop polls instead,
            // `wait_for_work`), so the display's rhythm holds.
            if resize_holds(pending, since, Instant::now()) {
                return true;
            }
            self.resize_sync = None;
        }
        // A frame being painted (between WinBeginPaint and WinEndPaint):
        // its last whole picture stays on screen until the paint ends, so a
        // half-drawn window is never shown.
        let (painting, all) = {
            let wm = shared.window_mgr.lock_or_recover();
            let painting: Vec<_> = wm.dirty.iter().flat_map(|&f| wm.paints_in_progress(Some(f))).collect();
            (painting, wm.paints_in_progress(None))
        };
        self.paint_gate.holds(&painting, &all, Instant::now())
    }

    /// Whether a window effect's next picture is due (ADR-0216).
    fn effects_due(&self) -> bool {
        self.effects.as_ref().is_some_and(frame_effects::FrameEffects::due)
    }

    /// Where each snapshot frame goes on the desktop (`dh` its height).
    fn place_snaps(&self, snaps: &[Snap], dh: i32) -> Vec<FramePlacement> {
        snaps.iter().map(|s| {
            let fb = {
                let fb = s.surface.lock_or_recover();
                (fb.width, fb.height)
            };
            let pulldown = self.chrome[&s.hwnd].menu.as_ref()
                .and_then(|m| m.pulldown.as_ref().map(|p| (p.dx, p.w, p.h)));
            let mut p = place_frame(s.hwnd, s.x, s.y, s.cx, s.cy, (s.frame_flags, s.state), (s.title_h, s.has_menu.then_some(s.menu_h)), pulldown,
                                    fb, dh);
            p.cascades = cascade_rects(&p, self.chrome[&s.hwnd].menu.as_ref());
            p
        }).collect()
    }

    /// Damage: whatever dirty or changed frames cover now or covered
    /// before, plus the old extent of frames that are gone or hidden. A
    /// frame redrawn in place with the same chrome damages only what its
    /// surface changed and its cursor's old and new cells, when this
    /// renderer takes the surface's changes (the software compositor;
    /// the layered one takes them itself for its textures). Records where
    /// each frame is now; whether the whole desktop is redrawn.
    #[allow(clippy::too_many_arguments)]
    fn frame_damage(&mut self, damage: &mut Damage, placements: &[FramePlacement], snaps: &[Snap],
                    cursor_marks: &HashMap<u32, CursorMark>, dirty_frames: &HashSet<u32>,
                    chrome_changed: &HashSet<u32>, poses: &HashMap<u32, Pose>) -> bool {
        let full = std::mem::take(&mut self.force_full);
        if full {
            damage.add_all();
        }
        let partial = matches!(&self.host, Host::Local(l) if !l.desktop.takes_surface_changes());
        let mut placed = HashMap::with_capacity(placements.len());
        for (p, s) in placements.iter().zip(snaps) {
            // With its shadows (ADR-0195), so a moved frame's old one goes.
            let pose = poses.get(&p.hwnd);
            let now = match pose {
                Some(pose) => super::window_effects::posed_extent(p.frame, pose, s.shadow),
                None => compositor::shadowed_extent(p, s.shadow),
            };
            let moved = self.effects.as_ref().is_some_and(|e| e.moved(p.hwnd));
            let before = self.placed.get(&p.hwnd).copied().unwrap_or(Rect::EMPTY);
            if now == before && !moved && partial && !full && !chrome_changed.contains(&p.hwnd) {
                let mut fb = s.surface.lock_or_recover();
                let cursors = [self.cursor_marks.get(&p.hwnd), cursor_marks.get(&p.hwnd)];
                for r in changed_on_desktop(p, fb.take_changes(), cursors, fb.height) {
                    damage.add(r);
                }
            } else if dirty_frames.contains(&p.hwnd) || now != before || moved {
                damage.add(before);
                damage.add(now);
            }
            placed.insert(p.hwnd, now);
        }
        for (hwnd, before) in &self.placed {
            if !placed.contains_key(hwnd) {
                damage.add(*before);
            }
        }
        self.placed = placed;
        full
    }

    fn composite_and_present(&mut self, shared: &Arc<SharedState>) {
        if self.composite_held(shared) {
            return;
        }
        let started = Instant::now();
        // Switched on by the host's answer: what is on the desktop already
        // does not open again.
        if self.motion.decided() == Some(true) {
            let stepped = self.script.as_ref().is_some_and(GuiScript::steps_effects);
            let mut e = frame_effects::FrameEffects::new(stepped);
            for hwnd in self.placed.keys() {
                e.settle(*hwnd);
                // Its menus as last drawn.
                if let Some(m) = self.chrome.get(hwnd).and_then(|c| c.menu.as_ref()).filter(|m| m.pulldown.is_some()) {
                    e.settle_menu(*hwnd, 1 + m.cascade_pd.len());
                }
            }
            if let Some(p) = self.popup.as_ref().filter(|_| !self.overlay_placed.is_empty()) {
                e.settle_menu(super::menu_fade::POP_UP, 1 + p.cascades());
            }
            self.effects = Some(e);
        }
        let (dw, dh) = self.desktop_size();
        let (dw, dh) = (dw as i32, dh as i32);
        let mut damage = Damage::new(dw, dh);

        // Snapshot geometry and bring the chrome cache up to date under the
        // lock; rendering happens after it is released.
        let mut dirty_frames: HashSet<u32> = HashSet::new();
        let mut chrome_changed: HashSet<u32> = HashSet::new();
        let mut cursor_marks: HashMap<u32, CursorMark> = HashMap::new();
        let (active, raised, lowered, desktop, taskbar, taskbar_strip): (crate::desktop::proto::Activation, Vec<u32>, Vec<u32>, u32, u32, u32);
        let mut minimized: HashMap<u32, frame_effects::Before> = HashMap::new();
        let homes;
        let snaps: Vec<Snap> = {
            let mut wm = shared.window_mgr.lock_or_recover();
            let tracked = self.tracked_frame();
            // A WinTrackRect's outline on the desktop moved (round nine P5).
            if std::mem::take(&mut wm.desktop_outline_changed) {
                self.track_outline = wm.desktop_outline.as_deref().and_then(|s| outline_overlay(s, dw, dh));
                self.overlay_changed = true;
            }
            if wm.dirty.is_empty() && !self.force_full && !self.overlay_changed && !self.effects_due() && tracked == self.cursor_hidden_for {
                return;
            }
            self.cursor_hidden_for = tracked;
            wm.set_tracked_frame(tracked);
            let dirty = std::mem::take(&mut wm.dirty);
            dirty_frames.extend(dirty.into_iter().filter_map(|h| owning_frame(&wm, h)));
            // PM text cursors: a frame whose cursor appeared, moved, changed
            // or went is redrawn.
            for (frame, mark) in wm.cursor_marks() {
                cursor_marks.entry(frame).or_insert(mark);
            }
            // A frame being moved or sized shows no text cursor until it
            // is let go (Warpine's choice, as the TODOs asked; unverified).
            if let Some(frame) = tracked {
                cursor_marks.remove(&frame);
            }
            for frame in cursor_marks.keys().chain(self.cursor_marks.keys()) {
                if cursor_marks.get(frame) != self.cursor_marks.get(frame) {
                    dirty_frames.insert(*frame);
                }
            }
            let focused = wm.focused_hwnd();
            active = wm.activation_report();
            raised = std::mem::take(&mut wm.raised_frames);
            lowered = std::mem::take(&mut wm.lowered_frames);
            desktop = wm.desktop_frame;
            taskbar = wm.taskbar_frame;
            taskbar_strip = wm.taskbar_strip.map_or(0, |(edge, t)| (edge << 16) | t.min(0xFFFF));
            let title_colors = ChromeColors::of(&wm.sys_colors);
            // An open pop-up menu follows the system colours too, under its
            // menu window's presentation parameters.
            if let Some(popup) = &mut self.popup {
                let colors = match &self.popup_owner {
                    PopupOwner::Menu { menu, .. } => title_colors.with_pres(&wm.menu_pres_colors(*menu)).menu,
                    _ => title_colors.menu,
                };
                popup.set_colors(colors);
            }
            homes = wm.minimized_homes(dh);
            wm.keep_minimized = self.effects.is_some();
            let mut before = std::mem::take(&mut wm.minimized_surfaces);
            let chrome = &mut self.chrome;
            wm.z_order.iter().filter_map(|&hwnd| {
                let w = wm.get_window(hwnd)?;
                // Frames are shown once they have a surface.
                let surface = wm.surfaces.get(&hwnd).filter(|_| w.visible)?.clone();
                // A minimized frame shows neither its own chrome nor its menu.
                let state = w.style & (WS_MINIMIZED | WS_MAXIMIZED);
                let frame_flags = display_flags(w.frame_flags, state);
                let menu_win = wm.get_window(w.menu_hwnd).filter(|_| w.menu_hwnd != 0 && state & WS_MINIMIZED == 0);
                // A conditional cascade's default drawn with its mark.
                let marked = menu_win.and_then(|m| crate::loader::pm_menuitems::with_default_mark(
                    &m.menu_items, wm.menu_cascade_style(w.menu_hwnd), m.control_state.get(&crate::loader::pm_menuitems::DEFAULT_ITEM_KEY).copied()));
                let menu = menu_win.map(|m| {
                    let ul = |k| m.control_state.get(&k).copied().unwrap_or(0);
                    (marked.as_deref().unwrap_or(m.menu_items.as_slice()), menubar::draw_state(ul(menubar::OPEN_ITEM_KEY), ul(menubar::MENU_MODE_KEY), ul(menubar::HOVER_ROW_KEY)),
                     menubar::CASCADE_KEYS.map(ul))
                });
                let bar_w = w.cx - 2 * frame_border_px(frame_flags);
                // Title and menu text follow the frame's queue codepage.
                let cjk = wm.queue_codepage(hwnd).map_or(CjkRegion::Auto, CjkRegion::from_codepage);
                // Minimized since the last composite: its picture is made of
                // what it was (ADR-0216).
                if state & WS_MINIMIZED != 0 && let Some(surface) = before.remove(&hwnd) && let Some(chrome) = chrome.remove(&hwnd) {
                    minimized.insert(hwnd, frame_effects::Before { surface, chrome });
                }
                let cache = chrome.entry(hwnd).or_insert_with(ChromeCache::new);
                // The system colours, under the frame's presentation parameters.
                let colors = title_colors.with_pres(&wm.chrome_pres_colors(hwnd));
                let cjk_changed = cache.set_cjk(cjk) | cache.set_colors(colors) | cache.set_icon(w.icon.1.as_ref())
                    | cache.set_fonts(wm.chrome_pres_fonts(hwnd));
                // A flashing frame (WinFlashWindow) swaps active and inactive.
                // TBM_SETHILITE's highlight while the activation stands.
                let active = wm.frame_flash.title_active(hwnd, wm.title_hilite(hwnd, hwnd == focused));
                if cache.sync(&w.text, w.cx, frame_flags, state, active, menu, bar_w) || cjk_changed {
                    dirty_frames.insert(hwnd);
                    chrome_changed.insert(hwnd);
                }
                let shadow = casts_shadow(hwnd, state, wm.desktop_frame);
                // The desktop and the Task Bar never move, nor does a
                // minimized frame's icon.
                let animated = hwnd != wm.desktop_frame && hwnd != wm.taskbar_frame && state & WS_MINIMIZED == 0;
                Some(Snap { hwnd, x: w.x, y: w.y, cx: w.cx, cy: w.cy,
                            frame_flags, state, has_menu: menu.is_some(), title_h: cache.title_h(), menu_h: cache.menu_h(),
                            surface, shadow, animated })
            }).collect()
        };
        // A frame that has gone fades out, and one minimized goes to its
        // home (ADR-0216), from a picture made while its chrome is still
        // there.
        if let Some(e) = &mut self.effects {
            let fate = |h| match snaps.iter().find(|s| s.hwnd == h) {
                None => Fate::Gone,
                Some(s) if s.shown_as() == State::Icon =>
                    Fate::Icon(homes.of(h, (dw, dh)).unwrap_or(Rect::at(s.x, dh - s.y - s.cy, s.cx, s.cy))),
                Some(_) => Fate::Shown,
            };
            e.leave(&fate, &minimized, &self.chrome, f64::from(super::scale::active_dp()));
        }
        self.chrome.retain(|h, _| snaps.iter().any(|s| s.hwnd == *h));
        for c in self.chrome.values_mut() {
            c.render();
        }

        let mut placements = self.place_snaps(&snaps, dh);
        let poses = match &mut self.effects {
            Some(e) => {
                e.update(placements.iter().zip(&snaps).map(|(p, s)| frame_effects::Shown {
                    placement: p.clone(), surface: s.surface.clone(), shadow: s.shadow, animated: s.animated,
                    state: s.shown_as(), cursor: cursor_marks.get(&p.hwnd).copied(),
                }).collect(), (dw, dh), &homes)
            }
            None => HashMap::new(),
        };
        let full = self.frame_damage(&mut damage, &placements, &snaps, &cursor_marks, &dirty_frames, &chrome_changed, &poses);
        let mut popup_fade = Fade::OVER;
        if let Some(e) = &mut self.effects {
            popup_fade = e.fade_menus(&mut placements, self.popup.as_ref());
            for r in e.take_damage() { damage.add(r); }
        }
        // The composition (ADR-0197) when no pop-up menu is open: given up
        // when the focus moved, drawn at the focused control's caret.
        if self.popup.is_none() {
            self.refresh_preedit(shared, dh);
        }
        // The pop-up menu, or the composition: where it was and where it is now.
        let overlay_rect = match (&self.popup, &self.track_outline, &self.preedit_picture) {
            (Some(p), _, _) => p.rect(),
            (None, Some((r, _, _)), _) => *r,
            (None, None, Some((r, _, _))) => *r,
            (None, None, None) => Rect::EMPTY,
        };
        if std::mem::take(&mut self.overlay_changed) {
            self.overlay_generation += 1;
            damage.add(self.overlay_placed);
            damage.add(super::shadow::grown(overlay_rect));
        }
        self.overlay_placed = super::shadow::grown(overlay_rect);
        if damage.is_empty() {
            // An effect seen nowhere is still paced: its next picture is
            // due in a frame's time, not at once.
            if self.effects.is_some() {
                self.next_frame = super::pacing::next_deadline(self.next_frame, Instant::now(), self.frame_period);
            }
            return;
        }

        let frames = placements.iter().zip(&snaps).map(|(p, s)| SceneFrame {
            placement: p, surface: &s.surface, chrome: &self.chrome[&p.hwnd],
            cursor: cursor_marks.get(&p.hwnd).copied(), shadow: s.shadow, animated: s.animated, state: s.shown_as(),
            pose: poses.get(&p.hwnd).copied(),
        }).collect();
        let dp = f64::from(super::scale::active_dp());
        let overlay = match (self.popup.as_mut(), &self.track_outline, &self.preedit_picture) {
            (Some(p), _, _) => {
                let parts = p.parts();
                let (pixels, hires) = p.pictures(dp);
                Some(Overlay { rect: overlay_rect, parts, pixels, hires, generation: self.overlay_generation, shadow: true, fade: popup_fade, takes_input: true })
            }
            // The tracking outline: its strips only, without a shadow.
            (None, Some((r, parts, pixels)), _) => Some(Overlay {
                rect: *r, parts: parts.clone(), pixels, hires: None, generation: self.overlay_generation, shadow: false, fade: Fade::OVER, takes_input: true,
            }),
            (None, None, Some((r, pixels, hires))) => Some(Overlay {
                rect: *r, parts: vec![Rect::at(0, 0, r.width(), r.height())], pixels, hires: hires.as_deref(),
                generation: self.overlay_generation, shadow: false, fade: Fade::OVER, takes_input: false,
            }),
            (None, None, None) => None,
        };
        let closing = self.effects.as_ref().map(|e| e.closing(&placements)).unwrap_or_default();
        let scene = Scene { frames, closing, damage: &damage, chrome_changed: &chrome_changed, full, overlay };
        let present = match &mut self.host {
            Host::Local(l) => l.desktop.compose(&scene),
            Host::Remote(r) => {
                use crate::desktop::proto::{Area, Update};
                let desk = Rect::at(0, 0, dw, dh);
                let taskbar_buttons = homes.buttons.iter().map(|(f, b)| (*f, b.intersect(&desk))).filter(|(_, b)| !b.is_empty())
                    .map(|(f, b)| (f, Area::new(b.x0, b.y0, b.width(), b.height()))).collect();
                r.compose(&scene, Update { active, raised, lowered, desktop, taskbar, taskbar_strip, taskbar_buttons, ..Update::default() });
                Duration::ZERO
            }
        };
        self.cursor_marks = cursor_marks;
        let finished = Instant::now();
        let damaged: i64 = damage.rects().iter().map(|r| r.width() as i64 * r.height() as i64).sum();
        self.stats.record_composite(finished - started, present,
                                    damaged as f64 / (dw as f64 * dh as f64).max(1.0));
        self.stats.record_present(finished);
        self.next_frame = super::pacing::next_deadline(self.next_frame, finished, self.frame_period);
        // A live resize: the next size goes to the program now, so it
        // repaints while this frame is on screen and the next one is ready
        // for the next refresh.
        self.apply_live_resize(shared);
    }

    /// Handle a single SDL event, posting OS/2 messages to `shared` as needed.
    /// Returns `false` when the session was closed.
    /// A mouse button event as PM sees it: left and right traded under
    /// `SV_SWAPBUTTON`, and, when `count`, a press's click count PM's own
    /// (the system values' double-click time and area, not the host's).
    /// Other events pass as they are.
    fn pm_mouse(&mut self, shared: &SharedState, event: Event, count: bool) -> Event {
        use super::clicks::{swapped, ClickSettings};
        use crate::loader::constants::{SV_CXDBLCLK, SV_CYDBLCLK, SV_DBLCLKTIME, SV_SWAPBUTTON};
        if !matches!(event, Event::MouseButtonDown { .. } | Event::MouseButtonUp { .. }) {
            return event;
        }
        let s = {
            let wm = shared.window_mgr.lock_or_recover();
            ClickSettings {
                time_ms: wm.sys_value(SV_DBLCLKTIME).max(0) as u32,
                cx: wm.sys_value(SV_CXDBLCLK),
                cy: wm.sys_value(SV_CYDBLCLK),
                swap: wm.sys_value(SV_SWAPBUTTON) != 0 && !super::desktop_events::is_touch(&event),
            }
        };
        match event {
            Event::MouseButtonDown { timestamp, window_id, which, mouse_btn, clicks, x, y } => {
                let mouse_btn = swapped(mouse_btn, s.swap);
                let clicks = if count { self.clicks.press(mouse_btn, Instant::now(), x as i32, y as i32, &s) } else { clicks };
                Event::MouseButtonDown { timestamp, window_id, which, mouse_btn, clicks, x, y }
            }
            Event::MouseButtonUp { timestamp, window_id, which, mouse_btn, clicks, x, y } =>
                Event::MouseButtonUp { timestamp, window_id, which, mouse_btn: swapped(mouse_btn, s.swap), clicks, x, y },
            other => other,
        }
    }

    /// What fingers did, as the mouse events of a program that draws its
    /// desktop itself.
    fn touch_events(&mut self, shared: &SharedState, acts: Vec<super::touch::Act>) -> Vec<Event> {
        if !acts.is_empty() && let Host::Local(l) = &mut self.host { l.pointer.moved_by_touch(true); }
        acts.into_iter().map(|a| self.pm_mouse(shared, super::desktop_events::touch_event(a), true)).collect()
    }

    fn handle_sdl_event(&mut self, event: Event, shared: &Arc<SharedState>) -> bool {
        self.touched(shared, event).into_iter().all(|e| self.handle_input(e, shared))
    }

    /// An event as the program gets it (see [`Self::handle_sdl_event`]).
    fn handle_input(&mut self, event: Event, shared: &Arc<SharedState>) -> bool {
        if matches!(event, Event::MouseMotion { .. } | Event::MouseButtonDown { .. } | Event::MouseButtonUp { .. }
                    | Event::MouseWheel { .. } | Event::KeyDown { .. } | Event::KeyUp { .. } | Event::TextInput { .. }) {
            self.stats.record_input(Instant::now());
            // A VIO window's screen likely changes now: its poll speeds up.
            if let Some(vio) = self.vio.as_mut() { vio.note_activity(); }
        }
        // A key still waiting for its text goes before what comes now.
        if !matches!(event, Event::TextInput { .. } | Event::MouseMotion { .. }) && let Some(key) = self.typing.flush() {
            shared.window_mgr.lock_or_recover().post_input(key);
        }
        if let Event::KeyDown { scancode: Some(sc), repeat, .. } = event {
            self.typing.note_down(sdl_scancode_to_os2(sc), repeat);
        }
        let dh = self.desktop_size().1;
        // The physical keyboard and the pointer position, whoever gets the
        // input (WinGetPhysKeyState, WinQueryPointerPos).
        track_physical_input(shared, &event, dh as i32);
        // Ctrl and Shift choose a drag's operation (DO_COPY / DO_MOVE / DO_LINK).
        if let Event::KeyDown { keymod, .. } | Event::KeyUp { keymod, .. } = &event {
            let ctrl = keymod.intersects(KeyMod::LCTRLMOD | KeyMod::RCTRLMOD);
            let shift = keymod.intersects(KeyMod::LSHIFTMOD | KeyMod::RSHIFTMOD);
            shared.drag_channel.modifiers(ctrl, shift);
            self.held_mods = (ctrl, shift, keymod.intersects(KeyMod::LALTMOD | KeyMod::RALTMOD));
        }
        // A windowed VIO program's mouse (MOUCALLS) sees the pointer over
        // its cells; PM handling (activation, chrome, drags) goes on below.
        // Not while the window uses the mouse itself: an open system menu,
        // Mark mode, a scroll-bar drag, or a frame drag or resize.
        if let Some(vio) = &self.vio && self.drag_state.is_none() && self.resize_state.is_none()
            && self.popup.is_none() && !vio.marking() && !vio.dragging() {
            vio_pointer_event(vio, shared, dh as i32, &event);
        }
        match event {
            Event::RenderTargetsReset { .. } | Event::RenderDeviceReset { .. } => {
                // The renderer may have lost its textures.
                self.force_full = true;
            }
            // The desktop closed: the session ends (`run_pm_loop` asks the
            // program to end; it gets XCPT_SIGNAL_KILLPROC and its exit list
            // runs).
            Event::Quit { .. } => return false,
            Event::Window { win_event, .. } => return self.on_window_event(shared, win_event),
            Event::ClipboardUpdate { .. } => {
                self.sync_host_clipboard(shared);
            }
            // Host files dropped on the desktop: one drop of them all, at the
            // pointer, for the window under it (ADR-0068).
            Event::DropBegin { .. } => self.dropped.clear(),
            Event::DropFile { filename, .. } => {
                if self.dropped.len() < crate::desktop::proto::MAX_DROP_FILES { self.dropped.push(filename); }
            }
            Event::DropComplete { .. } => {
                let at = shared.window_mgr.lock_or_recover().key_state.pointer.get();
                host_drop(shared, at.0, at.1, std::mem::take(&mut self.dropped));
            }
            // Keyboard input goes to the system input queue; the thread
            // that reads it delivers it to the PM focus window of that
            // moment (a control that was clicked or given the focus with
            // WinSetFocus), else to the active frame's client.
            // Keys for a windowed VIO program go to its keyboard queue
            // (KbdCharIn).
            // The window's own keys (its system menu, Mark mode, a keyboard
            // move or size) come first.
            // A pop-up menu or a keyboard move / size of a PM frame takes
            // the keyboard too.
            // Esc ends a running drag without a drop (pm_drag.rs).
            Event::KeyDown { keycode: Some(Keycode::Escape), .. } if shared.drag_channel.cancel() => {}
            // F1 ends it too and asks the window under the pointer for
            // drop help (DM_DROPHELP).
            Event::KeyDown { keycode: Some(Keycode::F1), .. } if shared.drag_channel.help() => {}
            // Ctrl+Esc with the VIO window hidden, or nothing here active:
            // its window list, which can bring the window back.
            Event::KeyDown { keycode: Some(Keycode::Escape), keymod, .. }
                if keymod.intersects(KeyMod::LCTRLMOD | KeyMod::RCTRLMOD) && self.popup.is_none()
                    && !self.takes_keys(shared) && self.vio_takes_window_list_key(shared) => {
                self.open_vio_window_list(shared);
            }
            Event::KeyDown { keycode: Some(kc), scancode: Some(sc), keymod, .. }
                if self.takes_keys(shared) => {
                return self.window_key(shared, kc, sc, keymod);
            }
            // In a program that makes input method calls it goes through its
            // queue (im32.rs); a menu or a move only lets one end.
            Event::TextEditing { ref text, start, length, .. } if (text.is_empty() || !self.takes_keys(shared)) && self.im_joined(shared) => {
                if self.composition.take().is_some() { self.overlay_changed = true; }
                let detail = std::mem::take(&mut self.compose_detail);
                let what = super::preedit::Composition::from_editing(0, text, start, length).map_or_else(Default::default, |c|
                    crate::loader::im32::Composed { text: c.text, cursor: c.cursor, selected: c.selected, parts: detail.parts, candidates: detail.candidates });
                shared.window_mgr.lock_or_recover().im_composed(what);
            }
            Event::TextInput { ref text, .. } if self.is_im_result(shared) => {
                if let Some(key) = self.typing.flush() { shared.window_mgr.lock_or_recover().post_input(key); }
                if self.composition.take().is_some() { self.overlay_changed = true; }
                shared.window_mgr.lock_or_recover().im_result(text.clone());
            }
            // A composition ends whatever has the keys: a menu hides one
            // that is there again when it closes.
            Event::TextEditing { text, .. } if text.is_empty() => {
                if self.composition.take().is_some() { self.overlay_changed = true; }
            }
            // An input method composing for the active VIO window (round
            // six): shown at its cursor cell; with a pop-up menu or a
            // keyboard move or size, ignored.
            Event::TextEditing { text, start, length, .. } if self.takes_keys(shared) => {
                if self.popup.is_none() && self.frame_track.is_none()
                    && let Some(v) = self.vio.as_ref().filter(|v| v.mode() == super::vio_window::VioMode::Normal) {
                    let next = super::preedit::Composition::from_editing(v.frame(), &text, start, length);
                    if next != self.composition {
                        self.composition = next;
                        self.overlay_changed = true;
                    }
                }
            }
            Event::KeyUp { .. } if self.takes_keys(shared) => {}
            Event::TextInput { text, .. } if self.takes_keys(shared) => {
                // A commit ends a VIO window's composition too (round six).
                if self.composition.take().is_some() { self.overlay_changed = true; }
                if self.popup.is_none() && self.frame_track.is_none() && self.vio_active(shared)
                    && self.vio.as_ref().is_some_and(|v| v.mode() == super::vio_window::VioMode::Normal
                                                       && !v.tracking()) {
                    super::vio_keys::kbd_text_input(shared, &text);
                }
            }
            Event::KeyDown { keycode, scancode, keymod, repeat, .. } => {
                self.key_mods = kc_modifiers(keymod);
                let key = build_wm_char(keycode, scancode, keymod, repeat, false);
                let follows = key.0 & KC_CHAR == 0 && keycode.is_some_and(types_text);
                let events = self.typing.down(scancode.map_or(0, sdl_scancode_to_os2), key, follows, Instant::now());
                let mut wm = shared.window_mgr.lock_or_recover();
                for ev in events { wm.post_input(ev); }
            }
            Event::KeyUp { keycode, scancode, keymod, .. } => {
                self.key_mods = kc_modifiers(keymod);
                let key = build_wm_char(keycode, scancode, keymod, false, true);
                let events = self.typing.up(scancode.map_or(0, sdl_scancode_to_os2), key);
                let mut wm = shared.window_mgr.lock_or_recover();
                for ev in events { wm.post_input(ev); }
            }
            // Typed text: the final characters after keyboard layout, Shift,
            // dead keys and input-method composition. The first is that of
            // the key before it (`typing.rs`). Each character is encoded in
            // the codepage of the queue that reads it.
            Event::TextInput { text, .. } => {
                // A commit ends the composition (ADR-0197).
                if self.composition.take().is_some() { self.overlay_changed = true; }
                let events = self.typing.text(&text);
                let mut wm = shared.window_mgr.lock_or_recover();
                for ev in events { wm.post_input(ev); }
            }
            // The text an input method is composing (ADR-0197): shown at the
            // focused control's caret; the program sees nothing until it is
            // committed. An empty text gives it up.
            Event::TextEditing { text, start, length, .. } => {
                let focus = shared.window_mgr.lock_or_recover().focus_hwnd();
                let next = super::preedit::Composition::from_editing(focus, &text, start, length);
                if next != self.composition {
                    self.composition = next;
                    self.overlay_changed = true;
                }
            }
            Event::MouseMotion { x, y, .. } => return self.on_mouse_motion(shared, dh, x, y),
            Event::MouseButtonDown { mouse_btn, clicks, x, y, .. } => return self.on_mouse_down(shared, dh, mouse_btn, clicks, x, y),
            Event::MouseButtonUp { mouse_btn, clicks, x, y, .. } => {
                let taken_back = super::desktop_events::is_touch(&event) && clicks == super::desktop_events::CANCELLED;
                return self.on_mouse_up(shared, dh, mouse_btn, x, y, taken_back);
            }
            // The wheel: WM_VSCROLL SB_LINEUP / SB_LINEDOWN, WHEEL_LINES a
            // notch, to the window under the pointer when it is read; its
            // tilt likewise WM_HSCROLL SB_LINELEFT / SB_LINERIGHT (round six,
            // Warpine's own: PM documents no horizontal wheel).
            Event::MouseWheel { x, y, integer_x, integer_y, direction, mouse_x, mouse_y, which, .. } => {
                // (What fingers scroll is counted in lines.)
                let touch = which == super::desktop_events::TOUCH;
                let (px, py) = (mouse_x as i32, (dh as i32 - 1) - mouse_y as i32);
                let steps = super::desktop_events::wheel_steps(y, integer_y, direction);
                let h_steps = super::desktop_events::wheel_steps(x, integer_x, direction);
                for (msg, cmd) in wheel_scrolls(steps, h_steps, if touch { 1 } else { loader_input::WHEEL_LINES as u32 }) {
                    push_pointer(shared, msg, px, py, cmd << 16);
                }
            }
            _ => {}
        }
        true
    }

    /// The desktop window's own events (`Event::Window`). Whether the session goes on, as [`Self::handle_sdl_event`].
    fn on_window_event(&mut self, shared: &Arc<SharedState>, win_event: sdl3::event::WindowEvent) -> bool {
        use sdl3::event::WindowEvent;
        match win_event {
            WindowEvent::CloseRequested => return false,
            WindowEvent::Resized(w, h) => {
                // The window's points as pels (ADR-0159 addendum).
                let density = match &self.host { Host::Local(l) => l.desktop.window().pixel_density(), Host::Remote(_) => 1.0 };
                let k = super::scale::points_per_pel(super::scale::active_dp(), density);
                let (w, h) = super::scale::to_pels(w.max(1) as u32, h.max(1) as u32, k);
                // Only the view of the desktop changes: PM windows
                // keep their size and position, as on an OS/2
                // desktop. (Positions count from the bottom edge, so
                // a change of height moves them on the screen.) The
                // Workplace desktop follows the screen (round five S2).
                self.resize_desktop(w, h);
                shared.window_mgr.lock_or_recover().session_resized(w, h);
                self.force_full = true;
            }
            WindowEvent::Exposed => {
                // Re-upload everything: the host discarded our pixels.
                self.force_full = true;
                self.composite_and_present(shared);
            }
            WindowEvent::FocusGained => {
                // The user may have copied something in another program.
                self.sync_host_clipboard(shared);
            }
            _ => {}
        }
        true
    }

    /// The pointer moved (`Event::MouseMotion`): drags, resizes, menus, hovering. Whether the session goes on, as [`Self::handle_sdl_event`].
    fn on_mouse_motion(&mut self, shared: &Arc<SharedState>, dh: u32, x: f32, y: f32) -> bool {
        // SDL3 reports float pixels; PM works in whole pels.
        let (x, y) = (x as i32, y as i32);
        // A drag (DrgDrag) takes the pointer; before it starts, a button
        // held and moved far enough makes a motion, which may ask for one
        // (WM_BEGINDRAG).
        let pm = (x, (dh as i32 - 1) - y);
        if shared.drag_channel.active() {
            shared.drag_channel.moved(pm);
            return true;
        }
        shared.drag_channel.moved(pm);
        // A lazy drag follows the pointer without taking it.
        {
            let mut wm = shared.window_mgr.lock_or_recover();
            if wm.drag.lazy.is_some() { wm.lazy_drag_moved(pm); }
        }
        if self.gestures.any_held() {
            let made = self.gestures.moved(pm, self.key_mods, &self.gesture_settings(shared));
            self.push_made(shared, &made, pm);
        }
        // A pop-up menu takes the pointer: the item under it lights up.
        if let Some(p) = self.popup.as_mut() {
            self.overlay_changed |= p.hover(x, y);
            self.popup_selection(shared);
            return true;
        }
        // A keyboard move or size: the pointer takes it over.
        if self.frame_track.is_some() {
            self.frame_track_pointer(shared, pm);
            return true;
        }
        // The VIO window's own drags (marking, a scroll-bar thumb).
        if let Some(vio) = self.vio.as_mut() && vio.dragging() {
            vio.drag_to(shared, x, (dh as i32 - 1) - y);
            vio.update(shared);
            return true;
        }
        // VDR-C5: if a resize is active, update window geometry.
        if let Some(ref rs) = self.resize_state {
            let hwnd = rs.hwnd;
            let orig = (rs.orig_x, rs.orig_y, rs.orig_cx, rs.orig_cy);
            let (dx, dy) = (x - rs.press_x, y - rs.press_y);
            let edge = rs.edge;
            let mut wm = shared.window_mgr.lock_or_recover();
            // The VIO frame shows at most its whole screen.
            let is_vio = wm.vio_frame == hwnd;
            let rect = resized_rect(orig, edge, dx, dy, |cx, cy| {
                wm.vio_clamp_size(hwnd, cx, cy).unwrap_or((cx.max(MIN_RESIZE), cy.max(MIN_RESIZE)))
            });
            if !is_vio {
                // A PM frame: the size is applied with its layout
                // and WM_SIZE once per frame, and shown when the
                // program has repainted (apply_live_resize).
                wm.mark_dirty(hwnd);
                drop(wm);
                if let Some(rs) = self.resize_state.as_mut() { rs.target = Some(rect); }
                return true;
            }
            wm.mark_dirty(hwnd); // VDR-B4
            if let Some(win) = wm.get_window_mut(hwnd) {
                (win.x, win.y, win.cx, win.cy) = rect;
            }
            if is_vio {
                // Lay the VIO window out at once: its view and
                // scroll bars follow the drag.
                let (scx, scy) = wm.layout_frame(hwnd);
                wm.resize_surface(hwnd, scx, scy);
                drop(wm);
                if let Some(vio) = self.vio.as_mut() { vio.update(shared); }
            }
        // VDR-D3: if a drag is active, move the window.
        } else if let Some(ds) = self.drag_state.as_mut() {
            ds.moved = true;
            let hwnd = ds.hwnd;
            let anchor_x = ds.anchor_x;
            let anchor_y_sdl = ds.anchor_y_sdl;
            let mut wm = shared.window_mgr.lock_or_recover();
            let cy = wm.get_window(hwnd).map_or(0, |w| w.cy);
            let new_top_y_sdl = y - anchor_y_sdl;
            wm.move_frame(hwnd, x - anchor_x, dh as i32 - new_top_y_sdl - cy);
        } else {
            // The capture window, a built-in control held with
            // button 1 (a text control extends its selection) or the
            // window under the pointer when the move is read.
            push_pointer(shared, WM_MOUSEMOVE, x, (dh as i32 - 1) - y, 0);
        }
        true
    }

    /// A button went down (`Event::MouseButtonDown`): menus, chrome, activation, clicks. Whether the session goes on, as [`Self::handle_sdl_event`].
    fn on_mouse_down(&mut self, shared: &Arc<SharedState>, dh: u32, mouse_btn: sdl3::mouse::MouseButton, clicks: u8, x: f32, y: f32) -> bool {
        // SDL3 reports float pixels; PM works in whole pels.
        let (x, y) = (x as i32, y as i32);
        let os2_y = (dh as i32 - 1) - y;
        // No clicks reach windows while a drag runs.
        if shared.drag_channel.active() {
            return true;
        }
        // Button 2 with Alt picks up for a lazy drag (WM_PICKUP), with
        // Ctrl / Shift during one drops (ADR-0045 addendum).
        if mouse_btn == sdl3::mouse::MouseButton::Right && self.popup.is_none() {
            let (ctrl, shift, alt) = self.held_mods;
            if crate::loader::pm_lazydrag::lazy_drag_button(shared, (x, os2_y), ctrl, shift, alt) {
                self.swallow_release = true;
                return true;
            }
        }
        if mouse_btn == sdl3::mouse::MouseButton::Right {
            shared.drag_channel.reset_if_idle();
        }
        // An open pop-up menu takes the click.
        if self.popup.is_some()
            && let Some(keep_running) = self.popup_press(shared, mouse_btn, clicks, x, y) {
            return keep_running;
        }
        // A click ends a keyboard move or size where the frame is
        // (Warpine's choice; the pointer's motion takes it over before,
        // `frame_track_pointer`).
        self.end_frame_track(shared);
        // VDR-D6: captured window overrides hit-test.
        let capture = shared.window_mgr.lock_or_recover().capture.hwnd();
        let target = if capture != 0 {
            Some(capture)
        } else {
            let wm = shared.window_mgr.lock_or_recover();
            wm.z_hit_test(x, os2_y)
        };
        if let Some(hwnd) = target {
            // The owner of a modal dialog is disabled: it takes no
            // clicks, cannot be activated, moved or resized.
            if clicks_blocked(shared, hwnd) {
                return true;
            }
            // VDR-D2/C3/C4: chrome hit-testing (title bar + buttons).
            let (chrome_hit, state) = {
                let wm = shared.window_mgr.lock_or_recover();
                // (A system-modal child's frame is not to be moved or closed.)
                wm.get_window(hwnd).filter(|_| wm.takes_input(hwnd)).map_or((ChromeHit::None, 0), |win| {
                    let state = win.style & (WS_MINIMIZED | WS_MAXIMIZED);
                    (frame_chrome_hit(win.x, win.y, win.cx, win.cy, win.frame_flags, state, x, os2_y, wm.frame_title_h(hwnd)),
                     state)
                })
            };
            // VDR-C5: a sizing-border hit, checked before the client.
            let resize_edge = if matches!(chrome_hit, ChromeHit::None) {
                let wm = shared.window_mgr.lock_or_recover();
                wm.get_window(hwnd).filter(|_| wm.takes_input(hwnd)).and_then(|win| {
                    // Minimized and maximized frames are not resized.
                    if win.style & (WS_MINIMIZED | WS_MAXIMIZED) != 0 { return None; }
                    resize_hit_test(win.x, win.y, win.cx, win.cy, win.frame_flags, x, os2_y)
                })
            } else { None };
            let is_vio = shared.window_mgr.lock_or_recover().is_vio_window(hwnd);
            // A press on the chrome of a frame whose procedure the program
            // subclassed asks it WM_HITTEST first, on its own thread
            // (ADR-0058 addendum 2026-12-11): queued behind the input before
            // it, carried out when the answer comes (`ChromeAnswer`).
            let on_chrome = !matches!(chrome_hit, ChromeHit::None) || resize_edge.is_some();
            if on_chrome && !is_vio && shared.window_mgr.lock_or_recover().asks_chrome_hit_test(hwnd) {
                self.chrome_id = self.chrome_id.wrapping_add(1);
                let id = self.chrome_id;
                {
                    let mut wm = shared.window_mgr.lock_or_recover();
                    wm.pin_pending_input();
                    wm.post_input(loader_input::InputEvent::Chrome { frame: hwnd, x, y: os2_y, id });
                }
                self.pending_chrome = Some(PendingChrome {
                    id, hwnd, hit: chrome_hit, edge: resize_edge, state, button: mouse_btn, clicks, x, y,
                    at: Instant::now(), released: false,
                });
                return true;
            }
            return self.chrome_act(shared, dh, hwnd, (chrome_hit, resize_edge, state, is_vio), mouse_btn, clicks, (x, y), false);
        }
        true
    }

    /// Carry out chrome press `p` its frame let through (`HT_NORMAL`, or no
    /// answer in time): the frame is activated, as a press on chrome does.
    fn carry_out_chrome(&mut self, shared: &Arc<SharedState>, p: PendingChrome) {
        let is_vio = shared.window_mgr.lock_or_recover().is_vio_window(p.hwnd);
        if shared.window_mgr.lock_or_recover().get_window(p.hwnd).is_none() { return; }
        let dh = self.desktop_size().1;
        // A move or size of a subclassed frame is its own (ADR-0089 phase
        // 2): WM_TRACKFRAME, which WinDefWindowProc tracks on its thread
        // after asking WM_QUERYTRACKINFO, instead of the drag here.
        let immovable = shared.window_mgr.lock_or_recover().get_window(p.hwnd).is_some_and(|w| w.immovable);
        if !p.released && !is_vio && p.button == sdl3::mouse::MouseButton::Left && p.clicks < 2
            && let Some(fs) = track_frame_flags(p.hit, p.edge, p.state, immovable) {
            activate_on_arrival(shared, p.hwnd);
            let at = (p.x, (dh as i32 - 1) - p.y);
            if shared.window_mgr.lock_or_recover().post_track_frame(p.hwnd, fs, at) { return; }
        }
        self.chrome_act(shared, dh, p.hwnd, (p.hit, p.edge, p.state, is_vio), p.button, p.clicks, (p.x, p.y), p.released);
    }

    /// A chrome press its frame has not answered within
    /// `CHROME_ANSWER_WAIT` is carried out as if it answered `HT_NORMAL`.
    fn expire_pending_chrome(&mut self, shared: &Arc<SharedState>) {
        if self.pending_chrome.as_ref().is_none_or(|p| p.at.elapsed() < CHROME_ANSWER_WAIT) { return; }
        let Some(p) = self.pending_chrome.take() else { return };
        shared.window_mgr.lock_or_recover().take_chrome_input(p.id);
        self.carry_out_chrome(shared, p);
    }

    /// What a press on frame `hwnd` does at once (or, for a subclassed
    /// frame, once it answered `WM_HITTEST`): its chrome part `chrome_hit`,
    /// the sizing edge, the frame's state; `released`: the button already
    /// came up, so no move or size starts. Whether the session goes on.
    #[allow(clippy::too_many_arguments)]
    fn chrome_act(&mut self, shared: &Arc<SharedState>, dh: u32, hwnd: u32,
                  (chrome_hit, resize_edge, state, is_vio): (ChromeHit, Option<ResizeEdge>, u32, bool),
                  mouse_btn: sdl3::mouse::MouseButton, clicks: u8, (x, y): (i32, i32), released: bool) -> bool {
        let os2_y = (dh as i32 - 1) - y;
            let to_queue = matches!(chrome_hit, ChromeHit::None) && resize_edge.is_none() && !is_vio;
            if !to_queue {
                activate_on_arrival(shared, hwnd);
            }
            let double = mouse_btn == sdl3::mouse::MouseButton::Left
                && button_down_msg(mouse_btn, clicks) == Some(WM_BUTTON1DBLCLK);
            // System commands from the chrome: MPFROM2SHORT(source, fPointer).
            let syscommand = |sc: u32, source: u32| push_msg(shared, hwnd, WM_SYSCOMMAND, sc, source | (1 << 16));
            match chrome_hit {
                // The VIO window's system commands are carried out
                // here (it has no message queue to post them to).
                ChromeHit::Close | ChromeHit::SysMenu if is_vio
                    && (matches!(chrome_hit, ChromeHit::Close) || double) => {
                    return self.vio_command(shared, SC_CLOSE);
                }
                ChromeHit::SysMenu if is_vio => {
                    // A single click opens the system menu.
                    self.open_vio_menu(shared, false);
                    self.swallow_release = true;
                }
                ChromeHit::TitleBar if is_vio && double => {
                    return self.vio_command(shared, if state != 0 { SC_RESTORE } else { SC_MAXIMIZE });
                }
                ChromeHit::Minimize if is_vio => return self.vio_command(shared, SC_MINIMIZE),
                ChromeHit::Maximize if is_vio => {
                    let sc = if state & WS_MAXIMIZED != 0 { SC_RESTORE } else { SC_MAXIMIZE };
                    return self.vio_command(shared, sc);
                }
                ChromeHit::Close => {
                    push_msg(shared, hwnd, WM_CLOSE, 0, 0);
                }
                ChromeHit::SysMenu if double => {
                    // Double click on the system-menu icon: Close.
                    syscommand(SC_CLOSE, CMDSRC_MENU);
                }
                ChromeHit::TitleBar if double => {
                    // Double click on the title bar (or on a minimized
                    // frame): restore a minimized or maximized frame,
                    // maximize any other.
                    syscommand(if state != 0 { SC_RESTORE } else { SC_MAXIMIZE }, CMDSRC_OTHER);
                }
                // A single click on the icon opens the system menu
                // (its release is not the menu's).
                ChromeHit::SysMenu => {
                    self.open_frame_menu(shared, hwnd, false);
                    self.swallow_release = self.popup.is_some() && !released;
                }
                // A maximized frame is not dragged, nor a message
                // box without MB_MOVEABLE.
                ChromeHit::TitleBar if released || state & WS_MAXIMIZED != 0
                    || shared.window_mgr.lock_or_recover().get_window(hwnd).is_some_and(|w| w.immovable) => {}
                ChromeHit::Minimize => {
                    // VDR-C4: post WM_SYSCOMMAND(SC_MINIMIZE) to the client.
                    syscommand(SC_MINIMIZE, CMDSRC_MENU);
                }
                ChromeHit::Hide => {
                    // FCF_HIDEBUTTON: WM_SYSCOMMAND(SC_HIDE) to the client.
                    syscommand(SC_HIDE, CMDSRC_MENU);
                }
                ChromeHit::Maximize => {
                    // VDR-C4: WM_SYSCOMMAND(SC_MAXIMIZE) to the client;
                    // on a maximized frame the button restores it.
                    let sc = if state & WS_MAXIMIZED != 0 { SC_RESTORE } else { SC_MAXIMIZE };
                    syscommand(sc, CMDSRC_MENU);
                }
                ChromeHit::TitleBar => {
                    // VDR-D3: start drag — record how far into the title bar the user clicked.
                    let (anchor_x, dst_top_y) = {
                        let wm = shared.window_mgr.lock_or_recover();
                        wm.get_window(hwnd)
                            .map(|w| (x - w.x, dh as i32 - w.y - w.cy))
                            .unwrap_or((0, 0))
                    };
                    self.drag_state = Some(DragState {
                        hwnd, anchor_x, anchor_y_sdl: y - dst_top_y,
                        minimized: state & WS_MINIMIZED != 0, moved: false,
                    });
                }
                ChromeHit::None => {
                    if let Some(edge) = resize_edge.filter(|_| !released) {
                        let (orig_x, orig_y, orig_cx, orig_cy) = {
                            let wm = shared.window_mgr.lock_or_recover();
                            wm.get_window(hwnd)
                                .map(|w| (w.x, w.y, w.cx, w.cy))
                                .unwrap_or((0, 0, 0, 0))
                        };
                        self.resize_state = Some(ResizeState {
                            hwnd, edge,
                            press_x: x, press_y: y,
                            orig_x, orig_y, orig_cx, orig_cy,
                            target: None,
                        });
                    } else if is_vio && mouse_btn == sdl3::mouse::MouseButton::Left
                        && let Some(vio) = self.vio.as_mut() && vio.press(shared, x, os2_y) {
                        // The VIO window's scroll bars, and marking.
                        vio.update(shared);
                    } else if let Some(m) = button_down_msg(mouse_btn, clicks) {
                        // Hit-tested again, and routed to a built-in
                        // control, when it is read (`take_up_input`).
                        push_pointer(shared, m, x, os2_y, mouse_mp2(self.key_mods));
                        let over = shared.window_mgr.lock_or_recover().window_under(x, os2_y);
                        let double = matches!(m, WM_BUTTON1DBLCLK | WM_BUTTON2DBLCLK | WM_BUTTON3DBLCLK);
                        let settings = self.gesture_settings(shared);
                        let made = self.gestures.press(button_number(mouse_btn), Instant::now(), (x, os2_y), over, double, self.key_mods, &settings);
                        self.push_made(shared, &made, (x, os2_y));
                        // (Pressed and let go while its frame was asked.)
                        if released { self.gestures.forget(button_number(mouse_btn)); }
                    }
                }
            }
        true
    }

    /// A button went up (`Event::MouseButtonUp`): drags and resizes end, clicks. `taken_back`: the host took the finger that held it, which chooses nothing. Whether the session goes on, as [`Self::handle_sdl_event`].
    fn on_mouse_up(&mut self, shared: &Arc<SharedState>, dh: u32, mouse_btn: sdl3::mouse::MouseButton, x: f32, y: f32, taken_back: bool) -> bool {
        // SDL3 reports float pixels; PM works in whole pels.
        let (x, y) = (x as i32, y as i32);
        let left = mouse_btn == sdl3::mouse::MouseButton::Left;
        // A drag takes the release of a button (the drop).
        let number = button_number(mouse_btn);
        // The click it makes, or the motion it ends (with what these ask
        // for: a selection, a pop-up menu, the end of a drag), after
        // WM_BUTTONnUP; nothing when something below takes the release.
        if taken_back { self.gestures.forget(number); }
        let made = self.gestures.release(number, Instant::now(), self.key_mods, &self.gesture_settings(shared));
        if number != 0 && shared.drag_channel.released(number, (x, (dh as i32 - 1) - y)) {
            return true;
        }
        // The release of a chrome press still waiting for its frame's
        // answer: the frame's (no move or size starts once it is up).
        if let Some(p) = self.pending_chrome.as_mut() && !p.released && p.button == mouse_btn {
            p.released = true;
            return true;
        }
        // A pop-up menu chooses the item the button comes up over.
        if (1..=3).contains(&number) && self.popup_buttons & (1 << (number - 1)) != 0
            && let Some(p) = self.popup.as_mut() && p.is_pressed() {
            let action = if taken_back { p.let_go() } else { p.release(x, y) };
            return self.popup_action(shared, action, true);
        }
        // The release of a click that closed a pop-up menu.
        if std::mem::take(&mut self.swallow_release) {
            return true;
        }
        if left && let Some(vio) = self.vio.as_mut() && vio.release() {
            vio.update(shared);
            return true;
        }
        // VDR-C5: end resize on button release: the last size the
        // pointer asked for is applied, and shown once repainted.
        if let Some(rs) = self.resize_state.take() {
            let rect = rs.target.or_else(|| {
                shared.window_mgr.lock_or_recover().get_window(rs.hwnd).map(|w| (w.x, w.y, w.cx, w.cy))
            });
            if let Some(rect) = rect {
                self.apply_resize(shared, rs.hwnd, rect);
            }
            self.composite_and_present(shared);
            return true;
        }
        // VDR-D3: end drag on button release, regardless of which button.
        if let Some(ds) = self.drag_state.take() {
            // A minimized frame clicked, not dragged: its system menu.
            if left && ds.minimized && !ds.moved {
                self.open_frame_menu(shared, ds.hwnd, false);
            }
            // Trigger one final composite to show the window at its resting position.
            self.composite_and_present(shared);
            return true;
        }
        // The capture window, the built-in control held with button 1
        // (it pops up, and is clicked only over itself) or the window
        // under the pointer, when the release is read.
        let msg = match mouse_btn {
            sdl3::mouse::MouseButton::Left   => Some(WM_BUTTON1UP),
            sdl3::mouse::MouseButton::Right  => Some(WM_BUTTON2UP),
            sdl3::mouse::MouseButton::Middle => Some(WM_BUTTON3UP),
            _ => None,
        };
        if let Some(m) = msg {
            push_pointer(shared, m, x, (dh as i32 - 1) - y, mouse_mp2(self.key_mods));
        }
        self.push_made(shared, &made, (x, (dh as i32 - 1) - y));
        true
    }

    /// The system values gestures are judged by; a scripted session's have
    /// no limits of time.
    fn gesture_settings(&self, shared: &SharedState) -> super::gestures::GestureSettings {
        let settings = {
            let wm = shared.window_mgr.lock_or_recover();
            super::gestures::GestureSettings::of(|index| wm.sys_value(index))
        };
        if self.script.is_some() { settings.untimed() } else { settings }
    }

    /// Queue the messages `made` of what was done with the buttons, the
    /// pointer at `pm` in the desktop's coordinates.
    fn push_made(&self, shared: &Arc<SharedState>, made: &[super::gestures::Made], pm: (i32, i32)) {
        use super::gestures::Place;
        for m in made {
            // The drag it may start is fed from here on.
            if m.msg == loader_drag::WM_BEGINDRAG { shared.drag_channel.arm(m.button, pm); }
            let mp2 = loader_input::gesture_mp2(m.msg, self.key_mods);
            match m.place {
                Place::Pointer => push_pointer(shared, m.msg, pm.0, pm.1, mp2),
                Place::Pressed { hwnd, x, y } => {
                    let (mp1, mp2) = loader_input::pointer_params(m.msg, loader_input::pack_point(x, y), mp2);
                    push_input(shared, hwnd, m.msg, mp1, mp2);
                }
            }
        }
    }
}

impl PmRenderer for SdlRenderer {
    fn handle_message(&mut self, msg: GUIMessage, shared: &Arc<SharedState>) {
        match msg {
            GUIMessage::SystemMenu { frame, keyboard } => self.open_frame_menu(shared, frame, keyboard),
            GUIMessage::TrackFrame { frame, size } => {
                self.close_popup(shared);
                self.start_frame_track(shared, frame, size);
            }
            GUIMessage::PopupMenu(req) => {
                self.end_frame_track(shared);
                self.close_popup(shared);
                self.open_popup_request(req);
            }
            GUIMessage::PopupItems { menu, items, default } => {
                // The open menu of `menu` only: one closed since is not opened again.
                if let (Some(popup), PopupOwner::Menu { menu: open, styles, .. }) = (self.popup.as_mut(), &mut self.popup_owner)
                    && *open == menu {
                    styles.clear();
                    collect_styles(&items, styles);
                    popup.replace_items(menu_popup_items(&items, default));
                    self.overlay_changed = true;
                }
            }
            // An API call's text: with a desktop server already taken by it
            // (`ClipboardSet`, pm_remote.rs), so only remembered, as sending
            // it again could undo a newer text of another program's.
            GUIMessage::SetClipboardText(text) => {
                match &mut self.host {
                    Host::Remote(r) => r.clipboard = text.clone(),
                    Host::Local(_) => { let _ = self.set_host_clipboard(shared, &text); }
                }
                self.cached_clipboard = text;
            }
            GUIMessage::SysColors { options, pairs } => match &self.host {
                // A package's process changes its own windows' colours, not
                // the session's (code review 2026-12-06): every program's
                // would follow.
                Host::Remote(_) if crate::loader::inherit::guest_read_only() => {}
                Host::Remote(r) => {
                    r.link().send(&crate::desktop::proto::ClientMsg::SysColors { options, pairs }, None);
                }
                Host::Local(_) => {
                    let bg = shared.window_mgr.lock_or_recover().sys_colors.get(crate::loader::constants::SYSCLR_BACKGROUND);
                    if bg.is_some_and(set_desktop_bg) { self.force_full = true; }
                }
            },
            // A package's process keeps the session's locale (as its
            // colours); the in-process desktop holds no other program.
            GUIMessage::Locale(said) => match &self.host {
                Host::Remote(_) if crate::loader::inherit::guest_read_only() => {}
                Host::Remote(r) => { r.link().send(&crate::desktop::proto::ClientMsg::Locale { said }, None); }
                Host::Local(_) => {}
            },
            GUIMessage::SystemModal { frame, window } => {
                // The in-process desktop holds one program, whose windows
                // are kept from input already (pm_sysmodal.rs).
                if let Host::Remote(r) = &self.host {
                    r.link().send(&crate::desktop::proto::ClientMsg::SystemModal { frame, window }, None);
                }
            }
            GUIMessage::SetMouseCapture(hwnd) => {
                // hwnd == 0 releases capture; any other value acquires it.
                match &self.host {
                    Host::Local(l) => {
                        l.mouse.capture(hwnd != 0);
                        // As the desktop server does: a move where the
                        // pointer is, for what lies under it.
                        if hwnd == 0 {
                            let (x, y) = shared.window_mgr.lock_or_recover().key_state.pointer.get();
                            push_pointer(shared, WM_MOUSEMOVE, x, y, 0);
                        }
                    }
                    Host::Remote(r) => {
                        r.link().send(&crate::desktop::proto::ClientMsg::Capture(hwnd != 0), None);
                    }
                }
            }
            GUIMessage::SetPointer(shape) => match &mut self.host {
                Host::Local(l) => l.pointer.apply(shape),
                Host::Remote(r) => {
                    self.remote_shape = Some(shape.clone());
                    r.link().send(&crate::desktop::proto::ClientMsg::Pointer(remote_pointer(shape)), None);
                }
            },
            GUIMessage::ChromeAnswer { id, act } => {
                if self.pending_chrome.as_ref().is_some_and(|p| p.id == id)
                    && let Some(p) = self.pending_chrome.take() && act {
                    self.carry_out_chrome(shared, p);
                }
            }
            GUIMessage::SetPointerPos { x, y } => {
                // A scripted session does not follow the host pointer, so
                // it does not move it either (WinSetPointerPos has already
                // set the PM pointer position).
                if !self.scripted {
                    let dh = self.desktop_size().1 as i32;
                    match &self.host {
                        Host::Local(l) => {
                            let k = super::scale::points_per_pel(super::scale::active_dp(), l.desktop.window().pixel_density());
                            l.mouse.warp_mouse_in_window(l.desktop.window(), x as f32 * k, (dh - 1 - y) as f32 * k)
                        }
                        Host::Remote(r) => {
                            r.link().send(&crate::desktop::proto::ClientMsg::WarpPointer { x, y: dh - 1 - y }, None);
                        }
                    }
                }
            }
        }
    }

    fn poll_events(&mut self, shared: &Arc<SharedState>) -> bool {
        self.expire_pending_chrome(shared);
        if let Some(key) = self.typing.expired(Instant::now()) { shared.window_mgr.lock_or_recover().post_input(key); }
        self.stats.record_iteration();
        // The session's scales, for the loader (once).
        if let Some(scale) = self.unpublished_scale.take() {
            debug!("[GUI] session scale {}x, text {}x (ADR-0159)", scale.dp, scale.sp);
            shared.window_mgr.lock_or_recover().set_session_scale(scale);
        }
        // Audio commands from the vCPU threads (they wake this loop too).
        self.audio.pump(&shared.audio);
        // A windowed VIO program: show what it wrote since the last pass.
        if let Some(vio) = self.vio.as_mut() {
            vio.autoscroll(Instant::now());
            vio.update(shared);
        }
        // Read the host clipboard once at start-up; after that SDL tells us
        // when it changes (ClipboardUpdate) and we re-read on focus gain.
        if !self.clipboard_synced {
            self.sync_host_clipboard(shared);
        }

        // A scripted session must not depend on where the host pointer is
        // or what is typed: a stray motion event during a scripted drag
        // would move the window off the scripted path. Its input is added
        // below, after this filter.
        // The desktop server's input and messages.
        self.answer_field(shared);
        if std::mem::take(&mut self.session_over) || !self.pump_remote(shared) {
            return false;
        }
        // Asked just now: the first look, for the next pass.
        if let Some((_, false, _)) = self.field_ask { self.answer_field(shared); }
        let scripted_session = self.script.is_some();
        let host_events: Vec<Event> = match &mut self.host {
            Host::Local(l) => l.event_pump.poll_iter().collect(),
            Host::Remote(_) => Vec::new(),
        };
        let raw: Vec<_> = self.pending_events.drain(..)
            .chain(host_events)
            .filter(|e| !is_wake_event(e) && !(scripted_session && is_host_input(e)))
            // Host pixels to pels (ADR-0159 addendum).
            .map(|mut e| { if let Host::Local(l) = &self.host { l.desktop.to_pels(&mut e); } e })
            .collect();
        let mut events = Vec::new();
        let size = self.desktop_size();
        for e in raw {
            match super::desktop_events::finger(&e, size) {
                Some(f) => { let acts = self.touch.finger(f, Instant::now()); events.extend(self.touch_events(shared, acts)); }
                None => {
                    if super::desktop_events::is_mouse(&e) && let Host::Local(l) = &mut self.host { l.pointer.moved_by_touch(false); }
                    events.push(self.pm_mouse(shared, e, true));
                }
            }
        }

        // Scripted session: turn due steps into input events and captures.
        let scripted = self.script.as_mut().map(GuiScript::due).unwrap_or_default();
        for input in scripted {
            match input {
                gui_script::Input::Dump(path, pointer) => {
                    // Input scripted before the capture must have taken
                    // effect by the time the desktop is read.
                    for event in events.drain(..) {
                        if !self.handle_sdl_event(event, shared) {
                            return false;
                        }
                    }
                    // Capture what is on screen now, including changes that
                    // have not been composited yet.
                    shared.window_mgr.lock_or_recover().mark_all_dirty();
                    self.composite_and_present(shared);
                    let Host::Local(l) = &mut self.host else { continue };
                    let (mut pixels, w, h) = l.desktop.snapshot();
                    if let (Some(at), Some(img)) = (pointer, l.pointer.current_image()) {
                        super::pointer::draw_pointer_into(&mut pixels, w, h, &img, at);
                    }
                    if let Err(e) = gui_script::write_ppm(&path, &pixels, w, h)
                        .and_then(|()| gui_script::write_input_record(&path, self.ime_kind, None)) {
                        eprintln!("warpine: cannot write {}: {e}", path.display());
                    }
                }
                gui_script::Input::Effects(ms) => {
                    for event in events.drain(..) {
                        if !self.handle_sdl_event(event, shared) {
                            return false;
                        }
                    }
                    // A window that appeared before this line starts its
                    // effect before the clock moves.
                    self.composite_and_present(shared);
                    if let Some(e) = &mut self.effects { e.step(Duration::from_millis(ms)); }
                }
                gui_script::Input::Drop { x, y, path } => {
                    // Input scripted before the drop comes first.
                    for event in events.drain(..) {
                        if !self.handle_sdl_event(event, shared) {
                            return false;
                        }
                    }
                    let dh = self.desktop_size().1 as i32;
                    host_drop(shared, x, (dh - 1) - y, vec![path]);
                }
                gui_script::Input::Finger { at, id, phase, x, y } => {
                    let now = self.script.as_ref().map_or_else(Instant::now, |s| s.moment(at));
                    let acts = self.touch.finger(super::touch::Finger { id: (0, id), phase, x: x as f32, y: y as f32 }, now);
                    events.extend(self.touch_events(shared, acts));
                }
                // A script's presses say themselves whether they are double
                // clicks; swapped buttons apply to them too.
                input => if let Some(e) = script_input_to_event(&input) {
                    if super::desktop_events::is_mouse(&e) && let Host::Local(l) = &mut self.host { l.pointer.moved_by_touch(false); }
                    let e = self.pm_mouse(shared, e, false);
                    events.push(e);
                },
            }
        }

        // A finger that has rested long enough.
        let acts = self.touch.tick(Instant::now());
        events.extend(self.touch_events(shared, acts));

        for event in events {
            if !self.handle_sdl_event(event, shared) {
                return false;
            }
        }

        // Caret blink: the focused text control toggles its caret.
        if let Some(next) = self.caret_next {
            let now = Instant::now();
            if now >= next {
                let mut wm = shared.window_mgr.lock_or_recover();
                wm.post_caret_blink();
                // CURSOR_FLASH cursors blink at the same rate.
                wm.flash_cursors();
                // Flashing title bars (WinFlashWindow) at the same rate,
                // the first five flashes with the alarm (SV_ALARM on).
                wm.flash_frames();
                let alarms = wm.frame_flash.take_alarms();
                let sound = alarms > 0 && wm.sys_value(crate::loader::constants::SV_ALARM) != 0;
                if sound && let Some((spec, pcm)) = crate::gui::assets::alarm(crate::loader::constants::WA_NOTE) {
                    let _ = shared.audio.play(*spec, pcm.clone(), crate::gui::audio::FULL_LEVELS);
                }
                // SV_CURSORRATE (WinSetSysValue) sets the interval.
                self.caret_next = Some(now + Duration::from_millis(wm.cursor_rate_ms as u64));
            }
        }

        // Drag scroll: an entry field, MLE or list box held with the pointer
        // resting outside it keeps scrolling. Not in scripted sessions,
        // which must not depend on timing.
        if !self.scripted {
            let (held, rates) = {
                let wm = shared.window_mgr.lock_or_recover();
                let ms = |v: u32| Duration::from_millis(v as u64);
                (wm.pressed_control != 0, (ms(wm.first_scroll_rate_ms), ms(wm.scroll_rate_ms)))
            };
            let (next, due) = drag_scroll_step(held, self.drag_scroll_next, Instant::now(), rates);
            self.drag_scroll_next = next;
            if due {
                shared.window_mgr.lock_or_recover().post_drag_scroll();
            }
        }

        // A cascade waiting under the resting pointer opens when its delay
        // (SV_MENUROLLDOWNDELAY) is up.
        shared.window_mgr.lock_or_recover().post_due_menu_hover(Instant::now());

        // Host input method: told what the focused control takes, a
        // password or text (through the server, which follows the active
        // program's), and its window goes where the control's caret is.
        let kind = shared.window_mgr.lock_or_recover().text_input_kind();
        self.tell_text_area(shared);
        // After the place: the input bar shows beside it as soon as text is
        // taken, and stays there. (Asked for before it, so that the place is
        // not the older of the two.)
        if kind != self.ime_kind {
            self.ime_kind = kind;
            match &self.host {
                Host::Local(l) => {
                    if let Err(e) = l.video.text_input().start_with_options(l.desktop.window(), text_input_options(kind)) {
                        log::warn!("[GUI] cannot tell the input method: {e}");
                    }
                }
                Host::Remote(r) => { r.link().send(&crate::desktop::proto::ClientMsg::TextKind(kind), None); }
            }
        }

        // A live resize: the size the pointer asks for now, applied once
        // per frame, while the last one is not waiting for its repaint.
        if Instant::now() >= self.next_frame { self.apply_live_resize(shared); }
        // Frame pacing: composite at most once per frame period, on the
        // display's rhythm (`pacing`). `composite_and_present` itself
        // returns early when nothing is dirty and no drag or resize is in
        // progress.
        if Instant::now() >= self.next_frame {
            self.composite_and_present(shared);
        }

        if let Some(report) = self.stats.take_report(Instant::now()) {
            debug!("[GUI] {report}");
        }
        true
    }

    fn install_waker(&mut self, wake: Arc<GuiWake>) {
        self.wake = Some(wake.clone());
        let _ = self.wake_slot.set(wake.clone());
        if let Host::Remote(r) = &self.host {
            // The server's messages wake the loop too.
            let w = wake.clone();
            r.link().set_waker(Box::new(move || w.wake()));
        }
        if !self.native_wait { return; }
        let Host::Local(l) = &self.host else { return };
        let sender = l.event.event_sender();
        wake.set_hook(Box::new(move || {
            // SDL_PushEvent is thread-safe. A failure (queue full, SDL shut
            // down) only costs latency: the loop still wakes by IDLE_WAIT.
            let _ = sender.push_custom_event(WakeEvent);
        }));
    }

    fn wait_for_work(&mut self, shared: &Arc<SharedState>) {
        // A composite is owed only for dirty windows (drags and resizes mark
        // theirs on every mouse move) or a pending full redraw. A drag with
        // the mouse at rest owes nothing: the compositor would return early
        // without advancing `next_frame`, and the zero timeout that follows
        // would spin the loop.
        // A resize waiting for its repaint is not owed a composite yet: the
        // loop looks again shortly (the program's drawing also wakes it).
        let resize_wait = self.resize_sync.is_some() || self.paint_gate.waiting();
        let busy = !resize_wait && (self.force_full || self.overlay_changed || self.effects_due()
            || !shared.window_mgr.lock_or_recover().dirty.is_empty());
        let script_next = self.script.as_ref().and_then(GuiScript::next_due);
        // The animated wait pointer's next frame (on a local desktop; the
        // desktop server animates its own).
        let pointer_next = match &mut self.host {
            Host::Local(l) => {
                l.pointer.set_scale(super::pointer::CursorScale::of(super::scale::active_dp(), l.desktop.window().pixel_density()));
                l.pointer.tick(Instant::now())
            }
            Host::Remote(_) => None,
        };
        let chrome_next = self.pending_chrome.as_ref().map(|p| p.at + CHROME_ANSWER_WAIT);
        let timed_next = script_next.into_iter().chain(self.caret_next).chain(self.drag_scroll_next).chain(pointer_next)
            .chain(chrome_next).chain(self.touch.deadline()).chain(self.typing.deadline()).min();
        let mut timeout = wait_timeout(Instant::now(), self.next_frame, busy, timed_next);
        if resize_wait {
            timeout = timeout.min(RESIZE_SYNC_POLL);
        }
        // Notice finished audio promptly (MCI_WAIT, MM_MCINOTIFY, DosBeep).
        if self.audio.busy() {
            timeout = timeout.min(super::audio::AUDIO_PUMP_INTERVAL);
        }
        // A VIO program writes its screen without waking the loop.
        if let Some(vio) = &self.vio {
            timeout = timeout.min(vio.poll_wait(Instant::now()));
        }
        match self.field_ask {
            Some((_, true, _)) => return,
            Some((_, false, at)) => timeout = timeout.min(if at.elapsed() < FIELD_LIMIT { FIELD_POLL } else { FIELD_POLL_LATE }),
            None => {}
        }
        if timeout.is_zero() {
            return;
        }
        match (self.native_wait, &self.wake) {
            // Native wait: input and wake-ups (pushed as user events) both
            // end it.
            (true, _) => {
                if let Host::Local(l) = &mut self.host
                    && let Some(event) = l.event_pump.wait_event_timeout(timeout.max(Duration::from_millis(1))) {
                    self.pending_events.push(event);
                }
            }
            // Headless driver: no real input, so wake-ups and the deadline
            // (which includes the next scripted step) are all there is.
            (false, Some(wake)) => wake.wait(timeout),
            (false, None) => std::thread::sleep(timeout.min(super::renderer::POLL_PERIOD)),
        }
    }
}

/// The protocol form of PM pointer `shape` for the desktop server. An image
/// larger than the socket takes (`MAX_POINTER_SIDE`) is scaled down to fit,
/// its proportions and hot spot kept (round eight P11; it showed as the
/// arrow before); a malformed one shows as the arrow.
fn remote_pointer(shape: Option<super::pointer::PointerShape>) -> crate::desktop::proto::Pointer {
    use crate::desktop::proto::{Pointer, MAX_POINTER_SIDE};
    use super::pointer::PointerShape;
    match shape {
        None => Pointer::Hidden,
        Some(PointerShape::System(p)) => Pointer::System(super::desktop_events::pointer_index(p)),
        Some(PointerShape::Image(img)) if img.width > 0 && img.height > 0
            && img.rgba.len() as u64 == u64::from(img.width) * u64::from(img.height) * 4 => {
            let (width, height, hot_x, hot_y, rgba) = fit_pointer(img.width, img.height, img.hot_x, img.hot_y, &img.rgba, MAX_POINTER_SIDE);
            // The server takes only a hot spot inside the image.
            Pointer::Image { width, height, hot_x: hot_x.clamp(0, width as i32 - 1), hot_y: hot_y.clamp(0, height as i32 - 1), rgba }
        }
        Some(PointerShape::Image(_)) => Pointer::System(0),
    }
}

/// An RGBA pointer image of `w` × `h` (rows top first) within `side` × `side`:
/// itself when it fits, else scaled down by the nearest pel, both sides by
/// the same factor, with its hot spot.
fn fit_pointer(w: u32, h: u32, hot_x: i32, hot_y: i32, rgba: &[u8], side: u32) -> (u32, u32, i32, i32, Vec<u8>) {
    if w <= side && h <= side { return (w, h, hot_x, hot_y, rgba.to_vec()); }
    let big = w.max(h);
    let shrink = |v: u32| u32::try_from(u64::from(v) * u64::from(side) / u64::from(big)).unwrap_or(side).max(1);
    let (nw, nh) = (shrink(w), shrink(h));
    let mut out = Vec::with_capacity(nw as usize * nh as usize * 4);
    for y in 0..nh {
        let sy = (u64::from(y) * u64::from(h) / u64::from(nh)) as usize;
        for x in 0..nw {
            let sx = (u64::from(x) * u64::from(w) / u64::from(nw)) as usize;
            let i = (sy * w as usize + sx) * 4;
            out.extend_from_slice(&rgba[i..i + 4]);
        }
    }
    let scale = |v: i32, from: u32, to: u32| (i64::from(v) * i64::from(to) / i64::from(from)) as i32;
    (nw, nh, scale(hot_x, w, nw), scale(hot_y, h, nh), out)
}

#[cfg(test)]
mod pointer_fit_tests {
    /// Round eight P11: a pointer over 128 pels is scaled to fit, not
    /// replaced by the arrow.
    #[test]
    fn a_large_pointer_is_scaled_to_fit() {
        // 256 x 128, its left half red, its right half blue; hot spot (200, 64).
        let (w, h) = (256u32, 128u32);
        let rgba: Vec<u8> = (0..w * h).flat_map(|i| if i % w < 128 { [255, 0, 0, 255] } else { [0, 0, 255, 255] }).collect();
        let (nw, nh, hx, hy, out) = super::fit_pointer(w, h, 200, 64, &rgba, 128);
        assert_eq!((nw, nh, hx, hy), (128, 64, 100, 32));
        assert_eq!(out.len(), (128 * 64 * 4) as usize);
        assert_eq!(&out[0..4], &[255, 0, 0, 255], "left still red");
        assert_eq!(&out[(127 * 4)..(128 * 4)], &[0, 0, 255, 255], "right still blue");
        let (sw, sh, _, _, same) = super::fit_pointer(2, 1, 0, 0, &[1; 8], 128);
        assert_eq!((sw, sh, same.len()), (2, 1, 8), "a small one unchanged");
    }
}

/// Pass a mouse event to the windowed VIO program's mouse queue.
fn vio_pointer_event(vio: &super::vio_window::VioWindow, shared: &SharedState, desk_h: i32, event: &Event) {
    match *event {
        Event::MouseMotion { x, y, .. } => vio.pointer_event(shared, desk_h, x as i32, y as i32, None),
        Event::MouseButtonDown { mouse_btn, x, y, .. } | Event::MouseButtonUp { mouse_btn, x, y, .. } => {
            if let Some(b) = mou_button(mouse_btn) {
                let down = matches!(event, Event::MouseButtonDown { .. });
                vio.pointer_event(shared, desk_h, x as i32, y as i32, Some((b, down)));
            }
        }
        _ => {}
    }
}

/// The OS/2 mouse button of an SDL button: 1 left, 2 right, 3 middle.
pub(crate) fn mou_button(button: sdl3::mouse::MouseButton) -> Option<crate::loader::moucalls::MouButton> {
    use crate::loader::moucalls::MouButton;
    use sdl3::mouse::MouseButton;
    match button {
        MouseButton::Left => Some(MouButton::B1),
        MouseButton::Right => Some(MouButton::B2),
        MouseButton::Middle => Some(MouButton::B3),
        _ => None,
    }
}

/// Host files `paths` dropped at desktop point `(x, y)` (PM coordinates):
/// those inside the process's drives go, by their OS/2 paths, to the
/// window under the point (`WindowManager::queue_host_drop`); the others
/// are left out — a guest never learns host paths outside its drives
/// (ADR-0066, ADR-0068).
pub(crate) fn host_drop(shared: &Arc<SharedState>, x: i32, y: i32, paths: Vec<String>) {
    let files: Vec<(String, bool)> = {
        let drives = shared.drive_mgr.lock_or_recover();
        paths.iter().take(crate::desktop::proto::MAX_DROP_FILES).filter_map(|p| {
            let host = std::path::Path::new(p);
            match drives.host_to_os2_path(host) {
                Some(os2) if !os2.ends_with('\\') => Some((os2, host.is_dir())),
                _ => {
                    log::warn!("dropped file outside the drives (or a drive itself) left out: {p}");
                    None
                }
            }
        }).collect()
    };
    if !files.is_empty() && !shared.window_mgr.lock_or_recover().queue_host_drop(x, y, files) {
        log::debug!("no window takes the dropped files at ({x}, {y})");
    }
}

/// Mouse, keyboard and text input from the host. Ignored while a GUI script
/// runs, so a scripted session behaves the same on a real display as on
/// the headless drivers; window events (resize, expose, close) still count.
pub(crate) fn is_host_input(event: &Event) -> bool {
    matches!(event,
        Event::MouseMotion { .. } | Event::MouseButtonDown { .. } | Event::MouseButtonUp { .. }
        | Event::MouseWheel { .. } | Event::KeyDown { .. } | Event::KeyUp { .. }
        | Event::TextInput { .. } | Event::TextEditing { .. }
        | Event::FingerDown { .. } | Event::FingerMotion { .. } | Event::FingerUp { .. } | Event::FingerCanceled { .. }
        | Event::DropBegin { .. } | Event::DropFile { .. } | Event::DropText { .. } | Event::DropComplete { .. })
}

/// SDL video drivers with no input source: SDL cannot block on them and
/// would poll inside its wait, so the loop waits on the channel instead.
const NON_WAITING_DRIVERS: &[&str] = &["dummy", "offscreen"];

/// Whether SDL's event wait can block on `driver` (as named by
/// `SDL_GetCurrentVideoDriver`).
pub(crate) fn driver_can_wait(driver: &str) -> bool {
    !NON_WAITING_DRIVERS.iter().any(|d| d.eq_ignore_ascii_case(driver))
}

/// Whether `kc` with `keymod` is a key that opens (or closes) a system
/// menu: Alt+Space or Shift+Esc (IBM OS/2 1.2 Quick Reference).
fn is_system_menu_key(kc: Keycode, keymod: KeyMod) -> bool {
    let alt = keymod.intersects(KeyMod::LALTMOD | KeyMod::RALTMOD);
    let shift = keymod.intersects(KeyMod::LSHIFTMOD | KeyMod::RSHIFTMOD);
    (alt && kc == Keycode::Space) || (shift && kc == Keycode::Escape)
}

/// The Mark or Scroll mode key `kc` stands for (with Ctrl held: Home and
/// End go to the top and bottom of the screen), if any.
fn view_key_of(kc: Keycode, ctrl: bool) -> Option<super::vio_window::ViewKey> {
    use super::vio_window::ViewKey;
    Some(match kc {
        Keycode::Left | Keycode::Kp4 => ViewKey::Left,
        Keycode::Right | Keycode::Kp6 => ViewKey::Right,
        Keycode::Up | Keycode::Kp8 => ViewKey::Up,
        Keycode::Down | Keycode::Kp2 => ViewKey::Down,
        Keycode::PageUp | Keycode::Kp9 => ViewKey::PageUp,
        Keycode::PageDown | Keycode::Kp3 => ViewKey::PageDown,
        Keycode::Home | Keycode::Kp7 if ctrl => ViewKey::Top,
        Keycode::End | Keycode::Kp1 if ctrl => ViewKey::Bottom,
        Keycode::Home | Keycode::Kp7 => ViewKey::Home,
        Keycode::End | Keycode::Kp1 => ViewKey::End,
        _ => return None,
    })
}

/// The keyboard move / size key `kc` stands for, if any.
fn track_key_of(kc: Keycode) -> Option<TrackKey> {
    match kc {
        Keycode::Left => Some(TrackKey::Left),
        Keycode::Right => Some(TrackKey::Right),
        Keycode::Up => Some(TrackKey::Up),
        Keycode::Down => Some(TrackKey::Down),
        Keycode::Return | Keycode::KpEnter => Some(TrackKey::Enter),
        Keycode::Escape => Some(TrackKey::Esc),
        _ => None,
    }
}

/// Give PM frame `frame` the position and size `r` (a keyboard size): its
/// menu bar, client and surface are laid out again at once.
fn set_frame_rect(wm: &mut WindowManager, frame: u32, r: WinRect) {
    let Some(w) = wm.get_window_mut(frame) else { return };
    (w.x, w.y, w.cx, w.cy) = (r.x, r.y, r.cx, r.cy);
    let (cx, cy) = wm.layout_frame(frame);
    wm.resize_surface(frame, cx, cy);
}

/// The user event the wake hook pushes: zero-sized, so pushing it
/// allocates nothing.
pub(crate) struct WakeEvent;

/// Whether [`WakeEvent`] is registered with SDL. SDL accepts a custom event
/// type once per process; whether that worked is remembered for every later
/// renderer.
pub(crate) fn wake_event_registered(event: &sdl3::EventSubsystem) -> bool {
    static REGISTERED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *REGISTERED.get_or_init(|| event.register_custom_event::<WakeEvent>()
        .map_err(|e| log::warn!("[GUI] no SDL user event for wake-ups ({e})"))
        .is_ok())
}

/// Whether `event` is a [`WakeEvent`]. Warpine pushes no other user events.
pub(crate) fn is_wake_event(event: &Event) -> bool {
    event.is_user_event() && event.as_user_event_type::<WakeEvent>().is_some()
}

// ── Internal helpers ───────────────────────────────────────────────────────

/// Result of a chrome hit-test on a mouse click.
#[derive(Debug, PartialEq, Clone, Copy)]
enum ChromeHit {
    /// Click is on the close (×) button — send WM_CLOSE.
    Close,
    /// Click is on the system-menu icon (VDR-C3): a click opens the system
    /// menu (`system_menu.rs`); a double click closes the window.
    SysMenu,
    /// Click is on the minimize button (VDR-C4) — send WM_SYSCOMMAND(SC_MINIMIZE).
    Minimize,
    /// Click is on the maximize button (VDR-C4) — send WM_SYSCOMMAND(SC_MAXIMIZE).
    Maximize,
    /// Click is on the hide button (`FCF_HIDEBUTTON`) — send WM_SYSCOMMAND(SC_HIDE).
    Hide,
    /// Click is in the title bar but not on any button — activate / drag.
    TitleBar,
    /// Click is in the client area — forward to the app.
    None,
}

/// Perform a chrome hit-test for a click at SDL `(x, _)` / OS/2 `os2_y` on `win`.
///
/// Returns the hit target.  `dst_top_y` is the SDL y of the top of the frame's
/// title bar.  Call only when the title bar is enabled (`FCF_TITLEBAR`).
#[allow(clippy::too_many_arguments)]
fn chrome_hit_test(win_x: i32, win_cx: i32, win_fcf: u32,
                   x: i32, os2_y: i32, win_y: i32, win_cy: i32, title_h: i32) -> ChromeHit {
    // Title bar occupies OS/2 y in [win_y + win_cy - title_h, win_y + win_cy).
    let title_bot_os2 = win_y + win_cy - title_h;
    if os2_y < title_bot_os2 {
        return ChromeHit::None;
    }
    // Right-side buttons: close is rightmost, then max (if present), then min.
    let mut btn_right = win_x + win_cx - CHROME_BTN_MARGIN;
    let close_x0 = btn_right - CHROME_BTN_W;
    if x >= close_x0 && x < btn_right {
        return ChromeHit::Close;
    }
    btn_right = close_x0 - CHROME_BTN_GAP;
    if win_fcf & FCF_MAXBUTTON != 0 {
        let max_x0 = btn_right - CHROME_BTN_W;
        if x >= max_x0 && x < btn_right {
            return ChromeHit::Maximize;
        }
        btn_right = max_x0 - CHROME_BTN_GAP;
    }
    if let Some(glyph) = min_slot_glyph(win_fcf) {
        let min_x0 = btn_right - CHROME_BTN_W;
        if x >= min_x0 && x < btn_right {
            return if matches!(glyph, ButtonGlyph::Hide) { ChromeHit::Hide } else { ChromeHit::Minimize };
        }
    }
    // Left-side: system menu icon.
    if win_fcf & FCF_SYSMENU != 0 {
        let sysmenu_x1 = win_x + SYSMENU_ICON_X + CHROME_BTN_W;
        if x >= win_x + SYSMENU_ICON_X && x < sysmenu_x1 {
            return ChromeHit::SysMenu;
        }
    }
    ChromeHit::TitleBar
}

/// Chrome hit-test of a click at `(x, os2_y)` on a frame at `(win_x, win_y)`
/// of size `win_cx` × `win_cy` in `state` (`WS_MINIMIZED` / `WS_MAXIMIZED`):
/// a minimized frame is all title bar; other frames are tested by
/// [`chrome_hit_test`] when they have a title bar, `title_h` high.
#[allow(clippy::too_many_arguments)]
fn frame_chrome_hit(win_x: i32, win_y: i32, win_cx: i32, win_cy: i32, frame_flags: u32, state: u32,
                    x: i32, os2_y: i32, title_h: i32) -> ChromeHit {
    if state & WS_MINIMIZED != 0 {
        let inside = x >= win_x && x < win_x + win_cx && os2_y >= win_y && os2_y < win_y + win_cy;
        return if inside { ChromeHit::TitleBar } else { ChromeHit::None };
    }
    if frame_flags & FCF_TITLEBAR == 0 {
        return ChromeHit::None;
    }
    chrome_hit_test(win_x, win_cx, frame_flags, x, os2_y, win_y, win_cy, title_h)
}

/// Test if a click at `(x, os2_y)` is on a resize edge of the window (VDR-C5).
///
/// Returns `Some(edge)` when `FCF_SIZEBORDER` is set and the click is within
/// `RESIZE_HIT_W` pixels of an edge.  Does NOT include the title-bar area for
/// N/NE/NW edges — those are handled by the chrome hit-test first.
pub(crate) fn resize_hit_test(win_x: i32, win_y: i32, win_cx: i32, win_cy: i32,
                   win_fcf: u32, x: i32, os2_y: i32) -> Option<ResizeEdge> {
    if win_fcf & FCF_SIZEBORDER == 0 { return None; }
    let near_left   = x   >= win_x            && x   < win_x            + RESIZE_HIT_W;
    let near_right  = x   >= win_x + win_cx - RESIZE_HIT_W && x < win_x + win_cx;
    let near_bottom = os2_y >= win_y            && os2_y < win_y            + RESIZE_HIT_W;
    let near_top    = os2_y >= win_y + win_cy - RESIZE_HIT_W && os2_y < win_y + win_cy;
    match (near_left, near_right, near_bottom, near_top) {
        (true,  false, false, false) => Some(ResizeEdge::W),
        (false, true,  false, false) => Some(ResizeEdge::E),
        (false, false, true,  false) => Some(ResizeEdge::S),
        (false, false, false, true ) => Some(ResizeEdge::N),
        (true,  false, true,  false) => Some(ResizeEdge::SW),
        (false, true,  true,  false) => Some(ResizeEdge::SE),
        (true,  false, false, true ) => Some(ResizeEdge::NW),
        (false, true,  false, true ) => Some(ResizeEdge::NE),
        _ => None,
    }
}

/// Smallest frame width and height a sizing-border drag leaves.
/// The smallest a frame is sized to (shared with a frame's
/// `WM_QUERYTRACKINFO` answer, ADR-0089 phase 2).
const MIN_RESIZE: i32 = crate::loader::track::FRAME_MIN_TRACK_SIZE;

/// A frame at `orig` (`x, y, cx, cy`, OS/2 coordinates, bottom-left origin)
/// after its `edge` was dragged by `(dx, dy)` desktop pels (`dy` positive
/// downwards, as SDL counts): the dragged edges follow the pointer, the
/// opposite ones stay, and `clamp` limits the size.
fn resized_rect(orig: (i32, i32, i32, i32), edge: ResizeEdge, dx: i32, dy: i32,
                clamp: impl Fn(i32, i32) -> (i32, i32)) -> (i32, i32, i32, i32) {
    use ResizeEdge::*;
    let (x, y, cx, cy) = orig;
    let left = matches!(edge, W | NW | SW);
    let right = matches!(edge, E | NE | SE);
    let top = matches!(edge, N | NE | NW);
    let bottom = matches!(edge, S | SE | SW);
    let ncx = if right { cx + dx } else if left { cx - dx } else { cx };
    // Dragging the bottom edge down or the top edge up makes it taller.
    let ncy = if bottom { cy + dy } else if top { cy - dy } else { cy };
    let (ncx, ncy) = clamp(ncx, ncy);
    // PM y is the bottom edge: it moves when the bottom edge is dragged.
    (if left { x + cx - ncx } else { x }, if bottom { y + cy - ncy } else { y }, ncx, ncy)
}

/// Make the frame of `hwnd` the active window at once, for a click the GUI
/// thread handles itself (frame chrome, the sizing border, the VIO window):
/// it goes to the top, and the windows are told by messages posted to them
/// (pm_focus.rs). Keys typed before the click were meant for the old active
/// window, so their target is fixed first.
fn activate_on_arrival(shared: &Arc<SharedState>, hwnd: u32) {
    let mut wm = shared.window_mgr.lock_or_recover();
    let frame = wm.client_to_frame(hwnd);
    let frame = if wm.is_frame(frame) { frame } else { hwnd };
    if !wm.is_frame(frame) { return; }
    let other = wm.focused_hwnd() != frame;
    if other { wm.pin_pending_input(); }
    wm.activate_frame(frame, other);
}

/// The PM message for a mouse button press: `WM_BUTTONnDOWN`, or
/// `WM_BUTTONnDBLCLK` for the second press of a double click (SDL counts
/// the presses of a multi-click; every second one completes a double click).
/// PM's number of a mouse button, 0 for one it does not know.
fn button_number(button: sdl3::mouse::MouseButton) -> u8 {
    use sdl3::mouse::MouseButton;
    match button {
        MouseButton::Left => 1,
        MouseButton::Right => 2,
        MouseButton::Middle => 3,
        _ => 0,
    }
}

fn button_down_msg(button: sdl3::mouse::MouseButton, clicks: u8) -> Option<u32> {
    use sdl3::mouse::MouseButton;
    let double = clicks >= 2 && clicks.is_multiple_of(2);
    match button {
        MouseButton::Left   => Some(if double { WM_BUTTON1DBLCLK } else { WM_BUTTON1DOWN }),
        MouseButton::Right  => Some(if double { WM_BUTTON2DBLCLK } else { WM_BUTTON2DOWN }),
        MouseButton::Middle => Some(if double { WM_BUTTON3DBLCLK } else { WM_BUTTON3DOWN }),
        _ => None,
    }
}

/// Whether mouse clicks on window `hwnd` are ignored because its frame is
/// disabled (the owner of a modal dialog), or kept from input by the
/// system-modal window.
fn clicks_blocked(shared: &Arc<SharedState>, hwnd: u32) -> bool {
    let wm = shared.window_mgr.lock_or_recover();
    wm.frame_inert(wm.find_frame_for_hwnd(hwnd))
}

/// Record what `event` says about the physical keyboard (keys by scan code)
/// and the pointer position (desktop coordinates, bottom-left origin) on a
/// desktop `desk_h` pixels tall.
fn track_physical_input(shared: &Arc<SharedState>, event: &Event, desk_h: i32) {
    let key = |sc: Option<Scancode>, down: bool| sc.map(|sc| (sdl_scancode_to_os2(sc), down));
    // The host's lock keys, for the first key event (pm_keystate.rs).
    let locks = match *event {
        Event::KeyDown { keymod, keycode, .. } => Some((host_locks(keymod), lock_vk(keycode))),
        Event::KeyUp { keymod, .. } => Some((host_locks(keymod), None)),
        _ => None,
    };
    let (key, pointer) = match *event {
        Event::KeyDown { scancode, .. } => (key(scancode, true), None),
        Event::KeyUp { scancode, .. } => (key(scancode, false), None),
        Event::MouseMotion { x, y, .. } | Event::MouseButtonDown { x, y, .. }
        | Event::MouseButtonUp { x, y, .. } => (None, Some((x as i32, desk_h - 1 - y as i32))),
        _ => return,
    };
    let mut wm = shared.window_mgr.lock_or_recover();
    if let Some((locks, pressed)) = locks {
        wm.key_state.host_locks(locks, pressed);
    }
    if let Some((sc, down)) = key.filter(|&(sc, _)| sc != 0) {
        wm.key_state.physical_key(sc, down);
    }
    if let Some(p) = pointer {
        wm.key_state.pointer.set(p);
    }
}

/// The host's lock keys in SDL's modifier state.
pub fn host_locks(keymod: KeyMod) -> crate::loader::pm_keystate::HostLocks {
    crate::loader::pm_keystate::HostLocks {
        caps: keymod.contains(KeyMod::CAPSMOD),
        num: keymod.contains(KeyMod::NUMMOD),
        scroll: keymod.contains(KeyMod::SCROLLMOD),
    }
}

/// The virtual key of a lock key (`None` for any other key).
fn lock_vk(kc: Option<Keycode>) -> Option<u32> {
    match kc? {
        Keycode::CapsLock => Some(VK_CAPSLOCK),
        Keycode::NumLockClear => Some(VK_NUMLOCK),
        Keycode::ScrollLock => Some(VK_SCRLLOCK),
        _ => None,
    }
}

/// Queue pointer message `msg` at desktop point `(x, y)` (bottom-left
/// origin) in the system input queue, behind the input before it: its
/// window is chosen when it is read (ADR-0051).
fn push_pointer(shared: &Arc<SharedState>, msg: u32, x: i32, y: i32, mp2: u32) {
    shared.window_mgr.lock_or_recover().post_input(InputEvent::Pointer { msg, x, y, mp2 });
}

/// Queue message `msg` for window `hwnd` (a frame stands for its client) in
/// the system input queue, behind the input before it.
fn push_input(shared: &Arc<SharedState>, hwnd: u32, msg: u32, mp1: u32, mp2: u32) {
    shared.window_mgr.lock_or_recover().post_input(InputEvent::Window { hwnd, msg, mp1, mp2 });
}

/// Post an OS/2 message to the queue associated with `hwnd`.
///
/// Looks up the client window via `frame_to_client` first; falls back to
/// `hwnd` itself.  Notifies the condvar so `WinGetMsg` wakes up.
pub fn push_msg(shared: &SharedState, hwnd: u32, msg: u32, mp1: u32, mp2: u32) {
    let wm = shared.window_mgr.lock_or_recover();
    let target = wm.frame_to_client.get(&hwnd).copied().unwrap_or(hwnd);
    let hmq = wm.find_hmq_for_hwnd(target).or_else(|| wm.find_hmq_for_hwnd(hwnd));
    if let Some(hmq) = hmq
        && let Some(mq_arc) = wm.get_mq(hmq) {
            let mut mq = mq_arc.lock_or_recover();
            mq.messages.push_back(OS2Message {
                hwnd: target, msg, mp1, mp2, time: 0, x: 0, y: 0, wide: None,
            });
            mq.cond.notify_one();
    }
}

/// The `TF_*` flags a press on frame chrome part `hit` (or sizing edge
/// `edge`) tracks the frame with (ADR-0089 phase 2): `TF_MOVE` for the
/// title bar of a frame neither maximized nor immovable, the edges for a
/// sizing border; `None` for the other parts.
fn track_frame_flags(hit: ChromeHit, edge: Option<ResizeEdge>, state: u32, immovable: bool) -> Option<u32> {
    use crate::loader::constants::{TF_BOTTOM, TF_LEFT, TF_MOVE, TF_RIGHT, TF_TOP};
    match (hit, edge) {
        (ChromeHit::TitleBar, _) if state & WS_MAXIMIZED == 0 && !immovable => Some(TF_MOVE),
        (ChromeHit::None, Some(e)) => Some(match e {
            ResizeEdge::N => TF_TOP, ResizeEdge::S => TF_BOTTOM, ResizeEdge::E => TF_RIGHT, ResizeEdge::W => TF_LEFT,
            ResizeEdge::NE => TF_TOP | TF_RIGHT, ResizeEdge::NW => TF_TOP | TF_LEFT,
            ResizeEdge::SE => TF_BOTTOM | TF_RIGHT, ResizeEdge::SW => TF_BOTTOM | TF_LEFT,
        }),
        _ => None,
    }
}

/// Map SDL hardware Scancode → IBM PC Set-1 make code (OS/2 scan code field).
///
/// Extended keys (with E0 prefix on real hardware) share the same Set-1 make
/// code in OS/2; the distinction is handled via VK_ virtual-key codes instead.
pub fn sdl_scancode_to_os2(sc: Scancode) -> u8 {
    match sc {
        Scancode::Escape       => 0x01,
        Scancode::_1         => 0x02,
        Scancode::_2         => 0x03,
        Scancode::_3         => 0x04,
        Scancode::_4         => 0x05,
        Scancode::_5         => 0x06,
        Scancode::_6         => 0x07,
        Scancode::_7         => 0x08,
        Scancode::_8         => 0x09,
        Scancode::_9         => 0x0A,
        Scancode::_0         => 0x0B,
        Scancode::Minus        => 0x0C,
        Scancode::Equals       => 0x0D,
        Scancode::Backspace    => 0x0E,
        Scancode::Tab          => 0x0F,
        Scancode::Q            => 0x10,
        Scancode::W            => 0x11,
        Scancode::E            => 0x12,
        Scancode::R            => 0x13,
        Scancode::T            => 0x14,
        Scancode::Y            => 0x15,
        Scancode::U            => 0x16,
        Scancode::I            => 0x17,
        Scancode::O            => 0x18,
        Scancode::P            => 0x19,
        Scancode::LeftBracket  => 0x1A,
        Scancode::RightBracket => 0x1B,
        Scancode::Return       => 0x1C,
        Scancode::LCtrl        => 0x1D,
        Scancode::RCtrl        => 0x1D, // E0-1D
        Scancode::A            => 0x1E,
        Scancode::S            => 0x1F,
        Scancode::D            => 0x20,
        Scancode::F            => 0x21,
        Scancode::G            => 0x22,
        Scancode::H            => 0x23,
        Scancode::J            => 0x24,
        Scancode::K            => 0x25,
        Scancode::L            => 0x26,
        Scancode::Semicolon    => 0x27,
        Scancode::Apostrophe   => 0x28,
        Scancode::Grave        => 0x29,
        Scancode::LShift       => 0x2A,
        Scancode::Backslash    => 0x2B,
        Scancode::Z            => 0x2C,
        Scancode::X            => 0x2D,
        Scancode::C            => 0x2E,
        Scancode::V            => 0x2F,
        Scancode::B            => 0x30,
        Scancode::N            => 0x31,
        Scancode::M            => 0x32,
        Scancode::Comma        => 0x33,
        Scancode::Period       => 0x34,
        Scancode::Slash        => 0x35,
        Scancode::KpDivide     => 0x35, // E0-35
        Scancode::RShift       => 0x36,
        Scancode::KpMultiply   => 0x37,
        Scancode::PrintScreen  => 0x37, // E0-37
        Scancode::LAlt         => 0x38,
        Scancode::RAlt         => 0x38, // E0-38
        Scancode::Space        => 0x39,
        Scancode::CapsLock     => 0x3A,
        Scancode::F1           => 0x3B,
        Scancode::F2           => 0x3C,
        Scancode::F3           => 0x3D,
        Scancode::F4           => 0x3E,
        Scancode::F5           => 0x3F,
        Scancode::F6           => 0x40,
        Scancode::F7           => 0x41,
        Scancode::F8           => 0x42,
        Scancode::F9           => 0x43,
        Scancode::F10          => 0x44,
        Scancode::NumLockClear => 0x45,
        Scancode::ScrollLock   => 0x46,
        Scancode::Kp7          => 0x47,
        Scancode::Home         => 0x47, // E0-47
        Scancode::Kp8          => 0x48,
        Scancode::Up           => 0x48, // E0-48
        Scancode::Kp9          => 0x49,
        Scancode::PageUp       => 0x49, // E0-49
        Scancode::KpMinus      => 0x4A,
        Scancode::Kp4          => 0x4B,
        Scancode::Left         => 0x4B, // E0-4B
        Scancode::Kp5          => 0x4C,
        Scancode::Kp6          => 0x4D,
        Scancode::Right        => 0x4D, // E0-4D
        Scancode::KpPlus       => 0x4E,
        Scancode::Kp1          => 0x4F,
        Scancode::End          => 0x4F, // E0-4F
        Scancode::Kp2          => 0x50,
        Scancode::Down         => 0x50, // E0-50
        Scancode::Kp3          => 0x51,
        Scancode::PageDown     => 0x51, // E0-51
        Scancode::Kp0          => 0x52,
        Scancode::Insert       => 0x52, // E0-52
        Scancode::KpPeriod     => 0x53,
        Scancode::Delete       => 0x53, // E0-53
        Scancode::KpEnter      => 0x1C, // E0-1C
        Scancode::F11          => 0x57,
        Scancode::F12          => 0x58,
        _                      => 0x00,
    }
}

/// Map an SDL Keycode to the OS/2 VK_* virtual key code.
/// Returns 0 for keys that have no VK_ mapping (regular printable characters).
pub fn sdl_keycode_to_vk(kc: Keycode) -> u32 {
    match kc {
        Keycode::Backspace => VK_BACKSPACE,
        Keycode::Tab       => VK_TAB,
        Keycode::Return    => VK_NEWLINE,
        Keycode::KpEnter   => VK_ENTER,
        Keycode::Escape    => VK_ESC,
        Keycode::Space     => VK_SPACE,
        Keycode::PageUp    => VK_PAGEUP,
        Keycode::PageDown  => VK_PAGEDOWN,
        Keycode::End       => VK_END,
        Keycode::Home      => VK_HOME,
        Keycode::Left      => VK_LEFT,
        Keycode::Up        => VK_UP,
        Keycode::Right     => VK_RIGHT,
        Keycode::Down      => VK_DOWN,
        Keycode::Insert    => VK_INSERT,
        Keycode::Delete    => VK_DELETE,
        Keycode::ScrollLock => VK_SCRLLOCK,
        Keycode::NumLockClear => VK_NUMLOCK,
        Keycode::F1        => VK_F1,
        Keycode::F2        => VK_F2,
        Keycode::F3        => VK_F3,
        Keycode::F4        => VK_F4,
        Keycode::F5        => VK_F5,
        Keycode::F6        => VK_F6,
        Keycode::F7        => VK_F7,
        Keycode::F8        => VK_F8,
        Keycode::F9        => VK_F9,
        Keycode::F10       => VK_F10,
        Keycode::F11       => VK_F11,
        Keycode::F12       => VK_F12,
        // The shift keys are virtual keys of their own (WM_CHAR with
        // KC_VIRTUALKEY when pressed alone; WinGetKeyState).
        Keycode::LShift | Keycode::RShift => VK_SHIFT,
        Keycode::LCtrl | Keycode::RCtrl   => VK_CTRL,
        Keycode::LAlt      => VK_ALT,
        Keycode::RAlt      => VK_ALTGRAF,
        Keycode::CapsLock  => VK_CAPSLOCK,
        Keycode::Pause     => VK_PAUSE,
        Keycode::PrintScreen => VK_PRINTSCRN,
        _                  => 0,
    }
}

/// The key press of the desktop protocol as an input method engine is asked
/// about it (ADR-0215): `WM_CHAR`'s fields, with the character it types
/// (`typed`, or the one a control key has) in Unicode.
pub(crate) fn engine_key(scancode: i32, keycode: u32, mods: u16, repeat: bool, typed: Option<char>) -> crate::input::proto::Key {
    let (mp1, mp2) = build_wm_char(Keycode::from_u32(keycode), Scancode::from_i32(scancode), KeyMod::from_bits_truncate(mods), repeat, false);
    let ch = typed.map_or(mp2 & 0xFFFF, u32::from);
    let flags = mp1 as u16 | if ch != 0 { KC_CHAR as u16 } else { 0 };
    crate::input::proto::Key { flags, vk: (mp2 >> WM_CHAR_VKEY_SHIFT) as u16, scan: (mp1 >> WM_CHAR_SCANCODE_SHIFT) as u8, ch }
}

/// Build WM_CHAR MP1 and MP2 from SDL key event fields.
///
/// Packing follows CHRMSG in `<pmwin.h>`:
///
/// MP1 layout:
///   bits 15–0  : KC_* flags (`fs`)
///   bits 23–16 : repeat count (`cRepeat`, always 1)
///   bits 31–24 : hardware scan code (`scancode`)
///
/// MP2 layout:
///   bits 15–0  : character code (`chr`, 0 if none)
///   bits 31–16 : virtual key code (`vkey`, 0 if none)
///
/// The character is here only when no `TextInput` event will bring it: for
/// control characters (Enter, Tab, Backspace, Esc, Delete) and for Ctrl/Alt
/// chords, which report the key's unshifted character for accelerators.
/// `typing.rs` adds a printable one, with the keyboard layout and Shift
/// state applied.
fn build_wm_char(
    keycode:  Option<Keycode>,
    scancode: Option<Scancode>,
    keymod:   KeyMod,
    repeat:   bool,
    key_up:   bool,
) -> (u32, u32) {
    let sc  = scancode.map(sdl_scancode_to_os2).unwrap_or(0);
    let vk  = keycode.map(sdl_keycode_to_vk).unwrap_or(0);
    let chord = keymod.intersects(
        KeyMod::LCTRLMOD | KeyMod::RCTRLMOD | KeyMod::LALTMOD | KeyMod::RALTMOD);
    let ch  = keycode.map(sdl_keycode_to_char)
        .filter(|&c| chord || !is_text_input_char(c)).unwrap_or(0);

    let mut flags = KC_SCANCODE | kc_modifiers(keymod);
    if key_up  { flags |= KC_KEYUP;   }
    if repeat  { flags |= KC_PREVDOWN; }

    // PM reports Shift+Tab as its own virtual key.
    let vk = if vk == VK_TAB && flags & KC_SHIFT != 0 { VK_BACKTAB } else { vk };
    if vk != 0 { flags |= KC_VIRTUALKEY; }
    if ch != 0 { flags |= KC_CHAR;       }

    let mp1 = flags | (1 << WM_CHAR_REPEAT_SHIFT) | ((sc as u32) << WM_CHAR_SCANCODE_SHIFT);
    let mp2 = ch | (vk << WM_CHAR_VKEY_SHIFT);
    (mp1, mp2)
}

// ── Scripted sessions: gui_script::Input → SDL events ──────────────────────

/// SDL button-state bit for the left mouse button (`SDL_BUTTON_LMASK`), the
/// state a real mouse reports in motion events while dragging.
const SDL_LEFT_BUTTON_MASK: u32 = 1;
/// The right button's bit (`SDL_BUTTON_RMASK`, button 3 in SDL's order).
const SDL_RIGHT_BUTTON_MASK: u32 = 4;
/// The middle button's bit (`SDL_BUTTON_MMASK`, button 2 in SDL's order).
const SDL_MIDDLE_BUTTON_MASK: u32 = 2;

/// SDL key code and hardware scan code a US keyboard reports for a script key.
/// `None` for a `Key::Char` that is not an unshifted printable key or an
/// `F` number without a key; the script parser never produces either.
fn script_key_to_sdl(key: gui_script::Key) -> Option<(Keycode, Scancode)> {
    use gui_script::Key;
    Some(match key {
        Key::Enter     => (Keycode::Return,    Scancode::Return),
        Key::Tab       => (Keycode::Tab,       Scancode::Tab),
        Key::Esc       => (Keycode::Escape,    Scancode::Escape),
        Key::Backspace => (Keycode::Backspace, Scancode::Backspace),
        Key::Delete    => (Keycode::Delete,    Scancode::Delete),
        Key::Insert    => (Keycode::Insert,    Scancode::Insert),
        Key::Left      => (Keycode::Left,      Scancode::Left),
        Key::Right     => (Keycode::Right,     Scancode::Right),
        Key::Up        => (Keycode::Up,        Scancode::Up),
        Key::Down      => (Keycode::Down,      Scancode::Down),
        Key::Home      => (Keycode::Home,      Scancode::Home),
        Key::End       => (Keycode::End,       Scancode::End),
        Key::PageUp    => (Keycode::PageUp,    Scancode::PageUp),
        Key::PageDown  => (Keycode::PageDown,  Scancode::PageDown),
        Key::Space     => (Keycode::Space,     Scancode::Space),
        Key::Shift     => (Keycode::LShift,    Scancode::LShift),
        Key::Ctrl      => (Keycode::LCtrl,     Scancode::LCtrl),
        Key::Alt       => (Keycode::LAlt,      Scancode::LAlt),
        Key::F(n) => match n {
            1  => (Keycode::F1,  Scancode::F1),
            2  => (Keycode::F2,  Scancode::F2),
            3  => (Keycode::F3,  Scancode::F3),
            4  => (Keycode::F4,  Scancode::F4),
            5  => (Keycode::F5,  Scancode::F5),
            6  => (Keycode::F6,  Scancode::F6),
            7  => (Keycode::F7,  Scancode::F7),
            8  => (Keycode::F8,  Scancode::F8),
            9  => (Keycode::F9,  Scancode::F9),
            10 => (Keycode::F10, Scancode::F10),
            11 => (Keycode::F11, Scancode::F11),
            12 => (Keycode::F12, Scancode::F12),
            _  => return None,
        },
        Key::Char(c) => {
            let scancode = match c {
                'a' => Scancode::A, 'b' => Scancode::B, 'c' => Scancode::C, 'd' => Scancode::D,
                'e' => Scancode::E, 'f' => Scancode::F, 'g' => Scancode::G, 'h' => Scancode::H,
                'i' => Scancode::I, 'j' => Scancode::J, 'k' => Scancode::K, 'l' => Scancode::L,
                'm' => Scancode::M, 'n' => Scancode::N, 'o' => Scancode::O, 'p' => Scancode::P,
                'q' => Scancode::Q, 'r' => Scancode::R, 's' => Scancode::S, 't' => Scancode::T,
                'u' => Scancode::U, 'v' => Scancode::V, 'w' => Scancode::W, 'x' => Scancode::X,
                'y' => Scancode::Y, 'z' => Scancode::Z,
                '1' => Scancode::_1, '2' => Scancode::_2, '3' => Scancode::_3,
                '4' => Scancode::_4, '5' => Scancode::_5, '6' => Scancode::_6,
                '7' => Scancode::_7, '8' => Scancode::_8, '9' => Scancode::_9,
                '0' => Scancode::_0,
                '`' => Scancode::Grave,       '-' => Scancode::Minus,
                '=' => Scancode::Equals,      '[' => Scancode::LeftBracket,
                ']' => Scancode::RightBracket, '\\' => Scancode::Backslash,
                ';' => Scancode::Semicolon,   '\'' => Scancode::Apostrophe,
                ',' => Scancode::Comma,       '.' => Scancode::Period,
                '/' => Scancode::Slash,
                _ => return None,
            };
            // SDL key codes of printable keys are their unshifted ASCII codes.
            (Keycode::from_u32(c as u32)?, scancode)
        }
    })
}

/// SDL modifier state for script modifiers (left-hand keys, as
/// [`script_key_to_sdl`] presses).
fn script_mods_to_sdl(mods: gui_script::Mods) -> KeyMod {
    let mut keymod = KeyMod::NOMOD;
    if mods.shift { keymod |= KeyMod::LSHIFTMOD; }
    if mods.ctrl  { keymod |= KeyMod::LCTRLMOD; }
    if mods.alt   { keymod |= KeyMod::LALTMOD; }
    if mods.caps  { keymod |= KeyMod::CAPSMOD; }
    if mods.num   { keymod |= KeyMod::NUMMOD; }
    keymod
}

/// The host's input method's options for a control taking `kind` (ADR-0197
/// addendum 2026-12-16): SDL's password type hides what is typed and keeps
/// no history.
pub(crate) fn text_input_options(kind: crate::desktop::proto::TextKind) -> sdl3::keyboard::TextInputOptions {
    use crate::desktop::proto::TextKind;
    use sdl3::keyboard::TextInputType;
    let input_type = match kind {
        TextKind::Text => TextInputType::Text,
        TextKind::Password => TextInputType::PasswordHidden,
    };
    sdl3::keyboard::TextInputOptions { input_type: Some(input_type), ..Default::default() }
}

/// The SDL event a real mouse or keyboard produces for one scripted input, so
/// that scripted sessions exercise the same `handle_sdl_event` paths as a
/// user. `None` for `Dump`, which is a request to the renderer rather than
/// input, and for a key SDL has no code for.
pub(crate) fn script_input_to_event(input: &gui_script::Input) -> Option<Event> {
    use gui_script::{Button, Input};
    use sdl3::mouse::{MouseButton, MouseState};
    let sdl_button = |b: &Button| match b {
        Button::Left  => MouseButton::Left,
        Button::Right => MouseButton::Right,
        Button::Middle => MouseButton::Middle,
    };
    let (timestamp, window_id, which) = (0, 0, 0);
    Some(match input {
        Input::MouseDown { button, x, y } => Event::MouseButtonDown {
            timestamp, window_id, which, mouse_btn: sdl_button(button), clicks: 1, x: *x as f32, y: *y as f32 },
        Input::MouseDoubleDown { button, x, y } => Event::MouseButtonDown {
            timestamp, window_id, which, mouse_btn: sdl_button(button), clicks: 2, x: *x as f32, y: *y as f32 },
        Input::MouseUp { button, x, y } => Event::MouseButtonUp {
            timestamp, window_id, which, mouse_btn: sdl_button(button), clicks: 1, x: *x as f32, y: *y as f32 },
        Input::MouseDrag { button, x, y, dx, dy } => Event::MouseMotion {
            timestamp, window_id, which,
            mousestate: MouseState::from_sdl_state(match button {
                Button::Left => SDL_LEFT_BUTTON_MASK,
                Button::Right => SDL_RIGHT_BUTTON_MASK,
                Button::Middle => SDL_MIDDLE_BUTTON_MASK,
            }),
            x: *x as f32, y: *y as f32, xrel: *dx as f32, yrel: *dy as f32 },
        Input::MouseMove { x, y } => Event::MouseMotion {
            timestamp, window_id, which, mousestate: MouseState::from_sdl_state(0),
            x: *x as f32, y: *y as f32, xrel: 0.0, yrel: 0.0 },
        Input::KeyDown { key, mods } => {
            let (keycode, scancode) = script_key_to_sdl(*key)?;
            Event::KeyDown { timestamp, window_id, keycode: Some(keycode),
                             scancode: Some(scancode), keymod: script_mods_to_sdl(*mods),
                             repeat: false, which, raw: 0 }
        }
        Input::KeyUp { key, mods } => {
            let (keycode, scancode) = script_key_to_sdl(*key)?;
            Event::KeyUp { timestamp, window_id, keycode: Some(keycode),
                           scancode: Some(scancode), keymod: script_mods_to_sdl(*mods),
                           repeat: false, which, raw: 0 }
        }
        Input::TextInput(text) => Event::TextInput { timestamp, window_id, text: text.clone() },
        // As an input method composes (ADR-0197): the cursor at the end.
        Input::TextEditing(text) => Event::TextEditing {
            timestamp, window_id, text: text.clone(), start: text.chars().count() as i32, length: 0,
        },
        Input::Drop { .. } => return None,
        Input::Wheel { x, y, steps, h_steps } => Event::MouseWheel {
            timestamp, window_id, which, x: *h_steps as f32, y: *steps as f32,
            direction: sdl3::mouse::MouseWheelDirection::Normal,
            mouse_x: *x as f32, mouse_y: *y as f32, integer_x: *h_steps, integer_y: *steps,
        },
        Input::Quit => Event::Quit { timestamp },
        Input::Dump(..) | Input::Effects(_) | Input::Finger { .. } => return None,
    })
}

/// Whether a key's character is printable, i.e. SDL reports it through a
/// `TextInput` event rather than only as a key press.
fn is_text_input_char(ch: u32) -> bool {
    const SPACE: u32 = 0x20;
    const DEL: u32 = 0x7F;
    ch >= SPACE && ch != DEL
}

/// Whether key `kc` types a character of its own: it names one, not a key
/// without (`SDLK_SCANCODE_MASK`) or a control character.
fn types_text(kc: Keycode) -> bool {
    const NAMED_BY_SCANCODE: u32 = 1 << 30;
    let kc = kc as u32;
    kc & NAMED_BY_SCANCODE == 0 && is_text_input_char(kc)
}

/// SDL modifier state → `KC_SHIFT` / `KC_CTRL` / `KC_ALT`.
fn kc_modifiers(keymod: KeyMod) -> u32 {
    let mut flags = 0;
    if keymod.intersects(KeyMod::LSHIFTMOD | KeyMod::RSHIFTMOD) { flags |= KC_SHIFT; }
    if keymod.intersects(KeyMod::LCTRLMOD  | KeyMod::RCTRLMOD)  { flags |= KC_CTRL;  }
    if keymod.intersects(KeyMod::LALTMOD   | KeyMod::RALTMOD)   { flags |= KC_ALT;   }
    flags
}

/// mp2 of a mouse button message (MSEMSG): `codeHitTest` (low word,
/// `HT_NORMAL` = 0) and `fsInp`, the `KC_*` modifier flags (high word).
fn mouse_mp2(key_mods: u32) -> u32 {
    key_mods << 16
}

/// Map an SDL Keycode to the unshifted OS/2 character code.
fn sdl_keycode_to_char(kc: Keycode) -> u32 {
    let name = kc.name();
    let b = name.as_bytes();
    if b.len() == 1 && b[0].is_ascii() {
        // Letter keys arrive as uppercase names; return lowercase (unshifted).
        let c = if b[0].is_ascii_uppercase() { b[0] + 32 } else { b[0] };
        return c as u32;
    }
    match kc {
        Keycode::Space     => b' ' as u32,
        Keycode::Return    => b'\r' as u32,
        Keycode::Tab       => b'\t' as u32,
        Keycode::Backspace => 8,
        Keycode::Escape    => 27,
        Keycode::Delete    => 127,
        _ => 0,
    }
}


/// The pel of the tracking outline at desktop point `(x, y)`: black and
/// white in a halftone, seen over any background (Warpine's own; OS/2
/// inverts the pels, which a compositor's overlay cannot).
const OUTLINE_DARK: u32 = 0x0000_0000;
const OUTLINE_LIGHT: u32 = 0x00FF_FFFF;

/// A `WinTrackRect` outline's overlay (round nine P5): `strips`, inclusive
/// boxes in PM's desktop coordinates (bottom-left origin), clipped to the
/// `dw` × `dh` desktop; `(rect, parts within it, its pels)`, or `None`
/// when nothing of it is on the desktop. Its size is the desktop's at
/// most, whatever the program's rectangle.
fn outline_overlay(strips: &[(i32, i32, i32, i32)], dw: i32, dh: i32) -> Option<(Rect, Vec<Rect>, Vec<u32>)> {
    let screen = Rect::at(0, 0, dw, dh);
    let boxes: Vec<Rect> = strips.iter().map(|&(x1, y1, x2, y2)| {
        let (l, r) = (i64::from(x1.min(x2)), i64::from(x1.max(x2)) + 1);
        let (b, t) = (i64::from(y1.min(y2)), i64::from(y1.max(y2)) + 1);
        // To top-left coordinates, within i32 once clipped to the screen.
        let clamp = |v: i64| v.clamp(-1, i64::from(dw.max(dh)) + 1) as i32;
        Rect::new(clamp(l), clamp(i64::from(dh) - t), clamp(r), clamp(i64::from(dh) - b)).intersect(&screen)
    }).filter(|r| !r.is_empty()).collect();
    let rect = boxes.iter().fold(Rect::EMPTY, |a, b| a.union(b));
    if rect.is_empty() { return None; }
    let (w, h) = (rect.width() as usize, rect.height() as usize);
    let pixels = (0..h).flat_map(|y| (0..w).map(move |x| {
        if (x + rect.x0 as usize + y + rect.y0 as usize).is_multiple_of(2) { OUTLINE_DARK } else { OUTLINE_LIGHT }
    })).collect();
    let parts = boxes.iter().map(|b| b.offset(-rect.x0, -rect.y0)).collect();
    Some((rect, parts, pixels))
}

#[cfg(test)]
mod tests {
    /// Round nine P5: a desktop tracking outline's overlay holds its
    /// strips, flipped to top-left coordinates and clipped to the desktop,
    /// in a halftone; a rectangle off the desktop has none, and a huge one
    /// no more pels than the desktop.
    /// A pop-up menu's top for any position a program gives.
    #[test]
    fn a_popup_menus_top_for_any_position() {
        assert_eq!(popup_top(768, 100, None, false, 60), 608);
        assert_eq!(popup_top(768, 100, None, true, 60), 668);
        assert_eq!(popup_top(768, 100, Some(30), false, 60), 637);
        for y in [i32::MIN, i32::MAX] {
            for (on_item, down) in [(None, false), (None, true), (Some(30), false)] {
                assert_eq!(popup_top(768, y, on_item, down, 60) > 0, y < 0);
            }
        }
    }

    #[test]
    fn a_tracking_outline_is_an_overlay_of_its_strips() {
        use super::{outline_overlay, OUTLINE_DARK, OUTLINE_LIGHT};
        // A 10 x 6 rectangle at PM (20, 30), border 1: its four strips.
        let strips = [(20, 35, 29, 35), (20, 30, 29, 30), (20, 31, 20, 34), (29, 31, 29, 34)];
        let (rect, parts, pixels) = outline_overlay(&strips, 100, 80).expect("on the desktop");
        assert_eq!(rect, Rect::at(20, 80 - 36, 10, 6), "top-left coordinates");
        assert_eq!(parts[0], Rect::at(0, 0, 10, 1), "the top strip first");
        assert_eq!(parts[1], Rect::at(0, 5, 10, 1));
        assert_eq!(pixels.len(), 60);
        assert_ne!(pixels[0], pixels[1], "a halftone");
        assert!(pixels.iter().all(|&p| p == OUTLINE_DARK || p == OUTLINE_LIGHT));
        assert!(outline_overlay(&[(500, 500, 600, 600)], 100, 80).is_none(), "off the desktop");
        let (rect, _, pixels) = outline_overlay(&[(i32::MIN, i32::MIN, i32::MAX, i32::MAX)], 100, 80).unwrap();
        assert_eq!((rect, pixels.len()), (Rect::at(0, 0, 100, 80), 8000), "clipped to the desktop");
    }

    use super::*;

    /// ADR-0195 and its addendum of 2026-12-17: the Task Bar casts a
    /// shadow as every frame does; the desktop and maximized or minimized
    /// frames do not.
    #[test]
    fn every_frame_but_the_desktop_and_maximized_ones_casts_a_shadow() {
        let (desktop, taskbar, program) = (0x8000_0010, 0x8000_0011, 0x8000_0012);
        assert!(casts_shadow(taskbar, 0, desktop), "the Task Bar");
        assert!(casts_shadow(program, 0, desktop), "a program's frame");
        assert!(!casts_shadow(desktop, 0, desktop), "the desktop");
        assert!(!casts_shadow(program, WS_MAXIMIZED, desktop), "maximized");
        assert!(!casts_shadow(program, WS_MINIMIZED, desktop), "minimized");
    }

    /// The input method goes to the active VIO window's cursor cell, not to
    /// a PM control's caret left behind; out of view, nowhere new.
    #[test]
    fn the_input_method_follows_the_vio_cursor() {
        let pm = || Some(((10, 20, 100, 16), 7));
        assert_eq!(ime_area(Some(Some((40, 50, 8, 16))), pm), Some(((40, 50, 8, 16), 0)));
        assert_eq!(ime_area(Some(None), pm), None);
        assert_eq!(ime_area(None, pm), pm());
    }

    use crate::loader::constants::MENU_DROPDOWN_W;
    use super::{sdl_keycode_to_char, sdl_keycode_to_vk, sdl_scancode_to_os2, build_wm_char,
        kc_modifiers, mouse_mp2};
    use super::{wait_timeout, is_wake_event, driver_can_wait, Event, Duration, Instant,
        IDLE_WAIT, resize_holds, PaintGate, RESIZE_SYNC_TIMEOUT};

    #[test]
    fn a_resized_frame_waits_for_its_repaint_at_most_the_timeout() {
        let t0 = Instant::now();
        assert!(resize_holds(true, t0, t0 + Duration::from_millis(10)));
        assert!(!resize_holds(true, t0, t0 + RESIZE_SYNC_TIMEOUT), "waited long enough");
        assert!(!resize_holds(false, t0, t0), "repainted");
    }

    /// No half-drawn window, but no paint waited for twice: a program stuck
    /// in one paint does not slow its other windows (code review 2026-12-04).
    #[test]
    fn composites_wait_once_for_each_paint() {
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        let mut gate = PaintGate::default();
        assert!(!gate.holds(&[], &[], t0) && !gate.waiting(), "nothing painted");
        let p = (7, t0);
        assert!(gate.holds(&[p], &[p], t0));
        assert!(gate.waiting());
        assert!(gate.holds(&[p], &[p], t0 + ms(30)));
        assert!(!gate.holds(&[p], &[p], t0 + RESIZE_SYNC_TIMEOUT), "shown after the timeout");
        // The same paint, still going: not waited for again.
        assert!(!gate.holds(&[p], &[p], t0 + ms(70)) && !gate.waiting());
        assert!(!gate.holds(&[p], &[p], t0 + ms(200)));
        // Another paint is waited for, the overdue one aside.
        let q = (8, t0 + ms(200));
        assert!(gate.holds(&[p, q], &[p, q], t0 + ms(200)));
        assert!(!gate.holds(&[p], &[p], t0 + ms(210)), "q ended");
        // The overdue paint ends; a new paint on the same presentation
        // space is a paint of its own.
        assert!(!gate.holds(&[], &[], t0 + ms(220)));
        let p2 = (7, t0 + ms(230));
        assert!(gate.holds(&[p2], &[p2], t0 + ms(230)));
    }

    #[test]
    fn headless_video_drivers_do_not_use_the_sdl_wait() {
        assert!(!driver_can_wait("dummy"));
        assert!(!driver_can_wait("OFFSCREEN"));
        for real in ["x11", "wayland", "kmsdrm", "windows", "cocoa"] {
            assert!(driver_can_wait(real), "{real}");
        }
    }
    use super::{CHROME_BORDER_W,
                SharedState, MutexExt};
    use std::sync::Arc;
    use super::{draw_frame_chrome, FrameChrome, chrome_title_height, CHROME_BTN_W, CHROME_BTN_GAP,
                CHROME_BTN_MARGIN, CHROME_BTN_INSET_Y, CHROME_TITLE_ACTIVE, CHROME_TITLE_INACTIVE,
                CHROME_LIGHT_COLOR, CHROME_SHADOW_COLOR, CHROME_FACE_COLOR, CHROME_DARK_COLOR,
                FCF_TITLEBAR, FCF_SYSMENU, FCF_MINBUTTON, FCF_MAXBUTTON, FCF_SIZEBORDER};
    use crate::loader::constants::{FCF_BORDER, WS_MINIMIZED, WS_MAXIMIZED};
    use super::{display_flags, frame_chrome_hit, ChromeHit};
    use super::{draw_menu_chrome, menu_bar_item_width, MenuItem,
                MENU_BG_COLOR, MENU_EDGE_COLOR,
                MENU_BAR_ITEM_INSET, MENU_DROPDOWN_ITEM_H, MIS_SEPARATOR};
    use crate::loader::constants::menu_bar_height;
    use crate::gui::font::FontSpec;
    use crate::gui::popup_menu::{MENU_SUNKEN_DARK, MENU_SUNKEN_LIGHT};
    use crate::loader::constants::{MIS_TEXT, MIS_SUBMENU};
    use sdl3::keyboard::{Keycode, Mod as KeyMod, Scancode};

    fn menu_item(text: &str, style: u16, children: Vec<MenuItem>) -> MenuItem {
        MenuItem { id: 0, style, attr: 0, text: text.to_string(), children, image: None, row_h: 0, col_w: 0, handle: 0 }
    }

    #[test]
    fn dragged_edges_follow_the_pointer_and_the_others_stay() {
        use super::ResizeEdge::*;
        let orig = (100, 200, 400, 300); // x, y (bottom), cx, cy
        let free = |cx: i32, cy: i32| (cx.max(super::MIN_RESIZE), cy.max(super::MIN_RESIZE));
        let r = |edge, dx, dy| super::resized_rect(orig, edge, dx, dy, free);
        assert_eq!(r(E, 10, 99), (100, 200, 410, 300), "right edge: wider");
        assert_eq!(r(W, 10, 0), (110, 200, 390, 300), "left edge moved right: narrower");
        // SDL dy > 0 is downwards: the bottom edge goes down (y smaller,
        // taller), the top edge comes down (shorter, bottom unchanged).
        assert_eq!(r(S, 0, 20), (100, 180, 400, 320));
        assert_eq!(r(N, 0, 20), (100, 200, 400, 280));
        assert_eq!(r(N, 0, -20), (100, 200, 400, 320), "top edge up: taller");
        assert_eq!(r(SE, 5, 5), (100, 195, 405, 305));
        assert_eq!(r(NW, -5, -5), (95, 200, 405, 305));
        assert_eq!(r(E, -1000, 0).2, super::MIN_RESIZE, "never below the minimum");
        // Limits: the size stays inside them, the fixed edges stay put.
        let limits = |cx: i32, cy: i32| (cx.clamp(160, 420), cy.clamp(70, 330));
        assert_eq!(super::resized_rect(orig, SW, -100, 100, limits), (80, 170, 420, 330));
        assert_eq!(super::resized_rect(orig, NE, -1000, 1000, limits), (100, 200, 160, 70));
    }

    /// The bar is drawn at the given screen position; with no open item nothing
    /// is painted below it.
    #[test]
    fn idle_loop_waits_the_full_idle_period() {
        let now = Instant::now();
        let long_ago = now - Duration::from_secs(1);
        assert_eq!(wait_timeout(now, long_ago, false, None), IDLE_WAIT);
    }

    #[test]
    fn owed_composite_waits_only_until_the_next_frame() {
        let now = Instant::now();
        // The next frame is due in 6 ms.
        let t = wait_timeout(now, now + Duration::from_millis(6), true, None);
        assert_eq!(t, Duration::from_millis(6));
        // Frame already overdue: do not block at all.
        assert!(wait_timeout(now, now - Duration::from_millis(30), true, None).is_zero());
    }

    #[test]
    fn scripted_step_shortens_the_wait() {
        let now = Instant::now();
        let long_ago = now - Duration::from_secs(1);
        let step = now + Duration::from_millis(30);
        assert_eq!(wait_timeout(now, long_ago, false, Some(step)), Duration::from_millis(30));
        // A step already due wins over everything.
        assert!(wait_timeout(now, now, true, Some(now - Duration::from_millis(1))).is_zero());
    }

    #[test]
    fn drag_scroll_timer_runs_only_while_a_control_is_held() {
        use super::drag_scroll_step;
        let (first, rate) = (Duration::from_millis(300), Duration::from_millis(50));
        let rates = (first, rate);
        let now = Instant::now();
        assert_eq!(drag_scroll_step(false, None, now, rates), (None, false));
        // Armed when the hold is first seen, after SV_FIRSTSCROLLRATE.
        let (next, due) = drag_scroll_step(true, None, now, rates);
        assert_eq!((next, due), (Some(now + first), false));
        // Not yet due: unchanged; due: a tick, rearmed after SV_SCROLLRATE.
        assert_eq!(drag_scroll_step(true, next, now + first / 2, rates), (next, false));
        let later = now + first * 3;
        assert_eq!(drag_scroll_step(true, next, later, rates), (Some(later + rate), true));
        // Released: off.
        assert_eq!(drag_scroll_step(false, next, later, rates), (None, false));
    }

    /// Input events are never mistaken for wake-ups. (A real `WakeEvent`
    /// needs an initialised SDL event subsystem to register its type; the
    /// GUI integration tests exercise that path.)
    #[test]
    fn input_events_are_not_wake_events() {
        assert!(!is_wake_event(&Event::Quit { timestamp: 0 }));
        assert!(!is_wake_event(&Event::TextInput { timestamp: 0, window_id: 0, text: "a".into() }));
    }

    #[test]
    fn draw_menu_chrome_closed_paints_only_the_bar() {
        const W: usize = 200;
        let mut buf = vec![0xFFFF_FFFFu32; W * 100];
        let items = vec![menu_item("~File", MIS_TEXT | MIS_SUBMENU,
                                   vec![menu_item("~About", MIS_TEXT, vec![])])];
        draw_menu_chrome(&mut buf, W, 0, 10, W as i32, &items, 0);
        let px = |x: usize, y: usize| buf[y * W + x];
        assert_eq!(px(150, 9), 0xFFFF_FFFF, "row above the bar untouched");
        assert_eq!(px(150, 10), MENU_BG_COLOR);
        assert_eq!(px(150, 10 + menu_bar_height() as usize - 1), MENU_EDGE_COLOR, "bottom rule");
        assert_eq!(px(10, 10 + menu_bar_height() as usize), 0xFFFF_FFFF, "no pull-down when closed");
    }

    /// A long minimized title wraps onto a second line at a word; a first
    /// word too long for a line is shortened alone; a short title is one
    /// line.
    #[test]
    fn a_minimized_title_takes_two_lines() {
        let face = FontSpec::system();
        assert_eq!(super::minimized_title_lines("Notes", 92, face), ["Notes"]);
        let two = super::minimized_title_lines("Settings of the notebook", 92, face);
        assert_eq!(two.len(), 2, "{two:?}");
        assert!(crate::gui::font::text_width(&two[0], face) <= 92 && "Settings of the notebook".starts_with(&two[0]));
        assert_eq!(super::minimized_title_lines("Supercalifragilisticexpialidocious", 92, face).len(), 1);
    }

    /// A menu bar in the menu's face: its items are as wide as their labels
    /// in that face, so the second item's highlight starts after the first
    /// one's width in it.
    #[test]
    fn a_menu_bar_lays_its_items_out_in_its_face() {
        const W: usize = 240;
        let mono = FontSpec::from_facename("Courier", false, false, 16);
        let items = vec![menu_item("~File", MIS_TEXT | MIS_SUBMENU, vec![menu_item("A", MIS_TEXT, vec![])]),
                         menu_item("~Edit", MIS_TEXT | MIS_SUBMENU, vec![menu_item("B", MIS_TEXT, vec![])])];
        let colors = crate::gui::popup_menu::MenuColors::default();
        let mut buf = vec![0xFFFF_FFFFu32; W * 100];
        let open = super::draw_menu_bar(&mut super::Canvas::pels(&mut buf, W), 0, 10, W as i32, &items, 2, mono, &colors);
        assert_eq!(open, Some(MENU_BAR_ITEM_INSET + menu_bar_item_width("File", mono)));
        let x = (MENU_BAR_ITEM_INSET + menu_bar_item_width("File", mono) + 2) as usize;
        assert_eq!(buf[10 * W + x], MENU_SUNKEN_DARK, "the open item's top edge");
        assert_ne!(menu_bar_item_width("File", mono), menu_bar_item_width("File", FontSpec::system()));
    }

    /// An open item is highlighted and its pull-down appears directly below the
    /// bar, one row per child, with a rule for separators.
    #[test]
    fn draw_menu_chrome_open_paints_highlight_and_pulldown() {
        const W: usize = 200;
        let mut buf = vec![0xFFFF_FFFFu32; W * 100];
        let items = vec![menu_item("~File", MIS_TEXT | MIS_SUBMENU, vec![
            menu_item("~About", MIS_TEXT, vec![]),
            menu_item("", MIS_SEPARATOR, vec![]),
            menu_item("E~xit", MIS_TEXT, vec![]),
        ])];
        draw_menu_chrome(&mut buf, W, 0, 10, W as i32, &items, 1);
        let px = |x: i32, y: i32| buf[y as usize * W + x as usize];
        let bar_bot = 10 + menu_bar_height() as i32;
        // The open item is sunken: shadowed at the top and left, lit at the
        // bottom (above the bar's edge line) and right, across its width.
        let item_r = MENU_BAR_ITEM_INSET + menu_bar_item_width("File", FontSpec::system()) - 1;
        assert_eq!(px(MENU_BAR_ITEM_INSET + 2, 10), MENU_SUNKEN_DARK);
        assert_eq!(px(MENU_BAR_ITEM_INSET, 12), MENU_SUNKEN_DARK);
        assert_eq!(px(MENU_BAR_ITEM_INSET + 2, bar_bot - 2), MENU_SUNKEN_LIGHT);
        assert_eq!(px(item_r, 12), MENU_SUNKEN_LIGHT);
        assert_eq!(px(MENU_BAR_ITEM_INSET + 2, bar_bot - 1), MENU_EDGE_COLOR, "the bar's edge line stays");
        assert_eq!(px(MENU_BAR_ITEM_INSET + menu_bar_item_width("File", FontSpec::system()), 10), MENU_BG_COLOR);
        // Pull-down: 3 rows, left edge is the border, interior is menu
        // background; below the rows the menu's colour, then the bottom
        // edge, as OS/2 Warp 3 closes a pull-down.
        let rows_bot = bar_bot + 3 * MENU_DROPDOWN_ITEM_H;
        for y in rows_bot..rows_bot + crate::gui::popup_menu::MENU_BOTTOM_PAD {
            assert_eq!(px(MENU_BAR_ITEM_INSET + 10, y), MENU_BG_COLOR, "the pad below the rows");
        }
        assert_eq!(px(MENU_BAR_ITEM_INSET + 10, rows_bot + crate::gui::popup_menu::MENU_BOTTOM_PAD), MENU_EDGE_COLOR,
                   "the bottom edge");
        let drop_bot = rows_bot + crate::gui::popup_menu::MENU_BOTTOM_PAD + 1;
        assert_eq!(px(MENU_BAR_ITEM_INSET, bar_bot + 1), MENU_EDGE_COLOR);
        assert_eq!(px(MENU_BAR_ITEM_INSET + MENU_DROPDOWN_W - 2, bar_bot + 1), MENU_BG_COLOR);
        assert_eq!(px(MENU_BAR_ITEM_INSET + MENU_DROPDOWN_W, bar_bot + 1), 0xFFFF_FFFF, "right of pull-down");
        assert_eq!(px(MENU_BAR_ITEM_INSET + 10, drop_bot), 0xFFFF_FFFF, "below pull-down");
        // Separator rule in the middle of the second row.
        let sep_y = bar_bot + MENU_DROPDOWN_ITEM_H + MENU_DROPDOWN_ITEM_H / 2;
        assert_eq!(px(MENU_BAR_ITEM_INSET + 60, sep_y), MENU_EDGE_COLOR);
    }

    /// A disabled item is drawn greyed and a checked one gets a mark at the
    /// right of its row (MM_SETITEMATTR).
    #[test]
    fn disabled_items_are_grey_and_checked_ones_marked() {
        const W: usize = 200;
        let mut buf = vec![0xFFFF_FFFFu32; W * 100];
        let mut grey = menu_item("~Grey", MIS_TEXT, vec![]);
        grey.attr = super::MIA_DISABLED;
        let mut tick = menu_item("~Tick", MIS_TEXT, vec![]);
        tick.attr = super::MIA_CHECKED;
        let items = vec![menu_item("~File", MIS_TEXT | MIS_SUBMENU, vec![grey, tick])];
        draw_menu_chrome(&mut buf, W, 0, 10, W as i32, &items, 1);
        let bar_bot = 10 + menu_bar_height() as i32;
        let row = |r: i32, x0: i32, x1: i32| (bar_bot + r * MENU_DROPDOWN_ITEM_H..bar_bot + (r + 1) * MENU_DROPDOWN_ITEM_H)
            .flat_map(move |y| (x0..x1).map(move |x| (x, y))).map(|(x, y)| buf[y as usize * W + x as usize]).collect::<Vec<_>>();
        let text = (MENU_BAR_ITEM_INSET + 2, MENU_BAR_ITEM_INSET + 40);
        // Text is antialiased: drawn (not all face) but nowhere black.
        assert!(row(0, text.0, text.1).iter().any(|&p| p != MENU_BG_COLOR), "greyed text is drawn");
        assert!(!row(0, text.0, text.1).contains(&super::MENU_TEXT_COLOR));
        let right = MENU_BAR_ITEM_INSET + MENU_DROPDOWN_W;
        assert!(row(1, right - super::PULLDOWN_CHECK_X - 1, right - 2).contains(&super::MENU_TEXT_COLOR), "a check mark");
        assert!(!row(0, right - super::PULLDOWN_CHECK_X - 1, right - 2).contains(&super::MENU_DISABLED_TEXT), "none unchecked");
    }

    /// Chrome for a 200×100 frame at (10, 10) in a 240×140 buffer.
    fn chrome_buf(frame_flags: u32, focused: bool) -> Vec<u32> {
        let mut buf = vec![0x00FF_00FFu32; 240 * 140];
        draw_frame_chrome(&mut buf, 240, &FrameChrome { icon: None, colors: Default::default(), title_face: FontSpec::system_bold(),
            x: 10, top: 10, cx: 200, cy: 100, frame_flags, title: "Title", focused, cjk: super::CjkRegion::Auto, state: 0,
        });
        buf
    }

    /// The title bar is navy when focused and grey otherwise, and each button
    /// is a raised box (lit top-left corner, shaded bottom-right) exactly where
    /// the hit-test expects it.
    #[test]
    fn frame_chrome_draws_title_bar_and_raised_buttons() {
        let flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_MINBUTTON | FCF_MAXBUTTON;
        let buf = chrome_buf(flags, true);
        let px = |x: i32, y: i32| buf[y as usize * 240 + x as usize];
        // Title bar fill between the system menu and the title text start.
        assert_eq!(px(10 + 3 + CHROME_BTN_W + 1, 12), CHROME_TITLE_ACTIVE);
        assert_eq!(px(100, 10 + chrome_title_height()), 0x00FF_00FF, "nothing drawn below the title bar");
        // Close, maximise, minimise from the right edge, raised buttons
        // (ADR-0140); the system menu on the left a flat mini-icon.
        let close_x = 10 + 200 - CHROME_BTN_MARGIN - CHROME_BTN_W;
        let max_x = close_x - CHROME_BTN_W - CHROME_BTN_GAP;
        let min_x = max_x - CHROME_BTN_W - CHROME_BTN_GAP;
        let btn_y = 10 + CHROME_BTN_INSET_Y;
        let btn_bot = 10 + chrome_title_height() - CHROME_BTN_INSET_Y - 1;
        let sys_x = 10 + super::SYSMENU_ICON_X;
        assert_eq!(px(sys_x, btn_y), CHROME_TITLE_ACTIVE, "no button around the system menu");
        assert_eq!(px(sys_x + 2, btn_y + 2), CHROME_DARK_COLOR, "the mini-icon's outline");
        assert_eq!(px(sys_x + CHROME_BTN_W / 2, btn_bot - 3), CHROME_LIGHT_COLOR, "its window");
        for x in [close_x, max_x, min_x] {
            assert_eq!(px(x, btn_y), CHROME_LIGHT_COLOR, "lit corner at x={x}");
            assert_eq!(px(x + CHROME_BTN_W - 1, btn_bot - 1), CHROME_SHADOW_COLOR, "shaded corner at x={x}");
            assert_eq!(px(x + 2, btn_y + 2), CHROME_FACE_COLOR, "face at x={x}");
        }
        // Each button carries a dark pictogram.
        for x in [close_x, max_x, min_x] {
            let dark = (0..CHROME_BTN_W).flat_map(|dx| (btn_y..btn_bot).map(move |y| (x + dx, y)))
                .filter(|&(x, y)| px(x, y) == CHROME_DARK_COLOR).count();
            assert!(dark >= 4, "button at x={x} has no pictogram");
        }
        // Inactive frames use the inactive title colour.
        let buf = chrome_buf(flags, false);
        assert_eq!(buf[12 * 240 + (10 + 3 + CHROME_BTN_W + 1) as usize], CHROME_TITLE_INACTIVE);
    }

    /// The title starts at the left, `TITLE_TEXT_GAP` pels after the
    /// system-menu button, as OS/2 Warp 3 draws it (ADR-0149 addendum); it
    /// is not centred.
    #[test]
    fn the_title_is_left_aligned_after_the_system_menu() {
        let mut buf = vec![0x00FF_00FFu32; 240 * 140];
        draw_frame_chrome(&mut buf, 240, &FrameChrome { icon: None, colors: Default::default(), title_face: FontSpec::system_bold(),
            x: 10, top: 10, cx: 200, cy: 100, frame_flags: FCF_TITLEBAR | FCF_SYSMENU, title: "Title",
            focused: true, cjk: super::CjkRegion::Auto, state: 0 });
        let text_left = 10 + super::SYSMENU_ICON_X + CHROME_BTN_W + super::TITLE_TEXT_GAP;
        // The title's ink: its white text (anti-aliased edges blend toward
        // the bar's colour; the brightest pels are the text).
        let ink = |x: i32| (10..10 + chrome_title_height()).any(|y| buf[y as usize * 240 + x as usize] == 0x00FF_FFFF);
        // From two pels past the button (its own edge comes first).
        let first = (10 + super::SYSMENU_ICON_X + CHROME_BTN_W + 2..200).find(|&x| ink(x)).unwrap();
        assert!((text_left..text_left + 3).contains(&first), "the title's ink starts at {first}, not near {text_left}");
    }

    /// A frame's icon (WM_SETICON) is its system menu, scaled into the
    /// slot, and a minimized frame shows it at icon size.
    #[test]
    fn the_frame_icon_is_the_system_menu() {
        let red = super::super::pointer::PointerImage { width: 4, height: 4, hot_x: 0, hot_y: 0,
            rgba: [0xFF, 0, 0, 0xFF].repeat(16), hi: None };
        let draw = |state: u32| {
            let mut buf = vec![0x00FF_00FFu32; 240 * 140];
            draw_frame_chrome(&mut buf, 240, &FrameChrome { icon: Some(&red), colors: Default::default(), title_face: FontSpec::system_bold(),
                x: 10, top: 10, cx: 200, cy: 100, frame_flags: FCF_TITLEBAR | FCF_SYSMENU,
                title: "T", focused: true, cjk: super::CjkRegion::Auto, state });
            buf
        };
        let buf = draw(0);
        let reds = |buf: &[u32], x0: i32, x1: i32| (x0..x1).flat_map(|x| (10..10 + chrome_title_height()).map(move |y| (x, y)))
            .filter(|&(x, y)| buf[y as usize * 240 + x as usize] == 0xFFFF_0000).count();
        let sys = 10 + super::SYSMENU_ICON_X;
        assert!(reds(&buf, sys, sys + CHROME_BTN_W) > 50, "the icon fills the system menu's slot");
        let buf = draw(WS_MINIMIZED);
        use crate::loader::constants::{MINIMIZED_CY, MINIMIZED_ICON};
        let icon_reds = (10..210).flat_map(|x| (10..10 + MINIMIZED_CY).map(move |y| (x, y)))
            .filter(|&(x, y)| buf[y as usize * 240 + x as usize] == 0xFFFF_0000).count();
        assert!(icon_reds > (MINIMIZED_ICON * MINIMIZED_ICON / 2) as usize, "a minimized frame shows its icon, large");
    }

    /// Without FCF_MINBUTTON / FCF_MAXBUTTON only the close button is drawn,
    /// and a long title is clipped before it.
    #[test]
    fn frame_chrome_omits_absent_buttons_and_clips_title() {
        let mut buf = vec![0u32; 240 * 140];
        draw_frame_chrome(&mut buf, 240, &FrameChrome { icon: None, colors: Default::default(), title_face: FontSpec::system_bold(),
            x: 10, top: 10, cx: 200, cy: 100, frame_flags: FCF_TITLEBAR,
            title: "A very long window title that cannot possibly fit in the bar", focused: true, cjk: super::CjkRegion::Auto, state: 0,
        });
        let px = |x: i32, y: i32| buf[y as usize * 240 + x as usize];
        let close_x = 10 + 200 - CHROME_BTN_MARGIN - CHROME_BTN_W;
        let max_x = close_x - CHROME_BTN_W - CHROME_BTN_GAP;
        assert_eq!(px(close_x, 10 + CHROME_BTN_INSET_Y), CHROME_LIGHT_COLOR);
        assert_eq!(px(max_x, 10 + CHROME_BTN_INSET_Y), CHROME_TITLE_ACTIVE, "no maximise button");
        // No title pixels in the 4-px gap before the close button or on it.
        for y in 10..10 + chrome_title_height() - 1 {
            for x in close_x - 4..close_x {
                assert_eq!(px(x, y), CHROME_TITLE_ACTIVE, "title text ran into the buttons at ({x},{y})");
            }
        }
    }

    /// A maximized frame's maximize button shows the restore pictogram; the
    /// other buttons stay as they are.
    #[test]
    fn frame_chrome_maximized_shows_a_restore_button() {
        let flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_MINBUTTON | FCF_MAXBUTTON;
        let draw = |state: u32| {
            let mut buf = vec![0u32; 240 * 140];
            draw_frame_chrome(&mut buf, 240, &FrameChrome { icon: None, colors: Default::default(), title_face: FontSpec::system_bold(),
                x: 10, top: 10, cx: 200, cy: 100, frame_flags: flags, title: "T", focused: true, state, cjk: super::CjkRegion::Auto,
            });
            buf
        };
        let (normal, maximized) = (draw(0), draw(WS_MAXIMIZED));
        let close_x = 10 + 200 - CHROME_BTN_MARGIN - CHROME_BTN_W;
        let max_x = close_x - CHROME_BTN_W - CHROME_BTN_GAP;
        let button = |buf: &[u32], x0: i32| -> Vec<u32> {
            (10..10 + chrome_title_height()).flat_map(|y| (x0..x0 + CHROME_BTN_W).map(move |x| (x, y)))
                .map(|(x, y)| buf[y as usize * 240 + x as usize]).collect()
        };
        assert_ne!(button(&normal, max_x), button(&maximized, max_x), "restore pictogram");
        assert_eq!(button(&normal, close_x), button(&maximized, close_x));
        assert_eq!(button(&normal, max_x - CHROME_BTN_W - CHROME_BTN_GAP),
                   button(&maximized, max_x - CHROME_BTN_W - CHROME_BTN_GAP));
    }

    /// FCF_HIDEBUTTON puts a hide button where the minimize button would be
    /// (it wins when both are asked for), with its own pictogram, and a
    /// click on it is a hide-button click.
    #[test]
    fn hide_button_takes_the_minimize_slot() {
        use crate::loader::constants::{FCF_HIDEBUTTON, FCF_HIDEMAX, FCF_MINMAX};
        let draw = |flags: u32| {
            let mut buf = vec![0u32; 240 * 140];
            draw_frame_chrome(&mut buf, 240, &FrameChrome { icon: None, colors: Default::default(), title_face: FontSpec::system_bold(),
                x: 10, top: 10, cx: 200, cy: 100, frame_flags: FCF_TITLEBAR | flags, title: "T",
                focused: true, state: 0, cjk: super::CjkRegion::Auto,
            });
            buf
        };
        let close_x = 10 + 200 - CHROME_BTN_MARGIN - CHROME_BTN_W;
        let slot_x = close_x - 2 * (CHROME_BTN_W + CHROME_BTN_GAP);
        let button = |buf: &[u32]| -> Vec<u32> {
            (10..10 + chrome_title_height()).flat_map(|y| (slot_x..slot_x + CHROME_BTN_W).map(move |x| (x, y)))
                .map(|(x, y)| buf[y as usize * 240 + x as usize]).collect()
        };
        let (hide, min, both) = (draw(FCF_HIDEMAX), draw(FCF_MINMAX), draw(FCF_MINMAX | FCF_HIDEBUTTON));
        assert_eq!(hide[(10 + CHROME_BTN_INSET_Y) as usize * 240 + slot_x as usize], CHROME_LIGHT_COLOR, "a button");
        assert!(button(&hide).contains(&CHROME_DARK_COLOR), "with a pictogram");
        assert_ne!(button(&hide), button(&min), "not the minimize pictogram");
        assert_eq!(button(&both), button(&hide));
        // Hit-testing (frame at the origin, 200 × 100; title bar at the top).
        let x = slot_x - 10 + 2;
        assert_eq!(frame_chrome_hit(0, 0, 200, 100, FCF_TITLEBAR | FCF_HIDEMAX, 0, x, 95, crate::loader::constants::chrome_title_height()), ChromeHit::Hide);
        assert_eq!(frame_chrome_hit(0, 0, 200, 100, FCF_TITLEBAR | FCF_MINMAX, 0, x, 95, crate::loader::constants::chrome_title_height()), ChromeHit::Minimize);
        // Without a maximize button the hide button sits next to close.
        let x = close_x - 10 - CHROME_BTN_GAP - 2;
        assert_eq!(frame_chrome_hit(0, 0, 200, 100, FCF_TITLEBAR | FCF_HIDEBUTTON, 0, x, 95, crate::loader::constants::chrome_title_height()), ChromeHit::Hide);
    }

    /// A minimized frame is an icon on the desktop: the desktop's colour,
    /// no border and no buttons, the default mini-icon at the top centre,
    /// its title below on the active title colour; every click on it is a
    /// title-bar click.
    #[test]
    fn minimized_frame_is_an_icon_on_the_desktop() {
        use crate::loader::constants::{ICON_AREA_GAP, MINIMIZED_CX, MINIMIZED_CY, MINIMIZED_ICON, MINIMIZED_PAD, WARP3_DESKTOP};
        let flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER | FCF_MINBUTTON | FCF_MAXBUTTON;
        let shown = display_flags(flags, WS_MINIMIZED);
        assert_eq!(shown, FCF_TITLEBAR);
        assert_eq!(display_flags(flags, WS_MAXIMIZED), flags);
        assert_eq!(super::chrome_title_h(shown, WS_MINIMIZED, crate::loader::constants::chrome_title_height()), MINIMIZED_CY, "all of it is its title part");
        let mut buf = vec![0u32; 240 * 80];
        draw_frame_chrome(&mut buf, 240, &FrameChrome { icon: None, colors: Default::default(), title_face: FontSpec::system_bold(),
            x: 0, top: 0, cx: MINIMIZED_CX, cy: MINIMIZED_CY, frame_flags: shown,
            title: "Iconic", focused: true, state: WS_MINIMIZED, cjk: super::CjkRegion::Auto,
        });
        let px = |x: i32, y: i32| buf[y as usize * 240 + x as usize];
        assert_eq!(px(1, 1), WARP3_DESKTOP, "the desktop's colour, no border");
        assert_eq!(px(MINIMIZED_CX - 2, 1), WARP3_DESKTOP, "no close button");
        let icon_area = (MINIMIZED_CX / 2 - 16..MINIMIZED_CX / 2 + 16)
            .flat_map(|x| (MINIMIZED_PAD..MINIMIZED_PAD + MINIMIZED_ICON).map(move |y| (x, y)));
        assert!(icon_area.filter(|&(x, y)| px(x, y) != WARP3_DESKTOP).count() > 100, "the mini-icon drawn");
        let text_top = MINIMIZED_PAD * 2 + MINIMIZED_ICON;
        let title_row = |c| (0..MINIMIZED_CX).any(|x| (text_top..MINIMIZED_CY).any(|y| px(x, y) == c));
        // The text is anti-aliased: pels other than the highlight's and the desktop's.
        let text = (0..MINIMIZED_CX).flat_map(|x| (text_top..MINIMIZED_CY).map(move |y| (x, y)))
            .filter(|&(x, y)| ![CHROME_TITLE_ACTIVE, WARP3_DESKTOP].contains(&px(x, y))).count();
        assert!(title_row(CHROME_TITLE_ACTIVE) && text > 20, "the title below, on the active colour");
        // Hit-testing: anywhere on the icon is the title bar.
        let (wx, wy) = (ICON_AREA_GAP, ICON_AREA_GAP);
        let hit = |x, y| frame_chrome_hit(wx, wy, MINIMIZED_CX, MINIMIZED_CY, flags, WS_MINIMIZED, x, y, crate::loader::constants::chrome_title_height());
        assert_eq!(hit(wx + MINIMIZED_CX - 5, wy + MINIMIZED_CY - 5), ChromeHit::TitleBar, "where close was");
        assert_eq!(hit(wx + 5, wy), ChromeHit::TitleBar, "the bottom border");
        assert_eq!(hit(wx + MINIMIZED_CX, wy), ChromeHit::None);
        // A normal frame keeps its buttons; without a title bar it has none.
        let close = frame_chrome_hit(0, 0, 200, 100, flags, 0, 200 - CHROME_BTN_MARGIN - 4, 95, crate::loader::constants::chrome_title_height());
        assert_eq!(close, ChromeHit::Close);
        assert_eq!(frame_chrome_hit(0, 0, 200, 100, FCF_SIZEBORDER, 0, 195, 95, crate::loader::constants::chrome_title_height()), ChromeHit::None);
        assert_eq!(frame_chrome_hit(0, 0, 200, 100, flags, WS_MAXIMIZED, 10, 95, crate::loader::constants::chrome_title_height()), ChromeHit::SysMenu);
    }

    /// A sizing border is a raised bevel; a plain border is a uniform outline;
    /// no border flag draws nothing at the frame edge.
    #[test]
    fn frame_chrome_border_styles() {
        let edge = |flags: u32| {
            let buf = chrome_buf(flags, true);
            // top-left outer, bottom-right outer, inner ring (left side, mid-height)
            (buf[10 * 240 + 10], buf[109 * 240 + 209], buf[60 * 240 + 11])
        };
        assert_eq!(edge(FCF_SIZEBORDER), (CHROME_LIGHT_COLOR, CHROME_SHADOW_COLOR, CHROME_FACE_COLOR));
        assert_eq!(edge(FCF_BORDER), (CHROME_SHADOW_COLOR, CHROME_SHADOW_COLOR, CHROME_FACE_COLOR));
        assert_eq!(edge(0), (0x00FF_00FF, 0x00FF_00FF, 0x00FF_00FF));
    }

    #[test]
    fn test_sdl_keycode_to_char_printable() {
        // SDL printable keycodes equal their ASCII value directly
        assert_eq!(sdl_keycode_to_char(Keycode::A), b'a' as u32);
        assert_eq!(sdl_keycode_to_char(Keycode::Space), b' ' as u32);
        assert_eq!(sdl_keycode_to_char(Keycode::_1), b'1' as u32);
    }

    #[test]
    fn test_sdl_keycode_to_char_special_returns_zero() {
        // Non-printable keys (arrows, F-keys) have SDLK_SCANCODE_MASK set
        assert_eq!(sdl_keycode_to_char(Keycode::Up), 0);
        assert_eq!(sdl_keycode_to_char(Keycode::F1), 0);
        assert_eq!(sdl_keycode_to_char(Keycode::Return), b'\r' as u32);
    }

    #[test]
    fn scancode_alpha_keys_are_set1() {
        assert_eq!(sdl_scancode_to_os2(Scancode::A), 0x1E);
        assert_eq!(sdl_scancode_to_os2(Scancode::Z), 0x2C);
        assert_eq!(sdl_scancode_to_os2(Scancode::Q), 0x10);
    }

    #[test]
    fn scancode_function_keys() {
        assert_eq!(sdl_scancode_to_os2(Scancode::F1),  0x3B);
        assert_eq!(sdl_scancode_to_os2(Scancode::F10), 0x44);
        assert_eq!(sdl_scancode_to_os2(Scancode::F11), 0x57);
        assert_eq!(sdl_scancode_to_os2(Scancode::F12), 0x58);
    }

    #[test]
    fn scancode_extended_nav_keys() {
        assert_eq!(sdl_scancode_to_os2(Scancode::Up),       0x48);
        assert_eq!(sdl_scancode_to_os2(Scancode::Down),     0x50);
        assert_eq!(sdl_scancode_to_os2(Scancode::Left),     0x4B);
        assert_eq!(sdl_scancode_to_os2(Scancode::Right),    0x4D);
        assert_eq!(sdl_scancode_to_os2(Scancode::Home),     0x47);
        assert_eq!(sdl_scancode_to_os2(Scancode::End),      0x4F);
        assert_eq!(sdl_scancode_to_os2(Scancode::PageUp),   0x49);
        assert_eq!(sdl_scancode_to_os2(Scancode::PageDown), 0x51);
        assert_eq!(sdl_scancode_to_os2(Scancode::Insert),   0x52);
        assert_eq!(sdl_scancode_to_os2(Scancode::Delete),   0x53);
    }

    #[test]
    fn vk_mapping_for_special_keys() {
        use crate::loader::*;
        assert_eq!(sdl_keycode_to_vk(Keycode::F1),        VK_F1);
        assert_eq!(sdl_keycode_to_vk(Keycode::F12),       VK_F12);
        assert_eq!(sdl_keycode_to_vk(Keycode::Up),        VK_UP);
        assert_eq!(sdl_keycode_to_vk(Keycode::Return),    VK_NEWLINE);
        assert_eq!(sdl_keycode_to_vk(Keycode::KpEnter),   VK_ENTER);
        assert_eq!(sdl_keycode_to_vk(Keycode::Escape),    VK_ESC);
        assert_eq!(sdl_keycode_to_vk(Keycode::Backspace), VK_BACKSPACE);
    }

    /// The shift keys have virtual keys of their own (WinGetKeyState), so
    /// their WM_CHAR carries KC_VIRTUALKEY.
    #[test]
    fn vk_mapping_for_shift_keys() {
        use crate::loader::constants::*;
        for (kc, vk) in [(Keycode::LShift, VK_SHIFT), (Keycode::RShift, VK_SHIFT), (Keycode::LCtrl, VK_CTRL),
                         (Keycode::RCtrl, VK_CTRL), (Keycode::LAlt, VK_ALT), (Keycode::RAlt, VK_ALTGRAF),
                         (Keycode::CapsLock, VK_CAPSLOCK), (Keycode::Pause, VK_PAUSE),
                         (Keycode::PrintScreen, VK_PRINTSCRN)] {
            assert_eq!(sdl_keycode_to_vk(kc), vk, "{kc:?}");
        }
        let (mp1, mp2) = build_wm_char(Some(Keycode::LShift), Some(Scancode::LShift), KeyMod::LSHIFTMOD, false, false);
        assert!(mp1 & KC_VIRTUALKEY != 0);
        assert_eq!(mp2 >> WM_CHAR_VKEY_SHIFT, VK_SHIFT);
        assert_eq!(mp1 >> WM_CHAR_SCANCODE_SHIFT, 0x2A);
    }

    #[test]
    fn vk_mapping_returns_zero_for_printable() {
        assert_eq!(sdl_keycode_to_vk(Keycode::A), 0);
        assert_eq!(sdl_keycode_to_vk(Keycode::_5), 0);
    }

    #[test]
    fn build_wm_char_regular_key() {
        use crate::loader::*;
        // 'A' key down, no modifiers
        let (mp1, mp2) = build_wm_char(
            Some(Keycode::A), Some(Scancode::A),
            KeyMod::NOMOD, false, false,
        );
        let flags = mp1 & 0xFFFF;
        let sc = mp1 >> WM_CHAR_SCANCODE_SHIFT;
        assert_eq!((mp1 >> WM_CHAR_REPEAT_SHIFT) & 0xFF, 1, "repeat count is 1");
        let ch = mp2 & 0xFFFF;
        let vk = mp2 >> 16;
        assert!(flags & KC_CHAR == 0,     "printable characters come from TextInput");
        assert!(flags & KC_SCANCODE != 0, "KC_SCANCODE always set");
        assert!(flags & KC_VIRTUALKEY == 0, "KC_VIRTUALKEY not set for plain char");
        assert_eq!(sc, 0x1E, "scan code for A is 0x1E");
        assert_eq!(ch, 0);
        assert_eq!(vk, 0);
    }

    #[test]
    fn build_wm_char_function_key() {
        use crate::loader::*;
        let (mp1, mp2) = build_wm_char(
            Some(Keycode::F1), Some(Scancode::F1),
            KeyMod::NOMOD, false, false,
        );
        let flags = mp1 & 0xFFFF;
        let sc = mp1 >> WM_CHAR_SCANCODE_SHIFT;
        let vk = mp2 >> 16;
        assert!(flags & KC_VIRTUALKEY != 0, "KC_VIRTUALKEY set for F1");
        assert!(flags & KC_SCANCODE != 0,   "KC_SCANCODE always set");
        assert!(flags & KC_CHAR == 0,       "KC_CHAR not set for F1");
        assert_eq!(sc, 0x3B, "scan code for F1");
        assert_eq!(vk, VK_F1);
    }

    #[test]
    fn every_second_press_of_a_multi_click_is_a_double_click() {
        use sdl3::mouse::MouseButton;
        use crate::loader::*;
        assert_eq!(super::button_down_msg(MouseButton::Left, 1), Some(WM_BUTTON1DOWN));
        assert_eq!(super::button_down_msg(MouseButton::Left, 2), Some(WM_BUTTON1DBLCLK));
        assert_eq!(super::button_down_msg(MouseButton::Left, 3), Some(WM_BUTTON1DOWN));
        assert_eq!(super::button_down_msg(MouseButton::Left, 4), Some(WM_BUTTON1DBLCLK));
        assert_eq!(super::button_down_msg(MouseButton::Right, 2), Some(WM_BUTTON2DBLCLK));
        assert_eq!(super::button_down_msg(MouseButton::Middle, 1), Some(WM_BUTTON3DOWN));
        assert_eq!(super::button_down_msg(MouseButton::X1, 1), None);
    }

    #[test]
    fn mouse_messages_report_the_modifier_keys_in_fsinp() {
        use crate::loader::*;
        assert_eq!(kc_modifiers(KeyMod::NOMOD), 0);
        assert_eq!(kc_modifiers(KeyMod::RSHIFTMOD | KeyMod::LCTRLMOD), KC_SHIFT | KC_CTRL);
        assert_eq!(kc_modifiers(KeyMod::RALTMOD | KeyMod::CAPSMOD), KC_ALT);
        // MSEMSG: codeHitTest (HT_NORMAL = 0) in the low word, fsInp high.
        assert_eq!(mouse_mp2(KC_SHIFT), KC_SHIFT << 16);
        assert_eq!(mouse_mp2(0), 0);
    }

    #[test]
    fn build_wm_char_shift_modifier() {
        use crate::loader::*;
        let (mp1, mp2) = build_wm_char(
            Some(Keycode::A), Some(Scancode::A),
            KeyMod::LSHIFTMOD, false, false,
        );
        let flags = mp1 & 0xFFFF;
        assert!(flags & KC_SHIFT != 0, "KC_SHIFT set when shift held");
        assert_eq!(mp2 & 0xFFFF, 0, "the shifted character comes from TextInput");
    }

    #[test]
    fn build_wm_char_keyup_flag() {
        use crate::loader::*;
        let (mp1, _) = build_wm_char(
            Some(Keycode::A), Some(Scancode::A),
            KeyMod::NOMOD, false, true,
        );
        let flags = mp1 & 0xFFFF;
        assert!(flags & KC_KEYUP != 0, "KC_KEYUP set on key release");
    }

    /// What `build_wm_char` produces is what the built-in edit controls and
    /// `WinTranslateAccel` decode (CHRMSG packing). Printable keys carry no
    /// character on key-down; editing keys and control characters do.
    #[test]
    fn build_wm_char_round_trips_through_the_edit_key_decoder() {
        use crate::loader::pm_edit::{key_from_wm_char, EditKey};
        let key = |kc, sc, km, up| {
            let (mp1, mp2) = build_wm_char(Some(kc), Some(sc), km, false, up);
            key_from_wm_char(mp1, mp2, 437)
        };
        for km in [KeyMod::NOMOD, KeyMod::RSHIFTMOD, KeyMod::CAPSMOD] {
            assert_eq!(key(Keycode::A, Scancode::A, km, false), None);
            assert_eq!(key(Keycode::_1, Scancode::_1, km, false), None);
            assert_eq!(key(Keycode::Space, Scancode::Space, km, false), None);
        }
        assert_eq!(key(Keycode::Backspace, Scancode::Backspace, KeyMod::NOMOD, false), Some((EditKey::Backspace, false)));
        assert_eq!(key(Keycode::Delete, Scancode::Delete, KeyMod::NOMOD, false), Some((EditKey::Delete, false)));
        assert_eq!(key(Keycode::Return, Scancode::Return, KeyMod::NOMOD, false), Some((EditKey::Enter, false)));
        assert_eq!(key(Keycode::Home, Scancode::Home, KeyMod::LSHIFTMOD, false), Some((EditKey::Home, false)));
        assert_eq!(key(Keycode::Left, Scancode::Left, KeyMod::NOMOD, true), Some((EditKey::Left, true)));
        assert_eq!(key(Keycode::Tab, Scancode::Tab, KeyMod::NOMOD, false), None);
        assert_eq!(key(Keycode::C, Scancode::C, KeyMod::LCTRLMOD, false), None);
    }

    #[test]
    fn build_wm_char_keeps_characters_that_text_input_will_not_send() {
        use crate::loader::*;
        let chr = |kc, sc, km| {
            let (mp1, mp2) = build_wm_char(Some(kc), Some(sc), km, false, false);
            ((mp1 & KC_CHAR != 0), mp2 & 0xFFFF)
        };
        // Control characters.
        assert_eq!(chr(Keycode::Return, Scancode::Return, KeyMod::NOMOD), (true, b'\r' as u32));
        assert_eq!(chr(Keycode::Tab, Scancode::Tab, KeyMod::NOMOD), (true, b'\t' as u32));
        assert_eq!(chr(Keycode::Backspace, Scancode::Backspace, KeyMod::NOMOD), (true, 8));
        assert_eq!(chr(Keycode::Escape, Scancode::Escape, KeyMod::NOMOD), (true, 27));
        // Ctrl / Alt chords report the key's character for accelerators.
        assert_eq!(chr(Keycode::C, Scancode::C, KeyMod::LCTRLMOD), (true, b'c' as u32));
        assert_eq!(chr(Keycode::F, Scancode::F, KeyMod::RALTMOD), (true, b'f' as u32));
        // Printable keys, shifted or not, do not.
        assert_eq!(chr(Keycode::C, Scancode::C, KeyMod::NOMOD), (false, 0));
        assert_eq!(chr(Keycode::Slash, Scancode::Slash, KeyMod::LSHIFTMOD), (false, 0));
        assert_eq!(chr(Keycode::Space, Scancode::Space, KeyMod::NOMOD), (false, 0));
    }

    #[test]
    fn build_wm_char_reports_shift_tab_as_backtab() {
        use crate::loader::*;
        let vk = |km| build_wm_char(Some(Keycode::Tab), Some(Scancode::Tab), km, false, false).1 >> WM_CHAR_VKEY_SHIFT;
        assert_eq!(vk(KeyMod::NOMOD), VK_TAB);
        assert_eq!(vk(KeyMod::LSHIFTMOD), VK_BACKTAB);
        assert_eq!(vk(KeyMod::RSHIFTMOD), VK_BACKTAB);
    }

    /// Where a button-1 message at client point `(x, y)` of `frame` goes:
    /// the built-in control under it, else the frame.
    fn route_button1(shared: &Arc<SharedState>, frame: u32, x: i32, y: i32) -> (u32, i32, i32) {
        shared.window_mgr.lock_or_recover().control_under(frame, x, y).unwrap_or((frame, x, y))
    }

    fn pressed_control_release(shared: &Arc<SharedState>, x: i32, y: i32) -> Option<(u32, i32, i32)> {
        shared.window_mgr.lock_or_recover().pressed_control_point(x, y)
    }

    /// A std window with one entry field; returns `(shared, frame, client, entry)`.
    fn routed_window(frame_flags: u32) -> (Arc<SharedState>, u32, u32, u32) {
        let loader = crate::loader::Loader::new_mock();
        let shared = loader.shared.clone();
        let mut wm = shared.window_mgr.lock_or_recover();
        let frame = wm.create_window("App".into(), 0, 0);
        let client = wm.create_window("App".into(), frame, 0);
        wm.frame_to_client.insert(frame, client);
        wm.get_window_mut(frame).unwrap().frame_flags = frame_flags;
        let entry = wm.create_window("WC_ENTRYFIELD".into(), client, 0);
        let w = wm.get_window_mut(entry).unwrap();
        (w.x, w.y, w.cx, w.cy, w.visible) = (10, 200, 200, 25, true);
        drop(wm);
        (shared, frame, client, entry)
    }

    /// A client moved up by a horizontal frame scroll bar: client
    /// coordinates reach its controls, and below the client the bar.
    #[test]
    fn button1_reaches_controls_of_a_moved_client_and_frame_scroll_bars() {
        let (shared, frame, client, entry) = routed_window(0);
        let hbar = {
            let mut wm = shared.window_mgr.lock_or_recover();
            wm.get_window_mut(client).unwrap().y = 18;
            let hbar = wm.create_window("WC_SCROLLBAR".into(), frame, 0);
            let w = wm.get_window_mut(hbar).unwrap();
            (w.x, w.y, w.cx, w.cy, w.visible, w.id) = (0, 2, 200, 16, true, crate::loader::FID_HORZSCROLL);
            hbar
        };
        // Client (15, 210) is surface (15, 228): the entry field.
        assert_eq!(route_button1(&shared, frame, 15, 210), (entry, 5, 10));
        // Client (20, -10) is surface (20, 8): on the bar.
        assert_eq!(route_button1(&shared, frame, 20, -10), (hbar, 20, 6));
        // A hidden bar is not hit.
        shared.window_mgr.lock_or_recover().get_window_mut(hbar).unwrap().visible = false;
        assert_eq!(route_button1(&shared, frame, 20, -10), (frame, 20, -10));
    }

    #[test]
    fn button1_is_routed_to_the_control_under_the_pointer() {
        let (shared, frame, _client, entry) = routed_window(0);
        // On the control: control-relative coordinates.
        assert_eq!(route_button1(&shared, frame, 15, 210), (entry, 5, 10));
        // Off the control: the frame gets it unchanged.
        assert_eq!(route_button1(&shared, frame, 300, 100), (frame, 300, 100));
    }

    #[test]
    fn clicks_on_a_disabled_frame_are_blocked() {
        let (shared, frame, client, entry) = routed_window(0);
        assert!(!super::clicks_blocked(&shared, frame));
        shared.window_mgr.lock_or_recover().get_window_mut(frame).unwrap().style |= crate::loader::WS_DISABLED;
        for h in [frame, client, entry] {
            assert!(super::clicks_blocked(&shared, h), "{h:#x}");
        }
    }

    #[test]
    fn a_held_button_gets_the_release_relative_to_itself() {
        let (shared, frame, _client, entry) = routed_window(FCF_SIZEBORDER);
        assert_eq!(pressed_control_release(&shared, 0, 0), None, "no button held");
        {
            let mut wm = shared.window_mgr.lock_or_recover();
            let f = wm.get_window_mut(frame).unwrap();
            (f.x, f.y) = (100, 50);
            wm.pressed_control = entry;
        }
        // Desktop point → frame (100, 50) → surface (inside the border) → control (10, 200).
        let (x, y) = (100 + CHROME_BORDER_W + 10 + 3, 50 + 200 + 4);
        assert_eq!(pressed_control_release(&shared, x, y), Some((entry, 3, 4)));
        // Far away the position is outside the button, so it is not clicked.
        let (_, bx, by) = pressed_control_release(&shared, 0, 0).unwrap();
        assert!(bx < 0 && by < 0);
    }

    #[test]
    fn button1_accounts_for_the_frame_border() {
        let (shared, frame, _client, entry) = routed_window(FCF_SIZEBORDER);
        // Client coordinates: the control's left edge is at 10, whatever the
        // border (the client lies inside it).
        assert_eq!(route_button1(&shared, frame, 10, 200), (entry, 0, 0));
        assert_eq!(route_button1(&shared, frame, 9, 200), (frame, 9, 200));
        // A desktop point inside the border is client x 0.
        let (x, y) = {
            let mut wm = shared.window_mgr.lock_or_recover();
            let f = wm.get_window_mut(frame).unwrap();
            (f.x, f.y) = (100, 50);
            wm.pointer_local(frame, 100 + CHROME_BORDER_W + 10, 50 + 200)
        };
        assert_eq!((x, y), (10, 200));
        assert_eq!(route_button1(&shared, frame, x, y), (entry, 0, 0));
    }
}

#[cfg(test)]
mod script_tests {
    use super::*;

    /// Round six: the wheel's tilt scrolls sideways, WM_HSCROLL
    /// SB_LINERIGHT / SB_LINELEFT, WHEEL_LINES a notch, after its turn.
    #[test]
    fn the_wheels_tilt_scrolls_sideways() {
        use crate::loader::constants::{SB_LINEDOWN, SB_LINELEFT, SB_LINERIGHT, SB_LINEUP, WM_HSCROLL, WM_VSCROLL};
        let lines = loader_input::WHEEL_LINES as usize;
        assert_eq!(wheel_scrolls(1, 0, lines as u32), vec![(WM_VSCROLL, SB_LINEUP); lines]);
        assert_eq!(wheel_scrolls(-1, 0, lines as u32), vec![(WM_VSCROLL, SB_LINEDOWN); lines]);
        assert_eq!(wheel_scrolls(0, 2, lines as u32), vec![(WM_HSCROLL, SB_LINERIGHT); 2 * lines]);
        assert_eq!(wheel_scrolls(0, -1, lines as u32), vec![(WM_HSCROLL, SB_LINELEFT); lines]);
        let both = wheel_scrolls(1, -1, lines as u32);
        assert_eq!(both.len(), 2 * lines);
        assert_eq!((both[0], both[lines]), ((WM_VSCROLL, SB_LINEUP), (WM_HSCROLL, SB_LINELEFT)), "the turn, then the tilt");
        assert!(wheel_scrolls(0, 0, lines as u32).is_empty());
    }
    use super::gui_script::{Input, Key, Mods};
    use sdl3::mouse::MouseButton;

    #[test]
    fn host_input_is_told_apart_from_window_events() {
        for line in ["0 click 5 6", "0 rclick 5 6", "0 drag 1 2 3 4", "0 key ctrl+a", "0 text hi"] {
            for event in script_events(line) {
                assert!(is_host_input(&event), "{line}: {event:?} is input");
            }
        }
        use sdl3::event::WindowEvent;
        let window = |win_event| Event::Window { timestamp: 0, window_id: 0, win_event };
        assert!(!is_host_input(&Event::Quit { timestamp: 0 }));
        assert!(!is_host_input(&window(WindowEvent::Exposed)));
        assert!(!is_host_input(&window(WindowEvent::Resized(10, 10))));
        assert!(!is_host_input(&Event::ClipboardUpdate { timestamp: 0 }));
    }

    /// The SDL events one script line turns into.
    fn script_events(line: &str) -> Vec<Event> {
        gui_script::parse(line).expect("script line parses").iter()
            .flat_map(|step| step.action.expand(step.at_ms))
            .filter_map(|(_, input)| script_input_to_event(&input))
            .collect()
    }

    /// The `WM_CHAR` parameters `handle_sdl_event` posts for a key event:
    /// `(KC_* flags, scan code, character, virtual key)`.
    fn wm_char(event: &Event) -> (u32, u32, u32, u32) {
        let (mp1, mp2) = match event {
            Event::KeyDown { keycode, scancode, keymod, repeat, .. } =>
                build_wm_char(*keycode, *scancode, *keymod, *repeat, false),
            Event::KeyUp { keycode, scancode, keymod, .. } =>
                build_wm_char(*keycode, *scancode, *keymod, false, true),
            other => panic!("not a key event: {other:?}"),
        };
        // CHRMSG layout: flags in the low word of mp1, scan code in its top
        // byte; character in the low word of mp2, virtual key in the high word.
        (mp1 & 0xFFFF, mp1 >> crate::loader::constants::WM_CHAR_SCANCODE_SHIFT,
         mp2 & 0xFFFF, mp2 >> crate::loader::constants::WM_CHAR_VKEY_SHIFT)
    }

    /// Every key a script can name has an SDL key code and scan code that
    /// agree with each other and that the WM_CHAR tables know.
    #[test]
    fn every_script_key_maps_to_a_consistent_sdl_key() {
        let named = gui_script::KEY_NAMES.iter().map(|&(_, key)| key);
        let function = (1..=gui_script::MAX_FUNCTION_KEY).map(Key::F);
        let printable = (' '..='~').map(|c| gui_script::key_for_char(c).expect("printable").0);
        let modifiers = [Key::Shift, Key::Ctrl, Key::Alt];
        for key in named.chain(function).chain(printable).chain(modifiers) {
            let (keycode, scancode) = script_key_to_sdl(key)
                .unwrap_or_else(|| panic!("{key:?} has no SDL key"));
            let no_mods = sdl3::sys::keycode::SDL_Keymod(KeyMod::NOMOD.bits());
            assert_eq!(Keycode::from_scancode(scancode, no_mods, false), Some(keycode),
                "{key:?}: scan code and key code name different keys");
            assert_ne!(sdl_scancode_to_os2(scancode), 0, "{key:?} has no OS/2 scan code");
            match key {
                Key::Char(c) => assert_eq!(sdl_keycode_to_char(keycode), c as u32, "{key:?}"),
                Key::Shift | Key::Ctrl | Key::Alt => {}
                Key::F(_) | Key::Left | Key::Right | Key::Up | Key::Down | Key::Home | Key::End
                | Key::PageUp | Key::PageDown | Key::Insert =>
                    assert_ne!(sdl_keycode_to_vk(keycode), 0, "{key:?} has no VK_ code"),
                Key::Enter | Key::Tab | Key::Esc | Key::Backspace | Key::Delete | Key::Space => {
                    assert_ne!(sdl_keycode_to_vk(keycode), 0, "{key:?} has no VK_ code");
                    assert_ne!(sdl_keycode_to_char(keycode), 0, "{key:?} has no character");
                }
            }
        }
        // Keys the parser cannot produce are refused rather than guessed.
        for key in [Key::F(0), Key::F(13), Key::Char('A'), Key::Char('!'), Key::Char('é'), Key::Char(' ')] {
            assert_eq!(script_key_to_sdl(key), None, "{key:?}");
        }
    }

    #[test]
    fn script_mods_map_to_left_hand_sdl_modifiers() {
        assert_eq!(script_mods_to_sdl(Mods::default()), KeyMod::NOMOD);
        assert_eq!(script_mods_to_sdl(Mods { shift: true, ctrl: false, alt: false, ..Mods::default() }), KeyMod::LSHIFTMOD);
        assert_eq!(script_mods_to_sdl(Mods { shift: true, ctrl: true, alt: true, ..Mods::default() }),
                   KeyMod::LSHIFTMOD | KeyMod::LCTRLMOD | KeyMod::LALTMOD);
        assert_eq!(script_mods_to_sdl(Mods { caps: true, num: true, ..Mods::default() }),
                   KeyMod::CAPSMOD | KeyMod::NUMMOD, "lock states");
    }

    /// `key esc` / `key enter` reach the application as the WM_CHAR pair a
    /// real key press and release produces.
    #[test]
    fn plain_key_becomes_wm_char_down_and_up() {
        let events = script_events("0 key esc");
        assert_eq!(events.len(), 2);
        let (flags, scan, ch, vk) = wm_char(&events[0]);
        assert_eq!((scan, ch, vk), (0x01, 27, VK_ESC));
        assert_eq!(flags, KC_SCANCODE | KC_VIRTUALKEY | KC_CHAR);
        let (flags, scan, ch, vk) = wm_char(&events[1]);
        assert_eq!((scan, ch, vk), (0x01, 27, VK_ESC));
        assert_eq!(flags, KC_SCANCODE | KC_VIRTUALKEY | KC_CHAR | KC_KEYUP);

        let (_, scan, ch, vk) = wm_char(&script_events("0 key enter")[0]);
        assert_eq!((scan, ch, vk), (0x1C, b'\r' as u32, VK_NEWLINE));
        // A printable key carries no character on its key press: the character
        // arrives separately through SDL text input (see the `text` action).
        let (flags, _, ch, vk) = wm_char(&script_events("0 key a")[0]);
        assert_eq!((flags, ch, vk), (KC_SCANCODE, 0, 0));
    }

    /// `key alt+f4`: Alt goes down first and up last, and F4 carries KC_ALT.
    #[test]
    fn modified_key_holds_the_modifier_around_the_key() {
        let events = script_events("0 key alt+f4");
        let keys: Vec<(bool, Option<Keycode>, KeyMod)> = events.iter().map(|e| match e {
            Event::KeyDown { keycode, keymod, .. } => (true, *keycode, *keymod),
            Event::KeyUp { keycode, keymod, .. } => (false, *keycode, *keymod),
            other => panic!("unexpected {other:?}"),
        }).collect();
        assert_eq!(keys, vec![
            (true, Some(Keycode::LAlt), KeyMod::LALTMOD),
            (true, Some(Keycode::F4), KeyMod::LALTMOD),
            (false, Some(Keycode::F4), KeyMod::LALTMOD),
            (false, Some(Keycode::LAlt), KeyMod::NOMOD),
        ]);
        let (flags, scan, ch, vk) = wm_char(&events[1]);
        assert_eq!((scan, ch, vk), (0x3E, 0, VK_F4));
        assert_eq!(flags, KC_SCANCODE | KC_VIRTUALKEY | KC_ALT);
        assert_eq!(wm_char(&events[2]).0, KC_SCANCODE | KC_VIRTUALKEY | KC_ALT | KC_KEYUP);

        let (flags, _, _, vk) = wm_char(&script_events("0 key shift+tab")[1]);
        assert_eq!(vk, VK_BACKTAB, "PM reports Shift+Tab as VK_BACKTAB");
        assert_ne!(flags & KC_SHIFT, 0);
        let (flags, _, ch, _) = wm_char(&script_events("0 key ctrl+c")[1]);
        assert_eq!(ch, b'c' as u32);
        assert_ne!(flags & KC_CTRL, 0);
    }

    /// `text` produces what a keyboard does: key down, the typed text, key
    /// up for ASCII; committed text alone for anything else.
    #[test]
    fn text_becomes_keystrokes_and_text_input_events() {
        let events = script_events("0 text aé日");
        assert_eq!(events.len(), 5);
        assert!(matches!(&events[0], Event::KeyDown { keycode: Some(k), scancode: Some(Scancode::A),
            keymod, repeat: false, .. } if *k == Keycode::A && *keymod == KeyMod::NOMOD));
        assert!(matches!(&events[1], Event::TextInput { text, .. } if text == "a"));
        assert!(matches!(&events[2], Event::KeyUp { keycode: Some(k), .. } if *k == Keycode::A));
        assert!(matches!(&events[3], Event::TextInput { text, .. } if text == "é"));
        assert!(matches!(&events[4], Event::TextInput { text, .. } if text == "日"));

        // A shifted character presses Shift around the key that carries it.
        let events = script_events("0 text ?");
        assert_eq!(events.len(), 5);
        assert!(matches!(&events[0], Event::KeyDown { keycode: Some(k), .. } if *k == Keycode::LShift));
        assert!(matches!(&events[1], Event::KeyDown { scancode: Some(Scancode::Slash), keymod, .. }
            if *keymod == KeyMod::LSHIFTMOD));
        assert!(matches!(&events[2], Event::TextInput { text, .. } if text == "?"));
        assert!(matches!(&events[4], Event::KeyUp { keycode: Some(k), keymod, .. }
            if *k == Keycode::LShift && *keymod == KeyMod::NOMOD));
    }

    /// `drag` is a left press, one motion event per step with the button
    /// held, and a release: the sequence `DragState`/`ResizeState` consume.
    #[test]
    fn drag_becomes_press_motions_and_release() {
        let events = script_events("0 drag 100 40 300 240");
        assert_eq!(events.len(), gui_script::DRAG_MOVES as usize + 2);
        assert!(matches!(events[0],
            Event::MouseButtonDown { mouse_btn: MouseButton::Left, x: 100.0, y: 40.0, .. }));
        let mut last = (100.0, 40.0);
        for event in &events[1..events.len() - 1] {
            let Event::MouseMotion { mousestate, x, y, xrel, yrel, .. } = event else {
                panic!("expected motion, got {event:?}");
            };
            assert!(mousestate.left() && !mousestate.right(), "left button held while dragging");
            assert_eq!((last.0 + xrel, last.1 + yrel), (*x, *y), "relative motion matches position");
            assert!(*x > last.0 && *y > last.1, "motions advance towards the target");
            last = (*x, *y);
        }
        assert_eq!(last, (300.0, 240.0), "the last motion reaches the target");
        assert!(matches!(events[events.len() - 1],
            Event::MouseButtonUp { mouse_btn: MouseButton::Left, x: 300.0, y: 240.0, .. }));
    }

    #[test]
    fn clicks_use_the_scripted_button_and_dump_is_not_an_event() {
        let events = script_events("0 rclick 7 9");
        assert!(matches!(events[..], [
            Event::MouseButtonDown { mouse_btn: MouseButton::Right, clicks: 1, x: 7.0, y: 9.0, .. },
            Event::MouseButtonUp { mouse_btn: MouseButton::Right, clicks: 1, x: 7.0, y: 9.0, .. },
        ]));
        let events = script_events("0 click 7 9");
        assert!(matches!(events[..], [
            Event::MouseButtonDown { mouse_btn: MouseButton::Left, .. },
            Event::MouseButtonUp { mouse_btn: MouseButton::Left, .. },
        ]));
        assert!(matches!(script_events("0 quit")[..], [Event::Quit { .. }]));
        assert!(script_input_to_event(&Input::Dump("x.ppm".into(), None)).is_none());
        assert!(script_events("0 dump x.ppm").is_empty());
    }
}

#[cfg(test)]
mod compositor_tests {
    use super::*;
    use crate::loader::constants::MENU_DROPDOWN_W;
    /// What closes a pull-down below its rows: the pad and the bottom edge.
    const PULLDOWN_CLOSE: i32 = crate::gui::popup_menu::MENU_BOTTOM_PAD + 1;

    /// A window's picture, whole, is what is drawn without an effect, pel
    /// for pel, wherever the frame lies on the grid of a fractional scale
    /// (review of round fifty-three b).
    #[test]
    fn a_whole_window_from_its_picture_is_the_window() {
        use crate::gui::effects::Pose;
        let flags = FCF_TITLEBAR | crate::loader::constants::FCF_SIZEBORDER;
        let title_h = crate::loader::constants::chrome_title_height();
        for dp in [1.0, 1.25, 1.5, 2.0] {
            for x in 0..4 {
                let (cx, cy) = (61 + x, 52);
                let p = place_frame(1, x + 3, x, cx, cy, (flags, 0), (title_h, None), None, (64, 64), 70);
                let mut fb = Surface::new(p.client.width() as u32, p.client.height() as u32);
                for (i, pel) in fb.buffer.iter_mut().enumerate() { *pel = (i as u32).wrapping_mul(0x9E_3779) & 0xFF_FFFF; }
                let mut chrome = ChromeCache::new();
                chrome.sync("Title", cx, flags, 0, true, None, cx);
                chrome.render();
                let (w, h) = ((80.0 * dp) as usize, (70.0 * dp) as usize);
                let (mut plain, mut posed) = (vec![0x55_5555u32; w * h], vec![0x55_5555u32; w * h]);
                let clip = Rect::at(0, 0, 80, 70);
                if dp == 1.0 {
                    draw_placed_frame(&mut plain, w, &p, &fb, &chrome, clip, false);
                } else {
                    draw_placed_frame_at_scale(&mut plain, w, dp, (0, 0), &p, &mut fb, &chrome, None, clip, false);
                }
                let surface: SharedSurface = Arc::new(std::sync::Mutex::new(fb));
                let picture = compositor::SceneFrame { placement: &p, surface: &surface, chrome: &chrome, cursor: None, shadow: false, animated: true, state: State::Normal, pose: None }
                    .picture(dp);
                compositor::Posed { picture: &picture, frame: p.frame, pose: Pose::WHOLE, shadow: false }.draw(&mut posed, w, dp, clip);
                assert!(plain == posed, "at {x}, scale {dp}");
                assert!(plain.iter().any(|&v| v != 0x55_5555));
            }
        }
    }

    #[test]
    fn a_frame_in_place_damages_only_its_changes_and_cursor() {
        use crate::gui::cursor::{CursorKind, CursorMark};
        let bare = place_frame(7, 0, 0, 50, 40, (0, 0), (crate::loader::constants::chrome_title_height(), None), None, (50, 40), 40);
        let (dx, dy) = (bare.client.x0, bare.client.y0);
        // A change, a cursor cell (PM rows 30..32 of 40: screen rows 8..10)
        // and a change reaching past the client, cut to it.
        let cursor = CursorMark { rect: (5, 30, 6, 32), clip: (0, 0, 50, 40), kind: CursorKind::Solid };
        let got = super::changed_on_desktop(&bare, vec![Rect::at(2, 3, 4, 5), Rect::at(45, 35, 20, 20)], [Some(&cursor), None], 40);
        assert_eq!(got, vec![Rect::at(2 + dx, 3 + dy, 4, 5), Rect::new(45 + dx, 35 + dy, 50, 40).intersect(&bare.client),
                             Rect::at(5 + dx, 8 + dy, 1, 2)]);
        assert!(super::changed_on_desktop(&bare, vec![], [None, None], 40).is_empty(), "nothing changed, nothing damaged");
    }

    #[test]
    fn place_frame_lays_out_chrome_and_client() {
        let flags = FCF_TITLEBAR | FCF_SIZEBORDER;
        // 200×150 frame at OS/2 (10, 20) on a 600-px-tall desktop: top = 430.
        // The client reaches the frame's bottom edge (the bottom border is
        // drawn over it), so a covering frame buffer is 150 - title - menu tall.
        let fb_h = (150 - chrome_title_height() - crate::loader::constants::menu_bar_height() as i32) as u32;
        let p = place_frame(7, 10, 20, 200, 150, (flags, 0), (crate::loader::constants::chrome_title_height(), Some(i32::from(crate::loader::constants::menu_bar_height()))), Some((30, 120, 48)), (196, fb_h), 600);
        let mh = crate::loader::constants::menu_bar_height() as i32;
        assert_eq!(p.frame, Rect::at(10, 430, 200, 150));
        assert_eq!(p.title, Rect::at(10, 430, 200, chrome_title_height()));
        assert_eq!(p.menu_bar, Rect::at(12, 450, 196, mh));
        assert_eq!(p.client, Rect::new(12, 450 + mh, 208, 580));
        assert_eq!(p.pulldown, Rect::at(42, 450 + mh, MENU_DROPDOWN_W, 48));
        assert_eq!(p.extent(), p.frame.union(&p.pulldown));
        assert!(p.opaque, "a frame buffer the size of the client covers it");

        let small = place_frame(7, 10, 20, 200, 150, (flags, 0), (crate::loader::constants::chrome_title_height(), Some(i32::from(crate::loader::constants::menu_bar_height()))), None, (100, fb_h), 600);
        assert!(!small.opaque, "a narrower frame buffer leaves desktop showing");
        assert!(small.pulldown.is_empty());
        assert_eq!(small.extent(), small.frame);

        let bare = place_frame(7, 0, 0, 50, 40, (0, 0), (crate::loader::constants::chrome_title_height(), None), None, (50, 40), 40);
        assert!(bare.title.is_empty() && bare.menu_bar.is_empty());
        assert_eq!(bare.client, Rect::at(0, 0, 50, 40));
    }

    fn items() -> Vec<MenuItem> {
        let child = MenuItem { id: 11, style: 0, attr: 0, text: "~Open".into(), children: vec![], image: None, row_h: 0, col_w: 0, handle: 0 };
        vec![MenuItem { id: 1, style: 0, attr: 0, text: "~File".into(), children: vec![child.clone(), child], image: None, row_h: 0, col_w: 0, handle: 0 }]
    }

    #[test]
    fn chrome_cache_reports_only_real_changes() {
        let mut c = ChromeCache::new();
        let items = items();
        assert!(c.sync("App", 200, FCF_TITLEBAR, 0, true, Some((&items, 0, [0; menubar::MAX_CASCADE_DEPTH])), 196), "first sync renders");
        c.render();
        assert!(!c.sync("App", 200, FCF_TITLEBAR, 0, true, Some((&items, 0, [0; menubar::MAX_CASCADE_DEPTH])), 196), "unchanged");
        for changed in [
            c.sync("App 2", 200, FCF_TITLEBAR, 0, true, Some((&items, 0, [0; menubar::MAX_CASCADE_DEPTH])), 196),
            c.sync("App 2", 220, FCF_TITLEBAR, 0, true, Some((&items, 0, [0; menubar::MAX_CASCADE_DEPTH])), 216),
            c.sync("App 2", 220, FCF_TITLEBAR, 0, false, Some((&items, 0, [0; menubar::MAX_CASCADE_DEPTH])), 216),
            c.sync("App 2", 220, FCF_TITLEBAR, 0, false, Some((&items, 1, [0; menubar::MAX_CASCADE_DEPTH])), 216),
            c.sync("App 2", 220, FCF_TITLEBAR, 0, false, None, 216),
        ] {
            assert!(changed);
            c.render();
        }
        assert!(!c.sync("App 2", 220, FCF_TITLEBAR, 0, false, None, 216));
    }

    /// The title and menus are drawn in the CJK face of the frame's queue
    /// codepage: changing it re-renders the chrome with other glyphs (直 and
    /// 骨 have different forms in Japanese and Simplified Chinese).
    /// A frame's presentation parameters replace the system colours they
    /// name and keep the rest.
    #[test]
    fn presentation_parameters_override_the_chrome_colours() {
        let p = crate::loader::ChromePresColors { active: Some(0x00_C000), menu_bg: Some(0x00_00C0), ..Default::default() };
        let d = ChromeColors::default();
        let c = d.with_pres(&p);
        assert_eq!((c.active, c.inactive, c.menu.bg, c.menu.text), (0x00_C000, d.inactive, 0x00_00C0, d.menu.text));
        assert_eq!(d.with_pres(&Default::default()), d);
    }

    #[test]
    fn chrome_cache_follows_the_cjk_face() {
        let mut c = ChromeCache::new();
        let items = vec![MenuItem { id: 1, style: 0, attr: 0, text: "直骨".into(), children: vec![], image: None, row_h: 0, col_w: 0, handle: 0 }];
        assert!(!c.set_cjk(CjkRegion::Auto), "unchanged");
        c.set_cjk(CjkRegion::Japanese);
        c.sync("直骨", 200, FCF_TITLEBAR, 0, true, Some((&items, 0, [0; menubar::MAX_CASCADE_DEPTH])), 196);
        c.render();
        let (title, bar) = (c.title_px.clone(), c.menu.as_ref().unwrap().bar_px.clone());
        assert!(c.set_cjk(CjkRegion::SimplifiedChinese), "a new face");
        assert!(!c.sync("直骨", 200, FCF_TITLEBAR, 0, true, Some((&items, 0, [0; menubar::MAX_CASCADE_DEPTH])), 196) || c.stale);
        c.render();
        assert_ne!(c.title_px, title, "title redrawn in the Chinese face");
        assert_ne!(c.menu.as_ref().unwrap().bar_px, bar, "menu bar redrawn in the Chinese face");
    }

    /// WinSetSysColors: the title bar follows the system colour table.
    #[test]
    fn chrome_cache_follows_the_system_title_colours() {
        use crate::loader::constants::{SYSCLR_ACTIVETITLE, SYSCLR_INACTIVETITLE};
        use crate::loader::pm_syscolor::SysColorTable;
        let table = SysColorTable::default();
        assert_eq!(ChromeColors::of(&table), ChromeColors::default(), "defaults match the drawing");
        let mut c = ChromeCache::new();
        c.sync("App", 200, FCF_TITLEBAR, 0, true, None, 196);
        assert!(!c.set_colors(ChromeColors::of(&table)), "unchanged");
        c.render();
        assert_eq!(c.title_px[200 * 5 + 100], CHROME_TITLE_ACTIVE);
        table.set(SYSCLR_ACTIVETITLE, 0x00_80_00_00);
        table.set(SYSCLR_INACTIVETITLE, 0x00_00_80_00);
        assert!(c.set_colors(ChromeColors::of(&table)), "changed: redraw");
        c.render();
        assert_eq!(c.title_px[200 * 5 + 100], 0x00_80_00_00, "active title in the new colour");
        c.sync("App", 200, FCF_TITLEBAR, 0, false, None, 196);
        c.render();
        assert_eq!(c.title_px[200 * 5 + 100], 0x00_00_80_00, "inactive title in the new colour");
        // The menu bar follows SYSCLR_MENU.
        let items = items();
        c.sync("App", 200, FCF_TITLEBAR, 0, false, Some((&items, 0, [0; menubar::MAX_CASCADE_DEPTH])), 196);
        c.render();
        assert_eq!(c.menu.as_ref().unwrap().bar_px[150], MENU_BG_COLOR);
        table.set(crate::loader::constants::SYSCLR_MENU, 0x00_12_34_56);
        assert!(c.set_colors(ChromeColors::of(&table)), "a new menu colour: redraw");
        c.render();
        assert_eq!(c.menu.as_ref().unwrap().bar_px[150], 0x00_12_34_56, "the menu bar in SYSCLR_MENU");
    }

    #[test]
    fn chrome_cache_renders_title_menu_and_open_pulldown() {
        let mut c = ChromeCache::new();
        let items = items();
        c.sync("App", 200, FCF_TITLEBAR, 0, true, Some((&items, 1, [0; menubar::MAX_CASCADE_DEPTH])), 196);
        c.render();
        assert_eq!(c.title_px.len(), 200 * chrome_title_height() as usize);
        assert_eq!(c.title_px[200 * 5 + 100], CHROME_TITLE_ACTIVE, "title bar background");
        let m = c.menu.as_ref().unwrap();
        assert_eq!(m.bar_px.len(), 196 * crate::loader::constants::menu_bar_height() as usize);
        let pd = m.pulldown.as_ref().expect("item 1 is open");
        assert_eq!((pd.dx, pd.h), (MENU_BAR_ITEM_INSET, 2 * MENU_DROPDOWN_ITEM_H + PULLDOWN_CLOSE));
        assert_eq!(pd.pixels.len(), (MENU_DROPDOWN_W * pd.h) as usize);
        // Closing the menu drops the pull-down.
        c.sync("App", 200, FCF_TITLEBAR, 0, true, Some((&items, 0, [0; menubar::MAX_CASCADE_DEPTH])), 196);
        c.render();
        assert!(c.menu.as_ref().unwrap().pulldown.is_none());
    }

    #[test]
    fn chrome_cache_pixmaps_are_bounded_whatever_the_frame_and_menu_size() {
        // Code review 2026-12-04: the title, menu-bar and pull-down pixmaps
        // grew with the guest's frame width and menu (100 000 rows of an
        // owner-measured height asked for gigabytes, and the row tops
        // overflowed); each side is now at most `MAX_CHROME_DIM`.
        let mut items = items();
        let child = items[0].children[0].clone();
        items[0].children = vec![child; 100_000];
        for row_h in [MENU_DROPDOWN_ITEM_H, i32::MAX] {
            items[0].row_h = row_h;
            let mut c = ChromeCache::new();
            c.sync("App", i32::MAX, FCF_TITLEBAR, 0, true, Some((&items, 1, [0; menubar::MAX_CASCADE_DEPTH])), i32::MAX - 8);
            c.render();
            assert_eq!(c.title_px.len(), MAX_CHROME_DIM as usize * chrome_title_height() as usize);
            let m = c.menu.as_ref().unwrap();
            assert_eq!(m.bar_px.len(), MAX_CHROME_DIM as usize * crate::loader::constants::menu_bar_height() as usize);
            let pd = m.pulldown.as_ref().expect("item 1 is open");
            assert_eq!(pd.h, MAX_CHROME_DIM);
            assert_eq!(pd.pixels.len(), (MENU_DROPDOWN_W * MAX_CHROME_DIM) as usize);
        }
        // A frame of normal size keeps its natural chrome.
        let mut c = ChromeCache::new();
        c.sync("App", 200, FCF_TITLEBAR, 0, true, None, 196);
        c.render();
        assert_eq!(c.title_px.len(), 200 * chrome_title_height() as usize);
    }

    /// A pull-down row with a submenu: its cascade is rendered beside the
    /// pull-down, at its row, inside the frame.
    #[test]
    fn chrome_cache_renders_an_open_cascade_beside_its_row() {
        let mut items = items();
        let leaf = |id| MenuItem { id, style: crate::loader::constants::MIS_TEXT, attr: 0, text: "Leaf".into(), children: vec![], image: None, row_h: 0, col_w: 0, handle: 0 };
        let row = items[0].children.len() - 1;
        items[0].children[row].style |= crate::loader::constants::MIS_SUBMENU;
        items[0].children[row].children = vec![leaf(901), leaf(902), leaf(903)];
        // A second level under its row 1.
        items[0].children[row].children[1].style |= crate::loader::constants::MIS_SUBMENU;
        items[0].children[row].children[1].children = vec![leaf(911), leaf(912)];
        let mut c = ChromeCache::new();
        let mut open = [0; menubar::MAX_CASCADE_DEPTH];
        open[0] = menubar::Cascade { row, hilite: Some(1) }.encode();
        open[1] = menubar::Cascade { row: 1, hilite: None }.encode();
        assert!(c.sync("App", 400, FCF_TITLEBAR, 0, true, Some((&items, 1, open)), 396));
        c.render();
        let m = c.menu.as_ref().unwrap();
        assert_eq!(m.cascade_pd.iter().map(|(r, cd)| (*r, cd.h)).collect::<Vec<_>>(),
                   vec![(row, 3 * MENU_DROPDOWN_ITEM_H + PULLDOWN_CLOSE), (1, 2 * MENU_DROPDOWN_ITEM_H + PULLDOWN_CLOSE)],
                   "both levels drawn");
        let p = place_frame(1, 0, 0, 400, 300, (FCF_TITLEBAR, 0), (crate::loader::constants::chrome_title_height(), Some(i32::from(crate::loader::constants::menu_bar_height()))), Some((m.pulldown.as_ref().unwrap().dx, m.pulldown.as_ref().unwrap().w, m.pulldown.as_ref().unwrap().h)), (400, 300), 300);
        let r = cascade_rects(&p, c.menu.as_ref());
        assert_eq!((r[0].x0, r[0].y0), (p.pulldown.x0 + MENU_DROPDOWN_W - menubar::CASCADE_OVERLAP,
                                        p.pulldown.y0 + row as i32 * MENU_DROPDOWN_ITEM_H));
        assert_eq!((r[1].x0, r[1].y0), (r[0].x0 + MENU_DROPDOWN_W - menubar::CASCADE_OVERLAP,
                                        r[0].y0 + MENU_DROPDOWN_ITEM_H), "the second beside the first's row 1");
        assert!(p.frame.contains(&r[0]) && p.frame.contains(&r[1]), "inside the frame");
        assert!(r[2].is_empty());
        assert!(!c.sync("App", 400, FCF_TITLEBAR, 0, true, Some((&items, 1, open)), 396), "unchanged");
        assert!(c.sync("App", 400, FCF_TITLEBAR, 0, true, Some((&items, 1, [0; menubar::MAX_CASCADE_DEPTH])), 396), "closing it is a change");
        c.render();
        assert!(c.menu.as_ref().unwrap().cascade_pd.is_empty());
    }

    #[test]
    fn dirty_windows_map_to_the_frame_that_draws_them() {
        let mut wm = WindowManager::new();
        let frame = wm.create_window("Frame".into(), 0, 0);
        let client = wm.create_window("Client".into(), frame, 0);
        wm.frame_to_client.insert(frame, client);
        let button = wm.create_window("WC_BUTTON".into(), client, 0);
        let loose = wm.create_window("Object".into(), 0, 0);
        wm.z_order.push(frame);
        assert_eq!(owning_frame(&wm, frame), Some(frame));
        assert_eq!(owning_frame(&wm, client), Some(frame));
        assert_eq!(owning_frame(&wm, button), Some(frame));
        assert_eq!(owning_frame(&wm, loose), None, "not drawn by the compositor");
        assert_eq!(owning_frame(&wm, 0xDEAD), None, "unknown window");
    }

    #[test]
    fn a_pulldown_rows_accelerator_follows_its_tab() {
        assert_eq!(pulldown_text("~New\tCtrl+N"), ("~New", "Ctrl+N"));
        assert_eq!(pulldown_text("Save ~as..."), ("Save ~as...", ""));
        assert_eq!(pulldown_text("a\tb\tc"), ("a", "b\tc"));
    }

    #[test]
    fn placed_frame_is_drawn_only_inside_the_clip() {
        let (dw, dh) = (64usize, 48usize);
        let mut buf = vec![desktop_bg(); dw * dh];
        let mut fb = Surface::new(40, 20);
        fb.buffer.fill(0x00_1234);
        let mut chrome = ChromeCache::new();
        chrome.sync("T", 44, FCF_TITLEBAR | crate::loader::constants::FCF_BORDER, 0, true, None, 40);
        chrome.render();
        let p = place_frame(1, 4, 4, 44, 42, (FCF_TITLEBAR | crate::loader::constants::FCF_BORDER, 0), (crate::loader::constants::chrome_title_height(), None), None, (40, 20), dh as i32);
        let clip = Rect::new(0, 0, 30, 30);
        draw_placed_frame(&mut buf, dw, &p, &fb, &chrome, clip, false);
        let px = |x: usize, y: usize| buf[y * dw + x];
        // Frame top is 48 - 4 - 42 = 2; (22, 5) is title bar right of the text.
        assert_eq!(px(22, 5), CHROME_TITLE_ACTIVE, "title bar inside the clip");
        assert_eq!(px(10, 25), 0x00_1234, "client inside the clip");
        assert_eq!(px(40, 25), desktop_bg(), "client outside the clip is untouched");
        assert_eq!(px(10, 35), desktop_bg(), "below the clip is untouched");
    }
}
