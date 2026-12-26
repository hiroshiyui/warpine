// SPDX-License-Identifier: GPL-3.0-or-later

//! What the process manager (ADR-0231) learns of a program with windows:
//! how long it has left messages unread, and which of its windows its *Close*
//! asks to close. No call of a program's reaches any of this.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::constants::{FCF_SYSMENU, FCF_TITLEBAR, HWND_DESKTOP, WS_DISABLED};
use super::mutex_ext::MutexExt;
use super::pm_types::{PM_MsgQueue, OS2Window, WindowManager};

/// A thread is looking for a message in its queue, for as long as this lives.
pub struct Reading(Arc<Mutex<PM_MsgQueue>>);

impl Reading {
    pub fn of(queue: &Arc<Mutex<PM_MsgQueue>>) -> Reading {
        let mut q = queue.lock_or_recover();
        q.reads = q.reads.wrapping_add(1);
        q.reading = true;
        Reading(queue.clone())
    }
}

impl Drop for Reading {
    fn drop(&mut self) { self.0.lock_or_recover().reading = false; }
}

/// Since when each queue with messages in it was not read: the count of its
/// reads then, and the time it was first seen so.
#[derive(Default)]
pub struct Unread(HashMap<u32, (u64, Instant)>);

impl WindowManager {
    /// How long, at `now`, the messages of a queue with a window on the
    /// desktop have waited without its thread looking for one: the longest.
    /// It counts from the first call that saw it, so it is asked again and
    /// again.
    pub fn unread_for(&self, seen: &mut Unread, now: Instant) -> Duration {
        let mut waiting = HashMap::new();
        for (&hmq, queue) in &self.msg_queues {
            let q = queue.lock_or_recover();
            if q.reading || (q.messages.is_empty() && q.sent.is_empty()) { continue; }
            if !self.windows().any(|w| w.hmq == hmq && w.visible && w.parent == HWND_DESKTOP) { continue; }
            let since = seen.0.get(&hmq).filter(|(reads, _)| *reads == q.reads).map_or(now, |(_, since)| *since);
            waiting.insert(hmq, (q.reads, since));
        }
        seen.0 = waiting;
        seen.0.values().map(|(_, since)| now.saturating_duration_since(*since)).max().unwrap_or_default()
    }

    /// The frames to ask to close, of those with a title bar or a system
    /// menu: those enabled now, Close not greyed; when none is to be seen,
    /// the hidden ones. `None` for a program with no such frame; empty when
    /// it has some, and takes no Close now.
    pub fn closable_frames(&self) -> Option<Vec<u32>> {
        let on_desktop = |w: &&OS2Window| w.parent == HWND_DESKTOP && w.frame_flags & (FCF_TITLEBAR | FCF_SYSMENU) != 0 && self.is_frame(w.handle);
        if !self.windows().any(|w| on_desktop(&w)) { return None; }
        let shown = self.windows().any(|w| on_desktop(&w) && w.visible);
        let mut frames: Vec<u32> = self.windows()
            .filter(|w| on_desktop(w) && w.visible == shown && w.style & WS_DISABLED == 0)
            .map(|w| w.handle).filter(|&h| !self.close_disabled(h)).collect();
        frames.sort_unstable();
        Some(frames)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::pm_types::OS2Message;

    fn message() -> OS2Message { OS2Message { hwnd: 1, msg: 0x400, mp1: 0, mp2: 0, time: 0, x: 0, y: 0, wide: None } }

    /// A manager with a queue and a frame of its thread on the desktop.
    fn with_frame(flags: u32) -> (WindowManager, u32, u32) {
        let mut wm = WindowManager::new();
        let hmq = wm.create_mq(437);
        let frame = frame_of(&mut wm, hmq, flags);
        (wm, hmq, frame)
    }

    fn frame_of(wm: &mut WindowManager, hmq: u32, flags: u32) -> u32 {
        let frame = wm.create_window("WC_FRAME".into(), HWND_DESKTOP, hmq);
        let client = wm.create_window("CLIENT".into(), frame, hmq);
        wm.frame_to_client.insert(frame, client);
        let w = wm.get_window_mut(frame).unwrap();
        (w.visible, w.frame_flags, w.parent) = (true, flags, HWND_DESKTOP);
        frame
    }

    #[test]
    fn a_queue_is_unread_until_its_thread_looks() {
        let (mut wm, hmq, frame) = with_frame(FCF_TITLEBAR);
        let queue = wm.get_mq(hmq).unwrap();
        let (mut seen, t) = (Unread::default(), Instant::now());
        let at = |s| t + Duration::from_secs(s);
        assert_eq!(wm.unread_for(&mut seen, at(0)), Duration::ZERO, "an empty queue");
        queue.lock_or_recover().post(message());
        assert_eq!(wm.unread_for(&mut seen, at(10)), Duration::ZERO, "seen for the first time");
        assert_eq!(wm.unread_for(&mut seen, at(16)), Duration::from_secs(6));
        // The thread looked and left one: it goes on.
        drop(Reading::of(&queue));
        assert_eq!(wm.unread_for(&mut seen, at(17)), Duration::ZERO);
        assert_eq!(wm.unread_for(&mut seen, at(20)), Duration::from_secs(3));
        // It waits for another kind of message.
        let reading = Reading::of(&queue);
        assert_eq!((wm.unread_for(&mut seen, at(30)), wm.unread_for(&mut seen, at(40))), (Duration::ZERO, Duration::ZERO));
        drop(reading);
        // One without a window to be seen is nobody's concern.
        wm.get_window_mut(frame).unwrap().visible = false;
        assert_eq!((wm.unread_for(&mut seen, at(50)), wm.unread_for(&mut seen, at(60))), (Duration::ZERO, Duration::ZERO));
    }

    #[test]
    fn only_a_window_the_user_could_close_is_asked_to() {
        let (mut wm, hmq, frame) = with_frame(FCF_TITLEBAR | FCF_SYSMENU);
        assert_eq!(wm.closable_frames(), Some(vec![frame]));
        wm.get_window_mut(frame).unwrap().style |= WS_DISABLED;
        assert_eq!(wm.closable_frames(), Some(vec![]), "a dialog is open over it: not ended for that");
        let (mut wm2, _, bare) = with_frame(0);
        assert_eq!(wm2.closable_frames(), None, "nothing to close it by, ever");
        let w = wm2.get_window_mut(bare).unwrap();
        (w.frame_flags, w.visible) = (FCF_TITLEBAR, false);
        assert_eq!(wm2.closable_frames(), Some(vec![bare]), "hidden, and the only one");
        // A hidden one is not asked while another is to be seen.
        let hidden = frame_of(&mut wm, hmq, FCF_TITLEBAR);
        wm.get_window_mut(hidden).unwrap().visible = false;
        assert_eq!(wm.closable_frames(), Some(vec![]));
        assert_eq!(WindowManager::new().closable_frames(), None);
    }
}
