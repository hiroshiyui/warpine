// SPDX-License-Identifier: GPL-3.0-or-later
//! PM timers: `WinStartTimer` and `WinStopTimer`. Each timer is a host
//! thread that posts `WM_TIMER` to its window's queue.

use std::sync::Arc;
use std::thread;

use log::debug;

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::pm_types::{OS2Message, TimerStop};
use super::ApiResult;

/// The most PM timers a process has at once (Warpine's limit; code
/// review 2026-12-03).
const MAX_PM_TIMERS: usize = 1024;

/// The first id a NULLHANDLE timer gets (above the ids programs use for
/// their windows' timers; Warpine's choice, unverified).
const NULL_TIMER_ID_BASE: u32 = 0x8000;

impl super::Loader {
    /// WinStartTimer: a thread that posts WM_TIMER every `dt_timeout` ms,
    /// until WinStopTimer or the window's end.
    pub(super) fn win_start_timer(&self, vcpu_id: u32, hwnd: u32, id_timer: u32, dt_timeout: u32) -> ApiResult {
        debug!("  [VCPU {}] WinStartTimer: hwnd={}, id={}, timeout={}ms", vcpu_id, hwnd, id_timer, dt_timeout);
        // A window of the session, or NULLHANDLE: a timer of the
        // calling thread's queue, which gets a unique id (PM
        // Reference). At most MAX_PM_TIMERS at once, the interval
        // at least a clock tick, and at most one WM_TIMER of a timer
        // waiting in its queue (code review 2026-12-03: a thread
        // per call, without limit, spinning at 0 ms).
        let Some(mut wm) = self.checked_hwnd(vcpu_id, hwnd, true) else { return ApiResult::Normal(0) };
        // A NULLHANDLE timer's id is reserved where it is picked (a
        // stopped placeholder in `timers`, replaced when the timer
        // is recorded): two threads picking at once took the same
        // id, and the second's timer replaced the first's (code
        // review 2026-12-12).
        let (target_hmq, id_timer) = {
            if hwnd == 0 {
                let Some(hmq) = wm.thread_queue(vcpu_id) else { return ApiResult::Normal(0) };
                if wm.timers.len() >= MAX_PM_TIMERS {
                    drop(wm);
                    return self.pm_fail(vcpu_id, PMERR_INSUFFICIENT_MEMORY);
                }
                let Some(id) = (NULL_TIMER_ID_BASE..=u32::from(u16::MAX))
                    .find(|id| !wm.timers.contains_key(&(0, *id))) else {
                    drop(wm);
                    return self.pm_fail(vcpu_id, PMERR_INSUFFICIENT_MEMORY);
                };
                // Its queue with it, so WinStopTimer's owner check
                // holds for the reservation too.
                wm.timers.insert((0, id), (Arc::new(TimerStop::default()), None));
                wm.null_timer_queues.insert(id, hmq);
                (Some(hmq), id)
            } else {
                (None, id_timer)
            }
        };
        let full = wm.timers.len() >= MAX_PM_TIMERS && !wm.timers.contains_key(&(hwnd, id_timer));
        drop(wm);
        // A reserved id given back on a failure before it is recorded.
        let unreserve = || if hwnd == 0 {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            wm.timers.remove(&(0, id_timer));
            wm.null_timer_queues.remove(&id_timer);
        };
        if full { return self.pm_fail(vcpu_id, PMERR_INSUFFICIENT_MEMORY); }

        let stop = Arc::new(TimerStop::default());
        let stop_clone = stop.clone();
        let shared = Arc::clone(&self.shared);

        // Stop any existing timer with the same id (immediate: its
        // thread sleeps on its TimerStop). A NULLHANDLE timer's id
        // is new: its reservation stays until the timer replaces it.
        let old = if hwnd == 0 { None } else { self.shared.window_mgr.lock_or_recover().timers.remove(&(hwnd, id_timer)) };
        if let Some((old_stop, old_handle)) = old {
            old_stop.stop();
            if let Some(h) = old_handle { let _ = h.join(); }
        }

        let timeout = super::dostimer::rounded_interval(dt_timeout);
        let spawned = thread::Builder::new().name("pm-timer".into()).spawn(move || {
            while !stop_clone.is_stopped()
                && !shared.exit_requested.load(std::sync::atomic::Ordering::Relaxed) {
                if stop_clone.sleep(timeout) { break; }
                let wm = shared.window_mgr.lock_or_recover();
                let hmq = target_hmq.or_else(|| wm.find_hmq_for_hwnd(hwnd));
                if let Some(hmq) = hmq
                    && let Some(mq_arc) = wm.get_mq(hmq) {
                        let mut mq = mq_arc.lock_or_recover();
                        let waiting = mq.messages.iter()
                            .any(|m| m.msg == WM_TIMER && m.hwnd == hwnd && m.mp1 == id_timer);
                        if !waiting {
                            let _ = mq.post(OS2Message {
                                hwnd, msg: WM_TIMER, mp1: id_timer, mp2: 0,
                                time: 0, x: 0, y: 0, wide: None,
                            });
                        }
                }
            }
        });
        let Ok(join_handle) = spawned else {
            unreserve();
            return self.pm_fail(vcpu_id, PMERR_INSUFFICIENT_MEMORY);
        };
        // The window, and the cap, checked again under the lock the
        // timer is recorded under (ADR-0191 rule 2): the window may
        // have gone, or other timers come, since the first check. A
        // timer another thread started meanwhile under the same id
        // is stopped, not left running unrecorded.
        let (refused, replaced) = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            if hwnd != 0 && !super::pm_error::valid_hwnd(&wm, hwnd) {
                (Some(PMERR_INVALID_HWND), None)
            } else if wm.timers.len() >= MAX_PM_TIMERS && !wm.timers.contains_key(&(hwnd, id_timer)) {
                (Some(PMERR_INSUFFICIENT_MEMORY), None)
            } else {
                let replaced = wm.timers.insert((hwnd, id_timer), (Arc::clone(&stop), Some(join_handle)));
                if let Some(hmq) = target_hmq { wm.null_timer_queues.insert(id_timer, hmq); }
                (None, replaced)
            }
        };
        if let Some((old_stop, old_handle)) = replaced {
            old_stop.stop();
            if let Some(h) = old_handle { let _ = h.join(); }
        }
        if let Some(code) = refused {
            stop.stop();
            return self.pm_fail(vcpu_id, code);
        }
        ApiResult::Normal(id_timer) // Return the timer ID
    }

    /// WinStopTimer: stop a timer and wait for its thread to end.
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
        if let Some((stop, handle)) = wm.timers.remove(&(hwnd, id_timer)) {
            stop.stop();
            drop(wm); // Release lock before joining
            if let Some(h) = handle { let _ = h.join(); }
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
