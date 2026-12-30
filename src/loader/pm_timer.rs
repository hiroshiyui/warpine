// SPDX-License-Identifier: GPL-3.0-or-later
//! PM timers: `WinStartTimer` and `WinStopTimer`. Each timer is a host
//! thread that posts `WM_TIMER` to its window's queue.

use std::sync::Arc;
use std::thread;

use log::debug;

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::pm_types::{OS2Message, TimerStop, WindowManager};
use super::ApiResult;

/// The most PM timers a process has at once (Warpine's limit; code
/// review 2026-12-03).
const MAX_PM_TIMERS: usize = 1024;

/// The first id a NULLHANDLE timer gets (above the ids programs use for
/// their windows' timers; Warpine's choice, unverified).
const NULL_TIMER_ID_BASE: u32 = 0x8000;

/// A timer as `WindowManager::timers` keeps it: its stop signal and its
/// thread (none for a reserved id).
type Timer = (Arc<TimerStop>, Option<thread::JoinHandle<()>>);

/// Stop `timer` and wait for its thread to end: at once, the thread sleeps
/// on its [`TimerStop`]. Not under the window manager's lock, which the
/// thread takes.
fn end_timer((stop, handle): Timer) {
    stop.stop();
    if let Some(h) = handle { let _ = h.join(); }
}

impl WindowManager {
    /// Whether timer `key` (window, id) may be started: there are fewer than
    /// [`MAX_PM_TIMERS`], or it replaces one.
    fn has_timer_room(&self, key: (u32, u32)) -> bool {
        self.timers.len() < MAX_PM_TIMERS || self.timers.contains_key(&key)
    }

    /// How many more timers may be started (`SV_CTIMERS`).
    pub fn timers_left(&self) -> usize { MAX_PM_TIMERS.saturating_sub(self.timers.len()) }

    /// Pick a NULLHANDLE timer's id for queue `hmq` and reserve it (a
    /// stopped placeholder in `timers`, replaced when the timer is
    /// recorded): two threads picking at once took the same id, and the
    /// second's timer replaced the first's (code review 2026-12-12). None
    /// when there are too many timers.
    fn reserve_null_timer(&mut self, hmq: u32) -> Option<u32> {
        if self.timers.len() >= MAX_PM_TIMERS { return None; }
        let id = (NULL_TIMER_ID_BASE..=u32::from(u16::MAX)).find(|id| !self.timers.contains_key(&(0, *id)))?;
        // Its queue with it, so WinStopTimer's owner check holds for the
        // reservation too.
        self.timers.insert((0, id), (Arc::new(TimerStop::default()), None));
        self.null_timer_queues.insert(id, hmq);
        Some(id)
    }

    /// Give a reserved id back, its timer not having started.
    fn unreserve_null_timer(&mut self, id: u32) {
        self.timers.remove(&(0, id));
        self.null_timer_queues.remove(&id);
    }

    /// Post timer `id`'s WM_TIMER for `hwnd` to `queue` (none: the queue of
    /// the window), unless one is waiting there already.
    fn post_timer(&self, queue: Option<u32>, hwnd: u32, id: u32) {
        let hmq = queue.or_else(|| self.find_hmq_for_hwnd(hwnd));
        let Some(mq_arc) = hmq.and_then(|hmq| self.get_mq(hmq)) else { return };
        let mut mq = mq_arc.lock_or_recover();
        let waiting = mq.messages.iter().any(|m| m.msg == WM_TIMER && m.hwnd == hwnd && m.mp1 == id);
        if !waiting {
            let _ = mq.post(OS2Message {
                hwnd, msg: WM_TIMER, mp1: id, mp2: 0,
                time: 0, x: 0, y: 0, wide: None,
            });
        }
    }

    /// Record a started timer, a NULLHANDLE one with its `queue`: the timer
    /// it replaces, or why it is refused. The window, and the cap, are
    /// checked again under the lock the timer is recorded under (ADR-0191
    /// rule 2): the window may have gone, or other timers come, since the
    /// first check.
    fn record_timer(&mut self, hwnd: u32, id: u32, queue: Option<u32>, timer: Timer) -> Result<Option<Timer>, u32> {
        if hwnd != 0 && !super::pm_error::valid_hwnd(self, hwnd) { return Err(PMERR_INVALID_HWND); }
        if !self.has_timer_room((hwnd, id)) { return Err(PMERR_INSUFFICIENT_MEMORY); }
        let replaced = self.timers.insert((hwnd, id), timer);
        if let Some(hmq) = queue { self.null_timer_queues.insert(id, hmq); }
        Ok(replaced)
    }
}

impl super::Loader {
    /// WinStartTimer: a thread that posts WM_TIMER every `dt_timeout` ms,
    /// until WinStopTimer or the window's end.
    ///
    /// A window of the session, or NULLHANDLE: a timer of the calling
    /// thread's queue, which gets a unique id (PM Reference). At most
    /// MAX_PM_TIMERS at once, the interval at least a clock tick, and at
    /// most one WM_TIMER of a timer waiting in its queue (code review
    /// 2026-12-03: a thread per call, without limit, spinning at 0 ms).
    pub(super) fn win_start_timer(&self, vcpu_id: u32, hwnd: u32, id_timer: u32, dt_timeout: u32) -> ApiResult {
        debug!("  [VCPU {}] WinStartTimer: hwnd={}, id={}, timeout={}ms", vcpu_id, hwnd, id_timer, dt_timeout);
        let Some(mut wm) = self.checked_hwnd(vcpu_id, hwnd, true) else { return ApiResult::Normal(0) };
        let (queue, id_timer) = if hwnd == 0 {
            let Some(hmq) = wm.thread_queue(vcpu_id) else { return ApiResult::Normal(0) };
            let Some(id) = wm.reserve_null_timer(hmq) else {
                drop(wm);
                return self.pm_fail(vcpu_id, PMERR_INSUFFICIENT_MEMORY);
            };
            (Some(hmq), id)
        } else {
            (None, id_timer)
        };
        let room = wm.has_timer_room((hwnd, id_timer));
        drop(wm);
        if !room { return self.pm_fail(vcpu_id, PMERR_INSUFFICIENT_MEMORY); }

        let stop = Arc::new(TimerStop::default());
        let Ok(thread) = self.spawn_timer_thread(&stop, queue, hwnd, id_timer, dt_timeout) else {
            if hwnd == 0 { self.shared.window_mgr.lock_or_recover().unreserve_null_timer(id_timer); }
            return self.pm_fail(vcpu_id, PMERR_INSUFFICIENT_MEMORY);
        };
        let recorded = self.shared.window_mgr.lock_or_recover()
            .record_timer(hwnd, id_timer, queue, (Arc::clone(&stop), Some(thread)));
        match recorded {
            // The timer there was under the same id ends once the new one
            // runs: a call that fails leaves it as it is.
            Ok(replaced) => {
                if let Some(other) = replaced { end_timer(other); }
                ApiResult::Normal(id_timer) // Return the timer ID
            }
            Err(code) => {
                stop.stop();
                self.pm_fail(vcpu_id, code)
            }
        }
    }

    /// The thread of a timer: every `dt_timeout` ms (rounded as DOSCALLS'
    /// timers are) a WM_TIMER, until `stop` or the process's end.
    fn spawn_timer_thread(&self, stop: &Arc<TimerStop>, queue: Option<u32>, hwnd: u32, id_timer: u32,
                          dt_timeout: u32) -> std::io::Result<thread::JoinHandle<()>> {
        let (stop, shared) = (Arc::clone(stop), Arc::clone(&self.shared));
        let timeout = super::dostimer::rounded_interval(dt_timeout);
        thread::Builder::new().name("pm-timer".into()).spawn(move || {
            while !stop.is_stopped() && !shared.exit_requested.load(std::sync::atomic::Ordering::Relaxed) {
                if stop.sleep(timeout) { break; }
                shared.window_mgr.lock_or_recover().post_timer(queue, hwnd, id_timer);
            }
        })
    }

    /// WinStopTimer: stop a timer and wait for its thread to end; FALSE
    /// for one that does not run. A `WM_TIMER` of it still in the queue
    /// goes ("no further messages are received from the stopped timer,
    /// even if it has timed out").
    pub(super) fn win_stop_timer(&self, vcpu_id: u32, hwnd: u32, id_timer: u32) -> ApiResult {
        // Checked and acted on under one lock (ADR-0191 rule 2).
        let Some(mut wm) = self.checked_hwnd(vcpu_id, hwnd, true) else { return ApiResult::Normal(0); };
        // A NULLHANDLE timer is its queue's thread's to stop.
        if hwnd == 0 {
            if let Some(&q) = wm.null_timer_queues.get(&id_timer)
                && Some(q) != wm.thread_queue(vcpu_id) {
                return ApiResult::Normal(0);
            }
            wm.null_timer_queues.remove(&id_timer);
        }
        let Some(timer) = wm.timers.remove(&(hwnd, id_timer)) else { return ApiResult::Normal(0) };
        let queue = if hwnd == 0 { wm.thread_queue(vcpu_id) } else { wm.find_hmq_for_hwnd(hwnd) };
        let queue = queue.and_then(|hmq| wm.get_mq(hmq));
        drop(wm); // Release lock before joining
        end_timer(timer);
        if let Some(mq) = queue {
            mq.lock_or_recover().messages.retain(|m| m.msg != WM_TIMER || m.hwnd != hwnd || m.mp1 != id_timer);
        }
        ApiResult::Normal(1)
    }
}

#[cfg(test)]
mod tests {
    use super::super::pm_win::tests::{TEST_CODEPAGE, write_stack};
    use super::super::mutex_ext::MutexExt;
    use super::super::vm_backend::mock::MockVcpu;
    use super::super::{ApiResult, Loader};

    /// Code review 2026-12-04: a NULLHANDLE timer is stopped only by its
    /// queue's thread, and ends with its queue.
    #[test]
    fn null_timers_belong_to_their_queue() {
        let loader = Loader::new_mock();
        let (q0, q1) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let (q0, q1) = (wm.create_mq(TEST_CODEPAGE), wm.create_mq(TEST_CODEPAGE));
            wm.tid_to_hmq.insert(0, q0);
            wm.tid_to_hmq.insert(1, q1);
            (q0, q1)
        };
        let mut vcpu = MockVcpu::new();
        let esp: u32 = 0x1000;
        vcpu.regs.rsp = esp as u64;
        write_stack(&loader, esp, &[0, 0, 0, 1000]);
        let ApiResult::Normal(id) = loader.handle_pmwin_call(&mut vcpu, 0, 884) else { panic!("WinStartTimer") };
        assert_ne!(id, 0);
        write_stack(&loader, esp, &[0, 0, id]);
        assert!(matches!(loader.handle_pmwin_call(&mut vcpu, 1, 885), ApiResult::Normal(0)), "another thread");
        assert!(loader.shared.window_mgr.lock_or_recover().timers.contains_key(&(0, id)));
        assert!(loader.shared.window_mgr.lock_or_recover().destroy_mq(0, q0));
        assert!(!loader.shared.window_mgr.lock_or_recover().timers.contains_key(&(0, id)), "gone with its queue");
        let _ = q1;
    }

    /// At the end every timer is stopped and its thread ends, also one that
    /// is due meanwhile (api_abuse: it was waited for under the lock it
    /// waited for).
    #[test]
    fn all_timers_end_though_one_is_due() {
        let loader = Loader::new_mock();
        let hmq = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(TEST_CODEPAGE);
            wm.tid_to_hmq.insert(0, hmq);
            hmq
        };
        for _ in 0..4 { assert!(matches!(loader.win_start_timer(0, 0, 0, 1), ApiResult::Normal(id) if id != 0)); }
        let threads = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            // All four are due and wait for the lock now.
            std::thread::sleep(std::time::Duration::from_millis(80));
            wm.stop_all_timers()
        };
        assert_eq!(threads.len(), 4);
        for t in threads { t.join().unwrap(); }
        let wm = loader.shared.window_mgr.lock_or_recover();
        assert!(wm.timers.is_empty() && wm.null_timer_queues.is_empty());
        assert!(wm.get_mq(hmq).is_some());
    }

    /// Code review 2026-12-12: two threads starting NULLHANDLE timers at
    /// once picked the same id, and the second's timer replaced the
    /// first's; ids are reserved where they are picked.
    #[test]
    fn null_timers_started_at_once_get_their_own_ids() {
        const EACH: usize = 40;
        let loader = Loader::new_mock();
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let (q0, q1) = (wm.create_mq(TEST_CODEPAGE), wm.create_mq(TEST_CODEPAGE));
            wm.tid_to_hmq.insert(0, q0);
            wm.tid_to_hmq.insert(1, q1);
        }
        let ids: Vec<u32> = std::thread::scope(|sc| {
            let start = |tid: u32| {
                let loader = &loader;
                sc.spawn(move || {
                    let mut vcpu = MockVcpu::new();
                    let esp: u32 = 0x1000 + tid * 0x100;
                    vcpu.regs.rsp = esp as u64;
                    (0..EACH).map(|_| {
                        write_stack(loader, esp, &[0, 0, 0, 60_000]);
                        let ApiResult::Normal(id) = loader.handle_pmwin_call(&mut vcpu, tid, 884) else { panic!("WinStartTimer") };
                        id
                    }).collect::<Vec<u32>>()
                })
            };
            let (a, b) = (start(0), start(1));
            a.join().expect("thread 0").into_iter().chain(b.join().expect("thread 1")).collect()
        });
        let distinct: std::collections::HashSet<u32> = ids.iter().copied().collect();
        assert_eq!(distinct.len(), 2 * EACH, "every timer its own id: {ids:?}");
        let wm = loader.shared.window_mgr.lock_or_recover();
        assert!(ids.iter().all(|id| wm.timers.get(&(0, *id)).is_some_and(|(_, h)| h.is_some())), "each recorded, running");
        for (stop, _) in wm.timers.values() { stop.stop(); }
    }
}
