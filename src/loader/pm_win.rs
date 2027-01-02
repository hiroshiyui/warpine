// SPDX-License-Identifier: GPL-3.0-or-later
//! The PMWIN dispatcher: a call's arguments are read here and handed to the
//! `win_…` method that does it, in the module of its subject (`pm_create.rs`
//! makes windows, `pm_msgqueue.rs` reads messages, `pm_paint.rs` paints, …).

use log::{debug, warn};

use super::constants::*;
use super::guest_ptr::GuestPtr;
use super::mutex_ext::MutexExt;
use super::pm_create::{CreateWindowArgs, StdWindowArgs};
use super::pm_msgqueue::MsgFilter;
use super::pm_types::{DeviceContext, PsOrigin};
use super::vm_backend::VcpuBackend;
use super::ApiResult;
use crate::lx::header::{RT_MESSAGE, RT_STRING};

/// `WinGetScreenPS`.
const ORD_WIN_GET_SCREEN_PS: u32 = 759;
/// PMWIN calls that make windows: WinLoadMenu (778), WinMessageBox (789),
/// WinCreateFrameControls (906), WinCreateMenu (907), WinCreateStdWindow (908), WinCreateWindow (909),
/// WinCreateDlg (922), WinDlgBox (923), WinLoadDlg (924), WinMessageBox2
/// (1015).
pub(super) const WINDOW_MAKING_CALLS: [u32; 10] = [778, 789, 906, 907, 908, 909, 922, 923, 924, 1015];

/// The calls that draw into the presentation space they name first:
/// WinDrawBitmap, WinDrawBorder, WinDrawPointer, WinFillRect, WinInvertRect,
/// WinDrawText.
const PS_DRAWING_CALLS: [u32; 6] = [730, 731, 732, 743, 767, 913];

impl super::Loader {
    pub(crate) fn handle_pmwin_call(&self, vcpu: &mut dyn VcpuBackend, vcpu_id: u32, ordinal: u32) -> ApiResult {
        let Ok(regs) = vcpu.get_regs() else { return super::api_dispatch::host_failure() };
        let esp = regs.rsp;
        // An argument past the end of guest memory reads 0, never a host
        // panic (code review 2026-12-03).
        let read_stack = |off: u64| -> u32 { self.guest_read::<u32>((esp.wrapping_add(off)) as u32).unwrap_or(0) };
        let result = self.pmwin_with(vcpu_id, ordinal, &read_stack);
        self.check_window_invariants("PMWIN", ordinal);
        result
    }

    /// In debug builds, the window manager's invariants after a call
    /// (ADR-0191 rule 5): a broken one panics, naming the call.
    pub(crate) fn check_window_invariants(&self, module: &str, ordinal: u32) {
        if cfg!(debug_assertions) && let Err(e) = self.shared.window_mgr.lock_or_recover().check_invariants() {
            panic!("{module}.{ordinal} left the window manager inconsistent: {e}");
        }
    }

    /// PMWIN call `ordinal` with its arguments read by `read_stack(offset)`
    /// as `_System` stack slots (the first argument at offset 4): from a
    /// 32-bit caller's stack, or a WE caller's arguments (ADR-0188).
    pub(crate) fn pmwin_with(&self, vcpu_id: u32, ordinal: u32, read_stack: &dyn Fn(u64) -> u32) -> ApiResult {
        let name = || super::descriptors::pm_dispatched("PMWIN")?.iter().find(|&&(_, o)| o == ordinal).map(|&(name, _)| name);
        let _in_call = if PS_DRAWING_CALLS.contains(&ordinal) {
            // The same rule as for the GPI calls (`pmgpi_with`): one thread
            // at a time.
            let hps = read_stack(4);
            let mut wm = self.shared.window_mgr.lock_or_recover();
            match wm.ps_map.get_mut(&hps) {
                Some(ps) if ps.draw.is_busy_for(vcpu_id) => {
                    drop(wm);
                    return self.pm_fail(vcpu_id, PMERR_PS_BUSY);
                }
                Some(ps) => {
                    ps.draw.begin_call(vcpu_id);
                    Some(super::pm_drawctl::InCall { loader: self, hps, tid: vcpu_id })
                }
                None => None,
            }
        } else { None };
        self.pm_checked(vcpu_id, name, || self.pmwin_call(vcpu_id, ordinal, read_stack))
    }

    fn pmwin_call(&self, vcpu_id: u32, ordinal: u32, read_stack: &dyn Fn(u64) -> u32) -> ApiResult {
        // The five arguments after `hab` of the rectangle calls; ones a call
        // does not take are read without failing (and ignored).
        let rect_args = || -> [u32; 5] { std::array::from_fn(|i| read_stack(8 + 4 * i as u64)) };
        // Argument `k` (0 the first) as a pointer at the program's width
        // (ADR-0213 stage 5a): whole for a WE program's in the
        // reservation area, `we_pm.rs`.
        let ptr = |k: usize| super::we_exec::pointer(k, read_stack(4 + 4 * k as u64));
        // The rectangle calls' three pointers after `hab`.
        let rect_ptrs = || -> [GuestPtr; 3] { std::array::from_fn(|i| ptr(1 + i)) };

        // A call on another program's window goes through the desktop
        // server (pm_remote.rs).
        if let Some(r) = self.remote_pmwin(vcpu_id, ordinal, &read_stack) {
            return r;
        }

        // The calls that make windows stop at MAX_WINDOWS (code review
        // 2026-12-04: past the handle space, new windows took the handles
        // of live ones or of another program's range).
        if WINDOW_MAKING_CALLS.contains(&ordinal)
            && self.shared.window_mgr.lock_or_recover().window_count() >= super::pm_types::MAX_WINDOWS {
            return self.pm_fail(vcpu_id, PMERR_INSUFFICIENT_MEMORY);
        }

        // While another thread holds the visible regions, what would change
        // them waits (pm_vislock.rs).
        if let Some(r) = self.wait_for_vis_regions(vcpu_id, ordinal) { return r; }

        match ordinal {
            763 => {
                // WinInitialize(flOptions)
                debug!("  [VCPU {}] WinInitialize called.", vcpu_id);
                ApiResult::Normal(MOCK_HAB)
            }
            888 => {
                // WinTerminate(hab)
                debug!("  [VCPU {}] WinTerminate called.", vcpu_id);
                ApiResult::Normal(1) // TRUE
            }
            716 => {
                // WinCreateMsgQueue(hab, cmsg)
                self.win_create_msg_queue(vcpu_id)
            }
            726 => {
                // WinDestroyMsgQueue(HMQ hmq)
                self.win_destroy_msg_queue(vcpu_id, read_stack(4))
            }
            926 => {
                // WinRegisterClass(hab, pszClassName, pfnWndProc, flStyle, cbWindowData)
                self.win_register_class(vcpu_id, ptr(1), read_stack(12), read_stack(16), read_stack(20))
            }
            908 => {
                // WinCreateStdWindow(hwndParent, flStyle, pflCreateFlags, pszClientClass, pszTitle, styleClient, hmod, idResources, phwndClient)
                self.win_create_std_window(vcpu_id, StdWindowArgs {
                    parent: read_stack(4),
                    style: read_stack(8),
                    pfc_flags_ptr: ptr(2),
                    psz_class_name_ptr: ptr(3),
                    psz_title_ptr: ptr(4),
                    client_style: read_stack(24),
                    hmod: read_stack(28),
                    id_resources: read_stack(32),
                    phwnd_client_ptr: ptr(8),
                })
            }
            915 => {
                // WinGetMsg(HAB hab, PQMSG pqmsg, HWND hwndFilter, ULONG msgFirst, ULONG msgLast)
                self.win_get_msg(vcpu_id, ordinal, read_stack(8),
                                 MsgFilter { hwnd: read_stack(12), first: read_stack(16), last: read_stack(20) })
            }
            918 => {
                // WinPeekMsg(HAB hab, PQMSG pqmsg, HWND hwndFilter, ULONG msgFirst, ULONG msgLast, ULONG fl)
                self.win_peek_msg(vcpu_id, ordinal, read_stack(8),
                                  MsgFilter { hwnd: read_stack(12), first: read_stack(16), last: read_stack(20) },
                                  read_stack(24))
            }
            912 => {
                // WinDispatchMsg(hab, pqmsg)
                self.win_dispatch_msg(vcpu_id, read_stack(8))
            }
            919 => {
                // WinPostMsg(hwnd, msg, mp1, mp2)
                self.win_post_msg(vcpu_id, read_stack(4), read_stack(8), super::we_exec::mparam(2, read_stack(12)),
                                  super::we_exec::mparam(3, read_stack(16)))
            }
            920 => {
                // WinSendMsg(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2):
                // synchronous, after the send hooks (pm_message.rs).
                let (mp1, mp2) = (super::we_exec::mparam(2, read_stack(12)), super::we_exec::mparam(3, read_stack(16)));
                self.win_send_msg(vcpu_id, read_stack(4), read_stack(8), mp1, mp2)
            }
            902 => {
                // WinPostQueueMsg(HMQ hmq, ULONG msg, MPARAM mp1, MPARAM mp2) -> BOOL
                self.win_post_queue_msg(vcpu_id, read_stack(4), read_stack(8), super::we_exec::mparam(2, read_stack(12)),
                                        super::we_exec::mparam(3, read_stack(16)))
            }
            901 => {
                // WinBroadcastMsg(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2, ULONG rgf) -> BOOL
                // A WE program's parameters whole, within the program
                // (ADR-0188 addendum 5) and to other programs (addendum 10).
                self.win_broadcast_msg(vcpu_id, read_stack(4), read_stack(8), super::we_exec::mparam(2, read_stack(12)),
                                       super::we_exec::mparam(3, read_stack(16)), read_stack(20))
            }
            761 => {
                // WinInSendMsg(HAB hab) -> BOOL
                self.win_in_send_msg(vcpu_id)
            }
            702 => {
                // WinBeginEnumWindows(HWND hwnd) -> HENUM (pm_enum.rs)
                self.win_begin_enum_windows(vcpu_id, read_stack(4))
            }
            756 => {
                // WinGetNextWindow(HENUM henum) -> HWND
                self.win_get_next_window(vcpu_id, read_stack(4))
            }
            737 => {
                // WinEndEnumWindows(HENUM henum) -> BOOL
                self.win_end_enum_windows(vcpu_id, read_stack(4))
            }
            897 => {
                // WinWaitMsg(HAB hab, ULONG msgFirst, ULONG msgLast) -> BOOL
                self.win_wait_msg(vcpu_id, read_stack(8), read_stack(12))
            }
            978 => {
                // WinWaitEventSem(HEV hev, ULONG ulTimeout) -> APIRET: as
                // DosWaitEventSem, running sent messages (pm_send.rs).
                let hev = read_stack(4);
                self.win_wait_sem(vcpu_id, 978, read_stack(8), self.sem_waker(hev), |ms| self.dos_wait_event_sem(hev, ms))
            }
            979 => {
                // WinRequestMutexSem(HMTX hmtx, ULONG ulTimeout) -> APIRET:
                // as DosRequestMutexSem, running sent messages.
                let hmtx = read_stack(4);
                self.win_wait_sem(vcpu_id, 979, read_stack(8), self.sem_waker(hmtx), |ms| self.dos_request_mutex_sem(vcpu_id, hmtx, ms))
            }
            861 => {
                // WinSetMsgInterest(HWND hwnd, ULONG ulMsgClass, LONG lControl) -> BOOL
                // (pm_interest.rs).
                let hwnd = read_stack(4);
                // check only: the window is looked up again when the hooks
                // have answered (msg_interest_done).
                if !self.pm_check_hwnd(vcpu_id, hwnd, false) { return ApiResult::Normal(0); }
                self.win_set_msg_interest(vcpu_id, super::pm_interest::InterestTarget::Window(hwnd), read_stack(8), read_stack(12))
            }
            853 => {
                // WinSetClassMsgInterest(HAB hab, PSZ pszClassName, ULONG ulMsgClass, LONG lControl) -> BOOL
                let p_class = ptr(1);
                if p_class.is_null() { return self.pm_fail(vcpu_id, PMERR_INVALID_PARAMETERS); }
                let class = self.string_at(p_class);
                self.win_set_msg_interest(vcpu_id, super::pm_interest::InterestTarget::Class(class), read_stack(12), read_stack(16))
            }
            862 => {
                // WinSetMsgMode(HAB hab, PSZ pszClassName, LONG lControl) -> BOOL
                let p_class = ptr(1);
                if p_class.is_null() { return self.pm_fail(vcpu_id, PMERR_INVALID_PARAMETERS); }
                self.win_set_msg_mode(vcpu_id, &self.string_at(p_class), read_stack(12))
            }
            870 => {
                // WinSetSynchroMode(HAB hab, LONG lMode) -> BOOL
                self.win_set_synchro_mode(vcpu_id, read_stack(8))
            }
            705 => {
                // WinCancelShutdown(HMQ hmq, BOOL fCancelAlways) -> BOOL
                self.win_cancel_shutdown(vcpu_id, read_stack(4))
            }
            824 => {
                // WinQueryQueueInfo(HMQ hmq, PMQINFO pmqiMqinfo, ULONG cbCopied) -> BOOL
                self.win_query_queue_info(vcpu_id, read_stack(4), ptr(1), read_stack(12))
            }
            820 => {
                // WinQueryObjectWindow(HWND hwndDesktop) -> HWND
                self.win_query_object_window(vcpu_id, read_stack(4))
            }
            // The system-modal window and physical input (pm_sysmodal.rs).
            872 => {
                // WinSetSysModalWindow(HWND hwndDesktop, HWND hwnd) -> BOOL
                self.win_set_sys_modal_window(vcpu_id, read_stack(4), read_stack(8))
            }
            827 => {
                // WinQuerySysModalWindow(HWND hwndDesktop) -> HWND
                self.win_query_sys_modal_window(vcpu_id, read_stack(4))
            }
            734 => {
                // WinEnablePhysInput(HWND hwndDesktop, BOOL fEnable) -> BOOL
                self.win_enable_phys_input(vcpu_id, read_stack(4), read_stack(8) != 0)
            }
            769 => {
                // WinIsPhysInputEnabled(HWND hwndDesktop) -> BOOL
                self.win_is_phys_input_enabled(vcpu_id, read_stack(4))
            }
            921 => {
                // WinSetKeyboardStateTable(HWND hwndDesktop, PBYTE abKeyStateTable, BOOL fSet) -> BOOL
                self.win_set_keyboard_state_table(vcpu_id, read_stack(4), ptr(1), read_stack(12) != 0)
            }
            928 => {
                // WinSetHook(HAB hab, HMQ hmq, LONG iHook, PFN pfnHook, HMODULE hmod) -> BOOL
                self.win_set_hook(vcpu_id, read_stack(8), read_stack(12) as i32, read_stack(16))
            }
            927 => {
                // WinReleaseHook(HAB hab, HMQ hmq, LONG iHook, PFN pfnHook, HMODULE hmod) -> BOOL
                self.win_release_hook(vcpu_id, read_stack(8), read_stack(12) as i32, read_stack(16))
            }
            905 => {
                // WinCallMsgFilter(HAB hab, PQMSG pqmsg, ULONG msgf) -> BOOL
                self.win_call_msg_filter(vcpu_id, read_stack(8), read_stack(12))
            }
            911 => {
                // WinDefWindowProc(hwnd, msg, mp1, mp2)
                // A WE program's parameter past 32 bits: a pointer, lowered
                // (ADR-0188 addendum 2).
                // (ADR-0188 addendum 2), one into the reservation area whole
                // for the handlers that take it there (ADR-0213 stage 5b).
                // check only: a message may come for a window that ends meanwhile.
                if !self.pm_check_hwnd(vcpu_id, read_stack(4), false) { return ApiResult::Normal(0); }
                self.with_builtin_mparams(super::we_exec::mparam(2, read_stack(12)), super::we_exec::mparam(3, read_stack(16)),
                                          |mp1, mp2| self.def_window_proc(vcpu_id, read_stack(4), read_stack(8), mp1, mp2))
                    .unwrap_or_else(|| self.pm_fail(vcpu_id, PMERR_PARAMETER_OUT_OF_RANGE))
            }
            703 => {
                // WinBeginPaint(HWND hwnd, HPS hps, PRECTL prclPaint) → HPS
                self.win_begin_paint(vcpu_id, read_stack(4), read_stack(8), ptr(2))
            }
            738 => {
                // WinEndPaint(hps)
                self.win_end_paint(vcpu_id, read_stack(4))
            }
            757 => {
                // WinGetPS(HWND hwnd) → HPS (freed by WinReleasePS); on the desktop
                // what WinGetScreenPS gives
                let hwnd = read_stack(4);
                if hwnd == HWND_DESKTOP && let Some(r) = self.pmwin_util_call(vcpu_id, ORD_WIN_GET_SCREEN_PS, read_stack) { return r; }
                // Checked and acted on under one lock (ADR-0191 rule 2).
                let Some(mut wm) = self.checked_hwnd(vcpu_id, hwnd, false) else { return ApiResult::Normal(0); };
                if wm.get_window(hwnd).is_none() { return ApiResult::Normal(0); }
                let hps = wm.create_ps(hwnd);
                if hps == 0 { drop(wm); return self.pm_fail(vcpu_id, PMERR_INSUFFICIENT_MEMORY); }
                if let Some(ps) = wm.ps_map.get_mut(&hps) { ps.origin = PsOrigin::Cached; }
                ApiResult::Normal(hps)
            }
            848 => {
                // WinReleasePS(HPS hps) → BOOL
                let hps = read_stack(4);
                let mut wm = self.shared.window_mgr.lock_or_recover();
                let ok = wm.ps_map.get(&hps).is_some_and(|ps| ps.origin == PsOrigin::Cached);
                if !ok {
                    drop(wm);
                    return self.pm_fail(vcpu_id, PMERR_INV_HPS);
                }
                wm.remove_ps(hps);
                ApiResult::Normal(1)
            }
            794 => {
                // WinOpenWindowDC(HWND hwnd) → HDC (one per window)
                let hwnd = read_stack(4);
                // Checked and acted on under one lock (ADR-0191 rule 2).
                let Some(mut wm) = self.checked_hwnd(vcpu_id, hwnd, false) else { return ApiResult::Normal(0); };
                if wm.get_window(hwnd).is_none() { return ApiResult::Normal(0); }
                if let Some(hdc) = wm.window_dc(hwnd) { return ApiResult::Normal(hdc); }
                let hdc = wm.open_dc(DeviceContext::Window(hwnd));
                drop(wm);
                self.window_dc_opened(vcpu_id, hwnd, hdc)
            }
            835 => {
                // WinQueryWindowDC(HWND hwnd) → HDC (0 if none was opened)
                let hwnd = read_stack(4);
                let Some(wm) = self.checked_hwnd(vcpu_id, hwnd, false) else { return ApiResult::Normal(0) };
                ApiResult::Normal(wm.window_dc(hwnd).unwrap_or(0))
            }
            730 => {
                // WinDrawBitmap(HPS hpsDst, HBITMAP hbm, PRECTL pwrcSrc, PPOINTL pptlDst,
                //               LONG clrFore, LONG clrBack, ULONG fl) → BOOL
                self.win_draw_bitmap(vcpu_id, read_stack(4), read_stack(8), (ptr(2), ptr(3)), (read_stack(20), read_stack(24)), read_stack(28))
            }
            753 => {
                // WinGetLastError(HAB hab): this thread's last PMERR_*, reset to 0.
                ApiResult::Normal(self.shared.pm_errors.take(vcpu_id))
            }
            789 => {
                // WinMessageBox(HWND hwndParent, HWND hwndOwner, PCSZ pszText,
                //               PCSZ pszCaption, ULONG idWindow, ULONG flStyle)
                self.win_message_box(vcpu_id, read_stack(4), read_stack(8), ptr(2), ptr(3), read_stack(20), read_stack(24))
            }
            1015 => {
                // WinMessageBox2(hwndParent, hwndOwner, pszText, pszTitle,
                // ulWindow, PMB2INFO): the box of an MB2INFO (pm_msgbox.rs).
                let hwnd_owner = read_stack(8);
                let (text_ptr, title_ptr, id, info) = (ptr(2), ptr(3), read_stack(20), ptr(5));
                // check only: the parent only says that the box is on the desktop.
                if !self.pm_check_hwnd(vcpu_id, read_stack(4), true) { return ApiResult::Normal(MBID_ERROR); }
                self.win_message_box2(vcpu_id, hwnd_owner, text_ptr, title_ptr, id, info)
            }
            883 => {
                // WinShowWindow(HWND hwnd, BOOL fShow)
                let hwnd = read_stack(4);
                let show = read_stack(8) != 0;
                debug!("  [VCPU {}] WinShowWindow hwnd={} show={}", vcpu_id, hwnd, show);
                // The user's kept backgrounds at a first show (ADR-0208).
                if show { self.apply_user_presparams_on_show(hwnd, true); }
                let Some(mut wm) = self.checked_hwnd(vcpu_id, hwnd, false) else { return ApiResult::Normal(0); };
                wm.show_window(hwnd, show);
                wm.place_waits(vcpu_id);
                ApiResult::Normal(1)
            }
            840 => {
                // WinQueryWindowRect(HWND hwnd, PRECTL prcl)
                self.win_query_window_rect(vcpu_id, read_stack(4), ptr(1))
            }
            728 => {
                // WinDestroyWindow(HWND hwnd): WM_DESTROY to the window and
                // its descendants, then they go (`pm_destroy.rs`).
                self.win_destroy_window(vcpu_id, read_stack(4))
            }
            772 => {
                // WinIsWindow(HAB hab, HWND hwnd)
                // The desktop and the object window are windows too.
                let is_window = super::pm_error::valid_hwnd(&self.shared.window_mgr.lock_or_recover(), read_stack(8));
                ApiResult::Normal(self.pm_check(vcpu_id, is_window, PMERR_INVALID_HWND) as u32)
            }
            884 => {
                // WinStartTimer(HAB hab, HWND hwnd, ULONG idTimer, ULONG dtTimeout)
                self.win_start_timer(vcpu_id, read_stack(8), read_stack(12), read_stack(16))
            }
            885 => {
                // WinStopTimer(HAB hab, HWND hwnd, ULONG idTimer)
                self.win_stop_timer(vcpu_id, read_stack(8), read_stack(12))
            }
            701 => {
                // WinAlarm(HWND hwndDesktop, ULONG rgfType)
                ApiResult::Normal(self.win_alarm(vcpu_id, read_stack(4), read_stack(8)) as u32)
            }
            707 => {
                // WinCloseClipbrd(HAB hab) (pm_clipboard.rs)
                self.win_close_clipbrd(vcpu_id)
            }
            857 => {
                // WinSetCp(HMQ hmq, ULONG idCodePage) -> BOOL
                let hmq = read_stack(4);
                let cp  = read_stack(8);
                debug!("  [VCPU {}] WinSetCp hmq={} cp={}", vcpu_id, hmq, cp);
                match self.win_set_cp(hmq, cp) {
                    Ok(old) => self.codepage_changed_hooks(vcpu_id, hmq, old, cp),
                    Err(code) => self.pm_fail(vcpu_id, code),
                }
            }
            811 => {
                // WinQueryCpList(HAB hab, ULONG ccpMax, PULONG prgcp) -> ULONG
                self.win_query_cp_list(vcpu_id, read_stack(8) as usize, ptr(2))
            }
            810 => {
                // WinQueryCp(HMQ hmq) -> ULONG (0 on error)
                let hmq = read_stack(4);
                let cp = self.win_query_cp(hmq);
                debug!("  [VCPU {}] WinQueryCp hmq={} -> {}", vcpu_id, hmq, cp);
                if cp == 0 { return self.pm_fail(vcpu_id, PMERR_INVALID_HMQ); }
                ApiResult::Normal(cp)
            }
            907 => {
                // WinCreateMenu(HWND hwndParent, PVOID pvmt)
                self.win_create_menu(vcpu_id, read_stack(4), ptr(1))
            }
            910 => {
                // WinDefDlgProc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
                // check only: as WinDefWindowProc.
                if !self.pm_check_hwnd(vcpu_id, read_stack(4), false) { return ApiResult::Normal(0); }
                self.with_builtin_mparams(super::we_exec::mparam(2, read_stack(12)), super::we_exec::mparam(3, read_stack(16)),
                                          |mp1, mp2| self.def_dlg_proc(read_stack(4), read_stack(8), mp1, mp2))
                    .unwrap_or_else(|| self.pm_fail(vcpu_id, PMERR_PARAMETER_OUT_OF_RANGE))
            }
            729 => {
                // WinDismissDlg(HWND hwndDlg, ULONG usResult)
                let hwnd   = read_stack(4);
                let result = read_stack(8);
                debug!("  [VCPU {}] WinDismissDlg hwnd={} result={}", vcpu_id, hwnd, result);
                self.win_dismiss_dlg(vcpu_id, hwnd, result)
            }
            923 => {
                // WinDlgBox(hwndParent, hwndOwner, pfnDlgProc, hmod, idDlg, pCreateParams)
                self.win_dlg_box(vcpu_id, read_stack(4), read_stack(8), read_stack(12), read_stack(16),
                                 read_stack(20), ptr(5))
            }
            733 => {
                // WinEmptyClipbrd(HAB hab)
                self.win_empty_clipbrd(vcpu_id)
            }
            743 => {
                // WinFillRect(HPS hps, PRECTL prcl, LONG lColor)
                self.win_fill_rect(vcpu_id, read_stack(4), ptr(1), read_stack(12))
            }
            766 => {
                // WinInvalidateRegion(HWND hwnd, HRGN hrgn, BOOL fIncludeChildren) (pm_region.rs)
                self.win_invalidate_region(vcpu_id, read_stack(4), read_stack(8), read_stack(12))
            }
            896 => {
                // WinValidateRegion(HWND hwnd, HRGN hrgn, BOOL fIncludeClippedChildren) (pm_region.rs)
                self.win_validate_region(vcpu_id, read_stack(4), read_stack(8), read_stack(12))
            }
            832 => {
                // WinQueryUpdateRegion(HWND hwnd, HRGN hrgn) (pm_region.rs)
                self.win_query_update_region(vcpu_id, read_stack(4), read_stack(8))
            }
            742 => {
                // WinExcludeUpdateRegion(HPS hps, HWND hwnd) (pm_region.rs)
                self.win_exclude_update_region(vcpu_id, read_stack(4), read_stack(8))
            }
            765 => {
                // WinInvalidateRect(HWND hwnd, PRECTL prcl, BOOL fIncludeChildren) (pm_paint.rs)
                self.win_invalidate_rect(vcpu_id, read_stack(4), ptr(1), read_stack(12))
            }
            895 => {
                // WinValidateRect(HWND hwnd, PRECTL prcl, BOOL fIncludeClippedChildren) (pm_paint.rs)
                self.win_validate_rect(vcpu_id, read_stack(4), ptr(1), read_stack(12))
            }
            831 => {
                // WinQueryUpdateRect(HWND hwnd, PRECTL prcl) (pm_paint.rs)
                self.win_query_update_rect(vcpu_id, read_stack(4), ptr(1))
            }
            849 => {
                // WinScrollWindow(hwnd, lDx, lDy, prclScroll, prclClip, hrgnUpdate, prclUpdate, flOptions)
                self.win_scroll_window(vcpu_id, read_stack(4), read_stack(8) as i32, read_stack(12) as i32,
                    ptr(3), ptr(4), read_stack(24), ptr(6), read_stack(32))
            }
            731 => {
                // WinDrawBorder(hps, prcl, cx, cy, clrFore, clrBack, flCmd) (pm_paint.rs)
                self.win_draw_border(vcpu_id, read_stack(4), ptr(1), read_stack(12) as i32,
                    read_stack(16) as i32, read_stack(20), read_stack(24), read_stack(28))
            }
            776 => {
                // WinLoadAccelTable(HAB hab, HMODULE hmod, ULONG idAccelTable)
                let table = self.load_accel_table(read_stack(8), read_stack(12));
                match table {
                    None => self.pm_fail(vcpu_id, PMERR_RESOURCE_NOT_FOUND),
                    Some(0) => self.pm_fail(vcpu_id, PMERR_HEAP_OUT_OF_MEMORY),
                    Some(haccel) => ApiResult::Normal(haccel),
                }
            }
            924 => {
                // WinLoadDlg(hwndParent, hwndOwner, pfnDlgProc, hmod, idDlg, pCreateParams)
                let pfn_dlg_proc = read_stack(12);
                let owner = self.shared.window_mgr.lock_or_recover().dialog_owner(read_stack(4), read_stack(8));
                let made = self.make_dialog(vcpu_id, read_stack(4), owner,
                    pfn_dlg_proc, read_stack(16), read_stack(20));
                if made.0 == 0 { return ApiResult::Normal(0); }
                // WM_INITDLG sent before WinLoadDlg returns (round eight R3).
                self.start_dialog(vcpu_id, made, pfn_dlg_proc, self.mparam_of(ptr(5)), false)
            }
            778 => {
                // WinLoadMenu(HWND hwndFrame, HMODULE hmod, ULONG idMenu)
                self.win_load_menu(vcpu_id, read_stack(4), read_stack(8), read_stack(12))
            }
            781 => {
                // WinLoadString(HAB hab, HMODULE hmod, ULONG id, LONG cchMax, PSZ pszBuffer) (pm_winmisc.rs)
                self.win_load_bundle_string(vcpu_id, RT_STRING, read_stack(8), read_stack(12),
                                            read_stack(16) as i32, ptr(4))
            }
            779 => {
                // WinLoadMessage(HAB hab, HMODULE hmod, ULONG id, LONG cchMax, PSZ pszBuffer) (pm_winmisc.rs)
                self.win_load_bundle_string(vcpu_id, RT_MESSAGE, read_stack(8), read_stack(12),
                                            read_stack(16) as i32, ptr(4))
            }
            793 => {
                // WinOpenClipbrd(HAB hab) (pm_clipboard.rs)
                self.win_open_clipbrd(vcpu_id)
            }
            851 => {
                // WinSetActiveWindow(HWND hwndDesktop, HWND hwnd) -> BOOL
                if !self.check_desktop_arg(vcpu_id, read_stack(4)) { return ApiResult::Normal(0); }
                let hwnd = read_stack(8);
                let Some(mut wm) = self.checked_hwnd(vcpu_id, hwnd, false) else { return ApiResult::Normal(0) };
                ApiResult::Normal(wm.set_active_window(hwnd) as u32)
            }
            860 => {
                // WinSetFocus(HWND hwndDesktop, HWND hwndNewFocus) -> BOOL
                if !self.check_desktop_arg(vcpu_id, read_stack(4)) { return ApiResult::Normal(0); }
                self.win_focus_change(vcpu_id, read_stack(8), 0)
            }
            746 => {
                // WinFocusChange(HWND hwndDesktop, HWND hwndNewFocus, ULONG flFocusChange) -> BOOL (pm_focus.rs)
                if !self.check_desktop_arg(vcpu_id, read_stack(4)) { return ApiResult::Normal(0); }
                self.win_focus_change(vcpu_id, read_stack(8), read_stack(12))
            }
            817 => {
                // WinQueryFocus(HWND hwndDesktop) -> HWND
                // The focus window, or the active frame's client when no
                // window has taken the focus explicitly; a minimized
                // frame, whose client is hidden, has it itself (round
                // seven P2).
                if !self.check_desktop_arg(vcpu_id, read_stack(4)) { return ApiResult::Normal(0); }
                let wm = self.shared.window_mgr.lock_or_recover();
                let target = wm.key_target();
                let minimized = wm.get_window(target).is_some_and(|w| w.style & WS_MINIMIZED != 0);
                ApiResult::Normal(if minimized { target } else { wm.frame_to_client.get(&target).copied().unwrap_or(target) })
            }
            799 => {
                // WinQueryActiveWindow(HWND hwndDesktop) -> HWND: this
                // program's active frame, or another program's (ADR-0052).
                if !self.check_desktop_arg(vcpu_id, read_stack(4)) { return ApiResult::Normal(0); }
                ApiResult::Normal(self.shared.window_mgr.lock_or_recover().active_window())
            }
            937 => {
                // WinPopupMenu(HWND hwndParent, HWND hwndOwner, HWND hwndMenu, LONG x, LONG y, LONG idItem, ULONG fs)
                let args = [read_stack(4), read_stack(8), read_stack(12), read_stack(16),
                            read_stack(20), read_stack(24), read_stack(28)];
                self.win_popup_menu(vcpu_id, args)
            }
            796 => {
                // WinProcessDlg(HWND hwndDlg)
                self.win_process_dlg(vcpu_id, read_stack(4))
            }
            804 => {
                // WinQueryCapture(HWND hwndDesktop) -> HWND
                if !self.check_desktop_arg(vcpu_id, read_stack(4)) { return ApiResult::Normal(0); }
                self.win_query_capture()
            }
            806 => {
                // WinQueryClipbrdData(HAB hab, ULONG fmt) (pm_clipboard.rs)
                self.win_query_clipbrd_data(vcpu_id, read_stack(8))
            }
            815 => {
                // WinQueryDlgItemText(HWND hwndDlg, ULONG idItem, LONG cchBufferMax, PCSZ pchBuffer)
                self.win_query_dlg_item_text(vcpu_id, read_stack(4), read_stack(8), read_stack(12) as usize, ptr(3))
            }
            828 => {
                // WinQuerySysPointer(HWND hwndDesktop, LONG iptr, BOOL fCopy)
                self.win_query_sys_pointer(vcpu_id, read_stack(4), read_stack(8), read_stack(12) != 0)
            }
            829 => {
                // WinQuerySysValue(HWND hwndDesktop, LONG iSysValue)
                if !self.check_desktop_arg(vcpu_id, read_stack(4)) { return ApiResult::Normal(0); }
                let sys_val = read_stack(8) as i32;
                if !super::pm_sysvalue::is_sys_value(sys_val) { return self.pm_fail(vcpu_id, PMERR_PARAMETER_OUT_OF_RANGE); }
                let v = self.pointer_sys_value(sys_val).unwrap_or_else(|| self.query_sys_value(sys_val));
                ApiResult::Normal(v as u32)
            }
            821 => {
                // WinQueryPointer(HWND hwndDesktop)
                self.win_query_pointer(vcpu_id, read_stack(4))
            }
            881 => {
                // WinShowPointer(HWND hwndDesktop, BOOL fShow)
                self.win_show_pointer(vcpu_id, read_stack(4), read_stack(8) != 0)
            }
            780 => {
                // WinLoadPointer(HWND hwndDesktop, HMODULE hmod, ULONG idres)
                self.win_load_pointer(vcpu_id, read_stack(4), read_stack(8), read_stack(12))
            }
            727 => {
                // WinDestroyPointer(HPOINTER hptr)
                self.win_destroy_pointer(vcpu_id, read_stack(4))
            }
            841 => {
                // WinQueryWindowText(HWND hwnd, LONG cchBufferMax, PCH pchBuffer)
                self.win_query_window_text(vcpu_id, read_stack(4), read_stack(8) as usize, ptr(2))
            }
            834 => {
                // WinQueryWindow(HWND hwnd, LONG lCode)
                let hwnd = read_stack(4);
                let code = read_stack(8) as i32;
                let Some(wm) = self.checked_hwnd(vcpu_id, hwnd, false) else { return ApiResult::Normal(0) };
                if !(QW_NEXT..=QW_FRAMEOWNER).contains(&code) {
                    drop(wm);
                    return self.pm_fail(vcpu_id, PMERR_PARAMETER_OUT_OF_RANGE);
                }
                let found = wm.query_window(hwnd, code);
                // The desktop's children are not in the window table, and
                // are other programs' too.
                let on_desktop = super::pm_message::is_desktop(hwnd) || wm.get_window(hwnd).is_some_and(|w| super::pm_message::is_desktop(w.parent));
                drop(wm);
                ApiResult::Normal(if found == 0 && on_desktop { self.query_main_window(hwnd, code) } else { found })
            }
            843 => {
                // WinQueryWindowULong(HWND hwnd, LONG index)
                let hwnd = read_stack(4);
                let index = read_stack(8) as i32;
                let Some(wm) = self.checked_window_word(vcpu_id, hwnd, index, 4) else { return ApiResult::Normal(0) };
                ApiResult::Normal(wm.query_window_ulong(hwnd, index))
            }
            844 => {
                // WinQueryWindowUShort(HWND hwnd, LONG index)
                let hwnd = read_stack(4);
                let index = read_stack(8) as i32;
                let Some(wm) = self.checked_window_word(vcpu_id, hwnd, index, 2) else { return ApiResult::Normal(0) };
                ApiResult::Normal(u32::from(wm.query_window_ushort(hwnd, index)))
            }
            903 => {
                // WinSendDlgItemMsg(HWND hwndDlg, ULONG idItem, ULONG msg, MPARAM mp1, MPARAM mp2)
                self.win_send_dlg_item_msg(vcpu_id, read_stack(4), read_stack(8), read_stack(12), read_stack(16),
                                           read_stack(20))
            }
            850 => {
                // WinSetAccelTable(HAB hab, HACCEL haccel, HWND hwnd)
                self.win_set_accel_table(vcpu_id, read_stack(8), read_stack(12))
            }
            852 => {
                // WinSetCapture(HWND hwndDesktop, HWND hwnd)
                if !self.check_desktop_arg(vcpu_id, read_stack(4)) { return ApiResult::Normal(0); }
                self.win_set_capture(vcpu_id, read_stack(8))
            }
            854 => {
                // WinSetClipbrdData(HAB hab, ULONG ulData, ULONG fmt, ULONG rgfFmtInfo)
                self.win_set_clipbrd_data(vcpu_id, read_stack(8), read_stack(12), read_stack(16))
            }
            859 => {
                // WinSetDlgItemText(HWND hwndDlg, ULONG idItem, PCSZ pszText)
                self.win_set_dlg_item_text(vcpu_id, read_stack(4), read_stack(8), ptr(2))
            }
            858 => {
                // WinSetDlgItemShort(HWND hwndDlg, ULONG idItem, USHORT usValue, BOOL fSigned) (pm_winmisc.rs)
                self.win_set_dlg_item_short(vcpu_id, read_stack(4), read_stack(8), read_stack(12) as u16, read_stack(16) != 0)
            }
            814 => {
                // WinQueryDlgItemShort(HWND hwndDlg, ULONG idItem, PSHORT psResult, BOOL fSigned) (pm_winmisc.rs)
                self.win_query_dlg_item_short(vcpu_id, read_stack(4), read_stack(8), ptr(2), read_stack(16) != 0)
            }
            873 => {
                // WinSetSysValue(HWND hwndDesktop, LONG iSysValue, LONG lValue)
                let hwnd = read_stack(4);
                let index = read_stack(8) as i32;
                let value = read_stack(12) as i32;
                self.set_sys_value(vcpu_id, hwnd, index, value)
            }
            715 => {
                // WinCreateCursor(HWND hwnd, LONG x, LONG y, LONG cx, LONG cy, ULONG fs, PRECTL prclClip)
                let rect = (read_stack(8) as i32, read_stack(12) as i32,
                            read_stack(16) as i32, read_stack(20) as i32);
                self.win_create_cursor(vcpu_id, read_stack(4), rect, read_stack(24), ptr(6))
            }
            880 => {
                // WinShowCursor(HWND hwnd, BOOL fShow) (pm_cursor.rs)
                self.win_show_cursor(vcpu_id, read_stack(4), read_stack(8) != 0)
            }
            725 => {
                // WinDestroyCursor(HWND hwnd) (pm_cursor.rs)
                self.win_destroy_cursor(vcpu_id, read_stack(4))
            }
            812 => {
                // WinQueryCursorInfo(HWND hwndDesktop, PCURSORINFO pCursorInfo) (pm_cursor.rs)
                self.win_query_cursor_info(vcpu_id, read_stack(4), ptr(1))
            }
            866 => {
                // WinSetPointer(HWND hwndDesktop, HPOINTER hptrNew)
                self.win_set_pointer(vcpu_id, read_stack(4), read_stack(8))
            }
            875 => {
                // WinSetWindowPos(HWND hwnd, HWND hwndInsertBehind, LONG x, LONG y, LONG cx, LONG cy, ULONG fl)
                self.win_set_window_pos(vcpu_id, super::pm_frame::Swp {
                    hwnd: read_stack(4), behind: read_stack(8), x: read_stack(12) as i32, y: read_stack(16) as i32,
                    cx: read_stack(20) as i32, cy: read_stack(24) as i32, fl: read_stack(28),
                })
            }
            863 => {
                // WinSetMultWindowPos(HAB hab, PSWP pswp, ULONG cswp) (pm_frame.rs)
                self.win_set_mult_window_pos(vcpu_id, ptr(1), read_stack(12))
            }
            877 => {
                // WinSetWindowText(HWND hwnd, PCSZ pszText)
                self.win_set_window_text(vcpu_id, read_stack(4), ptr(1))
            }
            878 => {
                // WinSetWindowULong(HWND hwnd, LONG index, ULONG ul)
                let hwnd = read_stack(4);
                let index = read_stack(8) as i32;
                let value = read_stack(12);
                // All bits of the word; QWL_STYLE is the style (pm_winmisc.rs).
                self.win_set_window_bits(vcpu_id, hwnd, index, value, u32::MAX)
            }
            874 => {
                // WinSetWindowBits(HWND hwnd, LONG index, ULONG flData, ULONG flMask) (pm_winmisc.rs)
                self.win_set_window_bits(vcpu_id, read_stack(4), read_stack(8) as i32, read_stack(12), read_stack(16))
            }
            833 => {
                // WinQueryVersion(HAB hab) (pm_winmisc.rs)
                self.win_query_version()
            }
            906 => {
                // WinCreateFrameControls(HWND hwndFrame, PFRAMECDATA pfcdata, PCSZ pszTitle) (pm_frame.rs)
                self.win_create_frame_controls(vcpu_id, read_stack(4), ptr(1), ptr(2))
            }
            704 => {
                // WinCalcFrameRect(HWND hwndFrame, PRECTL prcl, BOOL fClient) (pm_frame.rs)
                self.win_calc_frame_rect(vcpu_id, read_stack(4), ptr(1), read_stack(12) != 0)
            }
            745 => {
                // WinFlashWindow(HWND hwnd, BOOL fFlash) (pm_frame.rs)
                self.win_flash_window(vcpu_id, read_stack(4), read_stack(8) != 0)
            }
            713 => {
                // WinCreateAccelTable(HAB hab, PACCELTABLE pAccelTable) (pm_accel.rs)
                self.win_create_accel_table(vcpu_id, ptr(1))
            }
            723 => {
                // WinDestroyAccelTable(HACCEL haccel) (pm_accel.rs)
                self.win_destroy_accel_table(vcpu_id, read_stack(4))
            }
            709 => {
                // WinCopyAccelTable(HACCEL haccel, PACCELTABLE pAccelTable, ULONG cbCopyMax) (pm_accel.rs)
                self.win_copy_accel_table(vcpu_id, read_stack(4), ptr(1), read_stack(12))
            }
            798 => {
                // WinQueryAccelTable(HAB hab, HWND hwnd) (pm_accel.rs)
                self.win_query_accel_table(vcpu_id, read_stack(8))
            }
            879 => {
                // WinSetWindowUShort(HWND hwnd, LONG index, USHORT us)
                self.win_set_window_ushort(vcpu_id, read_stack(4), read_stack(8) as i32, read_stack(12) as u16)
            }
            904 => {
                // WinTranslateAccel(HAB hab, HWND hwnd, HACCEL haccel, PQMSG pqmsg)
                self.win_translate_accel(vcpu_id, read_stack(8), read_stack(12), read_stack(16))
            }
            892 => {
                // WinUpdateWindow(HWND hwnd): the window and its descendants
                // that need painting get WM_PAINT before the call returns
                // (pm_paint.rs).
                let hwnd = read_stack(4);
                // Checked and acted on under one lock (ADR-0191 rule 2).
                let Some(mut wm) = self.checked_hwnd(vcpu_id, hwnd, false) else { return ApiResult::Normal(0); };
                let controls = wm.queue_update_window(hwnd);
                let frame_hwnd = wm.client_to_frame(hwnd);
                wm.mark_dirty(frame_hwnd);
                drop(wm);
                for c in controls { self.repaint_control(c); }
                ApiResult::Normal(1)
            }
            899 => {
                // WinWindowFromID(HWND hwndParent, ULONG id)
                self.win_window_from_id(vcpu_id, read_stack(4), read_stack(8))
            }
            909 => {
                // WinCreateWindow(hwndParent, pszClass, pszName, flStyle,
                //                 x, y, cx, cy, hwndOwner, hwndInsertBehind,
                //                 id, pCtlData, pPresParams)
                self.win_create_window(vcpu_id, CreateWindowArgs {
                    hwnd_parent: read_stack(4),
                    class_ptr: ptr(1),
                    name_ptr: ptr(2),
                    fl_style: read_stack(16),
                    x: read_stack(20) as i32,
                    y: read_stack(24) as i32,
                    cx: read_stack(28) as i32,
                    cy: read_stack(32) as i32,
                    hwnd_owner: read_stack(36),
                    insert_behind: read_stack(40),
                    id: read_stack(44),
                    ctl_ptr: ptr(11),
                    pres_ptr: ptr(12),
                })
            }
            775 => {
                // WinIsWindowVisible(HWND hwnd) -> BOOL (pm_window.rs)
                self.win_is_window_visible(vcpu_id, read_stack(4))
            }
            842 => {
                // WinQueryWindowTextLength(HWND hwnd) -> LONG
                self.win_query_window_text_length(vcpu_id, read_stack(4))
            }
            865 => {
                // WinSetParent(HWND hwnd, HWND hwndNewParent, BOOL fRedraw) -> BOOL
                self.win_set_parent(vcpu_id, read_stack(4), read_stack(8))
            }
            864 => {
                // WinSetOwner(HWND hwnd, HWND hwndNewOwner) -> BOOL
                self.win_set_owner(vcpu_id, read_stack(4), read_stack(8))
            }
            839 => {
                // WinQueryWindowPtr(HWND hwnd, LONG index) -> PVOID
                self.win_query_window_ptr(vcpu_id, read_stack(4), read_stack(8) as i32)
            }
            876 => {
                // WinSetWindowPtr(HWND hwnd, LONG index, PVOID p) -> BOOL
                self.win_set_window_ptr(vcpu_id, read_stack(4), read_stack(8) as i32, ptr(2))
            }
            929 => {
                // WinSubclassWindow(HWND hwnd, PFNWP pfnwp) → PFNWP (old proc)
                self.win_subclass_window(vcpu_id, read_stack(4), read_stack(8))
            }
            735 => {
                // WinEnableWindow(HWND hwnd, BOOL fEnable) -> BOOL
                self.win_enable_window(vcpu_id, read_stack(4), read_stack(8) != 0)
            }
            // ── Presentation parameters (pm_presparam.rs) ──
            938 => {
                // WinSetPresParam(HWND hwnd, ULONG id, ULONG cbParam, PVOID pbParam) -> BOOL
                self.win_set_pres_param(vcpu_id, read_stack(4), read_stack(8), read_stack(12), ptr(3))
            }
            939 => {
                // WinQueryPresParam(HWND hwnd, ULONG id1, ULONG id2, PULONG pulId, ULONG cbBuf, PVOID pbBuf, ULONG fs) -> ULONG
                self.win_query_pres_param(vcpu_id, std::array::from_fn(|i| read_stack(4 + 4 * i as u64)), ptr(3), ptr(5))
            }
            940 => {
                // WinRemovePresParam(HWND hwnd, ULONG id) -> BOOL
                self.win_remove_pres_param(vcpu_id, read_stack(4), read_stack(8))
            }
            941 => {
                // WinRealizePalette(HWND hwnd, HPS hps, PULONG pcclr) -> LONG (pm_palette.rs)
                ApiResult::Normal(self.win_realize_palette(vcpu_id, read_stack(4), read_stack(8), ptr(2)))
            }
            784 => {
                // WinLockWindowUpdate(HWND hwndDesktop, HWND hwndLockUpdate) -> BOOL (pm_paint.rs)
                self.win_lock_window_update(vcpu_id, read_stack(4), read_stack(8))
            }
            1000 => {
                // WinQueryVisibleRegion(HWND hwnd, HRGN hrgn) -> ULONG (pm_visregion.rs)
                self.win_query_visible_region(vcpu_id, read_stack(4), read_stack(8))
            }
            1001 => {
                // WinSetVisibleRegionNotify(HWND hwnd, BOOL fEnable) -> BOOL
                self.win_set_visible_region_notify(vcpu_id, read_stack(4), read_stack(8) != 0)
            }
            736 => {
                // WinEnableWindowUpdate(HWND hwnd, BOOL fEnable) (pm_paint_style.rs)
                self.win_enable_window_update(vcpu_id, read_stack(4), read_stack(8) != 0)
            }
            773 => {
                // WinIsWindowEnabled(HWND hwnd) -> BOOL
                let hwnd = read_stack(4);
                // Checked and acted on under one lock (ADR-0191 rule 2).
                let Some(wm) = self.checked_hwnd(vcpu_id, hwnd, false) else { return ApiResult::Normal(0); };
                let enabled = wm.get_window(hwnd)
                    .map(|w| w.style & WS_DISABLED == 0)
                    .unwrap_or(false);
                ApiResult::Normal(enabled as u32)
            }
            837 => {
                // WinQueryWindowPos(HWND hwnd, PSWP pswp) -> BOOL
                self.win_query_window_pos(vcpu_id, read_stack(4), ptr(1))
            }
            913 => {
                // WinDrawText(HPS hps, LONG cchText, PCH lpchText, PRECTL prcl, LONG clrFore, LONG clrBack, ULONG flCmd)
                self.win_draw_text(vcpu_id, read_stack(4), read_stack(8) as i32, ptr(2), ptr(3),
                                   read_stack(20), read_stack(24), read_stack(28))
            }
            // ── Rectangle helpers (pm_rect.rs); the first argument is hab ──
            868 => {
                // WinSetRect(HAB hab, PRECTL prcl, LONG xLeft, LONG yBottom, LONG xRight, LONG yTop)
                ApiResult::Normal(self.win_rect_call(ordinal, rect_args(), rect_ptrs()))
            }
            869 => {
                // WinSetRectEmpty(HAB hab, PRECTL prcl)
                ApiResult::Normal(self.win_rect_call(ordinal, rect_args(), rect_ptrs()))
            }
            710 => {
                // WinCopyRect(HAB hab, PRECTL prclDst, PRECTL prclSrc)
                ApiResult::Normal(self.win_rect_call(ordinal, rect_args(), rect_ptrs()))
            }
            792 => {
                // WinOffsetRect(HAB hab, PRECTL prcl, LONG cx, LONG cy)
                ApiResult::Normal(self.win_rect_call(ordinal, rect_args(), rect_ptrs()))
            }
            762 => {
                // WinInflateRect(HAB hab, PRECTL prcl, LONG cx, LONG cy)
                ApiResult::Normal(self.win_rect_call(ordinal, rect_args(), rect_ptrs()))
            }
            797 => {
                // WinPtInRect(HAB hab, PRECTL prcl, PPOINTL pptl)
                ApiResult::Normal(self.win_rect_call(ordinal, rect_args(), rect_ptrs()))
            }
            764 => {
                // WinIntersectRect(HAB hab, PRECTL prclDst, PRECTL prclSrc1, PRECTL prclSrc2)
                ApiResult::Normal(self.win_rect_call(ordinal, rect_args(), rect_ptrs()))
            }
            891 => {
                // WinUnionRect(HAB hab, PRECTL prclDst, PRECTL prclSrc1, PRECTL prclSrc2)
                ApiResult::Normal(self.win_rect_call(ordinal, rect_args(), rect_ptrs()))
            }
            887 => {
                // WinSubtractRect(HAB hab, PRECTL prclDst, PRECTL prclSrc1, PRECTL prclSrc2)
                ApiResult::Normal(self.win_rect_call(ordinal, rect_args(), rect_ptrs()))
            }
            770 => {
                // WinIsRectEmpty(HAB hab, PRECTL prcl)
                ApiResult::Normal(self.win_rect_call(ordinal, rect_args(), rect_ptrs()))
            }
            741 => {
                // WinEqualRect(HAB hab, PRECTL prcl1, PRECTL prcl2)
                ApiResult::Normal(self.win_rect_call(ordinal, rect_args(), rect_ptrs()))
            }
            // ── Coordinates and lookups (pm_query.rs) ──
            788 => {
                // WinMapWindowPoints(HWND hwndFrom, HWND hwndTo, PPOINTL aptl, LONG cwpt) -> BOOL
                self.win_map_window_points(vcpu_id, read_stack(4), read_stack(8), ptr(2), read_stack(16) as i32)
            }
            900 => {
                // WinWindowFromPoint(HWND hwndParent, PPOINTL pptl, BOOL fChildren) -> HWND
                self.win_window_from_point(vcpu_id, read_stack(4), ptr(1), read_stack(12) != 0)
            }
            813 => {
                // WinQueryDesktopWindow(HAB hab, HDC hdc) -> HWND
                self.win_query_desktop_window(vcpu_id, read_stack(8))
            }
            800 => {
                // WinQueryAnchorBlock(HWND hwnd) -> HAB
                self.win_query_anchor_block(vcpu_id, read_stack(4))
            }
            768 => {
                // WinIsChild(HWND hwnd, HWND hwndParent) -> BOOL
                self.win_is_child(vcpu_id, read_stack(4), read_stack(8))
            }
            838 => {
                // WinQueryWindowProcess(HWND hwnd, PPID ppid, PTID ptid) -> BOOL
                self.win_query_window_process(vcpu_id, read_stack(4), ptr(1), ptr(2))
            }
            917 => {
                // WinMultWindowFromIDs(HWND hwndParent, PHWND ahwnd, ULONG idFirst, ULONG idLast) -> LONG
                self.win_mult_window_from_ids(vcpu_id, read_stack(4), ptr(1), read_stack(12), read_stack(16))
            }
            740 => {
                // WinEnumDlgItem(HWND hwndDlg, HWND hwnd, ULONG code) -> HWND
                self.win_enum_dlg_item(vcpu_id, read_stack(4), read_stack(8), read_stack(12))
            }
            805 => {
                // WinQueryClassName(HWND hwnd, LONG cchMax, PCH pch) -> LONG
                self.win_query_class_name(vcpu_id, read_stack(4), read_stack(8) as i32, ptr(2))
            }
            925 => {
                // WinQueryClassInfo(HAB hab, PCSZ pszClassName, PCLASSINFO pClassInfo) -> BOOL
                self.win_query_class_info(vcpu_id, ptr(1), read_stack(12))
            }
            // ── Input state (pm_keystate.rs) ──
            752 => {
                // WinGetKeyState(HWND hwndDesktop, LONG vkey) -> LONG
                self.win_get_key_state(vcpu_id, read_stack(4), read_stack(8))
            }
            758 => {
                // WinGetPhysKeyState(HWND hwndDesktop, LONG sc) -> LONG
                self.win_get_phys_key_state(vcpu_id, read_stack(4), read_stack(8))
            }
            818 => {
                // WinQueryMsgPos(HAB hab, PPOINTL pptl) -> BOOL
                self.win_query_msg_pos(vcpu_id, ptr(1))
            }
            819 => {
                // WinQueryMsgTime(HAB hab) -> ULONG
                self.win_query_msg_time(vcpu_id)
            }
            823 => {
                // WinQueryPointerPos(HWND hwndDesktop, PPOINTL pptl) -> BOOL
                self.win_query_pointer_pos(vcpu_id, read_stack(4), ptr(1))
            }
            867 => {
                // WinSetPointerPos(HWND hwndDesktop, LONG x, LONG y) -> BOOL
                self.win_set_pointer_pos(vcpu_id, read_stack(4), read_stack(8) as i32, read_stack(12) as i32)
            }
            825 => {
                // WinQueryQueueStatus(HWND hwndDesktop) → ULONG: the QS_*
                // kinds in the caller's queue (high word) and those added
                // since the last call (low word; pm_input.rs).
                let mut wm = self.shared.window_mgr.lock_or_recover();
                let hmq = wm.thread_queue(vcpu_id).unwrap_or(0);
                ApiResult::Normal(wm.queue_status(hmq))
            }
            // ── System colours (pm_syscolor.rs) ──
            826 => {
                // WinQuerySysColor(HWND hwndDesktop, LONG clr, LONG lReserved) -> LONG
                self.win_query_sys_color(vcpu_id, read_stack(4), read_stack(8) as i32, read_stack(12))
            }
            871 => {
                // WinSetSysColors(HWND hwndDesktop, ULONG flOptions, ULONG flFormat, LONG clrFirst, ULONG cColorData, PLONG pColorData) -> BOOL
                self.win_set_sys_colors(vcpu_id, std::array::from_fn(|i| read_stack(4 + 4 * i as u64)), ptr(5))
            }
            // ── Atom tables (pm_atom.rs) ──
            714 => {
                // WinCreateAtomTable(ULONG cbInitial, ULONG cBuckets) -> HATOMTBL
                self.win_create_atom_table(vcpu_id)
            }
            724 => {
                // WinDestroyAtomTable(HATOMTBL hAtomTbl) -> HATOMTBL
                self.win_destroy_atom_table(vcpu_id, read_stack(4))
            }
            830 => {
                // WinQuerySystemAtomTable() -> HATOMTBL
                self.win_query_system_atom_table()
            }
            700 => {
                // WinAddAtom(HATOMTBL hAtomTbl, PCSZ pszAtomName) -> ATOM
                self.win_add_atom(vcpu_id, read_stack(4), ptr(1))
            }
            744 => {
                // WinFindAtom(HATOMTBL hAtomTbl, PCSZ pszAtomName) -> ATOM
                self.win_find_atom(vcpu_id, read_stack(4), ptr(1))
            }
            721 => {
                // WinDeleteAtom(HATOMTBL hAtomTbl, ATOM atom) -> ATOM
                self.win_delete_atom(vcpu_id, read_stack(4), read_stack(8))
            }
            801 => {
                // WinQueryAtomLength(HATOMTBL hAtomTbl, ATOM atom) -> ULONG
                self.win_query_atom_length(vcpu_id, read_stack(4), read_stack(8))
            }
            802 => {
                // WinQueryAtomName(HATOMTBL hAtomTbl, ATOM atom, PSZ pchBuffer, ULONG cchBufferMax) -> ULONG
                self.win_query_atom_name(vcpu_id, read_stack(4), read_stack(8), ptr(2), read_stack(16))
            }
            803 => {
                // WinQueryAtomUsage(HATOMTBL hAtomTbl, ATOM atom) -> ULONG
                self.win_query_atom_usage(vcpu_id, read_stack(4), read_stack(8))
            }
            // ── Dynamic Data Exchange (pm_dde.rs) ──
            718 => {
                // WinDdeInitiate(HWND hwndClient, PCSZ pszAppName, PCSZ pszTopicName, PCONVCONTEXT pcctxt) -> BOOL
                self.win_dde_initiate(vcpu_id, read_stack(4), ptr(1), ptr(2), ptr(3))
            }
            720 => {
                // WinDdeRespond(HWND hwndClient, HWND hwndServer, PCSZ pszAppName, PCSZ pszTopicName, PCONVCONTEXT pcctxt) -> MRESULT
                self.win_dde_respond(vcpu_id, read_stack(4), read_stack(8), ptr(2), ptr(3), ptr(4))
            }
            719 => {
                // WinDdePostMsg(HWND hwndTo, HWND hwndFrom, ULONG wm, PDDESTRUCT pddest, ULONG flOptions) -> BOOL
                self.win_dde_post_msg(vcpu_id, read_stack(4), read_stack(8), read_stack(12), ptr(3), read_stack(20))
            }
            _ => {
                if let Some(r) = self.pmwin_util_call(vcpu_id, ordinal, &read_stack) { return r; }
                warn!("Warning: Unknown PMWIN Ordinal {} on VCPU {}", ordinal, vcpu_id);
                ApiResult::Normal(0)
            }
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::{Loader, ApiResult};
    use super::super::vm_backend::mock::MockVcpu;
    use super::super::mutex_ext::MutexExt;

    /// ADR-0191 addendum (rule 5 enforced): two threads drive the same
    /// windows from a seeded sequence (painted, timers started and stopped,
    /// destroyed under each other) and the window manager's invariants hold
    /// after every step (`handle_pmwin_call` checks them too).
    #[test]
    fn two_threads_on_shared_windows_keep_the_invariants() {
        const WIN_BEGIN_PAINT: u32 = 703;
        const WIN_END_PAINT: u32 = 738;
        const WIN_START_TIMER: u32 = 884;
        const WIN_STOP_TIMER: u32 = 885;
        let loader = Loader::new_mock();
        let pool: Vec<u32> = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            (0..8).map(|_| wm.create_window("WC_BUTTON".into(), super::super::constants::HWND_DESKTOP, 0)).collect()
        };
        std::thread::scope(|s| {
            for t in 0..2u32 {
                let (loader, pool) = (&loader, &pool);
                s.spawn(move || {
                    let (tid, esp, prcl) = (1 + t, 0x1000 + t * 0x400, 0x3000 + t * 0x100);
                    let call = |ordinal: u32, args: &[u32]| {
                        let mut v = MockVcpu::new();
                        v.regs.rsp = esp as u64;
                        for (i, &a) in args.iter().enumerate() { loader.guest_write::<u32>(esp + 4 + i as u32 * 4, a).unwrap(); }
                        loader.handle_pmwin_call(&mut v, tid, ordinal)
                    };
                    let mut x = 0x9E37_79B9u32.wrapping_mul(t + 1);
                    for _ in 0..300 {
                        x ^= x << 13;
                        x ^= x >> 17;
                        x ^= x << 5;
                        let h = pool[x as usize % pool.len()];
                        match (x >> 8) % 4 {
                            0 => if let ApiResult::Normal(hps) = call(WIN_BEGIN_PAINT, &[h, 0, prcl]) && hps != 0 {
                                call(WIN_END_PAINT, &[hps]);
                            },
                            1 => { call(WIN_START_TIMER, &[0, h, 1 + (x >> 16) % 3, 1000]); }
                            2 => { call(WIN_STOP_TIMER, &[0, h, 1 + (x >> 16) % 3]); }
                            _ => { loader.shared.window_mgr.lock_or_recover().destroy_window(h); }
                        }
                        if let Err(e) = loader.shared.window_mgr.lock_or_recover().check_invariants() {
                            panic!("thread {tid}: {e}");
                        }
                    }
                });
            }
        });
        // The timers left go with their windows.
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        for &h in &pool { wm.destroy_window(h); }
        assert!(wm.timers.is_empty(), "no timer outlives its window");
    }

    pub(crate) fn write_stack(loader: &Loader, esp: u32, args: &[u32]) {
        for (i, &a) in args.iter().enumerate() {
            loader.guest_write::<u32>(esp + 4 + i as u32 * 4, a).unwrap();
        }
    }

    /// Call a PMWIN API with `args` on the stack and return its plain result.
    pub(crate) fn call_pmwin(loader: &Loader, vcpu: &mut MockVcpu, ordinal: u32, args: &[u32]) -> u32 {
        call_pmwin_on(loader, vcpu, 0, ordinal, args)
    }

    /// [`call_pmwin`] from thread `tid`.
    pub(crate) fn call_pmwin_on(loader: &Loader, vcpu: &mut MockVcpu, tid: u32, ordinal: u32, args: &[u32]) -> u32 {
        let esp: u32 = 0x1000;
        vcpu.regs.rsp = esp as u64;
        write_stack(loader, esp, args);
        // The windows it places answer as by default.
        let result = loader.handle_pmwin_call(vcpu, tid, ordinal);
        match super::super::pm_place::tests::answered(loader, result, super::super::pm_place::tests::by_default) {
            ApiResult::Normal(v) => v,
            other => panic!("PMWIN ordinal {} returned {:?}", ordinal, other),
        }
    }

    /// Queue codepage for tests that create a queue without caring about it.
    pub(crate) const TEST_CODEPAGE: u32 = 437;

    pub(crate) const ORD_WIN_CREATE_MSG_QUEUE: u32 = 716;
    pub(crate) const ORD_WIN_QUERY_CP: u32 = 810;
    pub(crate) const ORD_WIN_SET_CP: u32 = 857;

    /// A std window with one entry field (id 7, text "ab") created through
    /// WinCreateWindow with an explicit owner. Returns `(frame, client, owner, entry)`.
    pub(crate) fn window_with_entry(loader: &Loader) -> (u32, u32, u32, u32) {
        let (frame, client, owner) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(TEST_CODEPAGE);
            wm.tid_to_hmq.insert(0, hmq);
            wm.register_class("App".into(), 0x1234, 0);
            let frame = wm.create_window("App".into(), 0, hmq);
            let client = wm.create_window("App".into(), frame, hmq);
            let owner = wm.create_window("App".into(), 0, hmq);
            wm.frame_to_client.insert(frame, client);
            wm.z_push_top(frame);
            wm.start_active(frame);
            (frame, client, owner)
        };
        // WC_ENTRYFIELD is passed the way the toolkit headers define it: as an atom.
        let (p_class, p_text) = (super::super::constants::WC_ENTRYFIELD_ATOM, 0x13100u32);
        for (i, b) in "ab\0".bytes().enumerate() {
            loader.guest_write::<u8>(p_text + i as u32, b).unwrap();
        }
        let mut vcpu = MockVcpu::new();
        let esp: u32 = 0x1000;
        vcpu.regs.rsp = esp as u64;
        // WinCreateWindow(parent, class, name, style, x, y, cx, cy, owner, behind, id, ctl, pres)
        write_stack(loader, esp, &[client, p_class, p_text, super::super::constants::WS_VISIBLE, 10, 200, 200, 25,
                                   owner, 0, 7, 0, 0]);
        let entry = match loader.handle_pmwin_call(&mut vcpu, 0, 909) {
            ApiResult::Normal(h) => h,
            _ => panic!("WinCreateWindow should return a handle"),
        };
        (frame, client, owner, entry)
    }

    /// Code review 2026-12-04: a program at MAX_WINDOWS gets no more
    /// windows (PMERR_INSUFFICIENT_MEMORY), so handles are never reused
    /// while live.
    #[test]
    fn window_creation_stops_at_max_windows() {
        let loader = Loader::new_mock();
        let (frame, client, owner, entry) = window_with_entry(&loader);
        assert_ne!(entry, 0);
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.thread_queue(0).unwrap();
            while wm.window_count() < super::super::pm_types::MAX_WINDOWS {
                wm.create_window("App".into(), 0, hmq);
            }
        }
        let mut vcpu = MockVcpu::new();
        let esp: u32 = 0x1000;
        vcpu.regs.rsp = esp as u64;
        write_stack(&loader, esp, &[client, super::super::constants::WC_ENTRYFIELD_ATOM, 0, 0, 0, 0, 10, 10,
                                    owner, 0, 8, 0, 0]);
        assert!(matches!(loader.handle_pmwin_call(&mut vcpu, 0, 909), ApiResult::Normal(0)));
        assert!(loader.shared.window_mgr.lock_or_recover().is_window(frame), "the others stay");
    }

    pub(crate) const ORD_WIN_DEF_WINDOW_PROC: u32 = 911;
    pub(crate) const ORD_WIN_GET_MSG: u32 = 915;
    pub(crate) const ORD_WIN_TRANSLATE_ACCEL: u32 = 904;

    /// A key press of F3 as `WM_CHAR` (mp1, mp2).
    pub(crate) fn f3_press() -> (u32, u32) {
        use super::super::constants::*;
        (KC_VIRTUALKEY | KC_SCANCODE | (1 << WM_CHAR_REPEAT_SHIFT) | (0x3D << WM_CHAR_SCANCODE_SHIFT),
         VK_F3 << WM_CHAR_VKEY_SHIFT)
    }

    pub(crate) fn read_qmsg(loader: &Loader, p: u32) -> (u32, u32, u32, u32) {
        let r = |o| loader.guest_read::<u32>(p + o).unwrap();
        (r(0), r(4), r(8), r(12))
    }

    pub(crate) const ORD_WIN_PEEK_MSG: u32 = 918;

    /// Call a PMWIN API with `args` on the stack and return its result as is.
    pub(crate) fn call_pmwin_raw(loader: &Loader, ordinal: u32, args: &[u32]) -> ApiResult {
        let mut vcpu = MockVcpu::new();
        let esp: u32 = 0x1000;
        vcpu.regs.rsp = esp as u64;
        write_stack(loader, esp, args);
        loader.handle_pmwin_call(&mut vcpu, 0, ordinal)
    }

    /// ADR-0191 rule 6, enforced for PMWIN (round three, E2), as the GPI
    /// table: each PMWIN call given a handle that names nothing at its first
    /// `HWND`, `HMQ`, `HPOINTER`, `HACCEL`, `HPS` or `HENUM` parameter (by
    /// the prototypes of `os2/pm*.h`; an `HAB` before it is passed as 0)
    /// must record a `PMERR_*` (`WinGetLastError`). The other arguments are
    /// 0; a call that runs guest code instead (a call chain) is not judged.
    #[test]
    fn every_pmwin_call_on_a_missing_handle_records_an_error() {
        const HEADERS: [&str; 5] = [include_str!("../../sdk/include/os2/pm.h"), include_str!("../../sdk/include/os2/pmctl.h"),
            include_str!("../../sdk/include/os2/pmshl.h"), include_str!("../../sdk/include/os2/pmhelp.h"),
            include_str!("../../sdk/include/os2/pmstddlg.h")];
        const HANDLES: [&str; 6] = ["HWND", "HMQ", "HPOINTER", "HACCEL", "HPS", "HENUM"];
        const BAD: u32 = 0xDEAD_0001;
        // Calls that answer a missing handle without an error, as the PM
        // Reference has them do, with the reason.
        const EXEMPT: &[(&str, &str)] = &[
            ("WinQueryQueueStatus", "its HWND is the desktop, unchecked: its page has no errors"),
        ];
        // Calls that check another argument before the handle, recording
        // that argument's error, with the reason.
        const OTHER_FIRST: &[(&str, &str)] = &[
            ("WinGetMsg", "the calling thread has no message queue (PMERR_NO_MSG_QUEUE), whatever the filter"),
            ("WinPeekMsg", "the calling thread has no message queue (PMERR_NO_MSG_QUEUE), whatever the filter"),
            ("WinTrackRect", "tracking needs the calling thread's message queue, which it has not"),
        ];
        use crate::loader::{PMERR_INVALID_HWND, PMERR_INVALID_HMQ, PMERR_INVALID_HPTR, PMERR_INVALID_HACCEL, PMERR_INV_HPS, PMERR_INVALID_HENUM};
        // Each handle type's own error (round four: any PMERR_* passed).
        let expected = |t: &str| match t {
            "HWND" => PMERR_INVALID_HWND, "HMQ" => PMERR_INVALID_HMQ, "HPOINTER" => PMERR_INVALID_HPTR,
            "HACCEL" => PMERR_INVALID_HACCEL, "HPS" => PMERR_INV_HPS, _ => PMERR_INVALID_HENUM,
        };
        // The prototype's parameter types, from the headers.
        let params = |name: &str| -> Option<Vec<String>> {
            let h = HEADERS.iter().find(|h| h.contains(&format!("APIENTRY {name}(")))?;
            let at = h.find(&format!("APIENTRY {name}("))? + "APIENTRY ".len() + name.len() + 1;
            let list = &h[at..at + h[at..].find(')')?];
            Some(list.split(',').map(|p| p.split_whitespace().next().unwrap_or("").to_string()).collect())
        };
        // Other pointers get writable scratch, so a NULL check cannot
        // answer before the handle's.
        const SCRATCH: u32 = 0x0030_0000;
        let mut silent = Vec::new();
        let mut wrong = Vec::new();
        let mut judged = 0;
        for &(name, ordinal) in super::super::descriptors::pm_dispatched("PMWIN").expect("the PMWIN table") {
            if EXEMPT.iter().any(|&(n, _)| n == name) { continue; }
            let Some(types) = params(name) else { continue };
            let Some(i) = types.iter().position(|t| HANDLES.contains(&t.as_str())) else { continue };
            let loader = Loader::new_mock();
            let mut args = [0u32; 10];
            for (k, t) in types.iter().enumerate().take(10) {
                if k != i && t.starts_with('P') && !HANDLES.contains(&t.as_str()) {
                    args[k] = SCRATCH + k as u32 * 0x1000;
                    loader.guest_write_bytes(args[k], &[0u8; 0x1000]).unwrap();
                }
            }
            args[i] = BAD;
            loader.shared.pm_errors.take(0);
            match call_pmwin_raw(&loader, ordinal, &args) {
                ApiResult::Normal(_) => {
                    judged += 1;
                    let got = loader.shared.pm_errors.take(0);
                    let want = expected(&types[i]);
                    if got == 0 { silent.push(name); }
                    else if got & 0xFFFF != want && !OTHER_FIRST.iter().any(|&(n, _)| n == name) {
                        wrong.push(format!("{name} ({}): {got:#x}, not {want:#x}", types[i]));
                    }
                }
                _ => continue,
            }
        }
        assert!(judged > 100, "too few PMWIN calls judged: {judged}");
        assert!(silent.is_empty(), "PMWIN calls that fail on a missing handle without an error ({}): {silent:?}", silent.len());
        assert!(wrong.is_empty(), "PMWIN calls recording another error than their handle's ({}):\n{}", wrong.len(), wrong.join("\n"));
    }

    /// A WE program's message parameter past 32 bits that is no pointer
    /// fails the calls that cannot carry it with an error recorded (round
    /// four: they returned 0 with none). A broadcast carries it, to other
    /// programs too (addendum 10).
    #[test]
    fn a_wide_parameter_no_call_can_carry_records_an_error() {
        use crate::loader::PMERR_PARAMETER_OUT_OF_RANGE;
        use super::super::constants::WM_USER;
        let loader = Loader::new_mock();
        let (_, client, _, _) = window_with_entry(&loader);
        const WIDE: u64 = 0x5_0000_0005; // past 32 bits, outside the high window
        for (ordinal, name, hwnd) in [(911, "WinDefWindowProc", client), (910, "WinDefDlgProc", client)] {
            loader.shared.pm_errors.take(0);
            super::super::we_exec::pass_whole_mparam(2, WIDE);
            let r = call_pmwin_raw(&loader, ordinal, &[hwnd, WM_USER, WIDE as u32, 0, 0]);
            assert!(matches!(r, ApiResult::Normal(0)), "{name}: {r:?}");
            assert_eq!(loader.shared.pm_errors.take(0) & 0xFFFF, PMERR_PARAMETER_OUT_OF_RANGE, "{name}");
        }
    }

    pub(crate) const ORD_WIN_SET_WINDOW_POS: u32 = 875;
    pub(crate) const ORD_WIN_QUERY_WINDOW_USHORT: u32 = 844;
    pub(crate) const ORD_WIN_SET_WINDOW_USHORT: u32 = 879;
    pub(crate) const ORD_WIN_QUERY_WINDOW_ULONG: u32 = 843;

    /// `window_with_entry` whose 640×480 frame at (50, 60) has a sizing
    /// border and minimize / maximize buttons.
    pub(crate) fn minmax_window(loader: &Loader) -> (u32, u32) {
        use super::super::constants::*;
        let (frame, client, _, _) = window_with_entry(loader);
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        let w = wm.get_window_mut(frame).unwrap();
        (w.x, w.y, w.cx, w.cy) = (50, 60, 640, 480);
        w.frame_flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER | FCF_MINBUTTON | FCF_MAXBUTTON;
        wm.layout_frame(frame);
        (frame, client)
    }

    /// The messages queued on thread 0's queue, removed from it, after what
    /// the windows are to be told of their places.
    pub(crate) fn drain_queue(loader: &Loader) -> Vec<(u32, u32, u32, u32)> {
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        let mut all = super::super::pm_place::tests::told(&mut wm);
        let mq = wm.get_mq(wm.tid_to_hmq[&0]).unwrap();
        let mut mq = mq.lock_or_recover();
        all.extend(mq.messages.drain(..).map(|m| (m.hwnd, m.msg, m.mp1, m.mp2)));
        all
    }

    pub(crate) const ORD_WIN_QUERY_WINDOW_POS: u32 = 837;

}
