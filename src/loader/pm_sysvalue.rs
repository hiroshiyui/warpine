// SPDX-License-Identifier: GPL-3.0-or-later
//! System values: `WinQuerySysValue` and `WinSetSysValue`, their defaults,
//! and the pointer settings the user saved.

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::pm_types::WindowManager;
use super::ApiResult;

/// A key or mouse message and the keys held with it: `VK_*` or `WM_*` in the
/// low word, `KC_*` in the high one; 0: none.
const ASSIGNMENT: std::ops::RangeInclusive<i32> = 0..=0x00FF_FFFF;
/// Milliseconds, up to a minute.
const DELAY: std::ops::RangeInclusive<i32> = 0..=60_000;
/// Pels, up to a large screen.
const PELS: std::ops::RangeInclusive<i32> = 0..=4096;
/// Hertz, as far as `DosBeep` goes.
const HERTZ: std::ops::RangeInclusive<i32> = 0..=0x7FFF;

/// The system values `WinSetSysValue` keeps besides the rates (those its
/// page marks with an asterisk), with the values it accepts.
///
/// What they do: `SV_MENUROLLDOWNDELAY` delays a cascade under the resting
/// pointer (pm_menubar.rs), `SV_ALARM` lets `WinAlarm` sound, the double
/// click's values and `SV_SWAPBUTTON` judge presses (`gui/clicks.rs`), those
/// of chords and motions and the mouse assignments make the messages of
/// `gui/gestures.rs`, the keyboard assignments those of [`asked_by_key`].
/// The others are only kept for `WinQuerySysValue`.
///
/// TODO(unverified): the ranges are Warpine's own; the PM Reference names
/// the values, not their limits. `SV_CXSIZEBORDER` and `SV_CYSIZEBORDER`
/// have an asterisk too and are not here: a frame's border is as broad as
/// Warpine draws it.
pub(super) const SETTABLE_SYS_VALUES: [(i32, std::ops::RangeInclusive<i32>); 48] = [
    (SV_SWAPBUTTON, 0..=1),
    (SV_DBLCLKTIME, 1..=60_000),
    (SV_CXDBLCLK, PELS),
    (SV_CYDBLCLK, PELS),
    (SV_ALARM, 0..=1),
    (SV_INSERTMODE, 0..=1),
    (SV_MENUROLLDOWNDELAY, DELAY),
    (SV_MENUROLLUPDELAY, DELAY),
    (SV_ANIMATION, 0..=1),
    (SV_WARNINGFREQ, HERTZ), (SV_NOTEFREQ, HERTZ), (SV_ERRORFREQ, HERTZ),
    (SV_WARNINGDURATION, DELAY), (SV_NOTEDURATION, DELAY), (SV_ERRORDURATION, DELAY),
    (SV_EXTRAKEYBEEP, 0..=1),
    (SV_SETLIGHTS, 0..=1),
    (SV_ALTMNEMONIC, 0..=1),
    (SV_TASKLISTMOUSEACCESS, 0..=i32::MAX),
    (SV_CXICONTEXTWIDTH, 0..=255),
    (SV_CICONTEXTLINES, 0..=255),
    (SV_CHORDTIME, DELAY),
    (SV_CXCHORD, PELS), (SV_CYCHORD, PELS),
    (SV_CXMOTIONSTART, PELS), (SV_CYMOTIONSTART, PELS),
    (SV_BEGINDRAG, ASSIGNMENT), (SV_ENDDRAG, ASSIGNMENT),
    (SV_SINGLESELECT, ASSIGNMENT), (SV_OPEN, ASSIGNMENT),
    (SV_CONTEXTMENU, ASSIGNMENT), (SV_CONTEXTHELP, ASSIGNMENT),
    (SV_TEXTEDIT, ASSIGNMENT),
    (SV_BEGINSELECT, ASSIGNMENT), (SV_ENDSELECT, ASSIGNMENT),
    (SV_BEGINDRAGKB, ASSIGNMENT), (SV_ENDDRAGKB, ASSIGNMENT),
    (SV_SELECTKB, ASSIGNMENT), (SV_OPENKB, ASSIGNMENT),
    (SV_CONTEXTMENUKB, ASSIGNMENT), (SV_CONTEXTHELPKB, ASSIGNMENT),
    (SV_TEXTEDITKB, ASSIGNMENT),
    (SV_BEGINSELECTKB, ASSIGNMENT), (SV_ENDSELECTKB, ASSIGNMENT),
    (SV_MONOICONS, 0..=1),
    (SV_KBDALTERED, 0..=0xFFFF),
    (SV_PRINTSCREEN, 0..=1),
    (SV_LOCKSTARTINPUT, 0..=1),
];

/// What a key asks for by a keyboard assignment: the system value that
/// names the key, and the message then posted to the focus window with
/// `fPointer` FALSE.
const KEY_ACTIONS: [(i32, u32); 8] = [
    (SV_CONTEXTMENUKB, super::pm_input::WM_CONTEXTMENU),
    (SV_BEGINDRAGKB, super::pm_drag::WM_BEGINDRAG),
    (SV_ENDDRAGKB, super::pm_drag::WM_ENDDRAG),
    (SV_SELECTKB, WM_SINGLESELECT),
    (SV_OPENKB, WM_OPEN),
    (SV_TEXTEDITKB, WM_TEXTEDIT),
    (SV_BEGINSELECTKB, WM_BEGINSELECT),
    (SV_ENDSELECTKB, WM_ENDSELECT),
];

/// The user profile's saved pointer settings (ADR-0204 addendum
/// 2026-12-18, Warpine's own): application and key, two LONGs, whether the
/// buttons are swapped and the double-click time in milliseconds, as
/// System Setup's Pointer page writes them (`apps/common/pointer.h`).
pub const SAVED_POINTER_APP: &[u8] = b"WrpPM:Pointer";

pub const SAVED_POINTER_KEY: &[u8] = b"Values";

/// A saved record's system values: `SV_SWAPBUTTON` and `SV_DBLCLKTIME`,
/// each only within the range `WinSetSysValue` accepts; none from a
/// record of another size.
pub fn saved_pointer(record: &[u8]) -> Vec<(i32, i32)> {
    let Ok(record) = <[u8; 8]>::try_from(record) else { return Vec::new() };
    let value = |at: usize| i32::from_le_bytes([record[at], record[at + 1], record[at + 2], record[at + 3]]);
    [(SV_SWAPBUTTON, value(0)), (SV_DBLCLKTIME, value(4))].into_iter()
        .filter(|&(index, v)| SETTABLE_SYS_VALUES.iter().any(|&(i, ref r)| i == index && r.contains(&v)))
        .collect()
}

/// Initial `SV_DBLCLKTIME` (ms) and `SV_CXDBLCLK` / `SV_CYDBLCLK` (pels):
/// SDL's defaults, which decide the host's double clicks (TODO(unverified):
/// PM's defaults are not public).
const DEFAULT_DBLCLK_MS: i32 = 500;

/// Side of the icons of the display (`SV_CXICON` / `SV_CYICON`).
const ICON_SIDE: i32 = 32;

/// Mouse buttons reported (`SV_CMOUSEBUTTONS`): SDL's left, right, middle.
const MOUSE_BUTTONS: i32 = 3;

/// The last index `<pmwin.h>` names.
const LAST_SYS_VALUE: i32 = SV_LOCKSTARTINPUT;

/// How soon after one another two buttons make a chord, milliseconds
/// (TODO(unverified): PM's default is not public).
const DEFAULT_CHORD_MS: i32 = 200;

/// The characters of a line, and the lines, of a minimized window's icon
/// text (TODO(unverified): Warpine's own; it shows a title bar instead).
const ICON_TEXT_WIDTH: i32 = 20;
const ICON_TEXT_LINES: i32 = 2;

/// The sounds of the alarms a program makes itself from the system values:
/// hertz and milliseconds (TODO(unverified): Warpine's own; `WinAlarm`
/// plays recorded sounds, ADR-0141, and these change nothing there).
const ALARM_MS: i32 = 100;
const WARNING_HZ: i32 = 880;
const NOTE_HZ: i32 = 1760;
const ERROR_HZ: i32 = 440;

/// Whether `index` is one of the system values `<pmwin.h>` names, or one of
/// the numbers it leaves free between them.
pub(super) fn is_sys_value(index: i32) -> bool { (0..=LAST_SYS_VALUE).contains(&index) }

/// WinQuerySysValue: the system value `index` (`SV_*`), describing the
/// desktop and the chrome Warpine draws; 0 for values it does not keep.
pub(crate) fn sys_value(index: i32) -> i32 {
    let (dw, dh) = desktop_size();
    match index {
        SV_DBLCLKTIME => DEFAULT_DBLCLK_MS,
        // The PM Reference: the system font's character width, and half
        // its character height.
        SV_CXDBLCLK => crate::gui::font::metrics(crate::gui::font::FontSpec::system()).avg_char_width,
        SV_CYDBLCLK => crate::gui::font::metrics(crate::gui::font::FontSpec::system()).line_height / 2,
        // Booleans on by default (TODO(unverified): Warpine's defaults);
        // the menu delays are 0: a cascade opens as the pointer reaches
        // its row.
        SV_ALARM | SV_INSERTMODE => 1,
        // Shift+F10 asks for a pop-up menu; no key begins a drag until a
        // program sets one (TODO(unverified): PM's defaults are not public).
        SV_CONTEXTMENUKB => (VK_F10 | (KC_SHIFT << 16)) as i32,
        SV_BEGINDRAGKB => 0,
        SV_CHORDTIME => DEFAULT_CHORD_MS,
        // As the double click's area.
        SV_CXCHORD => sys_value(SV_CXDBLCLK) * 2,
        SV_CYCHORD => sys_value(SV_CYDBLCLK) * 2,
        SV_CXMOTIONSTART | SV_CYMOTIONSTART => super::pm_drag::DRAG_THRESHOLD,
        // Button 1 selects and opens, button 2 drags and asks for the menu
        // (TODO(unverified): PM's own assignments are not public).
        SV_SINGLESELECT => WM_BUTTON1CLICK as i32,
        SV_OPEN => WM_BUTTON1DBLCLK as i32,
        SV_TEXTEDIT => (WM_BUTTON1CLICK | (KC_ALT << 16)) as i32,
        SV_BEGINSELECT => WM_BUTTON1MOTIONSTART as i32,
        SV_ENDSELECT => WM_BUTTON1MOTIONEND as i32,
        SV_BEGINDRAG => WM_BUTTON2MOTIONSTART as i32,
        SV_ENDDRAG => WM_BUTTON2MOTIONEND as i32,
        // Its release: a button held long asks for the menu too.
        SV_CONTEXTMENU => WM_BUTTON2UP as i32,
        SV_WARNINGFREQ => WARNING_HZ,
        SV_NOTEFREQ => NOTE_HZ,
        SV_ERRORFREQ => ERROR_HZ,
        SV_WARNINGDURATION | SV_NOTEDURATION | SV_ERRORDURATION => ALARM_MS,
        SV_SETLIGHTS | SV_PRINTSCREEN | SV_LOCKSTARTINPUT => 1,
        SV_CXICONTEXTWIDTH => ICON_TEXT_WIDTH,
        SV_CICONTEXTLINES => ICON_TEXT_LINES,
        // Warpine aligns windows to no more than a pel.
        SV_CXBYTEALIGN | SV_CYBYTEALIGN => 1,
        // An arrow, and a slider without a size of its own, are as long as
        // the bar is broad (pm_scrollbar.rs).
        SV_CYVSCROLLARROW | SV_CXHSCROLLARROW | SV_CYVSLIDER | SV_CXHSLIDER => super::pm_frame::FRAME_SCROLLBAR_W,
        // Both buttons, side by side.
        SV_CXMINMAXBUTTON => CHROME_BTN_W * 2 + CHROME_BTN_GAP,
        SV_CYMINMAXBUTTON => chrome_title_height(),
        SV_CXICON | SV_CYICON => ICON_SIDE,
        SV_CMOUSEBUTTONS => MOUSE_BUTTONS,
        SV_CXSCREEN | SV_CXFULLSCREEN => dw as i32,
        SV_CYSCREEN => dh as i32,
        // The full-screen client height leaves out the title bar.
        SV_CYFULLSCREEN => dh as i32 - chrome_title_height(),
        SV_CYTITLEBAR => chrome_title_height(),
        SV_CYMENU => menu_bar_height() as i32,
        // Frame scroll bars (pm_frame.rs).
        SV_CXVSCROLL | SV_CYHSCROLL => super::pm_frame::FRAME_SCROLLBAR_W,
        SV_CXSIZEBORDER | SV_CYSIZEBORDER | SV_CXDLGFRAME | SV_CYDLGFRAME => CHROME_BORDER_W,
        SV_CXBORDER | SV_CYBORDER => 1,
        _ => 0,
    }
}

impl WindowManager {
    /// System value `index`: the one `WinSetSysValue` set, else its default.
    pub fn sys_value(&self, index: i32) -> i32 {
        if let Some(v) = self.sys_values.get(&index) { return *v; }
        match index {
            SV_CTIMERS => return self.timers_left() as i32,
            SV_CURSORLEVEL => return self.cursor_level(),
            _ => {}
        }
        // The session's desktop as it is now (round five S2).
        if let Some((dw, dh)) = self.session_desktop {
            match index {
                SV_CXSCREEN | SV_CXFULLSCREEN => return dw as i32,
                SV_CYSCREEN => return dh as i32,
                SV_CYFULLSCREEN => return dh as i32 - chrome_title_height(),
                _ => {}
            }
        }
        sys_value(index)
    }

    /// The message key press `(mp1, mp2)` of a `WM_CHAR` asks for by one of
    /// [`KEY_ACTIONS`], instead of being typed.
    pub(super) fn asked_by_key(&self, mp1: u32, mp2: u32) -> Option<u32> {
        KEY_ACTIONS.iter().find(|&&(value, _)| super::pm_input::is_system_key(self.sys_value(value), mp1, mp2)).map(|&(_, msg)| msg)
    }
}

impl super::Loader {
    /// WinQuerySysValue: the fixed values of [`sys_value`] plus the ones
    /// `WinSetSysValue` can change (the rates, milliseconds, and
    /// [`SETTABLE_SYS_VALUES`]).
    pub(crate) fn query_sys_value(&self, index: i32) -> i32 {
        let wm = self.shared.window_mgr.lock_or_recover();
        match index {
            SV_CURSORRATE => wm.cursor_rate_ms as i32,
            SV_FIRSTSCROLLRATE => wm.first_scroll_rate_ms as i32,
            SV_SCROLLRATE => wm.scroll_rate_ms as i32,
            _ => wm.sys_value(index),
        }
    }

    /// WinSetSysValue: set system value `index` for the desktop `hwnd`.
    /// Warpine keeps `SV_CURSORRATE` (the caret blink interval),
    /// `SV_FIRSTSCROLLRATE` and `SV_SCROLLRATE` (the delays of a held scroll
    /// bar arrow), each a positive number of milliseconds, and the values
    /// of [`SETTABLE_SYS_VALUES`] within their ranges; any other index, or a
    /// value outside its range, fails with `PMERR_PARAMETER_OUT_OF_RANGE`
    /// (TODO(unverified): which values and ranges PM accepts; Warpine's
    /// choice). A handle other than `HWND_DESKTOP` fails with
    /// `PMERR_INVALID_HWND`. A failed call changes nothing.
    pub(crate) fn set_sys_value(&self, tid: u32, hwnd: u32, index: i32, value: i32) -> ApiResult {
        if hwnd != HWND_DESKTOP {
            return self.pm_fail(tid, PMERR_INVALID_HWND);
        }
        match index {
            SV_CURSORRATE | SV_FIRSTSCROLLRATE | SV_SCROLLRATE if value > 0 => {
                let mut wm = self.shared.window_mgr.lock_or_recover();
                *match index {
                    SV_CURSORRATE => &mut wm.cursor_rate_ms,
                    SV_FIRSTSCROLLRATE => &mut wm.first_scroll_rate_ms,
                    _ => &mut wm.scroll_rate_ms,
                } = value as u32;
                ApiResult::Normal(1)
            }
            _ if SETTABLE_SYS_VALUES.iter().any(|&(i, ref r)| i == index && r.contains(&value)) => {
                self.shared.window_mgr.lock_or_recover().sys_values.insert(index, value);
                ApiResult::Normal(1)
            }
            _ => self.pm_fail(tid, PMERR_PARAMETER_OUT_OF_RANGE),
        }
    }

    /// The pointer settings the user saved, from the user profile (a
    /// package's process reads its own profile, and so keeps the defaults).
    pub(super) fn saved_pointer_values(&self) -> Vec<(i32, i32)> {
        let profiles = self.shared.profiles.lock_or_recover();
        let dm = self.shared.drive_mgr.lock_or_recover();
        profiles.query_value(&dm, super::constants::HINI_USERPROFILE, SAVED_POINTER_APP, SAVED_POINTER_KEY)
            .map(|v| saved_pointer(&v)).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn test_sys_values_match_the_desktop_and_chrome() {
        use super::super::constants::*;
        let (dw, dh) = desktop_size();
        assert_eq!(super::sys_value(SV_CXSCREEN), dw as i32);
        assert_eq!(super::sys_value(SV_CYSCREEN), dh as i32);
        assert_eq!(super::sys_value(SV_CXFULLSCREEN), dw as i32);
        assert_eq!(super::sys_value(SV_CYFULLSCREEN), dh as i32 - chrome_title_height());
        assert_eq!(super::sys_value(SV_CYTITLEBAR), chrome_title_height());
        assert_eq!(super::sys_value(SV_CYMENU), menu_bar_height() as i32);
        assert_eq!(super::sys_value(SV_CXSIZEBORDER), CHROME_BORDER_W);
        assert_eq!(super::sys_value(SV_CYDLGFRAME), CHROME_BORDER_W);
        assert_eq!(super::sys_value(SV_CXBORDER), 1);
        assert_eq!(super::sys_value(-1), 0, "unknown index");
    }

    /// The saved pointer settings: both values of a whole record, a value
    /// outside what WinSetSysValue takes left out, any other size nothing.
    #[test]
    fn saved_pointer_settings_are_read_within_their_ranges() {
        use super::super::constants::{SV_DBLCLKTIME, SV_SWAPBUTTON};
        use super::saved_pointer;
        let record = |swap: i32, ms: i32| [swap.to_le_bytes(), ms.to_le_bytes()].concat();
        assert_eq!(saved_pointer(&record(1, 750)), [(SV_SWAPBUTTON, 1), (SV_DBLCLKTIME, 750)]);
        assert_eq!(saved_pointer(&record(2, 750)), [(SV_DBLCLKTIME, 750)]);
        assert_eq!(saved_pointer(&record(0, 0)), [(SV_SWAPBUTTON, 0)]);
        assert_eq!(saved_pointer(&record(0, 60_001)), [(SV_SWAPBUTTON, 0)]);
        assert!(saved_pointer(&record(1, 750)[..7]).is_empty());
        assert!(saved_pointer(&[0; 12]).is_empty());
    }
}
