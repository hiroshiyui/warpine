// SPDX-License-Identifier: GPL-3.0-or-later
//
// The mouse capture (`WinSetCapture`, `WinQueryCapture`; ADR-0249,
// decision 3).
//
// One window of the program, or one of its threads (`HWND_THREADCAPTURE`),
// gets every pointer message, wherever the pointer is. The capture belongs
// to the queue that reads those messages, and only that thread, or the one
// that set it, gives it up (the PM Reference: "This is to prevent
// applications from removing the capture from other windows or threads").
//
// Every change goes through `WindowManager::set_capture`, which tells the
// desktop: its server gives this program the whole session's pointer input
// for as long as it believes the capture is held.

use super::constants::*;
use super::pm_types::WindowManager;
use super::ApiResult;
use crate::gui::GUIMessage;

/// Who has the pointer; the default is nobody. The fields are set by
/// [`WindowManager::set_capture`] and its like only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Capture {
    /// The window, `HWND_THREADCAPTURE`, or 0.
    hwnd: u32,
    /// The queue whose thread reads the pointer's messages.
    hmq: u32,
    /// The queue of the thread that set it.
    by: u32,
}

impl Capture {
    /// The capturing window, `HWND_THREADCAPTURE` for a thread's, or 0.
    pub fn hwnd(&self) -> u32 { self.hwnd }

    /// The queue of a thread that captured the pointer for itself.
    pub fn thread_queue(&self) -> Option<u32> { (self.hwnd == HWND_THREADCAPTURE).then_some(self.hmq) }

    /// Whether the thread of queue `hmq` may give the capture to `hwnd`
    /// (0: nobody): nobody has it, or `hwnd` has it already, or the thread
    /// gives up what is its own.
    fn yields(&self, hwnd: u32, hmq: u32) -> bool {
        self.hwnd == 0 || (hwnd == 0 && (self.hmq == hmq || self.by == hmq)) || (hwnd == self.hwnd && (hwnd != HWND_THREADCAPTURE || self.hmq == hmq))
    }
}

impl WindowManager {
    /// Give the capture to this program's window `hwnd`, or to nobody (0,
    /// also for a window whose messages no queue takes), and tell the
    /// desktop.
    pub fn set_capture(&mut self, hwnd: u32) {
        match self.input_queue_of(hwnd) {
            Some(hmq) => self.capture_changes(Capture { hwnd, hmq, by: hmq }),
            None => self.capture_changes(Capture::default()),
        }
    }

    /// Give the capture back to `was`, unless its window or queue has gone
    /// meanwhile.
    pub(super) fn restore_capture(&mut self, was: Capture) {
        let there = self.msg_queues.contains_key(&was.hmq) && (was.hwnd == HWND_THREADCAPTURE || self.is_window(was.hwnd));
        self.capture_changes(if there { was } else { Capture::default() });
    }

    fn capture_changes(&mut self, to: Capture) {
        self.capture = to;
        if let Some(tx) = &self.gui_tx { let _ = tx.send(GUIMessage::SetMouseCapture(to.hwnd)); }
    }

    /// Window `hwnd` is destroyed: it gives up the capture.
    pub(super) fn window_leaves_capture(&mut self, hwnd: u32) {
        if self.capture.hwnd == hwnd { self.capture_changes(Capture::default()); }
    }

    /// Queue `hmq` is destroyed, its thread perhaps with it: nothing reads
    /// the pointer's messages any more.
    pub(super) fn queue_leaves_capture(&mut self, hmq: u32) {
        if self.capture.hwnd != 0 && self.capture.hmq == hmq { self.capture_changes(Capture::default()); }
    }
}

impl super::Loader {
    /// `WinSetCapture(hwndDesktop, hwnd)`: the window that gets every mouse
    /// message, the calling thread (`HWND_THREADCAPTURE`), or neither
    /// (NULLHANDLE). FALSE while another window or thread has the capture.
    pub(super) fn win_set_capture(&self, vcpu_id: u32, hwnd: u32) -> ApiResult {
        tracing::debug!("  [VCPU {}] WinSetCapture hwnd={}", vcpu_id, hwnd);
        use super::mutex_ext::MutexExt;
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let own = wm.thread_queue(vcpu_id).unwrap_or(0);
        let reader = match hwnd {
            0 | HWND_THREADCAPTURE => Some(own),
            // The desktop's messages, and another program's windows', are
            // read by nobody here.
            _ => wm.input_queue_of(hwnd),
        };
        let Some(hmq) = reader.filter(|&q| hwnd == 0 || q != 0) else {
            drop(wm);
            return self.pm_fail(vcpu_id, PMERR_INVALID_HWND);
        };
        if !wm.capture.yields(hwnd, own) { return ApiResult::Normal(0); }
        wm.capture_changes(if hwnd == 0 { Capture::default() } else { Capture { hwnd, hmq, by: own } });
        ApiResult::Normal(1)
    }

    /// `WinQueryCapture(hwndDesktop)`: the window that has the capture;
    /// NULLHANDLE for none, a thread's included.
    pub(super) fn win_query_capture(&self) -> ApiResult {
        use super::mutex_ext::MutexExt;
        let capture = self.shared.window_mgr.lock_or_recover().capture;
        ApiResult::Normal(if capture.thread_queue().is_some() { 0 } else { capture.hwnd })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::mutex_ext::MutexExt;
    use crate::loader::Loader;

    /// Threads 0 and 1 with a queue and a window each, and what the
    /// desktop was told.
    fn two_threads() -> (Loader, [(u32, u32); 2], crate::gui::message::GUIReceiver) {
        let l = Loader::new_mock();
        let (tx, rx) = crate::gui::message::create_gui_channel();
        let made = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            wm.gui_tx = Some(tx);
            [0, 1].map(|tid| {
                let q = wm.create_mq(850);
                wm.tid_to_hmq.insert(tid, q);
                (q, wm.create_window("App".into(), HWND_DESKTOP, q))
            })
        };
        while rx.try_recv().is_ok() {}
        (l, made, rx)
    }

    fn told(rx: &crate::gui::message::GUIReceiver) -> Vec<u32> {
        std::iter::from_fn(|| rx.try_recv().ok()).filter_map(|m| match m { GUIMessage::SetMouseCapture(h) => Some(h), _ => None }).collect()
    }

    #[test]
    fn the_capture_goes_with_its_window_and_its_queue_and_the_desktop_hears_of_it() {
        let (l, [(_, a), (q1, b)], rx) = two_threads();
        let set = |tid, hwnd| matches!(l.win_set_capture(tid, hwnd), ApiResult::Normal(1));
        assert!(set(0, a));
        assert!(!set(0, b) && !set(1, HWND_THREADCAPTURE) && !set(1, 0), "what is another's stays");
        assert_eq!(told(&rx), [a]);
        l.shared.window_mgr.lock_or_recover().destroy_window(a);
        assert_eq!(told(&rx), [0], "the server hears that it ended");
        assert!(set(1, HWND_THREADCAPTURE));
        assert!(matches!(l.win_query_capture(), ApiResult::Normal(0)), "no window's");
        assert!(l.shared.window_mgr.lock_or_recover().destroy_mq(1, q1));
        assert_eq!(told(&rx), [HWND_THREADCAPTURE, 0]);
        for no_window_of_ours in [HWND_DESKTOP, 0x7777, b] { assert!(!set(0, no_window_of_ours), "{no_window_of_ours:#x}"); }
        assert_eq!(l.shared.window_mgr.lock_or_recover().capture, Capture::default());
    }

    /// A capture that was another's before a tracking goes back to it, if
    /// it is still there.
    #[test]
    fn a_capture_is_restored_unless_its_holder_is_gone() {
        let (l, [(_, a), (_, b)], _rx) = two_threads();
        let _ = l.win_set_capture(1, HWND_THREADCAPTURE);
        let mut wm = l.shared.window_mgr.lock_or_recover();
        let was = wm.capture;
        wm.set_capture(a);
        wm.restore_capture(was);
        assert_eq!(wm.capture, was);
        wm.set_capture(b);
        let was = wm.capture;
        wm.set_capture(a);
        wm.destroy_window(b);
        wm.restore_capture(was);
        assert_eq!(wm.capture.hwnd(), 0);
    }
}
