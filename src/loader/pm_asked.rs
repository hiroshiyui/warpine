// SPDX-License-Identifier: GPL-3.0-or-later
//! What a window of PM's own answers about itself (PM Programming
//! Reference; ADR-0249):
//!
//! * `WM_QUERYCTLTYPE`: which type of control it is (`CCT_*`), 0 for a
//!   window of a program's class;
//! * `WM_QUERYCONVERTPOS`: whether text may be converted there, and where
//!   its cursor is;
//! * `WM_QUERYHELPINFO` and `WM_SETHELPINFO`: a frame's help instance, the
//!   one `WinAssociateHelpInstance` gives it.
//!
//! Warpine's own choices, where the pages are silent (unverified):
//! * a multiple-line entry field answers `WM_QUERYCONVERTPOS` as an entry
//!   field does, and every other control, a dialog and a frame with
//!   `QCP_NOCONVERT`;
//! * a field whose cursor is not shown gives its left edge;
//! * `WM_SETHELPINFO` with 0 takes the help instance away, and refuses a
//!   window that is none.

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::pm_rect::Rectl;
use super::pm_types::WindowManager;
use super::Loader;

pub const WM_QUERYHELPINFO: u32 = 0x005B;
pub const WM_SETHELPINFO: u32 = 0x005C;
pub const WM_QUERYCONVERTPOS: u32 = 0x00B0;
pub const WM_QUERYCTLTYPE: u32 = 0x0130;

pub const QCP_NOCONVERT: u32 = 0;
pub const QCP_CONVERT: u32 = 1;

/// What the default procedure gives as the cursor's place: none.
const NO_CURSOR: (i32, i32, i32, i32) = (-1, -1, 0, 0);
/// How wide the cursor of an entry field is.
const CURSOR_CX: i32 = 1;

impl WindowManager {
    /// Where the cursor of entry field `hwnd` is on the screen: left,
    /// bottom, right, top.
    fn field_cursor(&self, hwnd: u32) -> Option<(i32, i32, i32, i32)> {
        let shown = self.text_caret.filter(|c| c.hwnd == hwnd).and_then(|c| {
            let frame = self.get_window(c.frame)?;
            let (x, y, _, height) = c.line;
            Some((frame.x + frame_border_width(frame.frame_flags) + x + c.cursor, frame.y + y, height))
        });
        let (x, y, height) = shown.or_else(|| {
            let (x, y) = self.window_origin(hwnd)?;
            Some((x, y, self.get_window(hwnd)?.cy))
        })?;
        Some((x, y, x.saturating_add(CURSOR_CX), y.saturating_add(height)))
    }
}

impl Loader {
    /// The answer of window `hwnd` to `msg`, if it is one of this module's.
    pub(super) fn asked_message(&self, hwnd: u32, msg: u32, mp1: u32) -> Option<u32> {
        match msg {
            WM_QUERYCTLTYPE => Some(self.shared.window_mgr.lock_or_recover().control_type(hwnd)),
            WM_QUERYCONVERTPOS => Some(self.convert_position(hwnd, mp1)),
            WM_QUERYHELPINFO => {
                let wm = self.shared.window_mgr.lock_or_recover();
                Some(if wm.is_frame_window(hwnd) { wm.help.associated(hwnd).unwrap_or(0) } else { 0 })
            }
            WM_SETHELPINFO => {
                let mut wm = self.shared.window_mgr.lock_or_recover();
                Some(u32::from(wm.is_frame_window(hwnd) && wm.help.associate(hwnd, mp1)))
            }
            _ => None,
        }
    }

    /// `WM_QUERYCONVERTPOS`: mp1 is the RECTL the cursor's place goes to,
    /// left alone by what takes no text.
    fn convert_position(&self, hwnd: u32, mp1: u32) -> u32 {
        let place = {
            let wm = self.shared.window_mgr.lock_or_recover();
            match wm.control_type(hwnd) {
                _ if wm.is_frame_window(hwnd) => None,
                super::pm_ctlcolor::CCT_ENTRYFIELD | super::pm_ctlcolor::CCT_MLE => wm.field_cursor(hwnd),
                0 if !wm.get_window(hwnd).is_some_and(|w| w.class_name.starts_with("WC_") || w.class_name.starts_with('#')) => Some(NO_CURSOR),
                _ => None,
            }
        };
        let Some((x0, y0, x1, y1)) = place else { return QCP_NOCONVERT };
        let at = super::we_exec::message_pointer(1, mp1);
        // (No memory there: nothing is told, the answer stands.)
        if mp1 != 0 { self.write_rectl_at(at, Rectl::new(x0, y0, x1, y1)); }
        QCP_CONVERT
    }
}

#[cfg(test)]
mod tests {
    use super::super::pm_ctlcolor::{CCT_ENTRYFIELD, CCT_FRAME, CCT_PUSHBUTTON};
    use super::super::pm_types::TextCaret;
    use super::super::pm_win::tests::minmax_window;
    use super::*;

    const AT: u32 = 0x3000;

    fn control(l: &Loader, client: u32, class: &str) -> u32 {
        let mut wm = l.shared.window_mgr.lock_or_recover();
        let hmq = wm.find_hmq_for_hwnd(client).unwrap();
        let h = wm.create_window(class.into(), client, hmq);
        let w = wm.get_window_mut(h).unwrap();
        (w.x, w.y, w.cx, w.cy, w.visible) = (10, 20, 80, 24, true);
        h
    }

    fn place(l: &Loader) -> [i32; 4] { [0, 4, 8, 12].map(|o| l.guest_read::<i32>(AT + o).unwrap()) }

    #[test]
    fn a_window_says_which_control_it_is() {
        let l = Loader::new_mock();
        let (frame, client) = minmax_window(&l);
        let (field, button, own) = (control(&l, client, "WC_ENTRYFIELD"), control(&l, client, "WC_BUTTON"), control(&l, client, "App"));
        assert_eq!([frame, client, field, button, own].map(|h| l.asked_message(h, WM_QUERYCTLTYPE, 0)),
                   [Some(CCT_FRAME), Some(0), Some(CCT_ENTRYFIELD), Some(CCT_PUSHBUTTON), Some(0)]);
        assert_eq!(l.asked_message(field, WM_PAINT, 0), None);
    }

    #[test]
    fn text_is_converted_at_the_cursor_of_a_field() {
        let l = Loader::new_mock();
        let (frame, client) = minmax_window(&l);
        let (field, button, own) = (control(&l, client, "WC_ENTRYFIELD"), control(&l, client, "WC_BUTTON"), control(&l, client, "App"));
        for i in 0..4 { l.guest_write::<u32>(AT + 4 * i, 7).unwrap(); }
        for h in [frame, button] {
            assert_eq!((l.asked_message(h, WM_QUERYCONVERTPOS, AT), place(&l)), (Some(QCP_NOCONVERT), [7; 4]));
        }
        assert_eq!((l.asked_message(own, WM_QUERYCONVERTPOS, AT), place(&l)), (Some(QCP_CONVERT), [-1, -1, 0, 0]));
        let (x, y) = l.shared.window_mgr.lock_or_recover().window_origin(field).unwrap();
        assert_eq!((l.asked_message(field, WM_QUERYCONVERTPOS, AT), place(&l)), (Some(QCP_CONVERT), [x, y, x + 1, y + 24]), "no cursor shown");
        {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            wm.text_caret = Some(TextCaret { hwnd: field, frame, line: (12, 22, 76, 16), cursor: 30,
                                             face: crate::gui::font::FontSpec::system(), fg: 0, bg: 0 });
        }
        let left = 50 + CHROME_BORDER_W + 12 + 30;
        assert_eq!((l.asked_message(field, WM_QUERYCONVERTPOS, AT), place(&l)), (Some(QCP_CONVERT), [left, 82, left + 1, 98]));
        assert_eq!(l.asked_message(field, WM_QUERYCONVERTPOS, 0), Some(QCP_CONVERT), "nowhere to write");
    }

    #[test]
    fn a_frame_has_a_help_instance_by_message_too() {
        let l = Loader::new_mock();
        let (frame, client) = minmax_window(&l);
        let help = super::super::helpmgr::tests::an_instance(&l);
        assert_eq!(l.asked_message(frame, WM_QUERYHELPINFO, 0), Some(0));
        assert_eq!(l.asked_message(frame, WM_SETHELPINFO, client), Some(0), "no help instance");
        assert_eq!(l.asked_message(frame, WM_SETHELPINFO, help), Some(1));
        assert_eq!((l.asked_message(frame, WM_QUERYHELPINFO, 0), l.win_query_help_instance(client)), (Some(help), help));
        assert_eq!(l.asked_message(client, WM_SETHELPINFO, help), Some(0), "frames alone");
        assert_eq!(l.asked_message(client, WM_QUERYHELPINFO, 0), Some(0));
        assert_eq!((l.asked_message(frame, WM_SETHELPINFO, 0), l.win_query_help_instance(client)), (Some(1), 0));
    }
}
