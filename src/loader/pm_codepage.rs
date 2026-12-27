// SPDX-License-Identifier: GPL-3.0-or-later
//! The codepages of PM text: a message queue's (`WinSetCp`, `WinQueryCp`,
//! `WinQueryCpList`), and which one a window's or a thread's text has.

use super::constants::*;
use super::guest_ptr::GuestPtr;
use super::mutex_ext::MutexExt;
use super::ApiResult;

impl super::Loader {
    /// The process codepage (`DosSetProcessCp`).
    pub(crate) fn process_codepage(&self) -> u32 {
        self.shared.active_codepage.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Codepage of PM text belonging to window `hwnd`: its message queue's
    /// (`WinSetCp`), else the process codepage.
    pub(crate) fn window_codepage(&self, hwnd: u32) -> u32 {
        self.shared.window_mgr.lock_or_recover().queue_codepage(hwnd)
            .unwrap_or_else(|| self.process_codepage())
    }

    /// Codepage of PM text passed by thread `vcpu_id` where no window says
    /// otherwise (a window being created, a message box): its message
    /// queue's, else the process codepage.
    pub(crate) fn thread_codepage(&self, vcpu_id: u32) -> u32 {
        let wm = self.shared.window_mgr.lock_or_recover();
        wm.tid_to_hmq.get(&vcpu_id).and_then(|&hmq| wm.get_mq(hmq))
            .map(|mq| mq.lock_or_recover().codepage)
            .unwrap_or_else(|| self.process_codepage())
    }

    /// WinSetCp: set the codepage of message queue `hmq`, and return the one
    /// before the call. A failed call changes nothing.
    ///
    /// The value is per queue and independent of the process codepage
    /// (`DosSetProcessCp`), as in PM: text of the queue's windows (window
    /// text, list items, typed characters) and of presentation spaces created
    /// afterwards for them is converted with it.
    ///
    /// Only the codepages the PM Reference lists (`WinQueryCpList`) are
    /// accepted; 0 is not one of them and is refused like any other
    /// (`PMERR_RESOURCE_NOT_FOUND`; the Reference gives 0 no meaning,
    /// unverified). An unknown queue is `PMERR_INVALID_HMQ`.
    pub(super) fn win_set_cp(&self, hmq: u32, cp: u32) -> Result<u32, u32> {
        let mq = self.shared.window_mgr.lock_or_recover().get_mq(hmq).ok_or(PMERR_INVALID_HMQ)?;
        if !super::stubs::is_pm_codepage(cp) { return Err(PMERR_RESOURCE_NOT_FOUND); }
        Ok(std::mem::replace(&mut mq.lock_or_recover().codepage, cp))
    }

    /// `WinSetCp`'s end: the code-page changed hooks (`HK_CODEPAGECHANGED`,
    /// `VOID CodePageChangedHook(HMQ, USHORT usOld, USHORT usNew)`) of
    /// queue `hmq`, "after setting the new code page" (the PM Reference),
    /// every one of them (their result is not looked at), then TRUE.
    pub(super) fn codepage_changed_hooks(&self, tid: u32, hmq: u32, old: u32, new: u32) -> ApiResult {
        use super::pm_hook::{CallChain, CallStep, ChainThen, HK_CODEPAGECHANGED};
        let procs = self.hooks_to_call(tid, hmq, HK_CODEPAGECHANGED);
        if procs.is_empty() {
            return ApiResult::Normal(1);
        }
        let steps = procs.into_iter()
            .map(|p| CallStep::hook(p, vec![hmq, old & 0xFFFF, new & 0xFFFF], false))
            .collect();
        self.start_chain(CallChain::new(tid, steps, true, ChainThen::Return(1)))
    }

    /// WinQueryCp: codepage of message queue `hmq`, or 0 for an unknown queue.
    pub(super) fn win_query_cp(&self, hmq: u32) -> u32 {
        let Some(mq) = self.shared.window_mgr.lock_or_recover().get_mq(hmq) else { return 0 };
        mq.lock_or_recover().codepage
    }

    /// WinQueryCpList: the codepages a message queue can use; up to `max` are
    /// written, and the number available is returned.
    pub(super) fn win_query_cp_list(&self, vcpu_id: u32, max: usize, list: GuestPtr) -> ApiResult {
        let cps = super::stubs::pm_codepages();
        if !list.is_null() {
            let out: Vec<u8> = cps.iter().take(max).flat_map(|cp| cp.to_le_bytes()).collect();
            if self.write_bytes_at(list, &out).is_none() {
                return self.pm_fail(vcpu_id, PMERR_INVALID_PARAMETERS);
            }
        }
        ApiResult::Normal(cps.len() as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::super::pm_hook::CallStep;
    use super::super::pm_win::tests::{ORD_WIN_CREATE_MSG_QUEUE, ORD_WIN_QUERY_CP, ORD_WIN_SET_CP, call_pmwin,
        call_pmwin_on};
    use super::super::mutex_ext::MutexExt;
    use super::super::vm_backend::mock::MockVcpu;
    use super::super::{ApiResult, Loader};

    /// `WinSetCp` calls the queue's code-page changed hooks after setting
    /// it, with `(hmq, old, new)`, every hook, then returns TRUE; without
    /// hooks it returns TRUE at once (round eight P2).
    #[test]
    fn win_set_cp_calls_the_codepage_changed_hooks_after_setting_it() {
        use super::super::pm_hook::{ChainThen, HK_CODEPAGECHANGED};
        let loader = Loader::new_mock();
        let hmq = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(0, hmq);
            hmq
        };
        assert!(matches!(loader.codepage_changed_hooks(0, hmq, 437, 850), ApiResult::Normal(1)), "no hook");
        for p in [0x7100, 0x7200] {
            assert!(loader.shared.window_mgr.lock_or_recover().hooks.set(hmq, HK_CODEPAGECHANGED, p));
        }
        let old = loader.win_set_cp(hmq, 850).expect("850 is a PM codepage");
        assert_eq!(old, 437);
        assert_eq!(loader.win_query_cp(hmq), 850, "set before the hooks run");
        let ApiResult::CallChain(c) = loader.codepage_changed_hooks(0, hmq, old, 850) else { panic!("a chain") };
        let calls: Vec<(u32, Vec<u32>, bool)> = c.steps.iter().map(|s| match s {
            CallStep::Guest { proc_addr, args, stop_on_true, .. } => (*proc_addr, args.clone(), *stop_on_true),
            other => panic!("{other:?}"),
        }).collect();
        assert_eq!(calls, [(0x7200, vec![hmq, 437, 850], false), (0x7100, vec![hmq, 437, 850], false)],
                   "the hook set last first; none stops the chain");
        assert_eq!(c.then, ChainThen::Return(1));
    }

    /// A new queue reports the process codepage in force when it was created.
    #[test]
    fn test_win_query_cp_starts_as_process_codepage() {
        use std::sync::atomic::Ordering;
        let loader = Loader::new_mock();
        loader.shared.active_codepage.store(850, Ordering::Relaxed);
        let mut vcpu = MockVcpu::new();
        let hmq = call_pmwin(&loader, &mut vcpu, ORD_WIN_CREATE_MSG_QUEUE, &[0, 0]);
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_QUERY_CP, &[hmq]), 850);
    }

    /// WinSetCp (857) with a supported codepage returns TRUE, WinQueryCp (810)
    /// reports it, and the process codepage is left alone.
    #[test]
    fn test_win_set_cp_supported() {
        use std::sync::atomic::Ordering;
        let loader = Loader::new_mock();
        loader.shared.active_codepage.store(437, Ordering::Relaxed);
        let mut vcpu = MockVcpu::new();
        let hmq = call_pmwin(&loader, &mut vcpu, ORD_WIN_CREATE_MSG_QUEUE, &[0, 0]);
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_CP, &[hmq, 932]), 1);
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_QUERY_CP, &[hmq]), 932);
        assert_eq!(loader.shared.active_codepage.load(Ordering::Relaxed), 437);
    }

    /// CP1004 is a PM codepage: a queue may use it, the process may not.
    #[test]
    fn test_win_set_cp_accepts_1004_and_cp_list_reports_it() {
        let loader = Loader::new_mock();
        let mut vcpu = MockVcpu::new();
        let hmq = call_pmwin(&loader, &mut vcpu, ORD_WIN_CREATE_MSG_QUEUE, &[0, 0]);
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_CP, &[hmq, 1004]), 1);
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_QUERY_CP, &[hmq]), 1004);
        assert_ne!(loader.dos_set_process_cp(1004), 0, "DosSetProcessCp refuses a PM-only codepage");

        // WinQueryCpList(hab, ccpMax, prgcp): the number available; at most ccpMax written.
        let list: u32 = 0x13300;
        let all = super::super::stubs::pm_codepages();
        assert!(all.contains(&1004) && all.contains(&850) && all.is_sorted());
        loader.guest_write::<u32>(list.wrapping_add(8), 0xFFFF_FFFF).unwrap();
        assert_eq!(call_pmwin(&loader, &mut vcpu, 811, &[0, 2, list]) as usize, all.len());
        assert_eq!(loader.guest_read::<u32>(list), Some(all[0]));
        assert_eq!(loader.guest_read::<u32>(list.wrapping_add(4)), Some(all[1]));
        assert_eq!(loader.guest_read::<u32>(list.wrapping_add(8)), Some(0xFFFF_FFFF), "ccpMax respected");
        assert_eq!(call_pmwin(&loader, &mut vcpu, 811, &[0, 0, 0]) as usize, all.len(), "count only");
    }

    /// The codepage belongs to the queue: setting one leaves another unchanged.
    #[test]
    fn test_win_set_cp_is_per_queue() {
        use std::sync::atomic::Ordering;
        let loader = Loader::new_mock();
        loader.shared.active_codepage.store(437, Ordering::Relaxed);
        let mut vcpu = MockVcpu::new();
        let hmq_a = call_pmwin(&loader, &mut vcpu, ORD_WIN_CREATE_MSG_QUEUE, &[0, 0]);
        // Another thread's queue (one queue per thread).
        let hmq_b = call_pmwin_on(&loader, &mut vcpu, 1, ORD_WIN_CREATE_MSG_QUEUE, &[0, 0]);
        assert_ne!(hmq_a, hmq_b);
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_CP, &[hmq_a, 850]), 1);
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_QUERY_CP, &[hmq_a]), 850);
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_QUERY_CP, &[hmq_b]), 437);
    }

    /// An unsupported codepage returns FALSE and changes nothing.
    #[test]
    fn test_win_set_cp_unsupported_codepage() {
        use std::sync::atomic::Ordering;
        let loader = Loader::new_mock();
        loader.shared.active_codepage.store(437, Ordering::Relaxed);
        let mut vcpu = MockVcpu::new();
        let hmq = call_pmwin(&loader, &mut vcpu, ORD_WIN_CREATE_MSG_QUEUE, &[0, 0]);
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_CP, &[hmq, 12345]), 0);
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_QUERY_CP, &[hmq]), 437);
        assert_eq!(loader.shared.active_codepage.load(Ordering::Relaxed), 437);
    }

    /// An unknown queue handle returns FALSE from WinSetCp and 0 from
    /// WinQueryCp, and must not be mistaken for a frame window (the old
    /// WinSetMenu arm at this ordinal would have attached a "menu").
    #[test]
    fn test_win_set_cp_invalid_queue() {
        use super::super::mutex_ext::MutexExt;
        let loader = Loader::new_mock();
        let frame = loader.shared.window_mgr.lock_or_recover()
            .create_window("WC_FRAME".to_string(), 0, 0);
        let mut vcpu = MockVcpu::new();
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_CP, &[0xDEAD, 850]), 0);
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_QUERY_CP, &[0xDEAD]), 0);
        // A window handle is not a queue handle.
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_CP, &[frame, 850]), 0);
        assert_eq!(loader.shared.window_mgr.lock_or_recover()
            .get_window(frame).unwrap().menu_hwnd, 0);
    }
}
