// SPDX-License-Identifier: GPL-3.0-or-later
//! System values: `WinQuerySysValue` and `WinSetSysValue`, their defaults,
//! and the pointer settings the user saved.

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::pm_types::WindowManager;
use super::ApiResult;

/// The system values `WinSetSysValue` keeps besides the rates, with the
/// values it accepts: booleans (`SV_SWAPBUTTON`, `SV_ALARM`,
/// `SV_INSERTMODE`, `SV_ANIMATION`) 0 or 1, the double-click time and the
/// menu delays milliseconds up to a minute, the double-click box pels up to
/// a screen. `SV_MENUROLLDOWNDELAY` (the delay before a cascade opens
/// under the resting pointer, pm_menubar.rs) and `SV_ALARM` (whether
/// `WinAlarm` sounds) change what Warpine does; the others are kept for
/// `WinQuerySysValue` (the double-click values and `SV_SWAPBUTTON` judge
/// presses, `gui/clicks.rs`): entry fields start in insert mode and frames
/// do not animate (TODO(unverified): the ranges are Warpine's own; the PM
/// Reference names the values, not their limits).
pub(super) const SETTABLE_SYS_VALUES: [(i32, std::ops::RangeInclusive<i32>); 11] = [
    (SV_SWAPBUTTON, 0..=1),
    (SV_DBLCLKTIME, 1..=60_000),
    (SV_CXDBLCLK, 0..=4096),
    (SV_CYDBLCLK, 0..=4096),
    (SV_ALARM, 0..=1),
    (SV_INSERTMODE, 0..=1),
    (SV_MENUROLLDOWNDELAY, 0..=60_000),
    (SV_MENUROLLUPDELAY, 0..=60_000),
    (SV_ANIMATION, 0..=1),
    // A key and its shift keys (`VK_*` | `KC_*` << 16); 0: none.
    (SV_BEGINDRAGKB, 0..=0x00FF_FFFF),
    (SV_CONTEXTMENUKB, 0..=0x00FF_FFFF),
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
const SV_LOCKSTARTINPUT: i32 = 98;

/// Whether `index` is one of the system values `<pmwin.h>` names, or one of
/// the numbers it leaves free between them.
pub(super) fn is_sys_value(index: i32) -> bool { (0..=LAST_SYS_VALUE).contains(&index) }

/// WinQuerySysValue: the system value `index` (`SV_*`), describing the
/// desktop and the chrome Warpine draws; 0 for values it does not keep.
pub(super) fn sys_value(index: i32) -> i32 {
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
