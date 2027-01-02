// SPDX-License-Identifier: GPL-3.0-or-later
//! The language support procedures (PM Programming Reference, *Language
//! Support Window Processing* and *Language Support Dialog Processing*;
//! ADR-0249): what a window of a class registered without a procedure, and
//! a dialog made without one, does. A program in a language that cannot be
//! called back reads what happened from its queue: each of six messages is
//! posted to the window under a `WM_P...` number once it was handled.
//!
//! The window has the procedure of Warpine's own classes
//! (`WrpBuiltinWindowProc`), which comes here for it, so a program can
//! subclass it and query it like any other.

use super::constants::{WM_ACTIVATE, WM_CONTROL, WM_PAINT, WM_SETFOCUS, WM_SIZE, WM_SYSCOLORCHANGE};
use super::mutex_ext::MutexExt;
use super::{ApiResult, Loader};

pub const WM_PPAINT: u32 = 0x0011;
pub const WM_PSETFOCUS: u32 = 0x0012;
pub const WM_PSYSCOLORCHANGE: u32 = 0x0013;
pub const WM_PSIZE: u32 = 0x0014;
pub const WM_PACTIVATE: u32 = 0x0015;
pub const WM_PCONTROL: u32 = 0x0016;

/// What is posted for `msg`, with its second parameter: a control's is not
/// passed on, as it may not hold any more when it is read.
fn posted(msg: u32, mp2: u32) -> Option<(u32, u32)> {
    Some(match msg {
        WM_PAINT => (WM_PPAINT, 0),
        WM_SETFOCUS => (WM_PSETFOCUS, mp2),
        WM_SYSCOLORCHANGE => (WM_PSYSCOLORCHANGE, mp2),
        WM_SIZE => (WM_PSIZE, mp2),
        WM_ACTIVATE => (WM_PACTIVATE, mp2),
        WM_CONTROL => (WM_PCONTROL, 0),
        _ => return None,
    })
}

impl Loader {
    /// The language support procedure of window `hwnd`; `None` for a window
    /// that has a procedure of its own or of PM's.
    pub(super) fn language_support(&self, hwnd: u32, msg: u32, mp1: u32, mp2: u32) -> Option<ApiResult> {
        let (tid, dialog) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let w = wm.get_window(hwnd).filter(|w| w.no_procedure)?;
            let dialog = wm.is_dialog(hwnd);
            // A standard frame is named by its client's class.
            if !dialog && wm.is_frame_window(hwnd) { return None; }
            (wm.queue_thread(w.hmq).unwrap_or(0), dialog)
        };
        let answer = match posted(msg, mp2) {
            Some(_) if !dialog => ApiResult::Normal(0),
            _ if dialog => self.def_dlg_proc(hwnd, msg, mp1, mp2),
            _ => self.def_window_proc(tid, hwnd, msg, mp1, mp2),
        };
        if let Some((told, mp2)) = posted(msg, mp2) { self.post_to_window(hwnd, told, mp1, mp2); }
        Some(answer)
    }
}

#[cfg(test)]
mod tests {
    use super::super::constants::{HWND_DESKTOP, WM_CLOSE, WM_QUIT, WM_USER};
    use super::super::guest_ptr::GuestPtr;
    use super::*;

    const TID: u32 = 1;
    const NAME: u32 = 0x0001_3000;

    fn queued(l: &Loader) -> Vec<(u32, u32, u32, u32)> {
        let wm = l.shared.window_mgr.lock_or_recover();
        let mq = wm.get_mq(wm.thread_queue(TID).unwrap()).unwrap();
        mq.lock_or_recover().messages.drain(..).map(|m| (m.hwnd, m.msg, m.mp1, m.mp2)).collect()
    }

    #[test]
    fn a_class_without_a_procedure_posts_what_happened() {
        let l = Loader::new_mock();
        l.guest_write_bytes(NAME, b"Told\0").unwrap();
        {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(TID, hmq);
        }
        assert!(matches!(l.win_register_class(TID, GuestPtr::narrow(NAME), 0, 0, 0), ApiResult::Normal(1)));
        let hwnd = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let hmq = wm.thread_queue(TID).unwrap();
            wm.create_window("Told".into(), HWND_DESKTOP, hmq)
        };
        let builtin = l.builtin_window_proc();
        assert_eq!(l.shared.window_mgr.lock_or_recover().get_window(hwnd).unwrap().pfn_wp, builtin, "a procedure to call");
        for (msg, told, mp2) in [(WM_PAINT, WM_PPAINT, 0), (WM_SETFOCUS, WM_PSETFOCUS, 8), (WM_SYSCOLORCHANGE, WM_PSYSCOLORCHANGE, 8),
                                 (WM_SIZE, WM_PSIZE, 8), (WM_ACTIVATE, WM_PACTIVATE, 8), (WM_CONTROL, WM_PCONTROL, 0)] {
            let mp1 = if msg == WM_PAINT { 0 } else { 7 };
            assert!(matches!(l.wrp_builtin_window_proc(hwnd, msg, mp1, 8), ApiResult::Normal(0)));
            assert_eq!(queued(&l), [(hwnd, told, mp1, mp2)], "{msg:#x}");
        }
        // What was told is not told again; the rest is the default's.
        l.shared.window_mgr.lock_or_recover().invalidate_window_only(hwnd);
        for msg in [WM_PPAINT, WM_PSIZE, WM_USER] { assert!(matches!(l.wrp_builtin_window_proc(hwnd, msg, 0, 0), ApiResult::Normal(0))); }
        assert_eq!(queued(&l), []);
        assert!(l.shared.window_mgr.lock_or_recover().get_window(hwnd).unwrap().update.is_empty(), "WM_PPAINT validates");
        let _ = l.wrp_builtin_window_proc(hwnd, WM_CLOSE, 0, 0);
        assert!(queued(&l).iter().any(|m| m.1 == WM_QUIT));
        // Subclassed and back: its procedure again.
        assert_eq!(l.set_window_proc(hwnd, 0x5000), Some(builtin));
        assert_eq!(l.set_window_proc(hwnd, builtin), Some(0x5000));
        assert!(l.language_support(hwnd, WM_USER, 0, 0).is_some());
    }
}
