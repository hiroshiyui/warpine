// SPDX-License-Identifier: GPL-3.0-or-later
//
// OS/2 Presentation Manager PMWIN API handler methods.

use std::sync::Arc;
use std::thread;
use super::guest_ptr::GuestPtr;
use super::vm_backend::VcpuBackend;
use log::{debug, info, warn};

use super::constants::*;
use super::pm_remote::{AfterSent, SentMessage};

// ── Built-in class atom → canonical class name ────────────────────────────────

/// Bound guest-supplied window geometry `(x, y, cx, cy)` to
/// ±`MAX_WINDOW_COORD` (sizes to `0..=MAX_WINDOW_COORD`), so the arithmetic
/// on it elsewhere — hit tests, layout, the compositor — cannot overflow.
pub(super) fn bound_window_geometry(x: i32, y: i32, cx: i32, cy: i32) -> (i32, i32, i32, i32) {
    let pos = |v: i32| v.clamp(-MAX_WINDOW_COORD, MAX_WINDOW_COORD);
    let size = |v: i32| v.clamp(0, MAX_WINDOW_COORD);
    (pos(x), pos(y), size(cx), size(cy))
}

/// Resolve a WinCreateWindow `pszClass` argument.
///
/// OS/2 PM encodes built-in class atoms as `MAKEINTATOM(n) = 0xFFFF0000 | n`.
/// If `ptr` carries the `0xFFFF` high word (or is a small bare atom < 0x10000),
/// we map it to the canonical class-name string.  Otherwise `string` contains
/// the already-read guest class-name string.
pub(super) fn resolve_class_atom(ptr: u32, string: String) -> String {
    match ptr {
        WC_FRAME_ATOM      => "WC_FRAME".to_string(),
        WC_COMBOBOX_ATOM   => "WC_COMBOBOX".to_string(),
        WC_BUTTON_ATOM     => "WC_BUTTON".to_string(),
        WC_MENU_ATOM       => "WC_MENU".to_string(),
        WC_STATIC_ATOM     => "WC_STATIC".to_string(),
        WC_ENTRYFIELD_ATOM => "WC_ENTRYFIELD".to_string(),
        WC_LISTBOX_ATOM    => "WC_LISTBOX".to_string(),
        WC_SCROLLBAR_ATOM  => "WC_SCROLLBAR".to_string(),
        WC_TITLEBAR_ATOM   => "WC_TITLEBAR".to_string(),
        WC_MLE_ATOM        => "WC_MLE".to_string(),
        WC_SPINBUTTON_ATOM => "WC_SPINBUTTON".to_string(),
        WC_CONTAINER_ATOM  => "WC_CONTAINER".to_string(),
        WC_NOTEBOOK_ATOM   => "WC_NOTEBOOK".to_string(),
        WC_SLIDER_ATOM     => "WC_SLIDER".to_string(),
        WC_CIRCULARSLIDER_ATOM => "WC_CIRCULARSLIDER".to_string(),
        WC_VALUESET_ATOM   => "WC_VALUESET".to_string(),
        n if (n & 0xFFFF_0000) == 0xFFFF_0000
                           => format!("WC_ATOM_0x{:04X}", n & 0xFFFF),
        n if n < 0x10000   => format!("WC_ATOM_{}", n),
        _                  => string,
    }
}
use super::mutex_ext::MutexExt;
use super::pm_types::{OS2Message, WindowManager};
use super::ApiResult;
use crate::gui::GUIMessage;
use crate::gui::surface::{DrawOp, Mix};
use super::pm_types::{DeviceContext, PsOrigin, TimerStop};
use crate::lx::header::{RT_STRING, RT_MESSAGE, RT_MENU, RT_DIALOG, RT_ACCELTABLE};
use super::pm_types::MenuItem;

/// What [`super::Loader::take_message`] found: as [`Got`], with the
/// message itself.
#[derive(Debug, Clone)]
pub(super) enum Taken {
    Message(super::pm_types::OS2Message),
    Sent(SentMessage),
    HitTest(super::pm_input::HitAsk),
    /// As [`Got::AutoDispatch`]: taken out of the queue, to be sent.
    AutoDispatch([u32; 4], Option<[u64; 2]>),
    /// As [`Got::CheckFilter`].
    CheckFilter,
}

/// What [`super::Loader::next_message`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Got {
    /// A message, written to the `QMSG`: its number.
    Message(u32),
    /// A message another program sent, for the thread to run first.
    Sent(SentMessage),
    /// The pointer event at the head of the input queue waits for its
    /// window's `WM_HITTEST` answer: the thread asks, then reads again.
    HitTest(super::pm_input::HitAsk),
    /// A message to be dispatched to its window procedure at once
    /// (`SMI_AUTODISPATCH`, `pm_interest.rs`): `[hwnd, msg, mp1, mp2]`,
    /// taken from the queue; the thread sends it, then reads again.
    AutoDispatch([u32; 4], Option<[u64; 2]>),
    /// A message the check-filter hooks are to be asked about
    /// (`pm_checkfilter.rs`), left in the queue: the thread asks, then
    /// reads again.
    CheckFilter,
}

/// Whether queued message `m` is `read`, the copy a peek returned: the
/// same but for the time and position a message without them is stamped
/// with as it is read (`note_read`).
fn same_queued(m: &super::pm_types::OS2Message, read: &super::pm_types::OS2Message) -> bool {
    (m.hwnd, m.msg, m.mp1, m.mp2, m.wide) == (read.hwnd, read.msg, read.mp1, read.mp2, read.wide)
        && (m.time == 0 || (m.time, m.x, m.y) == (read.time, read.x, read.y))
}

/// The most PM timers a process has at once (Warpine's limit; code
/// review 2026-12-03).
const MAX_PM_TIMERS: usize = 1024;
/// The first id a NULLHANDLE timer gets (above the ids programs use for
/// their windows' timers; Warpine's choice, unverified).
const NULL_TIMER_ID_BASE: u32 = 0x8000;
/// A `WinCreateMenu` template's size field below a header (10 bytes)
/// reads 4096 bytes; no template is read past 64 KB.
const MENU_TEMPLATE_MIN: u32 = 10;
const MENU_TEMPLATE_GUESS: u32 = 4096;
const MAX_MENU_TEMPLATE: u32 = 64 * 1024;

/// The kernel's tables against each other (round eight K2, ADR-0193
/// rule 8): every mutex held is held by a running thread, and the pipe
/// table holds exactly the numbers the drive manager reserved for it.
/// Sound with other threads running (ADR-0193 addendum, round
/// forty-eight): a thread gives up its mutexes before the thread table says
/// it ended, and its number is never another's; the pipe table's lock is
/// held through every change of the two tables (`add_pipe_handle`,
/// `put_pipe_handle_at`, `close_pipe_handle`), so both are read under it. A
/// table whose lock is busy is left for a later call, as in
/// `check_kernel_invariants`. `handle_mgr` comes before `drive_mgr`.
pub fn cross_table_invariants(shared: &super::SharedState) -> Result<(), String> {
    compare_tables(shared, false).map(|_| ())
}

/// The comparisons of [`cross_table_invariants`]: whether each was made
/// (mutexes, pipes), or left as a table was busy; with `wait`, both are.
fn compare_tables(shared: &super::SharedState, wait: bool) -> Result<(bool, bool), String> {
    let held = shared.sem_mgr.lock_or_recover().held_mutexes();
    let threads = if wait { Some(shared.threads.table.lock_or_recover()) } else { shared.threads.table.try_lock().ok() };
    let stale: Option<Vec<(u32, u32)>> = threads.map(|threads| held.into_iter()
        .filter(|&(_, v)| !threads.is_running(super::threads::tid_of_vcpu(v))).collect());
    let mutexes = stale.is_some();
    // A thread that ended between the two looks gave up its mutexes
    // before the thread table said so (`owner_ended` first): looked at
    // again, only one still held is broken.
    if let Some(stale) = stale.filter(|s| !s.is_empty()) {
        let now = shared.sem_mgr.lock_or_recover().held_mutexes();
        if let Some((h, v)) = stale.iter().find(|p| now.contains(p)) {
            return Err(format!("mutex {h:#x} held by thread {} (vCPU {v}), which is not running",
                               super::threads::tid_of_vcpu(*v)));
        }
    }
    let hm = if wait { Some(shared.handle_mgr.lock_or_recover()) } else { shared.handle_mgr.try_lock() };
    let Some(hm) = hm else { return Ok((mutexes, false)) };
    let dm = if wait { Some(shared.drive_mgr.lock_or_recover()) } else { shared.drive_mgr.try_lock() };
    let Some(dm) = dm else { return Ok((mutexes, false)) };
    let (pipes, reserved) = (hm.numbers(), dm.pipe_handle_numbers());
    if pipes != reserved {
        return Err(format!("the pipe table holds {pipes:?}, the drive manager reserved {reserved:?}"));
    }
    Ok((mutexes, true))
}

/// At the process's end, after its threads ended (round eight K2): the
/// cross-table checks in debug builds; a broken one panics.
pub fn check_tables_at_end(shared: &super::SharedState) {
    if !cfg!(debug_assertions) { return; }
    // Mutexes of threads that ended went to the owner-died state, so
    // none is held now; pipes as after any call.
    // No later call looks again: the locks are waited for.
    if let Err(e) = compare_tables(shared, true) {
        panic!("the process ended with its kernel tables inconsistent with each other: {e}");
    }
}

/// PMWIN calls that make windows: WinLoadMenu (778), WinMessageBox (789),
/// WinCreateMenu (907), WinCreateStdWindow (908), WinCreateWindow (909),
/// WinCreateDlg (922), WinDlgBox (923), WinLoadDlg (924), WinMessageBox2
/// (1015).
const WINDOW_MAKING_CALLS: [u32; 9] = [778, 789, 907, 908, 909, 922, 923, 924, 1015];
/// Tables up to this many entries are checked after every call
/// (`check_kernel_invariants`); larger ones less often.
const KERNEL_CHECK_FULL: usize = 256;
/// Calls checked so far, for spacing the checks of large tables.
static KERNEL_CHECK_CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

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

    /// The kernel's tables' invariants (ADR-0193 rule 8), checked after
    /// each DOSCALLS call in debug builds: a call that leaves one broken
    /// panics there, naming itself. Each manager's lock is taken alone.
    pub(crate) fn check_kernel_invariants(&self, ordinal: u32) {
        if !cfg!(debug_assertions) { return; }
        // One table at a time: guards made inside one expression would all
        // live to its end, holding `sem_mgr` (40) while `queue_mgr` (30) is
        // taken.
        // A walk of every table after every call is quadratic in a program
        // filling a table (65,536 semaphores, `semquery_test`): past
        // `KERNEL_CHECK_FULL` entries a table is walked every
        // size / `KERNEL_CHECK_FULL` calls, so checking costs about the
        // same per call at any size.
        let calls = KERNEL_CHECK_CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let due = |size: usize| calls.is_multiple_of((size / KERNEL_CHECK_FULL).max(1) as u64);
        let check = |size: usize, run: &dyn Fn() -> Result<(), String>| if due(size) { run() } else { Ok(()) };
        let memory = { let m = self.shared.mem_mgr.lock_or_recover(); check(m.table_size(), &|| m.check_invariants()) };
        let queues = { let q = self.shared.queue_mgr.lock_or_recover(); check(q.table_size(), &|| q.check_invariants()) };
        let semaphores = { let s = self.shared.sem_mgr.lock_or_recover(); check(s.table_size(), &|| s.check_invariants()) };
        // These tables' locks are held across waits (a blocked thread's
        // bookkeeping, a file call in a FIFO's open): taken only if free,
        // a busy one checked at a later call.
        let threads = self.shared.threads.table.try_lock().map_or(Ok(()), |t| t.check_invariants());
        let crit = self.shared.threads.crit.try_lock().map_or(Ok(()), |c| c.check_invariants());
        let files = self.shared.drive_mgr.try_lock().map_or(Ok(()), |d| check(d.table_size(), &|| d.check_invariants()));
        for (what, r) in [("memory", memory), ("queues", queues), ("semaphores", semaphores), ("thread", threads),
                          ("critical section", crit), ("file handle", files)] {
            if let Err(e) = r { panic!("DOSCALLS.{ordinal} left the {what} table inconsistent: {e}"); }
        }
        // Across tables, spaced by the semaphore table's size, as the walks
        // above are.
        let sems = self.shared.sem_mgr.lock_or_recover().table_size();
        if due(sems) && let Err(e) = cross_table_invariants(&self.shared) {
            panic!("DOSCALLS.{ordinal} left the kernel's tables inconsistent with each other: {e}");
        }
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
                debug!("  [VCPU {}] WinCreateMsgQueue called.", vcpu_id);
                // The user's saved pointer settings, read before the window
                // manager's lock (ADR-0191 rule 5), for the program's first
                // queue; a value the program set itself stays.
                let saved = self.saved_pointer_values();
                let mut wm = self.shared.window_mgr.lock_or_recover();
                if wm.tid_to_hmq.is_empty() {
                    for (index, value) in saved { wm.sys_values.entry(index).or_insert(value); }
                }
                // One queue per thread: a second one fails with NULLHANDLE.
                if wm.thread_queue(vcpu_id).is_some() {
                    return self.pm_fail(vcpu_id, PMERR_MSG_QUEUE_ALREADY_EXISTS);
                }
                // The queue codepage starts as the process codepage.
                let cp = self.shared.active_codepage.load(std::sync::atomic::Ordering::Relaxed);
                let hmq = wm.create_mq(cp);
                wm.tid_to_hmq.insert(vcpu_id, hmq);
                ApiResult::Normal(hmq)
            }
            726 => {
                // WinDestroyMsgQueue(HMQ hmq): only the thread that created
                // the queue may destroy it (else FALSE, PMERR_INVALID_HMQ).
                let hmq = read_stack(4);
                debug!("  [VCPU {}] WinDestroyMsgQueue hmq={}", vcpu_id, hmq);
                let (destroyed, refused) = {
                    let mut wm = self.shared.window_mgr.lock_or_recover();
                    let refused = if wm.thread_queue(vcpu_id) == Some(hmq) { wm.drain_sent(hmq) } else { Vec::new() };
                    (wm.destroy_mq(vcpu_id, hmq), refused)
                };
                // Messages other programs sent to it will not run.
                self.refuse_sent(refused);
                if !destroyed { return self.pm_fail(vcpu_id, PMERR_INVALID_HMQ); }
                ApiResult::Normal(1)
            }
            926 => {
                // WinRegisterClass(hab, pszClassName, pfnWndProc, flStyle, cbWindowData)
                let _hab = read_stack(4);
                let psz_class_name_ptr = ptr(1);
                let pfn_wp = read_stack(12);
                let style = read_stack(16);
                let cb_window_data = read_stack(20);
                let name = self.string_at(psz_class_name_ptr);
                debug!("  [VCPU {}] WinRegisterClass: name='{}', pfn_wp=0x{:08X}", vcpu_id, name, pfn_wp);
                let mut wm = self.shared.window_mgr.lock_or_recover();
                wm.register_class(name.clone(), pfn_wp, style);
                wm.set_class_window_data(&name, cb_window_data);
                ApiResult::Normal(1) // TRUE
            }
            908 => {
                // WinCreateStdWindow(hwndParent, flStyle, pflCreateFlags, pszClientClass, pszTitle, styleClient, hmod, idResources, phwndClient)
                let parent = read_stack(4);
                // A parent that is no window (PMERR_INVALID_HWND), as
                // WinCreateWindow refuses one; NULL taken as before (round
                // three's PMWIN table).
                // check only: the frame is made in steps that send messages,
                // each looking its parent up again; a parent gone fails there.
                if !self.pm_check_hwnd(vcpu_id, parent, true) { return ApiResult::Normal(0); }
                let style = read_stack(8);
                let pfc_flags_ptr = ptr(2);
                let psz_class_name_ptr = ptr(3);
                let psz_title_ptr = ptr(4);
                let client_style = read_stack(24);
                let hmod = read_stack(28);
                let id_resources = read_stack(32);
                let phwnd_client_ptr = ptr(8);
                // The client's handle goes there: checked before anything is
                // made (ADR-0193 rule 6).
                if !phwnd_client_ptr.is_null() && !self.output_ok_at(phwnd_client_ptr, 4) {
                    return self.pm_fail(vcpu_id, PMERR_INVALID_PARAMETERS);
                }
                let class_name = self.string_at(psz_class_name_ptr);
                let title = if !psz_title_ptr.is_null() {
                    self.string_cp_at(psz_title_ptr, self.thread_codepage(vcpu_id))
                } else { "Warpine Window".to_string() };
                // VDR-C1: read the flCreateFlags (FCF_* bits) from the PULONG argument.
                let fl_create_flags = if !pfc_flags_ptr.is_null() {
                    self.read_at::<u32>(pfc_flags_ptr).unwrap_or(0)
                } else { 0 };
                debug!("  [VCPU {}] WinCreateStdWindow: class='{}', title='{}', parent=0x{:08X}, style=0x{:08X}, fcf=0x{:08X}", vcpu_id, class_name, title, parent, style, fl_create_flags);

                // FCF_MENU: the frame loads its menu bar from the RT_MENU resource
                // whose id is the idResources argument. A missing resource simply
                // leaves the frame without a menu.
                let fcf_menu_items = if fl_create_flags & FCF_MENU != 0 {
                    self.load_menu_resource(hmod, id_resources, vcpu_id)
                } else { None };
                // FCF_ACCELTABLE: the frame's accelerator table is the RT_ACCELTABLE
                // resource with the same id.
                let fcf_accel = if fl_create_flags & FCF_ACCELTABLE != 0 {
                    self.load_accel_table(hmod, id_resources)
                } else { None };
                // FCF_ICON: the frame's icon is the RT_POINTER resource with
                // that id (set once the frame exists, below).
                let fcf_icon = if fl_create_flags & FCF_ICON != 0 {
                    self.load_frame_icon(hmod, id_resources, vcpu_id)
                } else { None };

                // The switch-list title, in the thread's codepage (taken
                // before the window manager is locked).
                let tasklist_title = (fl_create_flags & FCF_TASKLIST != 0)
                    .then(|| (super::codepage::cp_encode(&title, self.thread_codepage(vcpu_id)), title.clone()));
                // Taken before the window manager is locked (it locks it).
                let thread_cp = self.thread_codepage(vcpu_id);
                let (h_frame, h_client, pfn_wp_client, start) = {
                    let mut wm = self.shared.window_mgr.lock_or_recover();
                    let hmq = wm.tid_to_hmq.get(&vcpu_id).copied().unwrap_or(0);
                    let h_frame = wm.create_window(class_name.clone(), parent, hmq);
                    // The first frame takes WinStartApp's options (pm_startapp.rs).
                    let start = wm.start_options.take();
                    let h_client = wm.create_window(class_name.clone(), h_frame, hmq);
                    wm.frame_to_client.insert(h_frame, h_client);
                    // Initialise both windows to the default SDL window size so that
                    // WinQueryWindowRect returns correct dimensions before the first resize.
                    // Default placement: cascade from the desktop's top-left corner
                    // so successive windows do not stack exactly on top of each other.
                    let area = wm.work_area();
                    let (def_x, def_y) = default_frame_pos(
                        wm.frame_to_client.len() - 1, FRAME_DEFAULT_CX, FRAME_DEFAULT_CY, area);
                    if let Some(win) = wm.get_window_mut(h_frame)  {
                        win.x = def_x; win.y = def_y;
                        win.cx = FRAME_DEFAULT_CX; win.cy = FRAME_DEFAULT_CY;
                        win.frame_flags = fl_create_flags;
                        // ulFrameId: the frame window's identifier, as well
                        // as its resources' (PM Reference).
                        win.id = id_resources & 0xFFFF;
                        // The frame's FS_* border style follows its flags,
                        // as WM_UPDATEFRAME reads it back (pm_frame.rs).
                        win.style = style | super::pm_frame::border_style(fl_create_flags);
                        win.visible = style & WS_VISIBLE != 0;
                        win.text = title.clone();
                        if let Some((_, x, y, cx, cy)) = start.as_ref().and_then(|s| s.swp).filter(|s| s.3 > 0 && s.4 > 0) {
                            (win.x, win.y, win.cx, win.cy) = (x, y, cx, cy);
                        }
                        // The frame runs the system frame procedure, not the
                        // client's (subclassing gives it one: pm_window.rs).
                        win.pfn_wp = 0;
                    }
                    // The client takes flClientStyle (the PM Guide's samples
                    // pass WS_VISIBLE there to "make client window visible").
                    let class_style = wm.class_window_style(&class_name);
                    if let Some(win) = wm.get_window_mut(h_client) {
                        // A standard frame's client is its frame control FID_CLIENT.
                        win.id = FID_CLIENT;
                        win.style = client_style | class_style;
                        win.visible = client_style & WS_VISIBLE != 0;
                    }
                    if let Some(items) = fcf_menu_items {
                        let h_menu = wm.create_window("#Menu".to_string(), h_frame, 0);
                        if let Some(win) = wm.get_window_mut(h_menu) {
                            win.menu_items = items;
                            win.id = FID_MENU;
                            win.owner = h_frame;
                        }
                        if let Some(win) = wm.get_window_mut(h_frame) { win.menu_hwnd = h_menu; }
                    }
                    if let Some(haccel) = fcf_accel {
                        wm.set_window_accel(h_frame, haccel);
                    }
                    // FCF_VERTSCROLL / FCF_HORZSCROLL (pm_frame.rs).
                    Self::add_frame_scroll_bars(&mut wm, h_frame, fl_create_flags, hmq);
                    // The title bar, system menu and min / max controls (ADR-0142).
                    Self::add_frame_title_controls(&mut wm, h_frame, fl_create_flags, hmq);
                    // Client fills the frame below the title bar and menu bar.
                    wm.layout_frame(h_frame);
                    // VDR-B1/E1: register in Z-order stack (top-most) and set focus.
                    wm.z_push_top(h_frame);
                    let background = start.as_ref().is_some_and(|s| s.options & super::pm_startapp::SAF_BACKGROUND != 0);
                    if !background { wm.focused_hwnd = h_frame; }
                    // FCF_TASKLIST: a switch-list entry with the frame's
                    // title (WinStartApp's, if it gave one), removed with the
                    // frame (pm_switch.rs). A full list leaves the frame
                    // without one.
                    let tasklist_title = match (tasklist_title, start.as_ref().and_then(|s| s.title.clone())) {
                        (Some(_), Some(t)) => Some((t.clone(), super::codepage::cp_decode(&t, thread_cp))),
                        (t, _) => t,
                    };
                    if let Some((bytes, text)) = tasklist_title {
                        wm.add_frame_switch(h_frame, bytes, text);
                    }

                    // The frame is composited once it has a surface.
                    wm.frame_surface(h_frame);

                    // The new client is invalid: it paints on creation,
                    // the frame having it erase its background first.
                    wm.invalidate(h_client, None, false);
                    wm.queue_erase_background(h_client);

                    let pfn_wp = wm.get_window(h_client).map(|w| w.pfn_wp).unwrap_or(0);
                    (h_frame, h_client, pfn_wp, start)
                };
                if let Some(hptr) = fcf_icon { self.frame_icon_message(h_frame, WM_SETICON, hptr); }
                // WinStartApp's pszIcon, over FCF_ICON's (round seven P6).
                if let Some(hptr) = start.as_ref().and_then(|s| s.icon.as_deref()).and_then(|i| self.start_icon(vcpu_id, i)) {
                    self.frame_icon_message(h_frame, WM_SETICON, hptr);
                }
                // SAF_MAXIMIZED / SAF_MINIMIZED (maximized wins).
                if let Some(o) = start.as_ref().map(|s| s.options) {
                    let sc = if o & super::pm_startapp::SAF_MAXIMIZED != 0 { SC_MAXIMIZE }
                             else if o & super::pm_startapp::SAF_MINIMIZED != 0 { SC_MINIMIZE } else { 0 };
                    if sc != 0 { self.post_to_window(h_frame, WM_SYSCOMMAND, sc, 0); }
                }

                if !phwnd_client_ptr.is_null() {
                    // best effort: checked before anything was made.
                    let _ = self.write_at::<u32>(phwnd_client_ptr, h_client);
                }
                // The user's kept background choices (ADR-0208).
                self.apply_user_presparams_on_create(h_frame);

                // Dispatch WM_CREATE synchronously to the client window procedure
                // before returning h_frame to the guest.  This mirrors real OS/2 PM
                // behaviour: controls and timers set up in WM_CREATE are ready before
                // WinCreateStdWindow returns.
                // Its TRUE fails the call: the frame is destroyed and
                // NULLHANDLE returned (PM Reference, WM_CREATE; round twelve
                // P1, it was ignored).
                if pfn_wp_client != 0 {
                    debug!("  [VCPU {}] WinCreateStdWindow: dispatching WM_CREATE to pfn_wp=0x{:08X}", vcpu_id, pfn_wp_client);
                    // The client as made: its class, its style and place in
                    // the frame, owned by it, FID_CLIENT; no text, control
                    // data or presentation parameters (Warpine's reading).
                    let (class_low, class_wide) = self.split_pointer(psz_class_name_ptr);
                    let create = {
                        let mut wm = self.shared.window_mgr.lock_or_recover();
                        wm.start_given = start.clone().map(|s| (h_frame, s));
                        let w = wm.get_window(h_client);
                        super::pm_structs::CreateStruct {
                            id: FID_CLIENT, insert_behind: HWND_TOP, owner: h_frame, parent: h_frame,
                            cy: w.map_or(0, |w| w.cy), cx: w.map_or(0, |w| w.cx), y: w.map_or(0, |w| w.y), x: w.map_or(0, |w| w.x),
                            style: client_style, class: class_low, class_wide, ..Default::default()
                        }
                    };
                    return ApiResult::WmCreateCallback {
                        wnd_proc: pfn_wp_client,
                        hwnd: h_client,
                        h_frame,
                        ctl_data: 0,
                        veto: true,
                        create,
                        client_out: phwnd_client_ptr,
                    };
                }

                ApiResult::Normal(h_frame)
            }
            915 => {
                // WinGetMsg(HAB hab, PQMSG pqmsg, HWND hwndFilter, ULONG msgFirst, ULONG msgLast):
                // wait for a message; FALSE when it is WM_QUIT.
                if !self.has_msg_queue(vcpu_id) { return self.pm_fail(vcpu_id, PMERR_NO_MSG_QUEUE); }
                // A filter that is no window: FALSE, PMERR_INVALID_HWND.
                // check only: a filter; the queue is read later, its windows
                // looked up as each message is taken.
                if !self.pm_check_hwnd(vcpu_id, read_stack(12), true) { return ApiResult::Normal(0); }
                // The input hooks (pm_hook.rs) see the message before it is
                // returned and accelerators are translated.
                let pqmsg = read_stack(8);
                // Checked before a message is taken, which an unwritable
                // QMSG would lose (ADR-0193 rule 6).
                if !self.qmsg_out_ok(pqmsg) { return self.pm_fail(vcpu_id, PMERR_INVALID_PARAMETERS); }
                let hooks = self.input_hooks(vcpu_id, pqmsg);
                let recorders = self.journal_record_hooks(vcpu_id, pqmsg);
                // A journal-playback hook plays the next input when nothing
                // is there to read (pm_journal.rs).
                let playing = self.shared.window_mgr.lock_or_recover().hooks.playback().is_some();
                // A message-input hook is asked for simulated input then too
                // (pm_msginput.rs); once it has no more, the call waits.
                let simulating = self.asks_message_input(vcpu_id, read_stack(16), read_stack(20));
                let found = self.next_message(vcpu_id, pqmsg, read_stack(12), read_stack(16),
                                              read_stack(20), PM_REMOVE, !playing && !simulating, hooks.is_empty() && recorders.is_empty());
                if found.is_none() && simulating { return self.message_input_chain(vcpu_id, ordinal); }
                if found.is_none() && playing && super::pm_hook::filter_admits_input(read_stack(16), read_stack(20))
                    && let Some(chain) = self.playback_chain(vcpu_id, ordinal) {
                    return chain;
                }
                if found.is_none() && playing {
                    // Another thread plays: wait a moment and read again.
                    std::thread::sleep(std::time::Duration::from_millis(u64::from(super::pm_journal::PLAYBACK_POLL_MS)));
                    return self.start_chain(super::pm_hook::CallChain::new(vcpu_id, Vec::new(), false,
                        super::pm_hook::ChainThen::Again { ordinal }));
                }
                // The journal-record hooks see an input message as it is
                // taken (pm_hook.rs).
                let recorders = if matches!(found, Some(Got::Message(m)) if super::pm_hook::is_input_msg(m)) && !self.read_no_record(vcpu_id) { recorders } else { Vec::new() };
                match found {
                    // A message from another program runs first (pm_remote.rs).
                    Some(Got::Sent(s)) => self.run_sent(vcpu_id, s, AfterSent::Rerun(ordinal)),
                    Some(Got::AutoDispatch(m, wide)) => self.auto_dispatch(vcpu_id, m, wide, ordinal),
                    Some(Got::HitTest(a)) => self.hit_test_chain(vcpu_id, a, AfterSent::Rerun(ordinal)),
                    Some(Got::CheckFilter) => self.check_filter_chain(vcpu_id, ordinal),
                    Some(_) if !hooks.is_empty() || !recorders.is_empty() =>
                        self.input_hook_chain(vcpu_id, recorders, hooks, ordinal, pqmsg, PM_REMOVE, false),
                    Some(Got::Message(msg)) => ApiResult::Normal((msg != WM_QUIT) as u32),
                    None => ApiResult::Normal(0),
                }
            }
            918 => {
                // WinPeekMsg(HAB hab, PQMSG pqmsg, HWND hwndFilter, ULONG msgFirst, ULONG msgLast, ULONG fl):
                // TRUE when a message is there, removed with PM_REMOVE; never waits.
                if !self.has_msg_queue(vcpu_id) { return self.pm_fail(vcpu_id, PMERR_NO_MSG_QUEUE); }
                // check only: a filter; the queue is read later, its windows
                // looked up as each message is taken.
                if !self.pm_check_hwnd(vcpu_id, read_stack(12), true) { return ApiResult::Normal(0); }
                // fl is PM_REMOVE or PM_NOREMOVE; other bits are invalid.
                if read_stack(24) & !PM_REMOVE != 0 { return self.pm_fail(vcpu_id, PMERR_INVALID_FLAG); }
                let (pqmsg, fl) = (read_stack(8), read_stack(24));
                if !self.qmsg_out_ok(pqmsg) { return self.pm_fail(vcpu_id, PMERR_INVALID_PARAMETERS); }
                let hooks = self.input_hooks(vcpu_id, pqmsg);
                let recorders = if fl & PM_REMOVE != 0 { self.journal_record_hooks(vcpu_id, pqmsg) } else { Vec::new() };
                let simulating = self.asks_message_input(vcpu_id, read_stack(16), read_stack(20));
                let found = self.next_message(vcpu_id, pqmsg, read_stack(12), read_stack(16),
                                              read_stack(20), fl, false, hooks.is_empty() && recorders.is_empty());
                if found.is_none() && simulating { return self.message_input_chain(vcpu_id, ordinal); }
                // A journal-playback hook plays once a call (pm_journal.rs):
                // not again when this call is the one made after it.
                let played = {
                    let mut wm = self.shared.window_mgr.lock_or_recover();
                    let mine = wm.playback.peek_played == Some(vcpu_id);
                    if mine { wm.playback.peek_played = None; }
                    mine
                };
                if found.is_none() && !played && super::pm_hook::filter_admits_input(read_stack(16), read_stack(20))
                    && let Some(chain) = self.playback_chain(vcpu_id, ordinal) {
                    return chain;
                }
                let recorders = if matches!(found, Some(Got::Message(m)) if super::pm_hook::is_input_msg(m)) && !self.read_no_record(vcpu_id) { recorders } else { Vec::new() };
                if let Some(Got::Sent(s)) = found {
                    return self.run_sent(vcpu_id, s, AfterSent::Rerun(ordinal));
                }
                if let Some(Got::HitTest(a)) = found {
                    return self.hit_test_chain(vcpu_id, a, AfterSent::Rerun(ordinal));
                }
                if let Some(Got::AutoDispatch(m, wide)) = found {
                    return self.auto_dispatch(vcpu_id, m, wide, ordinal);
                }
                if matches!(found, Some(Got::CheckFilter)) { return self.check_filter_chain(vcpu_id, ordinal); }
                if found.is_some() && (!hooks.is_empty() || !recorders.is_empty()) {
                    return self.input_hook_chain(vcpu_id, recorders, hooks, ordinal, pqmsg, fl, true);
                }
                ApiResult::Normal(found.is_some() as u32)
            }
            912 => {
                // WinDispatchMsg(hab, pqmsg)
                debug!("  [VCPU {}] WinDispatchMsg called.", vcpu_id);
                let _hab = read_stack(4);
                let pqmsg_ptr = read_stack(8);
                if pqmsg_ptr == 0 { return self.pm_fail(vcpu_id, PMERR_PARAMETER_OUT_OF_RANGE); }

                let (hwnd, msg, mp1, mp2) = (
                    self.guest_read::<u32>(pqmsg_ptr).unwrap_or(0),
                    self.guest_read::<u32>(pqmsg_ptr.wrapping_add(4)).unwrap_or(0),
                    self.guest_read::<u32>(pqmsg_ptr.wrapping_add(8)).unwrap_or(0),
                    self.guest_read::<u32>(pqmsg_ptr.wrapping_add(12)).unwrap_or(0),
                );

                // A frame not subclassed: its frame control, or the
                // client it passes the message to (round nine P2).
                let (pfn_wp, to) = self.shared.window_mgr.lock_or_recover().message_route(hwnd, msg, mp1);

                // A WE program's QMSG: its message parameters whole
                // (ADR-0188 addendum 2).
                let [wide1, wide2] = super::we_exec::qmsg_mparams([mp1, mp2]);
                // The Shell's Shut down: this program recorded for the
                // next session first (ADR-0199).
                if msg == WM_SAVEAPPLICATION { self.record_session_entry(hwnd); }
                // A window made visible and built: the user's kept
                // choices again (ADR-0208).
                self.apply_user_presparams_on_show(hwnd, false);
                // A palette's choice posted to any window (ADR-0208):
                // Warpine's to apply, before the window's procedure.
                if let Some(r) = self.palette_apply_message(hwnd, msg, mp1, mp2) { return r; }
                if pfn_wp != 0 {
                    debug!("  [VCPU {}] Callback: msg={} to pfn_wp 0x{:08X}", vcpu_id, msg, pfn_wp);
                    return ApiResult::Callback { wnd_proc: pfn_wp, hwnd: to, msg, mp1: wide1, mp2: wide2 };
                }
                // pfn_wp == 0: route to built-in control handler (WC_BUTTON, WC_STATIC, …)
                // A queued WM_PAINT for a control (creation, focus change) is
                // painted and presented; nothing else will present it.
                if msg == WM_PAINT && self.repaint_control(to) {
                    return ApiResult::Normal(0);
                }
                self.with_builtin_message(to, msg, wide1, wide2, |mp1, mp2| self.dispatch_builtin_control(to, msg, mp1, mp2))
                    .unwrap_or_else(|| self.pm_fail(vcpu_id, PMERR_PARAMETER_OUT_OF_RANGE))
            }
            919 => {
                // WinPostMsg(hwnd, msg, mp1, mp2)
                let hwnd = read_stack(4);
                let msg = read_stack(8);
                // A WE program's message parameters whole (ADR-0188 addendum 2).
                let mp1 = super::we_exec::mparam(2, read_stack(12));
                let mp2 = super::we_exec::mparam(3, read_stack(16));
                // check only: the send is a guest call chain, which cannot run
                // under the lock; it looks the window up again.
                if !self.pm_check_hwnd(vcpu_id, hwnd, true) { return ApiResult::Normal(0); }
                // A window of Warpine's own handling reads 32 bits: a
                // pointer above 4 GB is lowered for it; one into the
                // reservation area stays whole in the queue, for the
                // handler that takes it there when it is dispatched
                // (ADR-0213 stage 5b).
                let builtin = hwnd != 0 && self.shared.window_mgr.lock_or_recover().get_window(hwnd).is_some_and(|w| w.pfn_wp == 0);
                let (mp1, mp2) = if builtin {
                    // A value the window keeps for the program stays
                    // whole too (ADR-0214).
                    let values = self.value_mparams(hwnd, msg, mp1, mp2);
                    let low = |i: u8, v: u64| if values & (1 << i) != 0 { Some(v) }
                        else { self.builtin_mparam(v).map(u64::from).or_else(|| self.ext_offset(v).map(|_| v)) };
                    let (Some(a), Some(b)) = (low(0, mp1), low(1, mp2)) else { return self.pm_fail(vcpu_id, PMERR_PARAMETER_OUT_OF_RANGE) };
                    (a, b)
                } else { (mp1, mp2) };
                let wm = self.shared.window_mgr.lock_or_recover();
                // NULLHANDLE posts to the calling thread's queue (PM
                // Reference; code review 2026-12-03: it went to any queue).
                let hmq = if hwnd == 0 { wm.thread_queue(vcpu_id) } else { wm.find_hmq_for_hwnd(hwnd) };
                // FALSE when there is no queue to post to (e.g. destroyed)
                // or it is full.
                ApiResult::Normal(hmq.is_some_and(|hmq| wm.post_wide_to_queue(hmq, hwnd, msg, mp1, mp2)) as u32)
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
                // DosWaitEventSem (pm_message.rs: no sent messages to process).
                ApiResult::Normal(self.dos_wait_event_sem(read_stack(4), read_stack(8)))
            }
            979 => {
                // WinRequestMutexSem(HMTX hmtx, ULONG ulTimeout) -> APIRET:
                // as DosRequestMutexSem.
                ApiResult::Normal(self.dos_request_mutex_sem(vcpu_id, read_stack(4), read_stack(8)))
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
                self.with_builtin_mparams(super::we_exec::mparam(2, read_stack(12)), super::we_exec::mparam(3, read_stack(16)),
                                          |mp1, mp2| self.def_window_proc(vcpu_id, read_stack(4), read_stack(8), mp1, mp2))
                    .unwrap_or_else(|| self.pm_fail(vcpu_id, PMERR_PARAMETER_OUT_OF_RANGE))
            }
            703 => {
                // WinBeginPaint(HWND hwnd, HPS hps, PRECTL prclPaint) → HPS
                // With hps = 0 a presentation space is created for the paint
                // and freed by WinEndPaint; otherwise the given one is used.
                let hwnd = read_stack(4);
                let hps_in = read_stack(8);
                let prcl = ptr(2);
                // Checked and the PS made under one lock (ADR-0191 rule 2).
                let Some(mut wm) = self.checked_hwnd(vcpu_id, hwnd, false) else { return ApiResult::Normal(0) };
                // A presentation space given must be one (PM Reference:
                // PMERR_INV_HPS, NULLHANDLE returned).
                if hps_in != 0 && !wm.ps_map.contains_key(&hps_in) {
                    drop(wm);
                    self.pm_error(vcpu_id, PMERR_INV_HPS);
                    return ApiResult::Normal(0);
                }
                let hps = if hps_in != 0 {
                    hps_in
                } else {
                    let h = wm.create_ps(hwnd);
                    if let Some(ps) = wm.ps_map.get_mut(&h) { ps.origin = PsOrigin::Paint; }
                    h
                };
                drop(wm);
                // prclPaint receives the update rectangle, which is emptied
                // (pm_paint.rs); the PS is clipped to it until WinEndPaint.
                let r = self.begin_paint_region(hwnd, prcl);
                let mut wm = self.shared.window_mgr.lock_or_recover();
                // The window destroyed by another thread meanwhile takes its
                // presentation spaces: none is handed back (ADR-0191 rule 2;
                // code review 2026-12-12).
                if !wm.ps_map.contains_key(&hps) {
                    drop(wm);
                    self.pm_error(vcpu_id, PMERR_INVALID_HWND);
                    return ApiResult::Normal(0);
                }
                wm.set_paint_clip(hps, Some(r));
                if let Some(ps) = wm.ps_map.get_mut(&hps) { ps.painting = Some(std::time::Instant::now()); }
                ApiResult::Normal(hps)
            }
            738 => {
                // WinEndPaint(hps)
                let hps = read_stack(4);
                // Round three's PMWIN table: a PS that is none fails.
                if !self.shared.window_mgr.lock_or_recover().ps_map.contains_key(&hps) {
                    return self.pm_fail(vcpu_id, PMERR_INV_HPS);
                }
                let (frame_hwnd, controls) = {
                    let wm = self.shared.window_mgr.lock_or_recover();
                    let ps_hwnd = wm.ps_map.get(&hps).map(|ps| ps.hwnd).unwrap_or(0);
                    (wm.client_to_frame(ps_hwnd), wm.builtin_control_descendants(ps_hwnd))
                };
                // Child controls share the window's FrameBuffer, so whatever the
                // window just painted (typically a full background fill) has
                // covered them. Repaint them on top before presenting (a
                // subclassed one through its subclass, round eight P3).
                for hwnd_ctl in controls {
                    self.repaint_control(hwnd_ctl);
                }
                let mut wm = self.shared.window_mgr.lock_or_recover();
                // Dialogs embedded in the window (ADR-0042) paint over it again.
                let ps_hwnd = wm.ps_map.get(&hps).map(|ps| ps.hwnd).unwrap_or(0);
                for d in wm.embedded_dialogs(ps_hwnd) {
                    wm.invalidate_window_only(d);
                }
                wm.mark_dirty(frame_hwnd);
                if let Some(ps) = wm.ps_map.get_mut(&hps) { ps.painting = None; }
                // A presentation space WinBeginPaint created ends with the
                // paint; one the program passed in loses the paint clip.
                if wm.ps_map.get(&hps).is_some_and(|ps| ps.origin == PsOrigin::Paint) {
                    wm.remove_ps(hps);
                } else {
                    wm.set_paint_clip(hps, None);
                }
                ApiResult::Normal(1)
            }
            757 => {
                // WinGetPS(HWND hwnd) → HPS (freed by WinReleasePS)
                let hwnd = read_stack(4);
                // Checked and acted on under one lock (ADR-0191 rule 2).
                let Some(mut wm) = self.checked_hwnd(vcpu_id, hwnd, false) else { return ApiResult::Normal(0); };
                if wm.get_window(hwnd).is_none() { return ApiResult::Normal(0); }
                let hps = wm.create_ps(hwnd);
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
                // pptlDst is a RECTL with DBM_STRETCH. DBM_INVERT and DBM_XOR
                // select the raster operation; DBM_HALFTONE / DBM_IMAGEATTRS
                // (monochrome colouring) are ignored.
                let (hps, hbm, psrc, pdst, fl) =
                    (read_stack(4), read_stack(8), ptr(2), ptr(3), read_stack(28));
                if !self.shared.window_mgr.lock_or_recover().ps_map.contains_key(&hps) {
                    return self.pm_fail(vcpu_id, PMERR_INV_HPS);
                }
                let rect = |p: GuestPtr| -> Option<(i64, i64, i64, i64)> {
                    let v = |i: u64| self.i32_at(p, 4 * i).map(|v| v as i64);
                    Some((v(0)?, v(1)?, v(2)?, v(3)?))
                };
                let src = if !psrc.is_null() {
                    match rect(psrc) { Some(r) => Some(r), None => return ApiResult::Normal(0) }
                } else { None };
                let dst = if fl & DBM_STRETCH != 0 {
                    rect(pdst)
                } else {
                    let size = src.map(|(x0, y0, x1, y1)| (x1 - x0, y1 - y0)).or_else(|| {
                        let wm = self.shared.window_mgr.lock_or_recover();
                        wm.bitmaps.get(&hbm).map(|b| {
                            let s = b.surface.lock_or_recover();
                            (s.width as i64, s.height as i64)
                        })
                    });
                    match (self.i32_at(pdst, 0), self.i32_at(pdst, 4), size) {
                        (Some(x), Some(y), Some((w, h))) => Some((x as i64, y as i64, x as i64 + w, y as i64 + h)),
                        _ => None,
                    }
                };
                let Some(dst) = dst else { return ApiResult::Normal(0) };
                let rop = if fl & DBM_INVERT != 0 { ROP_NOTSRCCOPY }
                    else if fl & DBM_XOR != 0 { ROP_SRCINVERT } else { ROP_SRCCOPY };
                ApiResult::Normal(self.draw_bitmap(hps, hbm, src, dst, rop))
            }
            753 => {
                // WinGetLastError(HAB hab): this thread's last PMERR_*, reset to 0.
                ApiResult::Normal(self.shared.pm_errors.take(vcpu_id))
            }
            789 => {
                // WinMessageBox(HWND hwndParent, HWND hwndOwner, PCSZ pszText,
                //               PCSZ pszCaption, ULONG idWindow, ULONG flStyle)
                //
                // A modal PM dialog (pm_msgbox.rs) run by the dialog loop;
                // other windows keep running. A program without a PM desktop
                // (a text-mode program) gets MBID_OK at once.
                let hwnd_parent     = read_stack(4);
                let hwnd_owner      = read_stack(8);
                // A parent or owner that is no window: MBID_ERROR
                // (PMERR_INVALID_HWND; round three's PMWIN table).
                // check only: the box is made later, in steps that look its
                // parent and owner up again.
                if !self.pm_check_hwnd(vcpu_id, hwnd_parent, true) || !self.pm_check_hwnd(vcpu_id, hwnd_owner, true) {
                    return ApiResult::Normal(MBID_ERROR);
                }
                let psz_text_ptr    = ptr(2);
                let psz_caption_ptr = ptr(3);
                let _id             = read_stack(20);
                let style           = read_stack(24);

                let cp      = self.thread_codepage(vcpu_id);
                let text    = self.string_cp_at(psz_text_ptr, cp);
                let caption = self.string_cp_at(psz_caption_ptr, cp);
                info!("  [VCPU {}] WinMessageBox '{}' : '{}'", vcpu_id, caption, text);
                let has_desktop = self.shared.window_mgr.lock_or_recover().gui_tx.is_some();
                if !has_desktop {
                    return ApiResult::Normal(MBID_OK);
                }
                self.message_box(vcpu_id, hwnd_owner, caption, &text, style)
            }
            1015 => {
                // WinMessageBox2(hwndParent, hwndOwner, pszText, pszTitle,
                // ulWindow, PMB2INFO): the box of an MB2INFO (pm_msgbox.rs).
                let hwnd_owner = read_stack(8);
                let (text_ptr, title_ptr, id, info) = (ptr(2), ptr(3), read_stack(20), ptr(5));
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
                ApiResult::Normal(1)
            }
            840 => {
                // WinQueryWindowRect(HWND hwnd, PRECTL prcl)
                let hwnd = read_stack(4);
                let prcl_ptr = ptr(1);
                let Some(wm) = self.checked_hwnd(vcpu_id, hwnd, false) else { return ApiResult::Normal(0) };
                let (cx, cy) = wm.get_window(hwnd).map(|w| (w.cx, w.cy)).unwrap_or((640, 480));
                drop(wm);
                if !prcl_ptr.is_null() {
                    // RECTL: xLeft, yBottom, xRight, yTop.
                    let rect: Vec<u8> = [0, 0, cx, cy].iter().flat_map(|v| v.to_le_bytes()).collect();
                    if self.write_bytes_at(prcl_ptr, &rect).is_none() {
                        return self.pm_fail(vcpu_id, PMERR_INVALID_PARAMETERS);
                    }
                }
                ApiResult::Normal(1) // TRUE
            }
            728 => {
                // WinDestroyWindow(HWND hwnd): WM_DESTROY to the window and
                // its descendants, then they go (`pm_destroy.rs`).
                self.win_destroy_window(vcpu_id, read_stack(4))
            }
            772 => {
                // WinIsWindow(HAB hab, HWND hwnd)
                ApiResult::Normal(self.shared.window_mgr.lock_or_recover().is_window(read_stack(8)) as u32)
            }
            884 => {
                // WinStartTimer(HAB hab, HWND hwnd, ULONG idTimer, ULONG dtTimeout)
                let _hab = read_stack(4);
                let hwnd = read_stack(8);
                let id_timer = read_stack(12);
                let dt_timeout = read_stack(16);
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
            885 => {
                // WinStopTimer(HAB hab, HWND hwnd, ULONG idTimer)
                let _hab = read_stack(4);
                let hwnd = read_stack(8);
                let id_timer = read_stack(12);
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
            701 => {
                // WinAlarm(HWND hwndDesktop, ULONG rgfType)
                ApiResult::Normal(self.win_alarm(vcpu_id, read_stack(8)) as u32)
            }
            707 => {
                // WinCloseClipbrd(HAB hab): a change since it was opened is posted
                // to the viewer as WM_DRAWCLIPBOARD.
                let mut wm = self.shared.window_mgr.lock_or_recover();
                wm.clipboard_open = false;
                if std::mem::take(&mut wm.clipboard_changed) && wm.clipboard_viewer != 0 {
                    let viewer = wm.clipboard_viewer;
                    wm.post_msg(viewer, WM_DRAWCLIPBOARD, 0, 0);
                }
                ApiResult::Normal(1)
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
                // WinQueryCpList(HAB hab, ULONG ccpMax, PULONG prgcp) -> ULONG:
                // the codepages a message queue can use; up to ccpMax are
                // written, and the number available is returned.
                let max = read_stack(8) as usize;
                let list = ptr(2);
                let cps = super::stubs::pm_codepages();
                if !list.is_null() {
                    let out: Vec<u8> = cps.iter().take(max).flat_map(|cp| cp.to_le_bytes()).collect();
                    if self.write_bytes_at(list, &out).is_none() {
                        return self.pm_fail(vcpu_id, PMERR_INVALID_PARAMETERS);
                    }
                }
                ApiResult::Normal(cps.len() as u32)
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
                let hwnd_parent = read_stack(4);
                let pvmt        = ptr(1);
                // A parent that is no window (PMERR_INVALID_HWND): the menu
                // was made under it all the same, a child its parent never
                // listed (round three's PMWIN table).
                // check only: the template is read from guest memory first;
                // create_menu_window looks the parent up again under its lock.
                if !self.pm_check_hwnd(vcpu_id, hwnd_parent, true) { return ApiResult::Normal(0); }
                let items = self.read_menu_template_at(pvmt);
                debug!("  [VCPU {}] WinCreateMenu: {} top-level items from pvmt={:x?}",
                       vcpu_id, items.len(), pvmt);
                // Shown once the frame gets WM_UPDATEFRAME(FCF_MENU).
                ApiResult::Normal(self.create_menu_window(hwnd_parent, items))
            }
            910 => {
                // WinDefDlgProc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
                self.with_builtin_mparams(super::we_exec::mparam(2, read_stack(12)), super::we_exec::mparam(3, read_stack(16)),
                                          |mp1, mp2| self.def_dlg_proc(read_stack(4), read_stack(8), mp1, mp2))
                    .unwrap_or_else(|| self.pm_fail(vcpu_id, PMERR_PARAMETER_OUT_OF_RANGE))
            }
            729 => {
                // WinDismissDlg(HWND hwndDlg, ULONG usResult)
                let hwnd   = read_stack(4);
                let result = read_stack(8);
                debug!("  [VCPU {}] WinDismissDlg hwnd={} result={}", vcpu_id, hwnd, result);
                // check only: dismiss_dialog takes the lock itself and does
                // nothing for a window gone.
                if !self.pm_check_hwnd(vcpu_id, hwnd, false) { return ApiResult::Normal(0); }
                self.dismiss_dialog(hwnd, result);
                ApiResult::Normal(1)
            }
            923 => {
                // WinDlgBox(hwndParent, hwndOwner, pfnDlgProc, hmod, idDlg, pCreateParams)
                let pfn_dlg_proc = read_stack(12);
                if pfn_dlg_proc == 0 {
                    self.pm_error(vcpu_id, PMERR_INVALID_PARAMETERS);
                    return ApiResult::Normal(DID_ERROR);
                }
                let (hwnd_dlg, hmq, focus) = self.make_dialog(vcpu_id, read_stack(4), read_stack(8),
                    pfn_dlg_proc, read_stack(16), read_stack(20));
                // No dialog made (a parent or owner that is gone): no loop.
                if hwnd_dlg == 0 { return ApiResult::Normal(DID_ERROR); }
                // WM_INITDLG sent, then the modal loop (round eight R3).
                self.start_dialog(vcpu_id, (hwnd_dlg, hmq, focus), pfn_dlg_proc, self.mparam_of(ptr(5)), true)
            }
            733 => {
                // WinEmptyClipbrd(HAB hab): the owner is posted WM_DESTROYCLIPBOARD
                // and stops being the owner. A metafile there goes for the
                // session too (pm_metafile.rs).
                self.clipboard_empty();
                let mut wm = self.shared.window_mgr.lock_or_recover();
                wm.clipboard.clear();
                wm.clipboard_info.clear();
                wm.clipboard_changed = true;
                let owner = std::mem::take(&mut wm.clipboard_owner);
                if owner != 0 { wm.post_msg(owner, WM_DESTROYCLIPBOARD, 0, 0); }
                ApiResult::Normal(1)
            }
            743 => {
                // WinFillRect(HPS hps, PRECTL prcl, LONG lColor)
                let hps = read_stack(4);
                let prcl = ptr(1);
                let color_idx = read_stack(12);
                // The colour as the presentation space's colour table gives it
                // (RGB after GpiCreateLogColorTable(LCOLF_RGB)), as WinDrawText's.
                let resolved = self.shared.window_mgr.lock_or_recover().ps_map.get(&hps)
                    .map(|ps| ps.resolve_color(color_idx));
                let color = resolved.unwrap_or_else(|| self.map_color(color_idx));
                let (x_left, y_bottom, x_right, y_top) = (
                    self.i32_at(prcl, 0).unwrap_or(0),
                    self.i32_at(prcl, 4).unwrap_or(0),
                    self.i32_at(prcl, 8).unwrap_or(0),
                    self.i32_at(prcl, 12).unwrap_or(0),
                );
                // Into whatever the PS draws into (its window or a bitmap),
                // through its clip region.
                let Some(t) = self.ps_target(hps) else { return self.pm_fail(vcpu_id, PMERR_INV_HPS) };
                // RECTL is exclusive at the top and right.
                self.draw_ps(&t, DrawOp::Box {
                    x1: x_left, y1: y_bottom, x2: x_right - 1, y2: y_top - 1,
                    color, fill: true, mix: Mix::Overpaint,
                });
                ApiResult::Normal(1)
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
                ApiResult::Normal(self.load_accel_table(read_stack(8), read_stack(12)).unwrap_or(0))
            }
            924 => {
                // WinLoadDlg(hwndParent, hwndOwner, pfnDlgProc, hmod, idDlg, pCreateParams)
                let pfn_dlg_proc = read_stack(12);
                let (hwnd_dlg, hmq, focus) = self.make_dialog(vcpu_id, read_stack(4), read_stack(8),
                    pfn_dlg_proc, read_stack(16), read_stack(20));
                if hwnd_dlg == 0 { return ApiResult::Normal(0); }
                // WM_INITDLG sent before WinLoadDlg returns (round eight R3).
                self.start_dialog(vcpu_id, (hwnd_dlg, hmq, focus), pfn_dlg_proc, self.mparam_of(ptr(5)), false)
            }
            778 => {
                // WinLoadMenu(HWND hwndFrame, HMODULE hmod, ULONG idMenu)
                let hwnd_frame = read_stack(4);
                // A frame that is no window: no menu (PMERR_INVALID_HWND).
                // check only: the resource is read first; create_menu_window
                // looks the frame up again under its lock.
                if !self.pm_check_hwnd(vcpu_id, hwnd_frame, true) { return ApiResult::Normal(0); }
                let hmod       = read_stack(8);
                let id_menu    = read_stack(12);
                debug!("  [VCPU {}] WinLoadMenu hwnd_frame={} id={}", vcpu_id, hwnd_frame, id_menu);

                let items = self.load_menu_resource(hmod, id_menu, vcpu_id).unwrap_or_default();
                // As in PM, the frame shows the new menu once it is sent
                // WM_UPDATEFRAME(FCF_MENU).
                ApiResult::Normal(self.create_menu_window(hwnd_frame, items))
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
                // WinOpenClipbrd(HAB hab): what another program put on the
                // clipboard is read first (ADR-0108 addendum 2026-12-15).
                self.clipboard_catch_up();
                let mut wm = self.shared.window_mgr.lock_or_recover();
                wm.clipboard_open = true;
                wm.clipboard_opener = vcpu_id;
                ApiResult::Normal(1)
            }
            851 => {
                // WinSetActiveWindow(HWND hwndDesktop, HWND hwnd) -> BOOL
                // VDR-E2: set focused_hwnd and raise to top of Z-order;
                // post WM_ACTIVATE to both the old and new active windows (VDR-D4).
                let _hwnd_desktop = read_stack(4);
                let hwnd = read_stack(8);
                let Some(mut wm) = self.checked_hwnd(vcpu_id, hwnd, false) else { return ApiResult::Normal(0) };
                ApiResult::Normal(wm.set_active_window(hwnd) as u32)
            }
            860 => {
                // WinSetFocus(HWND hwndDesktop, HWND hwndNewFocus) -> BOOL
                // The focus window receives keyboard input; NULLHANDLE means
                // no window has the focus (keys go to the active frame's client).
                // A desktop window means the same (PM Reference, WinSetFocus
                // remarks: no window on that desktop receives the focus).
                let _hwnd_desktop = read_stack(4);
                let hwnd = read_stack(8);
                // Checked once (ADR-0191 rule 2): `set_focus_sending` takes
                // the window manager itself and sends messages, so it cannot
                // run under the check's guard; it looks the window up again.
                // check only: set_focus_sending sends WM_SETFOCUS (maybe to
                // another thread) and checks again under the lock the focus
                // changes under.
                if !self.pm_check_hwnd(vcpu_id, hwnd, true) { return ApiResult::Normal(0); }
                let hwnd = if hwnd == HWND_DESKTOP { 0 } else { hwnd };
                self.set_focus_sending(vcpu_id, hwnd)
            }
            817 => {
                // WinQueryFocus(HWND hwndDesktop) -> HWND
                // The focus window, or the active frame's client when no
                // window has taken the focus explicitly; a minimized
                // frame, whose client is hidden, has it itself (round
                // seven P2).
                let wm = self.shared.window_mgr.lock_or_recover();
                let target = wm.key_target();
                let minimized = wm.get_window(target).is_some_and(|w| w.style & WS_MINIMIZED != 0);
                ApiResult::Normal(if minimized { target } else { wm.frame_to_client.get(&target).copied().unwrap_or(target) })
            }
            799 => {
                // WinQueryActiveWindow(HWND hwndDesktop) -> HWND: this
                // program's active frame, or another program's (ADR-0052).
                let _hwnd_desktop = read_stack(4);
                ApiResult::Normal(self.shared.window_mgr.lock_or_recover().active_window())
            }
            937 => {
                // WinPopupMenu(HWND hwndParent, HWND hwndOwner, HWND hwndMenu, LONG x, LONG y, LONG idItem, ULONG fs)
                let args = [read_stack(4), read_stack(8), read_stack(12), read_stack(16),
                            read_stack(20), read_stack(24), read_stack(28)];
                self.win_popup_menu(vcpu_id, args)
            }
            796 => {
                // WinProcessDlg(HWND hwndDlg) — run the modal dialog loop
                let hwnd_dlg = read_stack(4);
                debug!("  [VCPU {}] WinProcessDlg hwnd={}", vcpu_id, hwnd_dlg);
                let Some(mut wm) = self.checked_hwnd(vcpu_id, hwnd_dlg, false) else { return ApiResult::Normal(DID_CANCEL) };
                let pfn_wp = wm.get_window(hwnd_dlg).map(|w| w.pfn_wp).unwrap_or(0);
                let hmq = wm.find_hmq_for_hwnd(hwnd_dlg).unwrap_or(0);
                if pfn_wp == 0 || hmq == 0 {
                    return ApiResult::Normal(DID_CANCEL);
                }
                // "This function shows the window, if it is hidden" (the PM
                // Reference; here as the loop starts, round eight P3): a
                // dialog loaded without WS_VISIBLE, or dismissed and run
                // again.
                if !wm.get_window(hwnd_dlg).is_some_and(|w| w.visible) {
                    wm.show_window(hwnd_dlg, true);
                    if wm.is_top_dialog(hwnd_dlg) { wm.z_push_top(hwnd_dlg); }
                }
                // Modal until dismissed; the dialog stays for WinDestroyWindow.
                wm.begin_modal_dialog(hwnd_dlg, false);
                drop(wm);
                ApiResult::DlgRunLoop { dlg_proc: pfn_wp, hwnd_dlg, hmq }
            }
            804 => {
                // WinQueryCapture(HWND hwndDesktop) -> HWND
                let _hwnd_desktop = read_stack(4);
                let wm = self.shared.window_mgr.lock_or_recover();
                ApiResult::Normal(wm.capture_hwnd)
            }
            806 => {
                // WinQueryClipbrdData(HAB hab, ULONG fmt)
                let _hab = read_stack(4);
                let fmt = read_stack(8);
                // Another program's or the host's text: in a block of the
                // reader's (pm_remote.rs).
                if fmt == CF_TEXT { return ApiResult::Normal(self.clipboard_text_handle(vcpu_id)); }
                let wm = self.shared.window_mgr.lock_or_recover();
                let data = wm.clipboard.get(&fmt).copied().unwrap_or(0);
                ApiResult::Normal(data)
            }
            815 => {
                // WinQueryDlgItemText(HWND hwndDlg, ULONG idItem, LONG cchBufferMax, PCSZ pchBuffer)
                let hwnd_dlg = read_stack(4);
                let id_item = read_stack(8);
                let cch_max = read_stack(12) as usize;
                let buffer_ptr = ptr(3);
                let process_cp = self.process_codepage();
                let Some(wm) = self.checked_hwnd(vcpu_id, hwnd_dlg, false) else { return ApiResult::Normal(0) };
                let cp = wm.queue_codepage(hwnd_dlg).unwrap_or(process_cp);
                let item = wm.find_child_by_id(hwnd_dlg, id_item);
                let text = item.and_then(|h| wm.get_window(wm.text_window(h)))
                    .map(|w| w.text.clone())
                    .unwrap_or_default();
                drop(wm);
                // An item the dialog does not have is an invalid window
                // (PM Reference: PMERR_INVALID_HWND); the buffer gets an
                // empty string.
                if item.is_none() {
                    self.pm_error(vcpu_id, PMERR_INVALID_HWND);
                    // The empty string, where there is room.
                    if cch_max > 0 { let _ = self.write_bytes_at(buffer_ptr, &[0]); } // best effort: the call fails with PMERR_INVALID_HWND either way
                    return ApiResult::Normal(0);
                }
                // WinQueryWindowText on the item (ADR-0209).
                if let Some(item) = item && let Some(r) = self.query_text_through_proc(vcpu_id, item, cch_max, buffer_ptr) { return r; }
                match self.write_text_out(buffer_ptr, cch_max, &super::codepage::cp_encode(&text, cp)) {
                    Some(n) => ApiResult::Normal(n),
                    None => self.pm_fail(vcpu_id, PMERR_INVALID_PARAMETERS),
                }
            }
            828 => {
                // WinQuerySysPointer(HWND hwndDesktop, LONG iptr, BOOL fCopy)
                self.win_query_sys_pointer(vcpu_id, read_stack(4), read_stack(8), read_stack(12) != 0)
            }
            829 => {
                // WinQuerySysValue(HWND hwndDesktop, LONG iSysValue)
                let _hwnd = read_stack(4);
                let sys_val = read_stack(8) as i32;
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
                let hwnd = read_stack(4);
                let cch_max = read_stack(8) as usize;
                let buffer_ptr = ptr(2);
                // A window that is none gets the error and an empty string.
                let process_cp = self.process_codepage();
                let (cp, text) = match self.checked_hwnd(vcpu_id, hwnd, false) {
                    Some(wm) => (wm.queue_codepage(hwnd).unwrap_or(process_cp),
                                 wm.get_window(wm.text_window(hwnd)).map(|w| w.text.clone()).unwrap_or_default()),
                    None => (process_cp, String::new()),
                };
                // A window with a procedure of the program's gives its text
                // itself (ADR-0209).
                if let Some(r) = self.query_text_through_proc(vcpu_id, hwnd, cch_max, buffer_ptr) { return r; }
                match self.write_text_out(buffer_ptr, cch_max, &super::codepage::cp_encode(&text, cp)) {
                    Some(n) => ApiResult::Normal(n),
                    None => self.pm_fail(vcpu_id, PMERR_INVALID_PARAMETERS),
                }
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
                ApiResult::Normal(wm.query_window(hwnd, code))
            }
            843 => {
                // WinQueryWindowULong(HWND hwnd, LONG index)
                let hwnd = read_stack(4);
                let index = read_stack(8) as i32;
                if !self.pm_check_window_word(vcpu_id, hwnd, index, 4) { return ApiResult::Normal(0); }
                ApiResult::Normal(self.shared.window_mgr.lock_or_recover().query_window_ulong(hwnd, index))
            }
            844 => {
                // WinQueryWindowUShort(HWND hwnd, LONG index)
                let hwnd = read_stack(4);
                let index = read_stack(8) as i32;
                if !self.pm_check_window_word(vcpu_id, hwnd, index, 2) { return ApiResult::Normal(0); }
                let val = self.shared.window_mgr.lock_or_recover().query_window_ushort(hwnd, index);
                ApiResult::Normal(val as u32)
            }
            903 => {
                // WinSendDlgItemMsg(HWND hwndDlg, ULONG idItem, ULONG msg, MPARAM mp1, MPARAM mp2)
                let hwnd_dlg = read_stack(4);
                let id_item  = read_stack(8);
                let msg      = read_stack(12);
                let mp1      = read_stack(16);
                let mp2      = read_stack(20);
                let (child_hwnd, pfn_wp) = {
                    let Some(wm) = self.checked_hwnd(vcpu_id, hwnd_dlg, false) else { return ApiResult::Normal(0) };
                    if let Some(ch) = wm.find_child_by_id(hwnd_dlg, id_item) {
                        (ch, wm.get_window(ch).map(|w| w.pfn_wp).unwrap_or(0))
                    } else { (0, 0) }
                };
                // No such item: as WinSendMsg(WinWindowFromID(...)) to NULLHANDLE.
                if child_hwnd == 0 { return self.pm_fail(vcpu_id, PMERR_INVALID_HWND); }
                // A WE program's message parameters whole (ADR-0188 addendum 2).
                let (mp1, mp2) = (super::we_exec::mparam(3, mp1), super::we_exec::mparam(4, mp2));
                if pfn_wp != 0 {
                    return ApiResult::Callback { wnd_proc: pfn_wp, hwnd: child_hwnd, msg, mp1, mp2 };
                }
                self.with_builtin_message(child_hwnd, msg, mp1, mp2, |mp1, mp2| self.dispatch_builtin_control(child_hwnd, msg, mp1, mp2))
                    .unwrap_or_else(|| self.pm_fail(vcpu_id, PMERR_PARAMETER_OUT_OF_RANGE))
            }
            850 => {
                // WinSetAccelTable(HAB hab, HACCEL haccel, HWND hwnd)
                let _hab = read_stack(4);
                let haccel = read_stack(8);
                let hwnd = read_stack(12);
                debug!("  [VCPU {}] WinSetAccelTable haccel={} hwnd={}", vcpu_id, haccel, hwnd);
                // Checked and acted on under one lock (ADR-0191 rule 2).
                let Some(mut wm) = self.checked_hwnd(vcpu_id, hwnd, true) else { return ApiResult::Normal(0); };
                if haccel != 0 && wm.accel_table(haccel).is_none() {
                    drop(wm);
                    return self.pm_fail(vcpu_id, PMERR_INVALID_HACCEL);
                }
                wm.set_window_accel(hwnd, haccel);
                ApiResult::Normal(1)
            }
            852 => {
                // WinSetCapture(HWND hwndDesktop, HWND hwnd)
                let _hwnd_desktop = read_stack(4);
                let hwnd = read_stack(8);
                debug!("  [VCPU {}] WinSetCapture hwnd={}", vcpu_id, hwnd);
                let wm = if hwnd == HWND_THREADCAPTURE { Some(self.shared.window_mgr.lock_or_recover()) }
                         else { self.checked_hwnd(vcpu_id, hwnd, true) };
                let Some(mut wm) = wm else { return ApiResult::Normal(0) };
                wm.capture_hwnd = hwnd;
                if let Some(ref sender) = wm.gui_tx {
                    let _ = sender.send(GUIMessage::SetMouseCapture(hwnd));
                }
                ApiResult::Normal(1)
            }
            854 => {
                // WinSetClipbrdData(HAB hab, ULONG ulData, ULONG fmt, ULONG rgfFmtInfo)
                let _hab = read_stack(4);
                let data = read_stack(8);
                let fmt = read_stack(12);
                let flags = read_stack(16);
                // A metafile is the session's too, in its stored form
                // (pm_metafile.rs, ADR-0212 step 4); a handle that is none
                // is refused.
                if fmt == CF_METAFILE && data != 0 && !self.clipboard_set_metafile(vcpu_id, data) {
                    return ApiResult::Normal(0);
                }
                // Without a handle, the clipboard's metafile goes (code
                // review 2026-12-19: it stayed, owned by nothing).
                if fmt == CF_METAFILE && data == 0 { self.clipboard_empty_metafile(); }
                {
                    let mut wm = self.shared.window_mgr.lock_or_recover();
                    wm.clipboard_info.insert(fmt, flags);
                    wm.clipboard_changed = true;
                }
                // CF_TEXT is the session's clipboard text too, taken by the
                // desktop server before the call returns (pm_remote.rs).
                if fmt == CF_TEXT && data != 0 {
                    let text = self.read_guest_string_cp(data, self.thread_codepage(vcpu_id));
                    debug!("  [VCPU {}] WinSetClipbrdData CF_TEXT: {:?}", vcpu_id, text);
                    self.clipboard_put(text, data);
                } else {
                    let mut wm = self.shared.window_mgr.lock_or_recover();
                    wm.clipboard.insert(fmt, data);
                }
                ApiResult::Normal(1)
            }
            859 => {
                // WinSetDlgItemText(HWND hwndDlg, ULONG idItem, PCSZ pszText)
                let hwnd_dlg = read_stack(4);
                let id_item = read_stack(8);
                let psz_text = ptr(2);
                // check only: the text is read from guest memory first;
                // set_dlg_item_text looks the item up again under its lock.
                if !self.pm_check_hwnd(vcpu_id, hwnd_dlg, false) { return ApiResult::Normal(0); }
                let text = self.window_text_at(psz_text, self.window_codepage(hwnd_dlg));
                // An item with a procedure of the program's sets it itself
                // (ADR-0209: WinSetWindowText on the item).
                let item = self.shared.window_mgr.lock_or_recover().find_child_by_id(hwnd_dlg, id_item);
                if let Some(item) = item && let Some(r) = self.set_text_through_proc(vcpu_id, item, &text) { return r; }
                // An item the dialog does not have is an invalid window
                // (PM Reference: PMERR_INVALID_HWND, FALSE).
                if !self.set_dlg_item_text(hwnd_dlg, id_item, text) {
                    self.pm_error(vcpu_id, PMERR_INVALID_HWND);
                    return ApiResult::Normal(0);
                }
                ApiResult::Normal(1)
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
                let hwnd         = read_stack(4);
                let hwnd_behind  = read_stack(8);
                // Bounded in set_window_pos (pm_frame.rs).
                let (x, y, cx, cy) = (read_stack(12) as i32, read_stack(16) as i32,
                                      read_stack(20) as i32, read_stack(24) as i32);
                let fl = read_stack(28);
                debug!("  [VCPU {}] WinSetWindowPos hwnd={} behind={} x={} y={} cx={} cy={} fl=0x{:04X}",
                       vcpu_id, hwnd, hwnd_behind, x, y, cx, cy, fl);
                // check only: set_window_pos takes the lock in steps, sending
                // messages between them, and looks the window up each time.
                if !self.pm_check_hwnd(vcpu_id, hwnd, false) { return ApiResult::Normal(0); }
                // The user's kept backgrounds at a first show (ADR-0208).
                if fl & SWP_SHOW != 0 { self.apply_user_presparams_on_show(hwnd, true); }
                // pm_frame.rs; a state change asks the client first.
                if let Some((op, target)) = self.set_window_pos(hwnd, hwnd_behind, x, y, cx, cy, fl) {
                    return self.send_minmax(hwnd, op, target, 1);
                }
                ApiResult::Normal(1)
            }
            863 => {
                // WinSetMultWindowPos(HAB hab, PSWP pswp, ULONG cswp) (pm_frame.rs)
                self.win_set_mult_window_pos(vcpu_id, ptr(1), read_stack(12))
            }
            877 => {
                // WinSetWindowText(HWND hwnd, PCSZ pszText)
                let hwnd = read_stack(4);
                let psz_text = ptr(1);
                // check only: the text is read from guest memory first;
                // set_window_text looks the window up again under its lock.
                if !self.pm_check_hwnd(vcpu_id, hwnd, false) { return ApiResult::Normal(0); }
                let text = self.window_text_at(psz_text, self.window_codepage(hwnd));
                // Through the window's procedure, when it has one of the
                // program's (ADR-0209); else set here.
                if let Some(r) = self.set_text_through_proc(vcpu_id, hwnd, &text) { return r; }
                self.set_window_text(hwnd, text);
                ApiResult::Normal(1)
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
                let hwnd = read_stack(4);
                let index = read_stack(8) as i32;
                let value = read_stack(12) as u16;
                if !self.pm_check_window_word(vcpu_id, hwnd, index, 2) { return ApiResult::Normal(0); }
                let mut wm = self.shared.window_mgr.lock_or_recover();
                let wm_is_frame = wm.is_frame_window(hwnd);
                if let Some(win) = wm.get_window_mut(hwnd) {
                    // QWS_ID changes the window's identity; a frame's
                    // QWS_FLAGS is its state, not changed by a write
                    // (Warpine's own, unverified).
                    if index == QWS_ID { win.id = value as u32; }
                    else if index != QWS_FLAGS || !wm_is_frame { win.window_ushort.insert(index, value); }
                }
                ApiResult::Normal(1)
            }
            904 => {
                // WinTranslateAccel(HAB hab, HWND hwnd, HACCEL haccel, PQMSG pqmsg):
                // a WM_CHAR in *pqmsg that is a key of table `haccel` becomes the
                // command it stands for, addressed to `hwnd`.
                let hwnd = read_stack(8);
                let haccel = read_stack(12);
                let pqmsg = read_stack(16);
                // check only: the message is read from guest memory and its
                // command written there; the window itself is not used.
                if !self.pm_check_hwnd(vcpu_id, hwnd, false) { return ApiResult::Normal(0); }
                if pqmsg == 0 { return self.pm_fail(vcpu_id, PMERR_INVALID_PARAMETERS); }
                if self.guest_read::<u32>(pqmsg.wrapping_add(4)) != Some(WM_CHAR) { return ApiResult::Normal(0); }
                let mp1 = self.guest_read::<u32>(pqmsg.wrapping_add(8)).unwrap_or(0);
                let mp2 = self.guest_read::<u32>(pqmsg.wrapping_add(12)).unwrap_or(0);
                let entry = self.shared.window_mgr.lock_or_recover().accel_table(haccel)
                    .and_then(|t| t.iter().find(|e| super::pm_dialog::accel_matches(e, mp1, mp2)).cloned());
                let Some(entry) = entry else { return ApiResult::Normal(0) };
                let (msg, mp1, mp2) = super::pm_dialog::accel_message(&entry);
                // The QMSG's hwnd, msg, mp1 and mp2, rewritten in one piece.
                let out: Vec<u8> = [hwnd, msg, mp1, mp2].iter().flat_map(|v| v.to_le_bytes()).collect();
                if self.guest_write_bytes(pqmsg, &out).is_none() {
                    return self.pm_fail(vcpu_id, PMERR_INVALID_PARAMETERS);
                }
                ApiResult::Normal(1)
            }
            892 => {
                // WinUpdateWindow(HWND hwnd): the window and its descendants
                // that need painting get WM_PAINT before the call returns
                // (pm_paint.rs).
                let hwnd = read_stack(4);
                // Checked and acted on under one lock (ADR-0191 rule 2).
                let Some(mut wm) = self.checked_hwnd(vcpu_id, hwnd, false) else { return ApiResult::Normal(0); };
                wm.queue_update_window(hwnd);
                let frame_hwnd = wm.client_to_frame(hwnd);
                wm.mark_dirty(frame_hwnd);
                ApiResult::Normal(1)
            }
            899 => {
                // WinWindowFromID(HWND hwndParent, ULONG id)
                let hwnd_parent = read_stack(4);
                let id = read_stack(8);
                // Checked and acted on under one lock (ADR-0191 rule 2).
                let Some(mut wm) = self.checked_hwnd(vcpu_id, hwnd_parent, false) else { return ApiResult::Normal(0); };
                // A frame's system menu window is made when first asked
                // for (pm_menuitems.rs).
                let result = match wm.find_child_by_id(hwnd_parent, id) {
                    None if id == FID_SYSMENU => wm.system_menu_window(hwnd_parent).unwrap_or(0),
                    found => found.unwrap_or(0),
                };
                ApiResult::Normal(result)
            }
            909 => {
                // WinCreateWindow(hwndParent, pszClass, pszName, flStyle,
                //                 x, y, cx, cy, hwndOwner, hwndInsertBehind,
                //                 id, pCtlData, pPresParams)
                let hwnd_parent     = read_stack(4);
                // The class and the text where the program has them
                // (ADR-0213 stage 5a): an atom is a value below 4 GB.
                let (class_ptr, name_ptr) = (ptr(1), ptr(2));
                let (psz_class, class_wide) = self.split_pointer(class_ptr);
                let (psz_name, text_wide) = self.split_pointer(name_ptr);
                let fl_style        = read_stack(16);
                let (x, y, cx, cy)  = bound_window_geometry(
                    read_stack(20) as i32, read_stack(24) as i32,
                    read_stack(28) as i32, read_stack(32) as i32);
                let hwnd_owner      = read_stack(36);
                // hwndInsertBehind (+40): only WM_CREATE's CREATESTRUCT
                // shows it yet.
                let insert_behind   = read_stack(40);
                let id              = read_stack(44);
                // The control data and the presentation parameters where
                // the program has them (round twenty-nine): a built-in
                // class reads them there, a program's class gets them
                // back whole in WM_CREATE.
                let (ctl_ptr, pres_ptr) = (ptr(11), ptr(12));
                let (p_ctl_data, ctl_data_wide) = self.split_pointer(ctl_ptr);
                let (p_pres_params, pres_params_wide) = self.split_pointer(pres_ptr);
                // check only: the window is made in steps that send
                // messages, each looking its parent and owner up again.
                if !self.pm_check_hwnd(vcpu_id, hwnd_parent, false)
                    || !self.pm_check_hwnd(vcpu_id, hwnd_owner, true) { // check only: as above
                    return ApiResult::Normal(0);
                }
                // A window belongs to its thread's message queue: a thread
                // without one gets PMERR_NO_MSG_QUEUE (PM Reference).
                if !self.shared.window_mgr.lock_or_recover().tid_to_hmq.contains_key(&vcpu_id) {
                    self.pm_error(vcpu_id, PMERR_NO_MSG_QUEUE);
                    return ApiResult::Normal(0);
                }

                // MAKEINTATOM atoms have high word 0xFFFF; also accept bare
                // small integers (< 0x10000) for robustness.
                // A name in the area has no 32-bit address (`psz_class` 0),
                // and is a string, never an atom.
                let class_name = if class_wide != 0 {
                    self.string_at(class_ptr)
                } else if (psz_class & 0xFFFF_0000) == 0xFFFF_0000 || psz_class < 0x10000 {
                    resolve_class_atom(psz_class, String::new())
                } else {
                    resolve_class_atom(psz_class, self.string_at(class_ptr))
                };
                // A WC_MENU window is a menu like WinCreateMenu's (class
                // "#Menu", which the menu code knows); its pCtlData is the
                // menu template, NULL an empty menu (PM Reference,
                // WinCreateWindow's remarks).
                let (class_name, menu_items) = if class_name == "WC_MENU" {
                    ("#Menu".to_string(), Some(self.read_menu_template_at(ctl_ptr)))
                } else {
                    (class_name, None)
                };
                let text = if !name_ptr.is_null() { self.window_text_at(name_ptr, self.thread_codepage(vcpu_id)) } else { String::new() };
                debug!("  [VCPU {}] WinCreateWindow class='{}' text='{}' parent={} ({},{}) {}x{} id={} style=0x{:08X}",
                       vcpu_id, class_name, text, hwnd_parent, x, y, cx, cy, id, fl_style);

                let hwnd = {
                    let mut wm = self.shared.window_mgr.lock_or_recover();
                    let hmq = wm.tid_to_hmq.get(&vcpu_id).copied().unwrap_or(0);
                    let h = wm.create_window(class_name.clone(), hwnd_parent, hmq);
                    // CS_CLIPCHILDREN & co. are window styles too (pm_paint_style.rs).
                    let class_style = wm.class_window_style(&class_name);
                    if let Some(win) = wm.get_window_mut(h) {
                        win.text = text;
                        win.x = x; win.y = y;
                        win.cx = cx; win.cy = cy;
                        win.id = id;
                        win.owner = hwnd_owner;
                        win.style = fl_style | class_style;
                        win.visible = fl_style & WS_VISIBLE != 0;
                        if let Some(items) = menu_items { win.menu_items = items; }
                    }
                    h
                };
                // Presentation parameters, before the window first paints;
                // then the user's kept choices for it (ADR-0208).
                self.apply_guest_presparams(hwnd, pres_ptr);
                self.apply_user_presparams_on_create(hwnd);
                if class_name == "WC_SCROLLBAR" {
                    self.scrollbar_init(hwnd, ctl_ptr);
                }
                // A slider's scales (SLDCDATA), a value set's rows and
                // columns (VSCDATA), a notebook's (empty) pages.
                self.init_slider_or_valueset(hwnd, ctl_ptr);
                // A picture push button's BTNCDATA.hImage.
                self.init_picture_button(hwnd, ctl_ptr);
                self.shared.window_mgr.lock_or_recover().build_notebook(hwnd);
                self.shared.window_mgr.lock_or_recover().build_container(hwnd);
                // The parts of a combination box / spin button.
                self.build_compound_control(hwnd);
                // The client of a WC_FRAME window (pm_frame.rs); a WC_FRAME
                // on the desktop is composited from the start.
                self.adopt_frame_client(hwnd);
                self.show_created_frame(hwnd);

                // A visible new window is invalid: it draws itself on creation.
                if fl_style & WS_VISIBLE != 0 {
                    self.shared.window_mgr.lock_or_recover().invalidate_window_only(hwnd);
                }
                // A program's class gets WM_CREATE before the call returns,
                // its control data in mp1; TRUE discards the window (PM
                // Reference, WM_CREATE). Built-in classes have no procedure
                // of the program's.
                let pfn_wp = self.shared.window_mgr.lock_or_recover().get_window(hwnd).map_or(0, |w| w.pfn_wp);
                if pfn_wp != 0 {
                    // mp2: what it was made with, the program's own
                    // pointers (round twelve P1).
                    let create = super::pm_structs::CreateStruct {
                        pres_params: p_pres_params, ctl_data: p_ctl_data, id, insert_behind, owner: hwnd_owner,
                        cy, cx, y, x, style: fl_style, text: psz_name, class: psz_class, parent: hwnd_parent,
                        text_wide, class_wide, pres_params_wide, ctl_data_wide,
                    };
                    return ApiResult::WmCreateCallback { wnd_proc: pfn_wp, hwnd, h_frame: hwnd, ctl_data: p_ctl_data, veto: true,
                                                         create, client_out: GuestPtr::narrow(0) };
                }
                ApiResult::Normal(hwnd)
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
                //
                // Replace hwnd's window procedure with pfnwp and return the
                // previous one.  The caller is responsible for chaining.
                let hwnd   = read_stack(4);
                let pfn_wp = read_stack(8);
                debug!("  [VCPU {}] WinSubclassWindow hwnd={} pfn_wp=0x{:08X}", vcpu_id, hwnd, pfn_wp);
                // check only: set_window_proc takes the lock itself and gives
                // None for a window gone.
                if !self.pm_check_hwnd(vcpu_id, hwnd, false) { return ApiResult::Normal(0); }
                // A built-in window's previous procedure is the built-in one
                // (WrpBuiltinWindowProc), which the new one chains to.
                ApiResult::Normal(self.set_window_proc(hwnd, pfn_wp).unwrap_or(0))
            }
            735 => {
                // WinEnableWindow(HWND hwnd, BOOL fEnable) -> BOOL
                //
                // Sets or clears the WS_DISABLED style bit and returns TRUE:
                // the PM Reference defines the result as "enabled state
                // successfully updated", not the previous state.
                let hwnd    = read_stack(4);
                let enable  = read_stack(8) != 0;
                debug!("  [VCPU {}] WinEnableWindow hwnd={} enable={}", vcpu_id, hwnd, enable);
                {
                    let Some(mut wm) = self.checked_hwnd(vcpu_id, hwnd, false) else { return ApiResult::Normal(0) };
                    let mut repaint = false;
                    if let Some(win) = wm.get_window_mut(hwnd) {
                        let before = win.style;
                        if enable {
                            win.style &= !WS_DISABLED;
                        } else {
                            win.style |= WS_DISABLED;
                        }
                        // A built-in control redraws itself on WM_ENABLE (a
                        // disabled button's label is greyed): Warpine paints
                        // them, so it repaints one whose state changed.
                        repaint = win.style != before && win.class_name.starts_with("WC_");
                    }
                    if repaint {
                        wm.invalidate_window_only(hwnd);
                    }
                    // Notify the window proc of the state change via WM_ENABLE.
                    wm.post_msg(hwnd, WM_ENABLE, enable as u32, 0);
                }

                ApiResult::Normal(1)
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
                //
                // Fills in the whole 36-byte SWP structure (<pmwin.h>) with
                // the window's current position and size.
                //
                //   LONG   fl;               +0  SWP_MOVE | SWP_SIZE, plus
                //                                SWP_MINIMIZE / SWP_MAXIMIZE and
                //                                SWP_ACTIVATE / SWP_DEACTIVATE
                //                                (`WindowManager::query_swp_flags`)
                //   LONG   cy;               +4  height
                //   LONG   cx;               +8  width
                //   LONG   y;                +12 y position
                //   LONG   x;                +16 x position
                //   HWND   hwndInsertBehind; +20 (always 0 here)
                //   HWND   hwnd;             +24 window handle
                //   ULONG  ulReserved1;      +28 0
                //   ULONG  ulReserved2;      +32 0
                let hwnd     = read_stack(4);
                let pswp_ptr = ptr(1);
                let Some(wm) = self.checked_hwnd(vcpu_id, hwnd, false) else { return ApiResult::Normal(0) };
                if pswp_ptr.is_null() {
                    drop(wm);
                    return self.pm_fail(vcpu_id, PMERR_PARAMETER_OUT_OF_RANGE);
                }
                let (x, y, cx, cy) = wm.get_window(hwnd)
                    .map(|w| (w.x, w.y, w.cx, w.cy))
                    .unwrap_or((0, 0, 0, 0));
                // fl: position and size, minimized / maximized, active.
                let fl = wm.query_swp_flags(hwnd);
                drop(wm);
                // The SWP in one piece (ADR-0193 rule 6): fl, cy, cx, y, x,
                // hwndInsertBehind, hwnd, the two reserved words.
                let swp: Vec<u8> = [fl, cy as u32, cx as u32, y as u32, x as u32, 0, hwnd, 0, 0]
                    .iter().flat_map(|v| v.to_le_bytes()).collect();
                if self.write_bytes_at(pswp_ptr, &swp).is_none() {
                    return self.pm_fail(vcpu_id, PMERR_PARAMETER_OUT_OF_RANGE);
                }
                ApiResult::Normal(1) // TRUE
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

    // ── Binary resource parser helpers ───────────────────────────────────────────

    /// Parse the MENUTEMPLATE at `guest_addr` (at most `size` bytes, fewer
    /// when memory ends first; `res_templates::parse_menu_template`), texts
    /// in the template's codepage or the process's.
    fn parse_menu_template(&self, guest_addr: u32, size: u32) -> Vec<MenuItem> {
        // In one read; byte by byte up to an unreadable byte only when the
        // whole does not read.
        let data: Vec<u8> = self.guest_read_bytes(guest_addr, size as usize).unwrap_or_else(|| {
            (0..size).map_while(|i| self.guest_read::<u8>(guest_addr.checked_add(i)?)).collect()
        });
        super::res_templates::parse_menu_template(&data, self.process_codepage(), &super::codepage::cp_decode)
    }

    /// Parse the RT_MENU resource `id_menu` of module `hmod` (0 = the
    /// executable) into a menu item tree; `None` when there is none.
    pub(super) fn load_menu_resource(&self, hmod: u32, id_menu: u32, vcpu_id: u32) -> Option<Vec<MenuItem>> {
        let res = self.shared.resource_mgr.lock_or_recover().find(hmod, RT_MENU, id_menu as u16);
        match res {
            Some((guest_addr, size)) => {
                let parsed = self.parse_menu_template(guest_addr, size);
                debug!("  [VCPU {}] RT_MENU id={}: parsed {} top-level items",
                       vcpu_id, id_menu, parsed.len());
                Some(parsed)
            }
            None => {
                debug!("  [VCPU {}] no RT_MENU resource for id={}", vcpu_id, id_menu);
                None
            }
        }
    }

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

    /// WinQuerySysValue: the fixed values of [`sys_value`] plus the ones
    /// `WinSetSysValue` can change (the rates, milliseconds, and
    /// [`SETTABLE_SYS_VALUES`]).
    /// WinAlarm: play alarm `kind`'s sound from the assets pack (ADR-0141)
    /// without waiting for it, when `SV_ALARM` is on and audio is there
    /// (silent otherwise, as headless). An unknown kind is refused with
    /// PMERR_INVALID_FLAG (TODO(unverified): the PM Reference gives no
    /// error for it).
    /// Whether `pqmsg` may take the QMSG a message call writes (NULL: none
    /// is written), checked before a message is taken from the queue.
    pub(super) fn qmsg_out_ok(&self, pqmsg: u32) -> bool {
        pqmsg == 0 || self.guest_output_ok(pqmsg, super::pm_hook::QMSG_BYTES)
    }

    /// A text output of at most `cch_max` bytes, its NUL included, at
    /// `buf` (ADR-0193 rule 6): `text` cut to fit and written in one piece.
    /// The bytes copied, NUL not counted; `None` when the buffer cannot
    /// take them. Nothing is written for a buffer of no bytes.
    pub(super) fn write_text_out(&self, buf: GuestPtr, cch_max: usize, text: &[u8]) -> Option<u32> {
        if cch_max == 0 { return Some(0); }
        let n = text.len().min(cch_max - 1);
        let mut out = text[..n].to_vec();
        out.push(0);
        self.write_bytes_at(buf, &out)?;
        Some(n as u32)
    }

    pub(super) fn win_alarm(&self, vcpu_id: u32, kind: u32) -> bool {
        let Some((spec, pcm)) = crate::gui::assets::alarm(kind) else {
            self.pm_error(vcpu_id, PMERR_INVALID_FLAG);
            return false;
        };
        if self.query_sys_value(SV_ALARM) != 0 {
            let _ = self.shared.audio.play(*spec, pcm.clone(), crate::gui::audio::FULL_LEVELS);
        }
        true
    }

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

    /// Codepage of PM text passed by thread `vcpu_id` where no window says
    /// otherwise (a window being created, a message box): its message
    /// queue's, else the process codepage.
    pub(crate) fn thread_codepage(&self, vcpu_id: u32) -> u32 {
        let wm = self.shared.window_mgr.lock_or_recover();
        wm.tid_to_hmq.get(&vcpu_id).and_then(|&hmq| wm.get_mq(hmq))
            .map(|mq| mq.lock_or_recover().codepage)
            .unwrap_or_else(|| self.process_codepage())
    }

    /// WinSetCp: set the codepage of message queue `hmq`. Fails for a
    /// codepage warpine cannot convert or an unknown queue, changing nothing.
    ///
    /// The value is per queue and independent of the process codepage
    /// (`DosSetProcessCp`), as in PM: text of the queue's windows (window
    /// text, list items, typed characters) and of presentation spaces created
    /// afterwards for them is converted with it.
    /// WinSetCp: the codepage of message queue `hmq`. Only the codepages
    /// the PM Reference lists (`WinQueryCpList`) are accepted; 0 is not one
    /// of them and is refused like any other (`PMERR_RESOURCE_NOT_FOUND`;
    /// the Reference gives 0 no meaning, unverified). An unknown queue is
    /// `PMERR_INVALID_HMQ`.
    /// Returns the queue's code page before the call.
    fn win_set_cp(&self, hmq: u32, cp: u32) -> Result<u32, u32> {
        let mq = self.shared.window_mgr.lock_or_recover().get_mq(hmq).ok_or(PMERR_INVALID_HMQ)?;
        if !super::stubs::is_pm_codepage(cp) { return Err(PMERR_RESOURCE_NOT_FOUND); }
        Ok(std::mem::replace(&mut mq.lock_or_recover().codepage, cp))
    }

    /// `WinSetCp`'s end: the code-page changed hooks (`HK_CODEPAGECHANGED`,
    /// `VOID CodePageChangedHook(HMQ, USHORT usOld, USHORT usNew)`) of
    /// queue `hmq`, "after setting the new code page" (the PM Reference),
    /// every one of them (their result is not looked at), then TRUE.
    fn codepage_changed_hooks(&self, tid: u32, hmq: u32, old: u32, new: u32) -> ApiResult {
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
    fn win_query_cp(&self, hmq: u32) -> u32 {
        let Some(mq) = self.shared.window_mgr.lock_or_recover().get_mq(hmq) else { return 0 };
        mq.lock_or_recover().codepage
    }

    /// Attach `hwnd_menu` as the menu bar of `hwnd_frame` and return the menu
    /// it replaces. The client area shrinks (or grows) to make room for the
    /// bar; when its size changes the FrameBuffer is resized and the client is
    /// told via WM_SIZE + WM_PAINT so it redraws at the new size.
    /// Create a menu window (`WinLoadMenu` / `WinCreateMenu`) with `items`:
    /// parent and owner `parent`, identity `FID_MENU`. It is not attached to
    /// a frame here; see [`Self::update_frame_menu`].
    /// The items of the menu template at `pvmt` (`WinCreateMenu`'s
    /// `lpmt`, a `WC_MENU` window's `pCtlData`); none for NULL.
    ///
    /// The template's first ULONG is its size (code review 2026-12-04: a
    /// fixed 4096 bytes cut longer ones); bounded, and a size smaller than
    /// the header reads as the old 4096.
    fn read_menu_template(&self, pvmt: u32) -> Vec<super::pm_types::MenuItem> {
        if pvmt == 0 { return Vec::new(); }
        let cb = self.guest_read::<u32>(pvmt).unwrap_or(0);
        let size = if cb < MENU_TEMPLATE_MIN { MENU_TEMPLATE_GUESS } else { cb.min(MAX_MENU_TEMPLATE) };
        self.parse_menu_template(pvmt, size)
    }

    /// [`Self::read_menu_template`] at a pointer of the program's width
    /// (ADR-0213 stage 5a): below 4 GB as before; in the reservation area
    /// the template's bytes as far as they are the program's.
    fn read_menu_template_at(&self, pvmt: GuestPtr) -> Vec<super::pm_types::MenuItem> {
        if let Some(low) = self.low_of(pvmt) { return self.read_menu_template(low); }
        let cb = self.read_at::<u32>(pvmt).unwrap_or(0);
        let size = if cb < MENU_TEMPLATE_MIN { MENU_TEMPLATE_GUESS } else { cb.min(MAX_MENU_TEMPLATE) };
        let data = self.prefix_at(pvmt, size as usize);
        super::res_templates::parse_menu_template(&data, self.process_codepage(), &super::codepage::cp_decode)
    }

    fn create_menu_window(&self, parent: u32, items: Vec<super::pm_types::MenuItem>) -> u32 {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let h = wm.create_window("#Menu".to_string(), parent, 0);
        if let Some(win) = wm.get_window_mut(h) {
            win.menu_items = items;
            win.id = FID_MENU;
            win.owner = parent;
        }
        h
    }

    /// Minimize, maximize or restore `frame` (`op`) to `target`, prepared by
    /// `WindowManager::begin_minmax`: `WM_MINMAXFRAME` goes to its client
    /// first (a dialog's to its own procedure), which can stop the change
    /// by returning TRUE. A client without a window procedure is not
    /// asked. The API returns `ret`.
    pub(super) fn send_minmax(&self, frame: u32, op: u32, target: super::pm_minmax::WinRect, ret: u32) -> ApiResult {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let client = wm.frame_msg_target(frame);
        let wnd_proc = wm.get_window(client).map_or(0, |w| w.pfn_wp);
        if wnd_proc != 0 {
            return ApiResult::MinMaxFrame { wnd_proc, client, frame, op, target, ret };
        }
        wm.finish_minmax(frame, op, target);
        ApiResult::Normal(ret)
    }

    /// WM_UPDATEFRAME(FCF_MENU) on `frame`: its menu bar becomes its
    /// topmost `FID_MENU` child menu, or none without one, and the frame
    /// is laid out again.
    fn update_frame_menu(&self, frame: u32) {
        let menu = {
            let wm = self.shared.window_mgr.lock_or_recover();
            wm.get_window(frame).and_then(|f| f.children.iter().rev().copied().find(|&c| {
                wm.get_window(c).is_some_and(|w| w.id == FID_MENU && w.class_name == "#Menu")
            })).unwrap_or(0)
        };
        self.attach_menu_to_frame(frame, menu);
    }

    pub(super) fn attach_menu_to_frame(&self, hwnd_frame: u32, hwnd_menu: u32) -> u32 {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let client = wm.frame_to_client.get(&hwnd_frame).copied();
        let old_size = client.and_then(|c| wm.get_window(c)).map(|w| (w.cx, w.cy));
        let prev = wm.attach_menu(hwnd_frame, hwnd_menu);
        // A dialog has no client: its surface (below its title and menu
        // bars) follows the menu bar coming or going.
        if client.is_none() && prev != hwnd_menu && wm.surfaces.contains_key(&hwnd_frame) {
            let surface = wm.layout_frame(hwnd_frame);
            wm.resize_surface(hwnd_frame, surface.0, surface.1);
            wm.mark_dirty(hwnd_frame);
            return prev;
        }
        let new_size = client.and_then(|c| wm.get_window(c)).map(|w| (w.cx, w.cy));
        if let (Some(client), Some(old), Some(new)) = (client, old_size, new_size)
            && old != new
        {
            // The surface is the frame below its title and menu bars.
            let surface = wm.layout_frame(hwnd_frame);
            wm.resize_surface(hwnd_frame, surface.0, surface.1);
            wm.post_size(client, old, new);
        }
        prev
    }

    /// `WinSetWindowText`: the window's text (a frame's in its title bar,
    /// a combination box's or spin button's in its field).
    pub(super) fn set_window_text(&self, hwnd: u32, text: String) {
        // Read before the window manager's lock (ADR-0191 rule 5).
        let process_cp = self.process_codepage();
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let target = wm.text_window(hwnd);
        // A FCF_TASKLIST frame's switch entry follows its title (PM Guide:
        // the Window List shows the frame's title; round five P2).
        // The frame named, not its title bar the text goes to.
        if wm.is_frame_window(hwnd) {
            let cp = wm.queue_codepage(hwnd).unwrap_or(process_cp);
            let bytes = super::codepage::cp_encode(&text, cp);
            wm.switch_list.retitle_frame(hwnd, bytes, text.clone());
        }
        let mut entry_field = false;
        if let Some(win) = wm.get_window_mut(target) {
            win.text = text;
            entry_field = win.class_name == "WC_ENTRYFIELD";
        }
        wm.mark_dirty(hwnd); // VDR-B4: title bar text changed
        if target != hwnd { wm.mark_dirty(target); }
        drop(wm);
        // The field of a combination box / spin button shows it, and so
        // does an entry field of its own: its caret and scroll position
        // were the old text's, and it painted that until its next input
        // (found 2026-12-18 by System Setup's Keyboard page).
        if target != hwnd || entry_field {
            self.set_field_text_done(target);
        }
    }

    /// WinGetMsg / WinPeekMsg: take the first message of the calling
    /// thread's queue that passes the filters (`hwnd_filter`: that window or
    /// one of its descendants, 0 = any; `first`..`last`: a message range, see
    /// [`msg_in_range`]), write it to `pqmsg` as a QMSG with any accelerator
    /// keystroke translated, and return its message number. The message is
    /// left in the queue unless `fl` is `PM_REMOVE`. With `wait`, block
    /// until one arrives; `None` when there is none (or on shutdown). A
    /// message another program sent to the thread's queue comes first, as
    /// [`Got::Sent`], for the caller to run (`pm_remote.rs`).
    /// Without `translate` the message is written as it was queued (the
    /// input hooks see it first and the accelerator is translated after
    /// them, `pm_hook.rs`).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn next_message(&self, vcpu_id: u32, pqmsg: u32, hwnd_filter: u32, first: u32, last: u32,
                    fl: u32, wait: bool, translate: bool) -> Option<Got> {
        let taken = self.take_message(vcpu_id, hwnd_filter, first, last, fl, wait, translate, true)?;
        Some(match taken {
            Taken::Message(msg) => {
                if pqmsg != 0 {
                    // hwnd, msg, mp1, mp2, time, ptl (two LONGs), reserved;
                    // the callers checked the QMSG (`qmsg_out_ok`).
                    let q: Vec<u8> = [msg.hwnd, msg.msg, msg.mp1, msg.mp2, msg.time, msg.x as u32, msg.y as u32, 0]
                        .iter().flat_map(|v| v.to_le_bytes()).collect();
                    self.write_out_bytes(pqmsg, &q);
                    // Whole for the WE program that posted them (ADR-0188
                    // addendum 2): the call boundary writes its 64-bit QMSG.
                    if let Some(wide) = msg.wide { super::we_exec::note_qmsg_mparams(wide); }
                }
                Got::Message(msg.msg)
            }
            Taken::Sent(s) => Got::Sent(s),
            Taken::HitTest(a) => Got::HitTest(a),
            Taken::AutoDispatch(m, wide) => Got::AutoDispatch(m, wide),
            Taken::CheckFilter => Got::CheckFilter,
        })
    }

    /// The interest `msg`'s window, or its class, set for it
    /// (`pm_interest.rs`); `SMI_INTEREST` when none is set, and for a
    /// message for no window (a class named "" cannot take its WM_QUIT).
    pub(super) fn message_interest(&self, msg: &super::pm_types::OS2Message) -> u32 {
        let wm = self.shared.window_mgr.lock_or_recover();
        if wm.msg_interest.is_empty() || msg.hwnd == 0 { return super::pm_interest::SMI_INTEREST; }
        let class = wm.get_window(msg.hwnd).map_or("", |w| w.class_name.as_str());
        wm.msg_interest.interest(msg.hwnd, class, msg.msg)
    }

    /// Send an auto-dispatched message `[hwnd, msg, mp1, mp2]` to its
    /// window procedure (the built-in handling for a window without one),
    /// then run API `ordinal` again (`SMI_AUTODISPATCH`, pm_interest.rs).
    /// `wide`: a WE program's parameters past 32 bits, whole for its own
    /// procedure (code review 2026-12-17).
    pub(super) fn auto_dispatch(&self, tid: u32, m: [u32; 4], wide: Option<[u64; 2]>, ordinal: u32) -> ApiResult {
        use super::pm_hook::{CallChain, CallStep, ChainThen};
        let [hwnd, msg, mp1, mp2] = m;
        let pfn = self.shared.window_mgr.lock_or_recover().get_window(hwnd).map_or(0, |w| w.pfn_wp);
        let mut step = match wide {
            Some([w1, w2]) if pfn != 0 => CallStep::send_whole(pfn, hwnd, msg, w1, w2),
            // A built-in control: a pointer lowered, as WinSendMsg does;
            // one into the reservation area has no 32-bit address and
            // goes whole beside, for the control to read where it is
            // (round thirty-four).
            Some([w1, w2]) => {
                // So does a value the control keeps for the program
                // (ADR-0214).
                let far = self.far_mparams(w1, w2) || self.value_mparams(hwnd, msg, w1, w2) != 0;
                let low = |w: u64, half: u32| self.builtin_mparam(w)
                    .unwrap_or(if self.ext_offset(w).is_some() { super::guest_ptr::NO_MEMORY } else { half });
                CallStep::send_builtin(hwnd, msg, (w1, w2), (low(w1, mp1), low(w2, mp2)), far)
            }
            None => CallStep::send(pfn, hwnd, msg, mp1, mp2),
        };
        if let CallStep::Guest { window, .. } = &mut step { *window = hwnd; }
        self.start_chain(CallChain::new(tid, vec![step], false, ChainThen::Again { ordinal }))
    }

    /// [`Self::next_message`]'s work: the message itself rather than a
    /// `QMSG` in guest memory (`WinTrackRect`'s loop reads its input so).
    /// With `check` a message in a range is put to the check-filter hooks
    /// first (`WinGetMsg`, `WinPeekMsg`, `WinWaitMsg`; `pm_checkfilter.rs`).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn take_message(&self, vcpu_id: u32, hwnd_filter: u32, first: u32, last: u32,
                    fl: u32, wait: bool, translate: bool, check: bool) -> Option<Taken> {
        let (hmq, mq_arc) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let hmq = wm.tid_to_hmq.get(&vcpu_id).copied().unwrap_or(0);
            (hmq, wm.get_mq(hmq)?)
        };
        let (cond, wait_lock) = {
            let mq = mq_arc.lock_or_recover();
            (Arc::clone(&mq.cond), Arc::clone(&mq.lock))
        };
        let remove = fl & PM_REMOVE != 0;
        let checking = check && self.checks_filter(vcpu_id, hmq, super::pm_checkfilter::MsgFilter { first, last, fl });
        // The answers are this call's: they go with what it returns.
        let done = || if checking { self.shared.window_mgr.lock_or_recover().filter_checks.remove(&vcpu_id); };
        loop {
            if self.stop_or_restart() { return None; }
            if let Some(s) = self.take_sent(hmq) {
                return Some(Taken::Sent(s));
            }
            if checking && self.ask_about_next(vcpu_id, hmq, hwnd_filter) { return Some(Taken::CheckFilter); }
            // Window-manager lock before the queue lock, as everywhere else.
            let found = self.shared.window_mgr.lock_or_recover().next_queued(hmq, remove, |wm, m| {
                // WM_QUIT passes every filter, so a filtered loop still ends.
                m.msg == WM_QUIT || ((hwnd_filter == 0 || wm.is_same_or_descendant(m.hwnd, hwnd_filter))
                    && if checking {
                        // One that came since is asked about next time round.
                        wm.filter_checks.get(&vcpu_id).and_then(|c| c.answer(m)).is_some_and(|yes| yes || msg_in_range(m.msg, first, last))
                    } else { msg_in_range(m.msg, first, last) })
            });
            if let Some(raw) = found {
                // Keystrokes that are accelerators arrive as the command
                // they stand for.
                let mut msg = raw.clone();
                if translate { self.translate_queued_accelerator(&mut msg); }
                // Message interest (pm_interest.rs): a message of no
                // interest is dropped, one to be auto-dispatched handed back
                // to send. A peek takes out the very message it found (code
                // review: a second take could remove another, a sent one or
                // WM_QUIT); one the queue cannot give up so (made as it is
                // read) is returned as of interest.
                use super::pm_interest::{SMI_AUTODISPATCH, SMI_NOINTEREST};
                let interest = self.message_interest(&msg);
                if matches!(interest, SMI_NOINTEREST | SMI_AUTODISPATCH)
                    && (remove || self.shared.window_mgr.lock_or_recover().next_queued(hmq, true, |_, m| same_queued(m, &raw)).is_some()) {
                    if interest == SMI_AUTODISPATCH {
                        return Some(Taken::AutoDispatch([msg.hwnd, msg.msg, msg.mp1, msg.mp2], msg.wide));
                    }
                    continue;
                }
                done();
                return Some(Taken::Message(msg));
            }
            // A pointer event waits for its window's WM_HITTEST answer.
            if let Some(a) = self.shared.window_mgr.lock_or_recover().take_hit_ask(hmq) {
                return Some(Taken::HitTest(a));
            }
            if !wait { done(); return None; }
            // Block on the queue's condvar instead of spinning.
            let guard = wait_lock.lock_or_recover();
            drop(cond.wait_timeout(guard, std::time::Duration::from_millis(100)).unwrap_or_else(std::sync::PoisonError::into_inner));
        }
    }

    /// Note the first message of queue `hmq` that passes the window filter
    /// and thread `tid`'s check-filter hooks have not judged, for them to
    /// be asked about; whether there is one. A message they or the range
    /// let through before it is read first.
    fn ask_about_next(&self, tid: u32, hmq: u32, hwnd_filter: u32) -> bool {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let Some(f) = wm.filter_checks.get(&tid).map(|c| c.filter()) else { return false };
        let next = wm.peek_queued(hmq, |wm, m| {
            m.msg == WM_QUIT || ((hwnd_filter == 0 || wm.is_same_or_descendant(m.hwnd, hwnd_filter))
                && wm.filter_checks.get(&tid).and_then(|c| c.answer(m)).is_none_or(|yes| yes || msg_in_range(m.msg, f.first, f.last)))
        });
        let Some(m) = next.filter(|m| m.msg != WM_QUIT) else { return false };
        let Some(c) = wm.filter_checks.get_mut(&tid) else { return false };
        if c.answer(&m).is_some() { return false; }
        c.ask(m);
        true
    }

    /// Load accelerator table `id` (RT_ACCELTABLE) of module `hmod` and
    /// return its handle, or `None` without such a resource.
    pub(super) fn load_accel_table(&self, hmod: u32, id: u32) -> Option<u32> {
        let (addr, size) = self.shared.resource_mgr.lock_or_recover().find(hmod, RT_ACCELTABLE, id as u16)?;
        let data = self.guest_read_bytes(addr, size as usize)?;
        let entries = super::pm_dialog::parse_accel_table(&data);
        debug!("  WinLoadAccelTable id={}: {} entries", id, entries.len());
        // ACCELTABLE.codepage follows cAccel.
        let codepage = data.get(2..4).map_or(0, |b| u16::from_le_bytes([b[0], b[1]]));
        Some(self.shared.window_mgr.lock_or_recover().create_accel_table(entries, codepage))
    }

    /// A notebook page's dialog: create dialog `id_dlg` (RT_DIALOG) of
    /// module `hmod` and queue WM_INITDLG (mp1 = the control given the
    /// focus, mp2 = `p_create_params`) and WM_PAINT for it. Without a
    /// usable template the dialog is an empty window. Returns `(hwnd_dlg,
    /// hmq)`. `WinDlgBox` / `WinLoadDlg` send WM_INITDLG instead
    /// ([`Self::start_dialog`]).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn load_dialog(&self, vcpu_id: u32, hwnd_parent: u32, hwnd_owner: u32, pfn_dlg_proc: u32,
                   hmod: u32, id_dlg: u32, p_create_params: u64) -> (u32, u32) {
        let (hwnd_dlg, hmq, focus) = self.make_dialog(vcpu_id, hwnd_parent, hwnd_owner, pfn_dlg_proc, hmod, id_dlg);
        // A notebook page's items of the program's classes get no WM_CREATE
        // yet: its WM_INITDLG is queued, not sent (doc/TODOs.md).
        self.shared.window_mgr.lock_or_recover().dialog_creates.remove(&hwnd_dlg);
        if hwnd_dlg != 0 { self.queue_dialog_start(hwnd_dlg, hmq, focus, p_create_params); }
        (hwnd_dlg, hmq)
    }

    /// Create dialog `id_dlg` (RT_DIALOG) of module `hmod`, its first
    /// messages not yet given: `(hwnd_dlg, hmq, focus control or 0)`, a
    /// window of 0 when the parent or owner is gone.
    pub(super) fn make_dialog(&self, vcpu_id: u32, hwnd_parent: u32, hwnd_owner: u32, pfn_dlg_proc: u32,
                   hmod: u32, id_dlg: u32) -> (u32, u32, u32) {
        debug!("  [VCPU {}] load dialog: parent={} owner={} idDlg={} pfnDlgProc=0x{:08X}",
               vcpu_id, hwnd_parent, hwnd_owner, id_dlg, pfn_dlg_proc);
        // A parent or owner that is no window: no dialog (PMERR_INVALID_HWND;
        // it was made under it, a child its parent never listed, round
        // three's PMWIN table).
        // check only: the dialog is made in steps that send messages,
        // each looking its parent and owner up again.
        if !self.pm_check_hwnd(vcpu_id, hwnd_parent, true) || !self.pm_check_hwnd(vcpu_id, hwnd_owner, true) {
            return (0, 0, 0);
        }
        let codepage = self.thread_codepage(vcpu_id);
        let res = self.shared.resource_mgr.lock_or_recover().find(hmod, RT_DIALOG, id_dlg as u16);
        let read = res
            .and_then(|(addr, size)| self.guest_read_bytes(addr, (size as usize).min(MAX_DLG_TEMPLATE)).map(|d| (addr, d)));
        let at = read.as_ref().map(|(addr, data)| (*addr, data.len()));
        let template = read.and_then(|(_, data)| super::pm_dialog::parse_dlg_template(&data, codepage));
        if template.is_none() {
            warn!("  [VCPU {}] dialog {}: no usable RT_DIALOG resource", vcpu_id, id_dlg);
        }
        let (hwnd_dlg, hmq, focus) = self.create_dialog_at(
            vcpu_id, hwnd_parent, hwnd_owner, pfn_dlg_proc, template, at);
        // Its statics' pictures come from the same module (round seven P5).
        if let Some(w) = self.shared.window_mgr.lock_or_recover().get_window_mut(hwnd_dlg) {
            w.resource_module = hmod;
        }
        (hwnd_dlg, hmq, focus)
    }

    /// Create a dialog from the `DLGTEMPLATE` at `addr` in guest memory (its
    /// first USHORT is its size, read up to `MAX_DLG_TEMPLATE` bytes) and
    /// queue its first messages, as `load_dialog` does; the dialog's
    /// window. An unreadable template gives an empty dialog.
    pub(super) fn load_dialog_template(&self, vcpu_id: u32, hwnd_parent: u32, hwnd_owner: u32, pfn_dlg_proc: u32,
                                       addr: u32, p_create_params: u64) -> u32 {
        let (hwnd_dlg, hmq, focus) = self.make_dialog_template(vcpu_id, hwnd_parent, hwnd_owner, pfn_dlg_proc, addr);
        // As load_dialog's: no WM_CREATE for a notebook page's items yet.
        self.shared.window_mgr.lock_or_recover().dialog_creates.remove(&hwnd_dlg);
        if hwnd_dlg != 0 { self.queue_dialog_start(hwnd_dlg, hmq, focus, p_create_params); }
        hwnd_dlg
    }

    /// [`Self::make_dialog`] from the `DLGTEMPLATE` at `addr`.
    pub(super) fn make_dialog_template(&self, vcpu_id: u32, hwnd_parent: u32, hwnd_owner: u32, pfn_dlg_proc: u32,
                                       addr: u32) -> (u32, u32, u32) {
        // As make_dialog: no dialog under a parent or owner that is gone.
        // check only: the dialog is made in steps that send messages,
        // each looking its parent and owner up again.
        if !self.pm_check_hwnd(vcpu_id, hwnd_parent, true) || !self.pm_check_hwnd(vcpu_id, hwnd_owner, true) {
            return (0, 0, 0);
        }
        let codepage = self.thread_codepage(vcpu_id);
        // Where the program has it: `addr` may stand in for a template in
        // the reservation area (a notebook page's, round thirty-four).
        let place = self.alias_ptr(addr);
        let read = self.read_at::<u16>(place)
            .and_then(|cb| self.read_bytes_at(place, (cb as usize).min(MAX_DLG_TEMPLATE)));
        let at = read.as_ref().map(|data| (addr, data.len()));
        let template = read.and_then(|data| super::pm_dialog::parse_dlg_template(&data, codepage));
        if template.is_none() {
            warn!("  [VCPU {}] dialog template at 0x{:08X} not usable", vcpu_id, addr);
        }
        self.create_dialog_at(vcpu_id, hwnd_parent, hwnd_owner, pfn_dlg_proc, template, at)
    }

    /// `WinDlgBox` / `WinLoadDlg` / `WinCreateDlg`: send the new dialog
    /// WM_INITDLG (mp1 = the control given the focus, mp2 =
    /// `p_create_params`) through its procedure before the call returns,
    /// as the PM Reference has it sent while the dialog is made (round
    /// eight R3; it was queued, so a modeless dialog destroyed at once
    /// never saw it), after its template's items of the program's classes
    /// got WM_CREATE ([`ChainThen::DialogItemCreated`], round twelve P1).
    /// Then [`ChainThen::DialogStarted`]: WM_PAINT, the
    /// focus notification, and the modal loop (`modal`) or the handle.
    /// `made` is [`Self::make_dialog`]'s `(hwnd_dlg, hmq, focus)`.
    pub(super) fn start_dialog(&self, vcpu_id: u32, made: (u32, u32, u32), pfn_dlg_proc: u32,
                               p_create_params: u64, modal: bool) -> ApiResult {
        // Its items of the program's own classes first get WM_CREATE, in
        // template order, their control data in mp1 and the CREATESTRUCT
        // in mp2 (round twelve P1; a WE program's at 64 bits, W3), one item
        // at a time, so one answering TRUE is gone before its children are
        // asked (code review of round twelve).
        if let Some(chain) = self.dialog_item_chain(vcpu_id, made, pfn_dlg_proc, p_create_params, modal, 0) {
            return self.start_chain(chain);
        }
        self.start_chain(self.dialog_init_chain(vcpu_id, made, pfn_dlg_proc, p_create_params, modal))
    }

    /// The chain sending WM_CREATE to dialog `made.0`'s first recorded item
    /// at `from` or after it that is still a window (a refusing item's
    /// children went with it), or `None` when none is left.
    fn dialog_item_chain(&self, tid: u32, made: (u32, u32, u32), dlg_proc: u32, params: u64, modal: bool,
                         from: usize) -> Option<super::pm_hook::CallChain> {
        use super::pm_hook::{CallChain, CallStep, ChainThen};
        let (hwnd_dlg, hmq, focus) = made;
        let (index, c) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let items = wm.dialog_creates.get(&hwnd_dlg)?;
            items.iter().enumerate().skip(from).find(|(_, c)| wm.is_window(c.hwnd)).map(|(i, c)| (i, *c))?
        };
        // A WE program's at 64 bits (round thirteen W3).
        let block = if self.is_we() { c.create.words_we(|v| self.we_raise(v)) } else { c.create.words32().to_vec() };
        let mut step = CallStep::send_block(c.wnd_proc, c.hwnd, WM_CREATE, c.create.ctl_data, block);
        // Control data in a template in the reservation area: mp1 whole.
        if c.create.ctl_data_wide != 0 && let CallStep::Guest { whole, .. } = &mut step {
            *whole = Some((2, c.create.ctl_data_wide));
        }
        Some(CallChain::new(tid, vec![step], false, ChainThen::DialogItemCreated {
            hwnd_dlg, hmq, focus, dlg_proc, modal, params, index: index as u32 }).positional())
    }

    /// Item `index` of dialog `made.0`'s recorded items answered WM_CREATE
    /// with `answer` ([`Self::start_dialog`]): TRUE discards it with its
    /// children, no more calls into them (Warpine's reading of
    /// WinCreateWindow's veto for a template's item: left out of the
    /// dialog, the dialog made without it); then the next item, or, when
    /// none is left, the focus moved on if it was to go to a discarded
    /// item, and WM_INITDLG.
    pub(super) fn dialog_item_created(&self, tid: u32, made: (u32, u32, u32), dlg_proc: u32, params: u64, modal: bool,
                                      (index, answer): (u32, u32)) -> super::pm_hook::ChainEnd {
        use super::pm_hook::ChainEnd;
        let (hwnd_dlg, hmq, mut focus) = made;
        let item = self.shared.window_mgr.lock_or_recover().dialog_creates.get(&hwnd_dlg)
            .and_then(|items| items.get(index as usize)).map(|c| c.hwnd);
        if answer != 0 && let Some(hwnd) = item {
            warn!("dialog {hwnd_dlg:#x}: item {hwnd:#x} answered WM_CREATE TRUE, left out of the dialog");
            self.discard_created_window(hwnd);
        }
        if let Some(next) = self.dialog_item_chain(tid, made, dlg_proc, params, modal, index as usize + 1) {
            return ChainEnd::Next(Box::new(next));
        }
        let mut wm = self.shared.window_mgr.lock_or_recover();
        wm.dialog_creates.remove(&hwnd_dlg);
        // A procedure that destroyed the dialog: no WM_INITDLG, as
        // `dialog_started` ends one destroyed by it.
        if !wm.is_window(hwnd_dlg) { return ChainEnd::Return(if modal { DID_ERROR } else { hwnd_dlg }); }
        if focus != 0 && !wm.is_window(focus) {
            focus = wm.initial_dialog_focus(hwnd_dlg, None).unwrap_or(0);
            if focus != 0 { wm.focus_hwnd = focus; }
        }
        drop(wm);
        ChainEnd::Next(Box::new(self.dialog_init_chain(tid, (hwnd_dlg, hmq, focus), dlg_proc, params, modal)))
    }

    /// The chain sending dialog `made.0` WM_INITDLG ([`Self::start_dialog`]).
    fn dialog_init_chain(&self, vcpu_id: u32, made: (u32, u32, u32), pfn_dlg_proc: u32,
                         p_create_params: u64, modal: bool) -> super::pm_hook::CallChain {
        let (hwnd_dlg, hmq, focus) = made;
        use super::pm_hook::{CallChain, CallStep, ChainThen};
        // A WE program's creation parameters above 4 GB were lowered at
        // its call: its dialog procedure gets them as it gave them
        // (ADR-0188 addendum 2).
        let raised = p_create_params;
        let step = CallStep::send_whole(pfn_dlg_proc, hwnd_dlg, WM_INITDLG, u64::from(focus), raised);
        // A modal dialog's owner is disabled before WM_INITDLG, as Warpine
        // did when it queued it (unverified: the PM Reference describes
        // WinDlgBox as WinLoadDlg then WinProcessDlg, without saying when
        // the owner is disabled).
        let owner = if modal {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            wm.begin_modal_dialog(hwnd_dlg, true);
            wm.get_window(hwnd_dlg).map_or(0, |w| w.modal_owner)
        } else { 0 };
        CallChain::new(vcpu_id, vec![step], false,
            ChainThen::DialogStarted { hwnd_dlg, hmq, focus, dlg_proc: pfn_dlg_proc, modal, owner })
    }

    /// A dialog's procedure answered WM_INITDLG ([`Self::start_dialog`]):
    /// its first paint and the focus notification of the control given
    /// the focus, if it still has it (the procedure's answer, TRUE when it
    /// moved the focus itself, is not needed for that); then a modal
    /// dialog's loop, or the handle. A dialog the
    /// procedure destroyed is no loop: `DID_ERROR` for `WinDlgBox`, the
    /// handle (now invalid) for the others, as they returned it.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn dialog_started(&self, hwnd_dlg: u32, hmq: u32, focus: u32, dlg_proc: u32, modal: bool,
                                 owner: u32, _answer: u32) -> super::pm_hook::ChainEnd {
        use super::pm_hook::ChainEnd;
        // Built by WM_INITDLG: the user's kept choices again (ADR-0208).
        self.apply_user_presparams_on_show(hwnd_dlg, true);
        let mut wm = self.shared.window_mgr.lock_or_recover();
        if !wm.is_window(hwnd_dlg) {
            // The owner a modal dialog disabled is enabled again.
            if owner != 0 && let Some(f) = wm.get_window_mut(owner) { f.style &= !super::constants::WS_DISABLED; }
            return ChainEnd::Return(if modal { DID_ERROR } else { hwnd_dlg });
        }
        wm.invalidate_window_only(hwnd_dlg);
        // The control told it has the focus only if it still has it: a
        // procedure that moved the focus (and returned either answer) had
        // the new window told by that move (code review of round eight).
        if focus != 0 && wm.focus_hwnd == focus { wm.notify_focus(focus, true); }
        if !modal { return ChainEnd::Return(hwnd_dlg); }
        // Modal (its owner disabled by start_dialog): WinDlgBox destroys
        // the dialog before it returns.
        ChainEnd::ModalLoop { dlg_proc, hwnd_dlg, hmq, msg: None }
    }

    /// Queue a new dialog's first messages: WM_INITDLG (mp1 = `focus`, mp2
    /// = `p_create_params`), WM_PAINT, then the focus notification of the
    /// control given the focus (`EN_SETFOCUS`...) to its owner.
    pub(super) fn queue_dialog_start(&self, hwnd_dlg: u32, hmq: u32, focus: u32, p_create_params: u64) {
        // A WE program's creation parameters above 4 GB were lowered at
        // its call: its dialog procedure gets them as it gave them
        // (ADR-0188 addendum 2).
        let raised = p_create_params;
        let wide = super::we_exec::is_wide(raised).then_some([u64::from(focus), raised]);
        let mut wm = self.shared.window_mgr.lock_or_recover();
        if let Some(mq_arc) = wm.get_mq(hmq) {
            let mut mq = mq_arc.lock_or_recover();
            mq.messages.push_back(OS2Message {
                hwnd: hwnd_dlg, msg: WM_INITDLG, mp1: focus, mp2: self.builtin_mparam(p_create_params).unwrap_or(p_create_params as u32), time: 0, x: 0, y: 0, wide,
            });
            mq.cond.notify_one();
        }
        wm.invalidate_window_only(hwnd_dlg);
        wm.notify_focus(focus, true);
    }

    /// Create a dialog window and its controls from `template` (an empty
    /// dialog when `None`), make it the active window and give the focus to
    /// its first control. Returns `(hwnd_dlg, hmq, focus control or 0)`.
    /// The user's kept background choices (ADR-0208) are given to the
    /// dialog and its controls after their own.
    pub(super) fn create_dialog(&self, vcpu_id: u32, hwnd_parent: u32, hwnd_owner: u32, pfn_dlg_proc: u32,
                     template: Option<super::pm_dialog::DlgTemplate>) -> (u32, u32, u32) {
        self.create_dialog_at(vcpu_id, hwnd_parent, hwnd_owner, pfn_dlg_proc, template, None)
    }

    /// [`Self::create_dialog`] from the program's template at `at`
    /// (`(address, bytes read)`): its items of the program's own classes
    /// are recorded for WM_CREATE, their CREATESTRUCT's pointers into the
    /// template ([`WindowManager::dialog_creates`], round twelve P1).
    pub(super) fn create_dialog_at(&self, vcpu_id: u32, hwnd_parent: u32, hwnd_owner: u32, pfn_dlg_proc: u32,
                     template: Option<super::pm_dialog::DlgTemplate>, at: Option<(u32, usize)>) -> (u32, u32, u32) {
        let made = self.create_dialog_windows(vcpu_id, hwnd_parent, hwnd_owner, pfn_dlg_proc, template, at);
        if made.0 != 0 { self.apply_user_presparams_on_create(made.0); }
        made
    }

    fn create_dialog_windows(&self, vcpu_id: u32, hwnd_parent: u32, hwnd_owner: u32, pfn_dlg_proc: u32,
                     template: Option<super::pm_dialog::DlgTemplate>, at: Option<(u32, usize)>) -> (u32, u32, u32) {
        use super::res_templates::ItemOffsets;
        use super::constants::{dlg_units_to_px_x as px_x, dlg_units_to_px_y as px_y};
        for (id, v) in template.iter().flat_map(|t| t.dialog.pres_params.iter().chain(t.items.iter().flat_map(|i| &i.pres_params))) {
            super::pm_presparam::warm_font(*id, v);
        }
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let hmq = wm.tid_to_hmq.get(&vcpu_id).copied().unwrap_or(0);
        // A dialog whose parent is another window is embedded in it
        // (ADR-0042): a child window placed relative to that parent, as PM
        // places every child. A dialog on the desktop is a frame of its
        // own, placed relative to the desktop.
        let embedded = hwnd_parent != HWND_DESKTOP && hwnd_parent != 0 && wm.get_window(hwnd_parent).is_some();
        let frame = wm.find_frame_for_hwnd(hwnd_parent);
        let (origin_x, origin_y) = if !embedded && wm.is_frame(frame) {
            wm.get_window(frame).map_or((0, 0), |w| (w.x, w.y))
        } else {
            (0, 0)
        };
        let h = wm.create_window(super::pm_types::WindowManager::DIALOG_CLASS.to_string(), hwnd_parent, hmq);
        let mut controls = Vec::new();
        if let Some(win) = wm.get_window_mut(h) {
            win.pfn_wp = pfn_dlg_proc;
            win.owner = hwnd_owner;
            win.visible = true; // dialogs are shown when created
            if let Some(t) = &template {
                // The compositor draws the chrome the template asks for.
                win.frame_flags = t.frame_flags;
                win.style = t.dialog.style;
                win.text = t.dialog.text.clone();
                win.id = t.dialog.id as u32;
                win.x = origin_x + px_x(t.dialog.x);
                win.y = origin_y + px_y(t.dialog.y);
                win.cx = px_x(t.dialog.cx);
                win.cy = px_y(t.dialog.cy);
                for (id, v) in &t.dialog.pres_params { win.pres_params.set(*id, v); }
                // An embedded dialog is shown when its template says so
                // (a notebook page is shown by the notebook).
                if embedded {
                    win.visible = t.dialog.style & WS_VISIBLE != 0;
                }
            }
        }
        if let Some(t) = &template {
            for item in &t.items {
                let parent = item.parent.map_or(h, |i| controls[i]);
                // A WC_MENU item is a menu, from the template in its
                // control data, as WinCreateWindow makes one.
                let is_menu = item.class_name == "WC_MENU";
                let class = if is_menu { "#Menu".to_string() } else { item.class_name.clone() };
                let ch = wm.create_window(class, parent, hmq);
                if let Some(cwin) = wm.get_window_mut(ch) {
                    if is_menu {
                        cwin.menu_items = super::res_templates::parse_menu_template(
                            &item.ctl_data, self.process_codepage(), &super::codepage::cp_decode);
                    }
                    cwin.text = item.text.clone();
                    cwin.x = px_x(item.x);
                    cwin.y = px_y(item.y);
                    cwin.cx = px_x(item.cx);
                    cwin.cy = px_y(item.cy);
                    cwin.id = item.id as u32;
                    cwin.style = item.style;
                    cwin.visible = item.style & WS_VISIBLE != 0;
                    // Controls notify the dialog.
                    cwin.owner = h;
                    for (id, v) in &item.pres_params { cwin.pres_params.set(*id, v); }
                }
                // The parts of a combination box / spin button, the state
                // of a slider / value set (from the item's control data).
                wm.build_combo_or_spin(ch);
                wm.build_slider_or_valueset(ch, &item.ctl_data);
                wm.build_picture_button(ch, &item.ctl_data);
                wm.build_notebook(ch);
                wm.build_container(ch);
                // An item of the program's own class: WM_CREATE before the
                // dialog's WM_INITDLG, with pointers into the template
                // where its parts lie inside what was read (round twelve
                // P1; the hwndInsertBehind is Warpine's choice).
                if let Some((base, size)) = at && let Some(w) = wm.get_window(ch).filter(|w| w.pfn_wp != 0) {
                    let o = &item.offsets;
                    // A template in the reservation area: its parts'
                    // addresses whole, as no word holds them.
                    let far = self.alias_address(base);
                    let ptr = |off: u16, len: usize| if far.is_some() { 0 } else {
                        ItemOffsets::inside(off, len, size).and_then(|off| base.checked_add(u32::from(off))).unwrap_or(0)
                    };
                    let wide = |off: u16, len: usize| far.and_then(|va| va.checked_add(u64::from(ItemOffsets::inside(off, len, size)?)))
                        .unwrap_or(0);
                    let create = super::pm_structs::CreateStruct {
                        pres_params: ptr(o.pres_params, 4), ctl_data: ptr(o.ctl_data, 2), id: w.id, insert_behind: HWND_TOP,
                        owner: w.owner, cy: w.cy, cx: w.cx, y: w.y, x: w.x, style: w.style, text: ptr(o.text, 1),
                        class: if o.class_is_atom { 0xFFFF_0000 | u32::from(o.class) } else { ptr(o.class, 1) },
                        pres_params_wide: wide(o.pres_params, 4), ctl_data_wide: wide(o.ctl_data, 2), text_wide: wide(o.text, 1),
                        class_wide: if o.class_is_atom { 0 } else { wide(o.class, 1) },
                        parent,
                    };
                    let entry = super::pm_types::DialogCreate { hwnd: ch, wnd_proc: w.pfn_wp, create };
                    wm.dialog_creates.entry(h).or_default().push(entry);
                }
                controls.push(ch);
            }
            // The title bar, system menu and min / max controls the
            // template's flags ask for (ADR-0142), after the items.
            if !embedded {
                Self::add_frame_title_controls(&mut wm, h, t.frame_flags, hmq);
            }
        }
        if embedded {
            // Part of the window it lies in: no Z-order place, activation
            // or focus of its own.
            if wm.get_window(h).is_some_and(|w| w.visible) {
                wm.invalidate_window_only(h);
            }
            return (h, hmq, 0);
        }
        wm.z_push_top(h);
        // A new dialog is the active window; z_remove hands activation back
        // to the window underneath when it is dismissed.
        wm.focused_hwnd = h;
        let preferred = template.as_ref().and_then(|t| t.focus).map(|i| controls[i]);
        let focus = wm.initial_dialog_focus(h, preferred).unwrap_or(0);
        if focus != 0 {
            wm.focus_hwnd = focus;
        }
        // The compositor reads position and size from the window; the
        // surface is allocated on the first draw (sized from cx × cy).
        (h, hmq, focus)
    }
}

/// Whether message `msg` passes the `msgFirst` / `msgLast` filter of
/// WinGetMsg / WinPeekMsg: both 0 = every message; `first <= last` = that
/// range; `first > last` = every message except those strictly between
/// `last` and `first` (TODO(unverified): the exact bounds of the exclusion).
fn msg_in_range(msg: u32, first: u32, last: u32) -> bool {
    match (first, last) {
        (0, 0) => true,
        (f, l) if f <= l => (f..=l).contains(&msg),
        (f, l) => msg <= l || msg >= f,
    }
}

/// WinQuerySysValue: the system value `index` (`SV_*`), describing the
/// desktop and the chrome Warpine draws; 0 for values it does not keep.
/// The system values `WinSetSysValue` keeps besides the rates, with the
/// values it accepts: booleans (`SV_SWAPBUTTON`, `SV_ALARM`,
/// `SV_INSERTMODE`, `SV_ANIMATION`) 0 or 1, the double-click time and the
/// menu delays milliseconds up to a minute, the double-click box pels up to
/// a screen. `SV_MENUROLLDOWNDELAY` (the delay before a cascade opens
/// under the resting pointer, pm_menubar.rs) and `SV_ALARM` (whether
/// `WinAlarm` sounds) change what Warpine does; the others are kept for
/// `WinQuerySysValue` (the double-click values and `SV_SWAPBUTTON` judge presses, `gui/clicks.rs`): entry
/// fields start in insert mode
/// and frames do not animate (TODO(unverified): the ranges are Warpine's
/// own; the PM Reference names the values, not their limits).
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

impl super::Loader {
    /// The pointer settings the user saved, from the user profile (a
    /// package's process reads its own profile, and so keeps the defaults).
    fn saved_pointer_values(&self) -> Vec<(i32, i32)> {
        let profiles = self.shared.profiles.lock_or_recover();
        let dm = self.shared.drive_mgr.lock_or_recover();
        profiles.query_value(&dm, super::constants::HINI_USERPROFILE, SAVED_POINTER_APP, SAVED_POINTER_KEY)
            .map(|v| saved_pointer(&v)).unwrap_or_default()
    }
}

/// Initial `SV_DBLCLKTIME` (ms) and `SV_CXDBLCLK` / `SV_CYDBLCLK` (pels):
/// SDL's defaults, which decide the host's double clicks (TODO(unverified):
/// PM's defaults are not public).
const DEFAULT_DBLCLK_MS: i32 = 500;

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
/// Side of the icons of the display (`SV_CXICON` / `SV_CYICON`).
const ICON_SIDE: i32 = 32;
/// Mouse buttons reported (`SV_CMOUSEBUTTONS`): SDL's left, right, middle.
const MOUSE_BUTTONS: i32 = 3;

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


impl super::Loader {
    /// `WinDefWindowProc`: the default handling of a message. It is also the
    /// procedure of a standard frame, which has none of its own until it is
    /// subclassed (`WrpBuiltinWindowProc`, pm_window.rs).
    pub(crate) fn def_window_proc(&self, vcpu_id: u32, hwnd: u32, msg: u32, mp1: u32, mp2: u32) -> ApiResult {
        // A window's text through WM_SETWINDOWPARAMS / WM_QUERYWINDOWPARAMS:
        // none kept for a program's class (ADR-0209).
        if let Some(r) = self.window_params_plain_default(hwnd, msg, mp1) { return ApiResult::Normal(r); }
        // A DDEINIT from another program nobody takes up (pm_dde.rs).
        self.dde_default(msg, mp2);
        // DM_DROPHELP: the DRAGINFO's string handles deleted and the
        // DRAGINFO freed, 0 (the PM Reference's default processing).
        if msg == super::pm_drag::DM_DROPHELP {
            self.drop_help_default(mp1);
            return ApiResult::Normal(0);
        }
        // WM_PICKUP: TRUE; DM_DROPNOTIFY: 0 (the PM Reference's default
        // processing, ADR-0045 addendum).
        if msg == super::pm_lazydrag::WM_PICKUP { return ApiResult::Normal(1); }
        if msg == super::pm_lazydrag::DM_DROPNOTIFY { return ApiResult::Normal(0); }
        // A window of DrgAcceptDroppedFiles leaving its drops to the
        // default procedure: Warpine takes them (pm_drag.rs).
        if matches!(msg, super::pm_drag::DM_DRAGOVER | super::pm_drag::DM_DROP)
            && let Some(r) = self.accepted_files_message(vcpu_id, hwnd, msg, mp1) {
            return r;
        }
        // "The default window procedure sends the message to the owner
        // window if it exists" (WM_CHAR): a key a control does not use
        // reaches its dialog. The direct-manipulation messages go the same
        // way, so a child window's drag or context menu reaches the window
        // that owns it (ADR-0068; unverified for these: their pages' default
        // processing is read as WM_CHAR's).
        // Tab in a window around embedded dialogs moves between its
        // controls and theirs (ADR-0069).
        if msg == WM_CHAR && self.tab_around_embedded_dialogs(hwnd, mp1, mp2) {
            return ApiResult::Normal(1);
        }
        if matches!(msg, WM_CHAR | super::pm_drag::WM_BEGINDRAG | super::pm_drag::WM_ENDDRAG
                         | super::pm_input::WM_CONTEXTMENU) {
            let owner = {
                let wm = self.shared.window_mgr.lock_or_recover();
                wm.get_window(hwnd).map_or(0, |w| w.owner)
            };
            let ok = owner != 0 && owner != hwnd && self.shared.window_mgr.lock_or_recover().is_window(owner);
            // (Passed on as they came: a pointer into the area whole.)
            let whole = |k: usize, mp: u32| self.mparam_of(super::we_exec::message_pointer(k, mp));
            return if ok { self.win_send_msg(vcpu_id, owner, msg, whole(1, mp1), whole(2, mp2)) } else { ApiResult::Normal(0) };
        }
        // A frame's tracking with the pointer and its limits (ADR-0089
        // phase 2, pm_track.rs).
        if matches!(msg, WM_TRACKFRAME | WM_QUERYTRACKINFO) && self.shared.window_mgr.lock_or_recover().is_frame_window(hwnd) {
            return match msg {
                WM_TRACKFRAME => self.frame_track(vcpu_id, hwnd, mp1),
                _ => ApiResult::Normal(self.frame_query_track_info(hwnd, mp1, mp2)),
            };
        }
        // Frame formatting messages of frame windows (pm_frame.rs).
        if let Some(r) = self.frame_default_message(hwnd, msg, mp1, mp2) {
            return ApiResult::Normal(r);
        }
        // A window takes no drop unless its procedure says so.
        if msg == super::pm_drag::DM_DRAGOVER {
            return ApiResult::Normal(super::pm_drag::DOR_NEVERDROP);
        }
        match msg {
            // The system menu and keyboard move / size (pm_sysmenu.rs).
            WM_SYSCOMMAND if self.frame_syscommand(hwnd, mp1 & 0xFFFF, mp2) => {}
            // F10 / Alt: keyboard menu mode on the menu bar (pm_menubar.rs).
            WM_SYSCOMMAND if mp1 & 0xFFFF == SC_APPMENU => self.app_menu(hwnd),
            // The window list and its items (pm_switch.rs).
            WM_SYSCOMMAND if mp1 & 0xFFFF == SC_TASKMANAGER => self.show_window_list(vcpu_id, hwnd),
            WM_SYSCOMMAND if self.window_list_pick(vcpu_id, mp1 & 0xFFFF) => {}
            // A frame sends WM_CLOSE on to its client when it has one
            // (PM Reference, "WM_CLOSE (in Frame Controls)"); otherwise,
            // and for any other window, WM_QUIT is posted.
            WM_CLOSE => {
                let client = {
                    let wm = self.shared.window_mgr.lock_or_recover();
                    if wm.is_frame(hwnd) { wm.frame_to_client.get(&hwnd).copied().filter(|&c| c != hwnd && wm.is_window(c)) }
                    else { None }
                };
                if let Some(client) = client {
                    return self.win_send_msg(vcpu_id, client, WM_CLOSE, mp1.into(), mp2.into()); // values, by the message
                }
                self.post_wm_quit(hwnd);
            }
            // Help: the help hooks of a frame (pm_message.rs).
            WM_HELP => return self.help_hook(vcpu_id, hwnd, mp1, mp2),
            // The pointer the control proposed.
            WM_CONTROLPOINTER => return ApiResult::Normal(mp2),
            // "Set rc to TRUE": the menu posts the chosen item's command.
            WM_MENUSELECT => return ApiResult::Normal(1),
            // "The default window procedure sets the pointer shape":
            // the arrow (pm_pointer.rs).
            WM_MOUSEMOVE => {
                self.default_mouse_pointer(hwnd, mp1);
                // Over an open pull-down of the frame's menu bar, the
                // pointer highlights its rows (pm_menubar.rs), as clicks
                // there go to the menu (WM_BUTTON1DOWN below).
                let open_menu = {
                    let wm = self.shared.window_mgr.lock_or_recover();
                    let frame = wm.client_to_frame(hwnd);
                    let menu = wm.get_window(hwnd).map(|w| w.menu_hwnd).filter(|&m| m != 0)
                        .or_else(|| wm.get_window(frame).map(|w| w.menu_hwnd)).unwrap_or(0);
                    wm.get_window(menu).filter(|m| m.window_ulong.get(&super::pm_menubar::OPEN_ITEM_KEY).is_some_and(|&o| o != 0)).map(|_| menu)
                };
                if let Some(menu) = open_menu {
                    self.dispatch_builtin_control(menu, WM_MOUSEMOVE, mp1, 0);
                }
            }
            // A disabled window takes no pointer input (pm_input.rs).
            super::pm_input::WM_HITTEST => {
                let disabled = self.shared.window_mgr.lock_or_recover().get_window(hwnd)
                    .is_some_and(|w| w.style & WS_DISABLED != 0);
                return ApiResult::Normal(if disabled { super::pm_input::HT_ERROR as u32 } else { 0 });
            }
            // As WinBeginPaint + WinEndPaint would: the window is valid.
            // (Its children keep their own update rectangles.)
            WM_PAINT => { self.shared.window_mgr.lock_or_recover().begin_paint(hwnd); }
            // Frame controls changed: show the frame's current menu, a
            // standard frame's or a dialog's (one given an FID_MENU child
            // by WinLoadMenu or WinSetParent).
            WM_UPDATEFRAME => {
                let is_frame = {
                    let wm = self.shared.window_mgr.lock_or_recover();
                    wm.frame_to_client.contains_key(&hwnd) || wm.is_dialog(hwnd)
                };
                if is_frame && mp1 & FCF_MENU != 0 {
                    self.update_frame_menu(hwnd);
                }
                // The title bar, system menu and min / max controls (pm_frame.rs).
                if is_frame { self.update_frame_title_controls(hwnd, mp1); }
                return ApiResult::Normal(is_frame as u32);
            }
            // The system command Close (system menu, Alt+F4) asks the
            // window to close.
            // ... unless Close is disabled in its system menu (pm_menuitems.rs).
            WM_SYSCOMMAND if mp1 & 0xFFFF == SC_CLOSE => {
                if !self.shared.window_mgr.lock_or_recover().close_disabled(hwnd) {
                    self.post_to_window(hwnd, WM_CLOSE, 0, 0);
                }
            }
            // Hide (the hide button): the frame becomes invisible
            // (PM Reference, WM_SYSCOMMAND: "Sets the visibility
            // state of the frame window to off").
            // Alt+F11 hides only a frame whose system menu offers Hide (a
            // hide button), as the menu's item is greyed otherwise.
            WM_SYSCOMMAND if mp1 & 0xFFFF == SC_HIDE => {
                let mut wm = self.shared.window_mgr.lock_or_recover();
                let frame = wm.client_to_frame(hwnd);
                let keyed = mp2 & 0xFFFF == CMDSRC_ACCELERATOR;
                let offered = wm.get_window(frame).is_some_and(|w| w.frame_flags & FCF_HIDEBUTTON != 0);
                if wm.is_frame(frame) && (!keyed || offered) { wm.hide_frame(frame); }
            }
            // Minimize, maximize, restore: done by frames with
            // minimize / maximize buttons (FID_MINMAX), else nothing.
            WM_SYSCOMMAND => {
                if let Some(op) = super::pm_minmax::syscommand_state(mp1 & 0xFFFF) {
                    let prepared = {
                        let mut wm = self.shared.window_mgr.lock_or_recover();
                        let frame = wm.client_to_frame(hwnd);
                        if wm.has_minmax_buttons(frame) {
                            wm.begin_minmax(frame, op, None, None).map(|t| (frame, t))
                        } else { None }
                    };
                    if let Some((frame, target)) = prepared {
                        return self.send_minmax(frame, op, target, 0);
                    }
                }
            }
            WM_BUTTON1DOWN | WM_BUTTON1DBLCLK | WM_BUTTON1UP => {
                // If this frame has a menu, delegate mouse events to the menu
                // control handler so it can handle menu-bar clicks and dropdown
                // item selection.
                //
                // The input queue (pm_input.rs) delivers a frame's pointer messages to
                // its client (frame_to_client),
                // so WM_BUTTON1DOWN arrives with hwnd = client_hwnd.  We must also
                // check the frame window (via client_to_frame) for menu_hwnd.
                // The menu and its bar's bottom edge in the frame.
                let (menu_hwnd, menu_y1) = {
                    let wm = self.shared.window_mgr.lock_or_recover();
                    // First try hwnd directly, then its frame ancestor.
                    let mut mh = wm.get_window(hwnd).map(|w| w.menu_hwnd).unwrap_or(0);
                    let mut frame_h = hwnd;
                    if mh == 0 {
                        frame_h = wm.client_to_frame(hwnd);
                        if frame_h != hwnd {
                            mh = wm.get_window(frame_h).map(|w| w.menu_hwnd).unwrap_or(0);
                        }
                    }
                    let cy = wm.get_window(frame_h).map(|w| w.cy).unwrap_or(0);
                    // The frame's own bars, which its fonts size (round eight P1).
                    (mh, cy - wm.frame_title_h(frame_h) - wm.frame_menu_h(frame_h))
                };
                // The second press of a double click acts as a press.
                if menu_hwnd != 0 && msg != WM_BUTTON1UP {
                    let click_y = ((mp1 >> 16) & 0xFFFF) as i32;
                    // Check if click is in the menu bar or open dropdown.
                    // The menu bar lies below the title bar; the dropdown
                    // further below: any click at or above the menu bar's
                    // bottom edge is forwarded.
                    // Only intercept clicks that are at or above menu_y1 (in bar),
                    // or check if there's an open dropdown covering the click area.
                    let open_item = {
                        let wm = self.shared.window_mgr.lock_or_recover();
                        wm.get_window(menu_hwnd)
                            .and_then(|w| w.window_ulong.get(&super::pm_menubar::OPEN_ITEM_KEY)).copied().unwrap_or(0)
                    };
                    if click_y >= menu_y1 || open_item > 0 {
                        return self.dispatch_builtin_control(menu_hwnd, WM_BUTTON1DOWN, mp1, 0);
                    }
                }
            }
            _ => {}
        }
        ApiResult::Normal(0)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Loader, ApiResult};
    use super::super::vm_backend::mock::MockVcpu;
    use super::super::mutex_ext::MutexExt;
    use std::sync::atomic::Ordering;
    use super::super::pm_hook::CallStep;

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

    /// Round eight K2: the kernel's tables are held to each other. A mutex
    /// held by a thread that is not running, and a pipe-table number the
    /// drive manager did not reserve (or one reserved for nothing), are
    /// caught; a sound state passes.
    #[test]
    fn cross_table_checks_catch_a_dead_owner_and_unreserved_pipes() {
        use super::super::threads::MAIN_VCPU_ID;
        let loader = Loader::new_mock();
        let shared = &loader.shared;
        assert_eq!(super::cross_table_invariants(shared), Ok(()));
        // Thread 1 holds a mutex: sound while it runs.
        let h = shared.sem_mgr.lock_or_recover().create_mutex(None, 0, Some(MAIN_VCPU_ID)).expect("mutex");
        assert_eq!(super::cross_table_invariants(shared), Ok(()));
        // Held by vCPU 7, a thread that never started.
        let other = shared.sem_mgr.lock_or_recover().create_mutex(None, 0, Some(7)).expect("mutex");
        let e = super::cross_table_invariants(shared).expect_err("a mutex of a thread not running");
        assert!(e.contains("not running"), "{e}");
        let _ = (h, other);
        let loader = Loader::new_mock();
        let shared = &loader.shared;
        // A pipe number reserved, but the pipe table empty.
        let n = shared.drive_mgr.lock_or_recover().reserve_pipe_handle();
        assert!(super::cross_table_invariants(shared).expect_err("reserved, no pipe").contains("pipe table"));
        // The pipe put there: sound again.
        let (r, _w) = std::io::pipe().expect("pipe");
        let file = std::fs::File::from(std::os::fd::OwnedFd::from(r));
        shared.handle_mgr.lock_or_recover().replace(n, super::super::managers::PipeHandle {
            obj: super::super::managers::PipeObject::Host(std::sync::Arc::new(file)), fh_state: 0 });
        assert_eq!(super::cross_table_invariants(shared), Ok(()));
        // The reservation dropped while the pipe stays.
        shared.drive_mgr.lock_or_recover().release_pipe_handle(n);
        assert!(super::cross_table_invariants(shared).is_err());
    }

    /// Round forty-eight: the cross-table checks hold while other threads
    /// change both tables: pipes made, replaced and closed, mutexes taken by
    /// threads that then end.
    #[test]
    fn cross_table_checks_hold_while_threads_change_the_tables() {
        use super::super::managers::{PipeHandle, PipeObject};
        use super::super::threads::ThreadMemory;
        let loader = Loader::new_mock();
        let shared = &loader.shared;
        let done = std::sync::atomic::AtomicBool::new(false);
        let checks = std::thread::scope(|s| {
            let pipes = s.spawn(|| {
                let null = std::sync::Arc::new(std::fs::File::open("/dev/null").expect("/dev/null"));
                let pipe = || PipeHandle { obj: PipeObject::Host(null.clone()), fh_state: 0 };
                for _ in 0..3000 {
                    let h = loader.add_pipe_handle(pipe());
                    loader.put_pipe_handle_at(h + 1, pipe());
                    assert!(loader.close_pipe_handle(h) && loader.close_pipe_handle(h + 1));
                }
            });
            let threads = s.spawn(|| for _ in 0..3000 {
                let tid = {
                    let mut t = shared.threads.table.lock_or_recover();
                    let tid = t.next_tid().expect("a tid");
                    t.start(tid, ThreadMemory { stack: 0, tib: 0, paging: 0 });
                    tid
                };
                let h = shared.sem_mgr.lock_or_recover().create_mutex(None, 0, Some(tid)).expect("mutex");
                // As a thread ends (`vcpu.rs`): its mutexes first.
                shared.sem_mgr.lock_or_recover().owner_ended(tid, tid);
                shared.threads.table.lock_or_recover().end(tid);
                shared.sem_mgr.lock_or_recover().close(super::super::ipc::SemKind::Mutex, h);
            });
            let checker = s.spawn(|| {
                let mut made = (0, 0);
                while !done.load(std::sync::atomic::Ordering::Relaxed) {
                    let (mutexes, pipes) = super::compare_tables(shared, false).expect("the tables agree");
                    made = (made.0 + usize::from(mutexes), made.1 + usize::from(pipes));
                }
                assert_eq!(super::compare_tables(shared, true), Ok((true, true)));
                made
            });
            let ended = (pipes.join(), threads.join());
            done.store(true, std::sync::atomic::Ordering::Relaxed);
            assert!(ended.0.is_ok() && ended.1.is_ok());
            checker.join().expect("the tables agree throughout")
        });
        assert!(checks.0 > 0 && checks.1 > 0, "both were compared meanwhile: {checks:?}");
    }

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

    /// WinFillRect on a memory presentation space fills the bitmap selected
    /// into it (it used to look for the PS's window and draw nothing).
    #[test]
    fn test_win_fill_rect_fills_the_bitmap_of_a_memory_ps() {
        use crate::gui::surface::Surface;
        /// `CLR_RED` (`<pmgpi.h>`).
        const CLR_RED: u32 = 2;
        const ORD_WIN_FILL_RECT: u32 = 743;
        let loader = Loader::new_mock();
        let (hps, hbm) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hbm = wm.create_bitmap(Surface::new(8, 8), 24, 1);
            let hps = wm.create_ps(0);
            wm.ps_map.get_mut(&hps).unwrap().bitmap = hbm;
            (hps, hbm)
        };
        let prcl = 0x0008_0000;
        for (i, v) in [1i32, 1, 4, 4].into_iter().enumerate() {
            loader.guest_write::<i32>(prcl + 4 * i as u32, v).unwrap();
        }
        let mut vcpu = MockVcpu::new();
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_FILL_RECT, &[hps, prcl, CLR_RED]), 1);
        let wm = loader.shared.window_mgr.lock_or_recover();
        let s = wm.bitmaps[&hbm].surface.lock_or_recover();
        assert_eq!(s.pel(1, 1), Some(0xFF_0000));
        assert_eq!(s.pel(3, 3), Some(0xFF_0000));
        assert_ne!(s.pel(4, 4), Some(0xFF_0000), "RECTL exclusive at the top and right");
        drop(s);
        drop(wm);
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_FILL_RECT, &[0xDEAD, prcl, 0]), 0, "no such PS");
    }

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

    #[test]
    fn test_window_geometry_is_bounded() {
        use super::super::constants::MAX_WINDOW_COORD as M;
        assert_eq!(super::bound_window_geometry(10, -20, 300, 200), (10, -20, 300, 200));
        assert_eq!(super::bound_window_geometry(i32::MAX, i32::MIN, i32::MAX, -5), (M, -M, M, 0));
        // x + cx stays far from overflow.
        let (x, _, cx, _) = super::bound_window_geometry(i32::MAX, 0, i32::MAX, 0);
        assert!(x.checked_add(cx).is_some());
    }

    fn write_stack(loader: &Loader, esp: u32, args: &[u32]) {
        for (i, &a) in args.iter().enumerate() {
            loader.guest_write::<u32>(esp + 4 + i as u32 * 4, a).unwrap();
        }
    }

    /// WinLoadMenu (778) with a wrc-format RT_MENU binary resource must parse
    /// a two-item top-level menu and store the items in the menu window.
    ///
    /// The wrc OS/2 MENUTEMPLATE header is 10 bytes:
    ///   u32 total_size, u16 codepage, u16 reserved, u16 item_count.
    #[test]
    fn test_win_load_menu_parses_items() {
        let loader = Loader::new_mock();

        // Build a wrc-format MENUTEMPLATE in guest RAM at 0x5000.
        // Header: u32 total_size=0x20, u16 codepage=850, u16 reserved=4, u16 count=2
        // Item 1: style=MIS_TEXT(0x0001), attr=0, id=100, text="File\0"
        // Item 2: style=MIS_TEXT(0x0001), attr=0, id=200, text="Help\0"
        let base: u32 = 0x5000;
        // total_size = 10 header + 11 + 11 = 32 = 0x20
        let data: &[u8] = &[
            0x20, 0x00, 0x00, 0x00, // u32 total_size = 32
            0x52, 0x03,             // u16 codepage = 850
            0x04, 0x00,             // u16 reserved = 4
            0x02, 0x00,             // u16 item_count = 2
            // Item 1: style=0x0001, attr=0x0000, id=100, text="File\0"
            0x01, 0x00, 0x00, 0x00, 0x64, 0x00, b'F', b'i', b'l', b'e', 0x00,
            // Item 2: style=0x0001, attr=0, id=200, text="Help\0"
            0x01, 0x00, 0x00, 0x00, 0xC8, 0x00, b'H', b'e', b'l', b'p', 0x00,
        ];
        for (i, &b) in data.iter().enumerate() {
            loader.guest_write::<u8>(base + i as u32, b).unwrap();
        }

        let items = loader.parse_menu_template(base, data.len() as u32);
        assert_eq!(items.len(), 2, "Expected 2 top-level items");
        assert_eq!(items[0].id, 100);
        assert_eq!(items[0].text, "File");
        assert_eq!(items[1].id, 200);
        assert_eq!(items[1].text, "Help");
    }

    /// Menu item texts are decoded with the template's codepage (the process
    /// codepage when the template gives 0), not byte by byte as Latin-1.
    #[test]
    fn test_menu_template_texts_use_the_template_codepage() {
        let loader = Loader::new_mock();
        let base: u32 = 0x5000;
        let menu = |cp: u16| -> Vec<u8> {
            let mut d = vec![0x13, 0x00, 0x00, 0x00, cp as u8, (cp >> 8) as u8, 0x04, 0x00, 0x01, 0x00];
            // One item: MIS_TEXT, id 1, text 0x82 0xA0 (CP932 'あ', CP850 'éá').
            d.extend_from_slice(&[0x01, 0x00, 0x00, 0x00, 0x01, 0x00, 0x82, 0xA0, 0x00]);
            d
        };
        let parse = |data: &[u8]| {
            for (i, &b) in data.iter().enumerate() {
                loader.guest_write::<u8>(base + i as u32, b).unwrap();
            }
            loader.parse_menu_template(base, data.len() as u32)[0].text.clone()
        };
        assert_eq!(parse(&menu(932)), "あ");
        assert_eq!(parse(&menu(850)), "éá");
        loader.shared.active_codepage.store(932, Ordering::Relaxed);
        assert_eq!(parse(&menu(0)), "あ", "codepage 0: the process codepage");
    }

    /// WinCreateStdWindow (908) with FCF_MENU must load the RT_MENU resource
    /// named by idResources, attach it to the frame, and size the client so it
    /// ends below the menu bar. Without the resource the frame has no menu.
    #[test]
    fn test_win_create_std_window_fcf_menu_loads_menu_resource() {
        use super::super::mutex_ext::MutexExt;
        use super::super::constants::{FCF_TITLEBAR, FCF_MENU, menu_bar_height, chrome_title_height};
        let loader = Loader::new_mock();
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(TEST_CODEPAGE);
            wm.tid_to_hmq.insert(0, hmq);
        }
        // One-item wrc MENUTEMPLATE ("File", id 100) registered as RT_MENU id 7.
        let base: u32 = 0x5000;
        let data: &[u8] = &[
            0x15, 0x00, 0x00, 0x00, 0x52, 0x03, 0x04, 0x00, 0x01, 0x00,
            0x01, 0x00, 0x00, 0x00, 0x64, 0x00, b'F', b'i', b'l', b'e', 0x00,
        ];
        for (i, &b) in data.iter().enumerate() {
            loader.guest_write::<u8>(base + i as u32, b).unwrap();
        }
        loader.shared.resource_mgr.lock_or_recover().add(0, crate::lx::header::RT_MENU, 7, base, data.len() as u32);
        // Class name string and flCreateFlags in guest memory.
        let (p_class, p_flags, p_client) = (0x6000u32, 0x6100u32, 0x6200u32);
        for (i, &b) in b"MenuTest\0".iter().enumerate() {
            loader.guest_write::<u8>(p_class + i as u32, b).unwrap();
        }
        loader.guest_write::<u32>(p_flags, FCF_TITLEBAR | FCF_MENU).unwrap();

        let create = |id_resources: u32| {
            let mut vcpu = MockVcpu::new();
            let esp: u32 = 0x1000;
            vcpu.regs.rsp = esp as u64;
            write_stack(&loader, esp, &[0, 0, p_flags, p_class, 0, 0, 0, id_resources, p_client]);
            loader.handle_pmwin_call(&mut vcpu, 0, 908);
            loader.guest_read::<u32>(p_client).unwrap()
        };

        let client = create(7);
        {
            let wm = loader.shared.window_mgr.lock_or_recover();
            let frame = wm.client_to_frame(client);
            let menu_hwnd = wm.get_window(frame).unwrap().menu_hwnd;
            assert_ne!(menu_hwnd, 0, "FCF_MENU must attach a menu");
            let menu = wm.get_window(menu_hwnd).unwrap();
            assert_eq!(wm.find_child_by_id(frame, super::super::constants::FID_MENU), Some(menu_hwnd));
            assert_eq!(wm.find_child_by_id(frame, super::super::constants::FID_CLIENT), Some(client),
                       "the client is the frame control FID_CLIENT");
            assert_eq!(menu.menu_items.len(), 1);
            assert_eq!(menu.menu_items[0].text, "File");
            assert_eq!(wm.get_window(client).unwrap().cy,
                       480 - chrome_title_height() - menu_bar_height() as i32);
            assert_eq!(menu.y, wm.get_window(client).unwrap().cy);
        }

        // idResources with no RT_MENU resource: no menu, client only loses the title bar.
        let client = create(99);
        let wm = loader.shared.window_mgr.lock_or_recover();
        let frame = wm.client_to_frame(client);
        assert_eq!(wm.get_window(frame).unwrap().menu_hwnd, 0);
        assert_eq!(wm.get_window(client).unwrap().cy, 480 - chrome_title_height());
    }

    /// Replacing a frame's menu as the PM reference describes: WinLoadMenu /
    /// WinCreateMenu create an FID_MENU child of the frame, which the frame
    /// shows once it is sent WM_UPDATEFRAME(FCF_MENU); destroying the shown
    /// menu takes the bar away.
    #[test]
    fn test_menus_are_shown_by_wm_updateframe_and_replaced() {
        use super::super::constants::*;
        let loader = Loader::new_mock();
        let (frame, client, _, _) = window_with_entry(&loader);
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let w = wm.get_window_mut(frame).unwrap();
            (w.cx, w.cy, w.frame_flags) = (640, 480, FCF_TITLEBAR);
            wm.layout_frame(frame);
        }
        // One-item wrc MENUTEMPLATE ("File", id 100), as RT_MENU 7 and inline.
        let base: u32 = 0x5000;
        let data: &[u8] = &[
            0x15, 0x00, 0x00, 0x00, 0x52, 0x03, 0x04, 0x00, 0x01, 0x00,
            0x01, 0x00, 0x00, 0x00, 0x64, 0x00, b'F', b'i', b'l', b'e', 0x00,
        ];
        for (i, &b) in data.iter().enumerate() {
            loader.guest_write::<u8>(base + i as u32, b).unwrap();
        }
        loader.shared.resource_mgr.lock_or_recover().add(0, crate::lx::header::RT_MENU, 7, base, data.len() as u32);
        let mut vcpu = MockVcpu::new();
        let mut call = |ord: u32, args: &[u32]| call_pmwin(&loader, &mut vcpu, ord, args);
        let shown = || loader.shared.window_mgr.lock_or_recover().get_window(frame).unwrap().menu_hwnd;
        let client_cy = || loader.shared.window_mgr.lock_or_recover().get_window(client).unwrap().cy;
        let full = 480 - chrome_title_height();

        let loaded = call(778, &[frame, 0, 7]);
        assert_ne!(loaded, 0);
        assert_eq!(shown(), 0, "not shown before WM_UPDATEFRAME");
        assert_eq!(call(899, &[frame, FID_MENU]), loaded, "WinWindowFromID(frame, FID_MENU)");
        assert_eq!(loader.shared.window_mgr.lock_or_recover().get_window(loaded).unwrap().owner, frame);

        assert_eq!(call(911, &[frame, WM_UPDATEFRAME, FCF_MENU, 0]), 1);
        assert_eq!(shown(), loaded);
        assert_eq!(client_cy(), full - menu_bar_height() as i32, "the client makes room for the bar");

        // A second menu replaces it on the next WM_UPDATEFRAME.
        let created = call(907, &[frame, base]);
        assert_eq!(shown(), loaded);
        call(911, &[frame, WM_UPDATEFRAME, FCF_MENU, 0]);
        assert_eq!(shown(), created);

        // Destroying the shown menu removes the bar.
        assert_eq!(call(728, &[created]), 1);
        assert_eq!(shown(), 0);
        assert_eq!(client_cy(), full);
        call(911, &[frame, WM_UPDATEFRAME, FCF_MENU, 0]);
        assert_eq!(shown(), loaded, "the remaining FID_MENU child");

        // Other flags and windows that are not frames leave it alone.
        call(911, &[frame, WM_UPDATEFRAME, FCF_TITLEBAR, 0]);
        assert_eq!(shown(), loaded);
        assert_eq!(call(911, &[client, WM_UPDATEFRAME, FCF_MENU, 0]), 0);
    }

    /// Code review 2026-12-04: WinCreateMenu reads its template's own size,
    /// so items past 4096 bytes are kept.
    #[test]
    fn win_create_menu_reads_its_templates_size() {
        let loader = Loader::new_mock();
        let (frame, _, _, _) = window_with_entry(&loader);
        let count = 600u16;
        let mut items = Vec::new();
        for i in 0..count {
            items.extend_from_slice(&[0, 0, 0, 0]);
            items.extend_from_slice(&(100 + i).to_le_bytes());
            items.extend_from_slice(format!("Item{i:03}\0").as_bytes());
        }
        let mut t = Vec::new();
        t.extend_from_slice(&((10 + items.len()) as u32).to_le_bytes());
        t.extend_from_slice(&[0x52, 0x03, 0, 0]);
        t.extend_from_slice(&count.to_le_bytes());
        t.extend_from_slice(&items);
        assert!(t.len() > 4096);
        let base = loader.shared.mem_mgr.lock_or_recover().alloc(t.len() as u32).unwrap();
        loader.guest_write_bytes(base, &t).unwrap();
        let mut vcpu = MockVcpu::new();
        let menu = call_pmwin(&loader, &mut vcpu, 907, &[frame, base]);
        let wm = loader.shared.window_mgr.lock_or_recover();
        let items = &wm.get_window(menu).unwrap().menu_items;
        assert_eq!(items.len(), count as usize);
        assert_eq!(items.last().unwrap().text, "Item599");
    }

    /// WinCreateWindow(WC_MENU) makes a menu ("#Menu") from the template
    /// its pCtlData points to, keeping the id it is given; NULL makes an
    /// empty one (PM Reference, WinCreateWindow's remarks).
    #[test]
    fn win_create_window_wc_menu_reads_its_template() {
        use crate::loader::constants::{MIS_TEXT, WC_MENU_ATOM, HWND_TOP, FID_MENU};
        let loader = Loader::new_mock();
        let (frame, _, _, _) = window_with_entry(&loader);
        let mut t = Vec::new();
        t.extend_from_slice(&0u32.to_le_bytes());
        t.extend_from_slice(&[0x52, 0x03, 10, 0]);
        t.extend_from_slice(&2u16.to_le_bytes());
        for (id, text) in [(100u16, "~File\0"), (101, "~Edit\0")] {
            t.extend_from_slice(&[MIS_TEXT as u8, 0, 0, 0]);
            t.extend_from_slice(&id.to_le_bytes());
            t.extend_from_slice(text.as_bytes());
        }
        let cb = t.len() as u32;
        t[..4].copy_from_slice(&cb.to_le_bytes());
        let base = loader.shared.mem_mgr.lock_or_recover().alloc(cb).unwrap();
        loader.guest_write_bytes(base, &t).unwrap();
        let mut vcpu = MockVcpu::new();
        let create = |vcpu: &mut MockVcpu, id: u32, ctl: u32| call_pmwin(&loader, vcpu, 909,
            &[frame, WC_MENU_ATOM, 0, 0, 0, 0, 0, 0, frame, HWND_TOP, id, ctl, 0]);
        let menu = create(&mut vcpu, FID_MENU, base);
        let empty = create(&mut vcpu, 200, 0);
        let wm = loader.shared.window_mgr.lock_or_recover();
        let w = wm.get_window(menu).unwrap();
        assert_eq!(w.class_name, "#Menu");
        assert_eq!(w.id, FID_MENU);
        assert_eq!(w.menu_items.iter().map(|i| i.text.as_str()).collect::<Vec<_>>(), ["~File", "~Edit"]);
        let e = wm.get_window(empty).unwrap();
        assert_eq!((e.class_name.as_str(), e.id, e.menu_items.len()), ("#Menu", 200, 0));
    }

    /// parse_menu_template with a SUBMENU item must recurse into the child
    /// block (10-byte sub-header) and return the nested structure.
    #[test]
    fn test_win_load_menu_submenu() {
        let loader = Loader::new_mock();

        // MENUTEMPLATE with 1 top-level SUBMENU "File" (id=200) containing
        // 2 children: "About" (id=201) and "Exit" (id=202).
        //
        // Main header (10 bytes): total=66, codepage=850, reserved=4, count=1
        // File item (17 bytes): style=MIS_TEXT|MIS_SUBMENU, attr=0, id=200, "~File\0"
        // Child sub-header (10 bytes): total=44, codepage=850, reserved=4, count=2
        // About item (16 bytes): style=MIS_TEXT, attr=0, id=201, "~About\0"
        // Exit item (15 bytes): style=MIS_TEXT, attr=0, id=202, "Exit\0"
        let base: u32 = 0x5000;
        let data: &[u8] = &[
            // Main header: count=1
            0x44, 0x00, 0x00, 0x00,  // total_size=68
            0x52, 0x03,               // codepage=850
            0x04, 0x00,               // reserved=4
            0x01, 0x00,               // item_count=1
            // File SUBMENU item: style=MIS_TEXT|MIS_SUBMENU=0x0011
            0x11, 0x00, 0x00, 0x00, 0xC8, 0x00,  // style, attr, id=200
            b'~', b'F', b'i', b'l', b'e', 0x00,   // "~File\0"
            // Child sub-header: count=2
            0x27, 0x00, 0x00, 0x00,  // total_size=39
            0x52, 0x03,               // codepage=850
            0x04, 0x00,               // reserved=4
            0x02, 0x00,               // child_count=2
            // About item: style=MIS_TEXT
            0x01, 0x00, 0x00, 0x00, 0xC9, 0x00,  // style, attr, id=201
            b'~', b'A', b'b', b'o', b'u', b't', 0x00, // "~About\0"
            // Exit item: style=MIS_TEXT
            0x01, 0x00, 0x00, 0x00, 0xCA, 0x00,  // style, attr, id=202
            b'E', b'x', b'i', b't', 0x00,          // "Exit\0"
        ];
        for (i, &b) in data.iter().enumerate() {
            loader.guest_write::<u8>(base + i as u32, b).unwrap();
        }

        let items = loader.parse_menu_template(base, data.len() as u32);
        assert_eq!(items.len(), 1, "Expected 1 top-level item");
        assert_eq!(items[0].id, 200);
        assert_eq!(items[0].text, "~File");
        assert_eq!(items[0].children.len(), 2, "Expected 2 children");
        assert_eq!(items[0].children[0].id, 201);
        assert_eq!(items[0].children[0].text, "~About");
        assert_eq!(items[0].children[1].id, 202);
        assert_eq!(items[0].children[1].text, "Exit");
    }

    /// WinDismissDlg (729) must set dialog_dismissed and dialog_result on the window.
    #[test]
    fn test_win_dismiss_dlg_sets_flag() {
        use super::super::mutex_ext::MutexExt;
        let loader = Loader::new_mock();
        let hwnd = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(TEST_CODEPAGE);
            wm.tid_to_hmq.insert(0, hmq);
            wm.create_window("#Dialog".to_string(), 0, hmq)
        };
        let mut vcpu = MockVcpu::new();
        let esp: u32 = 0x1000;
        vcpu.regs.rsp = esp as u64;
        write_stack(&loader, esp, &[hwnd, 42]);
        let result = loader.handle_pmwin_call(&mut vcpu, 0, 729); // WinDismissDlg
        assert!(matches!(result, ApiResult::Normal(1)));
        let wm = loader.shared.window_mgr.lock_or_recover();
        let win = wm.get_window(hwnd).unwrap();
        assert!(win.dialog_dismissed, "dialog_dismissed should be true");
        assert_eq!(win.dialog_result, 42, "dialog_result should be 42");
    }

    /// DLGTEMPLATE geometry is in dialog units; the created dialog and its
    /// children must be scaled to pixels.
    #[test]
    fn test_create_dialog_scales_dialog_units_to_pixels() {
        use super::super::mutex_ext::MutexExt;
        use super::super::res_templates::{DlgItem, DlgTemplate};
        let loader = Loader::new_mock();
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(TEST_CODEPAGE);
            wm.tid_to_hmq.insert(0, hmq);
        }
        use super::super::constants::{dlg_units_to_px_x as dx, dlg_units_to_px_y as dy,
                                      HWND_DESKTOP, FCF_TITLEBAR, FCF_DLGBORDER, WS_VISIBLE};
        let item = |class: &str, text: &str, x, y, cx, cy, id| DlgItem {
            class_name: class.to_string(), text: text.to_string(),
            x, y, cx, cy, id, style: WS_VISIBLE, parent: None, pres_params: Vec::new(), ctl_data: Vec::new(),
            offsets: Default::default(),
        };
        let template = DlgTemplate {
            dialog: item("WC_FRAME", "About", 40, 40, 180, 80, 101),
            frame_flags: FCF_TITLEBAR | FCF_DLGBORDER,
            focus: None,
            items: vec![item("WC_BUTTON", "OK", 70, 10, 40, 14, 1)],
        };
        let (hwnd_dlg, _, _) = loader.create_dialog(0, HWND_DESKTOP, 0, 0, Some(template.clone()));
        // One horizontal unit is 1/4 of the system font's average character
        // width, one vertical unit 1/8 of its 16-px line height (= 2 px).
        let avg_w = crate::gui::font::metrics(crate::gui::font::FontSpec::system()).avg_char_width;
        assert_eq!(dx(4), avg_w);
        assert_eq!(dy(8), 16);
        assert!(dx(180) > 180 && dx(180) < 360, "dialogs are scaled, but no longer by a fixed 8-px cell");
        {
            let wm = loader.shared.window_mgr.lock_or_recover();
            let dlg = wm.get_window(hwnd_dlg).unwrap();
            // Parent is the desktop: template position is desktop-relative.
            assert_eq!((dlg.x, dlg.y, dlg.cx, dlg.cy), (dx(40), dy(40), dx(180), dy(80)));
            assert_eq!(dlg.frame_flags & (FCF_TITLEBAR | FCF_DLGBORDER), FCF_TITLEBAR | FCF_DLGBORDER,
                       "dialogs use the standard compositor chrome");
            let child = wm.get_window(dlg.children[0]).unwrap();
            assert_eq!((child.x, child.y, child.cx, child.cy), (dx(70), dy(10), dx(40), dy(14)));
        }

        // The newest dialog on the desktop is the active window until it
        // is removed.
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            assert_eq!(wm.focused_hwnd, hwnd_dlg);
            wm.z_remove(hwnd_dlg);
            assert_ne!(wm.focused_hwnd, hwnd_dlg);
        }

        // Parent is a window: the dialog is embedded in it (ADR-0042), its
        // template position relative to that window, and it takes no
        // activation or Z-order place.
        let client = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let frame = wm.create_window("F".to_string(), 0, 0);
            let client = wm.create_window("C".to_string(), frame, 0);
            wm.frame_to_client.insert(frame, client);
            let f = wm.get_window_mut(frame).unwrap();
            f.x = 300; f.y = 200;
            client
        };
        let active = loader.shared.window_mgr.lock_or_recover().focused_hwnd;
        let (hwnd_dlg, _, focus) = loader.create_dialog(0, client, client, 0, Some(template));
        let wm = loader.shared.window_mgr.lock_or_recover();
        let dlg = wm.get_window(hwnd_dlg).unwrap();
        assert_eq!((dlg.x, dlg.y), (dx(40), dy(40)));
        assert!(wm.is_embedded_dialog(hwnd_dlg));
        assert!(!wm.z_order.contains(&hwnd_dlg));
        assert_eq!(wm.focused_hwnd, active);
        assert_eq!(focus, 0);
    }

    /// Frames created without an explicit position cascade from the desktop's
    /// top-left corner and always stay on the desktop.
    #[test]
    fn test_default_frame_pos_cascades_and_stays_on_desktop() {
        use super::super::constants::{default_frame_pos, FRAME_CASCADE_ORIGIN as O,
                                      FRAME_CASCADE_STEP as STEP, FRAME_CASCADE_SLOTS};
        let desk = (0, 0, 1024, 768);
        // First frame: inset from the top-left corner (OS/2 y is from the bottom).
        assert_eq!(default_frame_pos(0, 640, 480, desk), (O, 768 - 480 - O));
        assert_eq!(default_frame_pos(1, 640, 480, desk), (O + STEP, 768 - 480 - O - STEP));
        // The cascade wraps round.
        assert_eq!(default_frame_pos(FRAME_CASCADE_SLOTS as usize, 640, 480, desk),
                   default_frame_pos(0, 640, 480, desk));
        // A frame as large as (or larger than) the desktop is pinned to the origin.
        assert_eq!(default_frame_pos(3, 1024, 768, desk), (0, 0));
        assert_eq!(default_frame_pos(3, 2000, 2000, desk), (0, 0));
        for n in 0..20 {
            let (x, y) = default_frame_pos(n, 640, 480, desk);
            assert!(x >= 0 && y >= 0 && x + 640 <= 1024 && y + 480 <= 768, "frame {n} off-desktop");
        }
        // Below a 28-pel Task Bar at the top (ADR-0192): the cascade starts
        // under it and stays in the work area.
        let area = (0, 0, 1024, 740);
        assert_eq!(default_frame_pos(0, 640, 480, area), (O, 740 - 480 - O));
        assert_eq!(default_frame_pos(3, 1024, 768, area), (0, 0));
        // A strip on the left moves it right.
        assert_eq!(default_frame_pos(0, 640, 480, (40, 0, 984, 768)), (40 + O, 768 - 480 - O));
    }

    /// WinSendDlgItemMsg (903) routes to a child control's built-in handler.
    #[test]
    fn test_win_send_dlg_item_msg_routes_to_child() {
        use super::super::mutex_ext::MutexExt;
        use super::super::constants::LM_INSERTITEM;
        let loader = Loader::new_mock();
        let (dlg_hwnd, _list_hwnd) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(TEST_CODEPAGE);
            wm.tid_to_hmq.insert(0, hmq);
            let dlg = wm.create_window("#Dialog".to_string(), 0, hmq);
            let list = wm.create_window("WC_LISTBOX".to_string(), dlg, hmq);
            wm.get_window_mut(list).unwrap().id = 101;
            (dlg, list)
        };
        // Write "ItemA\0" into guest RAM at 0x3000
        let text_ptr: u32 = 0x3000;
        for (i, &b) in b"ItemA\0".iter().enumerate() {
            loader.guest_write::<u8>(text_ptr + i as u32, b).unwrap();
        }
        let mut vcpu = MockVcpu::new();
        let esp: u32 = 0x1000;
        vcpu.regs.rsp = esp as u64;
        // WinSendDlgItemMsg(dlg, id=101, LM_INSERTITEM, LIT_END, text_ptr)
        write_stack(&loader, esp, &[dlg_hwnd, 101, LM_INSERTITEM, 0xFFFF_FFFF, text_ptr]);
        let result = loader.handle_pmwin_call(&mut vcpu, 0, 903);
        // Should return index 0 (first inserted item)
        assert!(matches!(result, ApiResult::Normal(0)), "Expected index 0, got {:?}", result);
    }

    /// Attaching a menu through the loader-level helper (the path WinLoadMenu
    /// takes) stores the menu hwnd on the frame and returns the menu it
    /// replaces. There is no PMWIN export for this; ordinal 857 is WinSetCp.
    #[test]
    fn test_attach_menu_to_frame() {
        use super::super::mutex_ext::MutexExt;
        let loader = Loader::new_mock();
        let (frame_hwnd, menu_hwnd, menu2_hwnd) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let frame = wm.create_window("WC_FRAME".to_string(), 0, 0);
            let menu  = wm.create_window("#Menu".to_string(), frame, 0);
            let menu2 = wm.create_window("#Menu".to_string(), frame, 0);
            (frame, menu, menu2)
        };
        assert_eq!(loader.attach_menu_to_frame(frame_hwnd, menu_hwnd), 0); // previous menu was 0
        assert_eq!(loader.shared.window_mgr.lock_or_recover()
            .get_window(frame_hwnd).unwrap().menu_hwnd, menu_hwnd);
        // Replacing the menu hands back the old one.
        assert_eq!(loader.attach_menu_to_frame(frame_hwnd, menu2_hwnd), menu_hwnd);
        assert_eq!(loader.shared.window_mgr.lock_or_recover()
            .get_window(frame_hwnd).unwrap().menu_hwnd, menu2_hwnd);
    }

    /// Call a PMWIN API with `args` on the stack and return its plain result.
    fn call_pmwin(loader: &Loader, vcpu: &mut MockVcpu, ordinal: u32, args: &[u32]) -> u32 {
        call_pmwin_on(loader, vcpu, 0, ordinal, args)
    }

    /// [`call_pmwin`] from thread `tid`.
    fn call_pmwin_on(loader: &Loader, vcpu: &mut MockVcpu, tid: u32, ordinal: u32, args: &[u32]) -> u32 {
        let esp: u32 = 0x1000;
        vcpu.regs.rsp = esp as u64;
        write_stack(loader, esp, args);
        match loader.handle_pmwin_call(vcpu, tid, ordinal) {
            ApiResult::Normal(v) => v,
            other => panic!("PMWIN ordinal {} returned {:?}", ordinal, other),
        }
    }

    /// Queue codepage for tests that create a queue without caring about it.
    const TEST_CODEPAGE: u32 = 437;

    const ORD_WIN_CREATE_MSG_QUEUE: u32 = 716;
    const ORD_WIN_QUERY_CP: u32 = 810;
    const ORD_WIN_SET_CP: u32 = 857;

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

    /// One message queue per thread: a second WinCreateMsgQueue fails;
    /// WinDestroyMsgQueue destroys only the calling thread's own queue, drops
    /// its messages (posting to its windows then fails), and the thread can
    /// create a new queue afterwards.
    #[test]
    fn test_message_queue_lifecycle() {
        const ORD_WIN_DESTROY_MSG_QUEUE: u32 = 726;
        const ORD_WIN_POST_MSG: u32 = 919;
        use super::super::constants::WM_USER;
        let loader = Loader::new_mock();
        let mut vcpu = MockVcpu::new();
        let hmq = call_pmwin(&loader, &mut vcpu, ORD_WIN_CREATE_MSG_QUEUE, &[0, 0]);
        assert_ne!(hmq, 0);
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_CREATE_MSG_QUEUE, &[0, 0]), 0,
                   "the thread already has a queue");
        let hwnd = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            wm.create_window("App".into(), 0, hmq)
        };
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_POST_MSG, &[hwnd, WM_USER, 0, 0]), 1);

        // Another thread may not destroy it, nor may a wrong handle.
        assert_eq!(call_pmwin_on(&loader, &mut vcpu, 1, ORD_WIN_DESTROY_MSG_QUEUE, &[hmq]), 0,
                   "another thread's queue");
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_DESTROY_MSG_QUEUE, &[hmq + 99]), 0);

        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_DESTROY_MSG_QUEUE, &[hmq]), 1);
        assert!(loader.shared.window_mgr.lock_or_recover().get_mq(hmq).is_none(), "gone with its messages");
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_DESTROY_MSG_QUEUE, &[hmq]), 0, "already destroyed");
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_POST_MSG, &[hwnd, WM_USER, 0, 0]), 0,
                   "nothing to post to");

        let again = call_pmwin(&loader, &mut vcpu, ORD_WIN_CREATE_MSG_QUEUE, &[0, 0]);
        assert_ne!(again, 0, "a new queue after the old one is destroyed");
        assert_ne!(again, hmq);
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

    /// Window text is converted with the codepage of the window's message
    /// queue, not the process codepage.
    #[test]
    fn test_window_text_uses_the_queue_codepage() {
        let loader = Loader::new_mock();
        loader.shared.active_codepage.store(437, Ordering::Relaxed);
        let (frame, client, _, entry) = window_with_entry(&loader);
        {
            let wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.find_hmq_for_hwnd(client).unwrap();
            wm.get_mq(hmq).unwrap().lock_or_recover().codepage = 932;
        }
        let mut vcpu = MockVcpu::new();
        // "日本" in CP932.
        let (text, buf) = (0x13400u32, 0x13500u32);
        for (i, b) in [0x93u8, 0xFA, 0x96, 0x7B, 0].iter().enumerate() {
            loader.guest_write::<u8>(text + i as u32, *b).unwrap();
        }
        assert_eq!(call_pmwin(&loader, &mut vcpu, 877, &[frame, text]), 1); // WinSetWindowText
        assert_eq!(loader.shared.window_mgr.lock_or_recover().get_window(frame).unwrap().text, "日本");
        assert_eq!(call_pmwin(&loader, &mut vcpu, 841, &[frame, 16, buf]), 4); // WinQueryWindowText
        assert_eq!(loader.guest_read_bytes(buf, 5).unwrap(), vec![0x93, 0xFA, 0x96, 0x7B, 0]);
        assert_eq!(loader.window_codepage(entry), 932);
        assert_eq!(loader.thread_codepage(0), 932, "the calling thread's queue");
        assert_eq!(loader.thread_codepage(99), 437, "no queue: the process codepage");
        assert_eq!(loader.window_codepage(0xDEAD), 437);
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

    /// WinQueryWindowText (ordinal 841) must encode the stored UTF-8 window
    /// title back into the guest's active codepage before writing to guest RAM.
    #[test]
    fn test_win_query_window_text_encodes_to_active_codepage() {
        let loader = Loader::new_mock();
        // Store a window with a non-ASCII title (CP850: é = 0x82)
        let hwnd = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let h = wm.create_window("WC_FRAME".to_string(), 0, 1);
            wm.get_window_mut(h).unwrap().text = "caf\u{00E9}".to_string(); // "café"
            h
        };
        // Switch active codepage to CP850
        loader.shared.active_codepage.store(850, Ordering::Relaxed);

        let mut vcpu = MockVcpu::new();
        let esp: u32    = 0x1000;
        let buf_ptr: u32 = 0x2000;
        vcpu.regs.rsp = esp as u64;
        // WinQueryWindowText(hwnd, cchMax=16, pchBuffer)
        write_stack(&loader, esp, &[hwnd, 16, buf_ptr]);
        let result = loader.handle_pmwin_call(&mut vcpu, 0, 841);
        assert!(matches!(result, ApiResult::Normal(4))); // "café" = 4 bytes in CP850

        // CP850: 'c'=0x63, 'a'=0x61, 'f'=0x66, 'é'=0x82
        assert_eq!(loader.guest_read::<u8>(buf_ptr).unwrap(),     b'c');
        assert_eq!(loader.guest_read::<u8>(buf_ptr.wrapping_add(1)).unwrap(), b'a');
        assert_eq!(loader.guest_read::<u8>(buf_ptr.wrapping_add(2)).unwrap(), b'f');
        assert_eq!(loader.guest_read::<u8>(buf_ptr.wrapping_add(3)).unwrap(), 0x82); // é in CP850
        assert_eq!(loader.guest_read::<u8>(buf_ptr.wrapping_add(4)).unwrap(), 0x00); // NUL terminator
    }

    /// dispatch_builtin_control #Menu WM_BUTTON1DOWN must toggle the open-item
    /// state when clicking a top-level SUBMENU item, and must post WM_COMMAND
    /// to the client window when a child item is clicked.
    #[test]
    fn test_menu_bar_click_opens_submenu_and_posts_command() {
        menu_click_posts_command(0);
    }

    /// An `MIA_NODISMISS` item posts its command and leaves its pull-down
    /// open (PM Reference, menu item attributes).
    #[test]
    fn a_nodismiss_item_posts_its_command_and_stays_open() {
        menu_click_posts_command(super::super::constants::MIA_NODISMISS);
    }

    /// The pointer over an open pull-down highlights the row under it:
    /// an owner-drawn row is redrawn highlighted, the one it leaves
    /// redrawn plain, and WM_MENUSELECT names the new item; a move within
    /// the same row, or onto nothing, changes nothing (pm_menubar.rs).
    #[test]
    fn the_pointer_highlights_pull_down_rows() {
        use super::super::mutex_ext::MutexExt;
        use super::super::constants::{WM_BUTTON1DOWN, WM_MOUSEMOVE, MIS_TEXT, MIS_OWNERDRAW};
        use super::super::pm_owner::OwnerCallKind;
        use super::super::pm_menubar::HOVER_ROW_KEY;
        let loader = Loader::new_mock();
        let (_frame, menu, _client, _hmq) = menu_fixture(&loader, MIS_TEXT | MIS_OWNERDRAW, 0);
        loader.dispatch_builtin_control(menu, WM_BUTTON1DOWN, 6 | (445 << 16), 0);
        let take = || {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            std::mem::take(&mut wm.owner_calls).into_iter().map(|c| c.kind).collect::<Vec<_>>()
        };
        let hover = || loader.shared.window_mgr.lock_or_recover().get_window(menu).unwrap()
            .window_ulong.get(&HOVER_ROW_KEY).copied().unwrap_or(0);
        take();
        // Rows of 16 pels below the bar's bottom at 440: About [424, 440), Exit [408, 424).
        loader.dispatch_builtin_control(menu, WM_MOUSEMOVE, 6 | (430 << 16), 0);
        assert_eq!(hover(), 1, "About highlighted");
        assert_eq!(take(), vec![OwnerCallKind::MenuSelect { id: 201, post: None }]);
        loader.dispatch_builtin_control(menu, WM_MOUSEMOVE, 8 | (428 << 16), 0);
        assert!(take().is_empty(), "the same row: nothing");
        loader.dispatch_builtin_control(menu, WM_MOUSEMOVE, 6 | (415 << 16), 0);
        assert_eq!(hover(), 2, "Exit highlighted");
        assert_eq!(take(), vec![OwnerCallKind::DrawMenuItem { id: 202, hilite: Some(true) },
                                OwnerCallKind::MenuSelect { id: 202, post: None }]);
        loader.dispatch_builtin_control(menu, WM_MOUSEMOVE, 6 | (430 << 16), 0);
        assert_eq!(take(), vec![OwnerCallKind::DrawMenuItem { id: 202, hilite: Some(false) },
                                OwnerCallKind::MenuSelect { id: 201, post: None }]);
        loader.dispatch_builtin_control(menu, WM_MOUSEMOVE, 600 | (200 << 16), 0);
        assert!(take().is_empty() && hover() == 1, "off the pull-down the highlight stays");
        loader.close_pulldown(menu);
        assert_eq!(hover(), 0, "a closed pull-down has none");
    }

    /// A frame (cy 480) with a client and a menu bar (y 440, cy 20) whose
    /// "File" (200) holds "About" (201) and "Exit" (202, `exit_style`,
    /// `exit_attr`): (frame, menu, client, queue).
    fn menu_fixture(loader: &Loader, exit_style: u16, exit_attr: u16) -> (u32, u32, u32, u32) {
        use super::super::mutex_ext::MutexExt;
        use super::super::constants::{MIS_SUBMENU, MIS_TEXT, menu_bar_height, chrome_title_height};
        use super::super::pm_types::MenuItem;
        // Build: frame (cy=480) → menu window (y=440, cy=20) with one SUBMENU "File"
        //        containing two children: "About" (id=201) and "Exit" (id=202).
        //        Menu sits just below the title bar: y = frame_cy - chrome_title_height() - menu_bar_height().
        //        Also create a client window so frame_to_client resolves.
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(TEST_CODEPAGE);
            wm.tid_to_hmq.insert(0, hmq);
            let frame = wm.create_window("TestClass".to_string(), 0, hmq);
            let client = wm.create_window("TestClass".to_string(), frame, hmq);
            wm.frame_to_client.insert(frame, client);
            let menu = wm.create_window("#Menu".to_string(), frame, hmq);
            // Position frame and menu windows
            let frame_cy = 480i32;
            wm.get_window_mut(frame).unwrap().cy = frame_cy;
            wm.get_window_mut(menu).unwrap().y = frame_cy - chrome_title_height() - menu_bar_height() as i32;
            wm.get_window_mut(menu).unwrap().cy = menu_bar_height() as i32;
            wm.get_window_mut(menu).unwrap().cx = 640;
            wm.get_window_mut(frame).unwrap().menu_hwnd = menu;
            // Load items: "~File" SUBMENU with two children
            let file_item = MenuItem {
                id: 200, style: MIS_TEXT | MIS_SUBMENU, attr: 0,
                text: "~File".to_string(),
                children: vec![
                    MenuItem { id: 201, style: MIS_TEXT, attr: 0, text: "~About".to_string(), children: vec![], image: None, row_h: 0, col_w: 0, handle: 0 },
                    MenuItem { id: 202, style: exit_style, attr: exit_attr, text: "Exit".to_string(), children: vec![], image: None, row_h: 0, col_w: 0, handle: 0 },
                ],
                image: None, row_h: 0, col_w: 0, handle: 0,
            };
            wm.get_window_mut(menu).unwrap().menu_items = vec![file_item];
            (frame, menu, client, hmq)
        }
    }

    /// Open "File" with a click, click "Exit" (attributes `exit_attr`):
    /// the command is posted; the pull-down closes unless `MIA_NODISMISS`.
    fn menu_click_posts_command(exit_attr: u16) {
        use super::super::mutex_ext::MutexExt;
        use super::super::constants::{WM_BUTTON1DOWN, WM_COMMAND};

        let loader = Loader::new_mock();
        let (_frame_hwnd, menu_hwnd, client_hwnd, hmq) = menu_fixture(&loader, super::super::constants::MIS_TEXT, exit_attr);

        // --- Step 1: click on "File" in the menu bar (x=6, y=445) ---
        // item_x starts at x+4 = 0+4 = 4; "File" label_w = 4*8+8 = 40 (stripping ~)
        // click_x=6 is within [4, 44), click_y=445 >= y=440 (menu bar occupies [440,460))
        let mp1_bar: u32 = 6u32 | (445u32 << 16);
        let res = loader.dispatch_builtin_control(menu_hwnd, WM_BUTTON1DOWN, mp1_bar, 0);
        assert!(matches!(res, ApiResult::Normal(0)));
        // open_item should now be 1 (1-based index 0)
        let open_item = loader.shared.window_mgr.lock_or_recover()
            .get_window(menu_hwnd).unwrap()
            .window_ulong.get(&super::super::pm_menubar::OPEN_ITEM_KEY).copied().unwrap_or(0);
        assert_eq!(open_item, 1, "open_item should be 1 after clicking File");

        // --- Step 2: click on "Exit" (child index 1) in the dropdown ---
        // Dropdown y range: [y - 2*16, y] = [440 - 32, 440] = [408, 440]
        // Exit is child index 1: item_y range [440 - 32, 440 - 16] = [408, 424]
        // Click at (x=6, y=415) → child_idx = (440-1-415)/16 = 24/16 = 1 → Exit (id=202)
        let mp1_drop: u32 = 6u32 | (415u32 << 16);
        let res = loader.dispatch_builtin_control(menu_hwnd, WM_BUTTON1DOWN, mp1_drop, 0);
        assert!(matches!(res, ApiResult::Normal(0)));
        // Dropdown should be closed
        let open_item = loader.shared.window_mgr.lock_or_recover()
            .get_window(menu_hwnd).unwrap()
            .window_ulong.get(&super::super::pm_menubar::OPEN_ITEM_KEY).copied().unwrap_or(0);
        let keeps = exit_attr & super::super::constants::MIA_NODISMISS != 0;
        assert_eq!(open_item, u32::from(keeps), "the pull-down closes after Exit unless MIA_NODISMISS");
        // WM_MENUSELECT(TRUE) decides; without a window procedure the
        // command is posted (pm_menubar.rs).
        loader.drain_owner_calls(|_| 1);
        // WM_COMMAND with id=202 should be in the client's message queue
        let mq_arc = loader.shared.window_mgr.lock_or_recover()
            .get_mq(hmq).expect("mq should exist");
        let mq = mq_arc.lock_or_recover();
        let cmd_msg = mq.messages.iter().find(|m| m.msg == WM_COMMAND);
        assert!(cmd_msg.is_some(), "WM_COMMAND should be posted");
        let cmd = cmd_msg.unwrap();
        assert_eq!(cmd.hwnd, client_hwnd);
        // CMDMSG: mp1 = command id, mp2 = MPFROM2SHORT(source, fPointer).
        assert_eq!(cmd.mp1, 202); // Exit
        assert_eq!(cmd.mp2, super::super::constants::CMDSRC_MENU | (1 << 16), "menu, by the pointer");
    }

    // ── Parse robustness tests (T-2) ─────────────────────────────────────────

    /// parse_menu_template with a resource shorter than the 10-byte header
    /// must return an empty Vec without panicking.
    #[test]
    fn test_parse_menu_template_truncated_does_not_panic() {
        let loader = Loader::new_mock();
        let base: u32 = 0x5000;
        // Write only 5 bytes — less than the 10-byte header minimum.
        let data: &[u8] = &[0xFF, 0x01, 0x00, 0x00, 0x00];
        for (i, &b) in data.iter().enumerate() {
            loader.guest_write::<u8>(base + i as u32, b).unwrap();
        }
        let items = loader.parse_menu_template(base, data.len() as u32);
        assert!(items.is_empty(), "truncated header must produce no items");
    }

    /// parse_menu_template with an all-zero resource (item_count=0, no items)
    /// must return an empty Vec without panicking.
    #[test]
    fn test_parse_menu_template_all_zero_does_not_panic() {
        let loader = Loader::new_mock();
        let base: u32 = 0x5100;
        // 16 zero bytes — header is valid (size 16 >= 10) but item_count=0 and
        // every potential item byte is 0x00 (MIS_END sentinel with count fallback).
        let data = [0u8; 16];
        for (i, &b) in data.iter().enumerate() {
            loader.guest_write::<u8>(base + i as u32, b).unwrap();
        }
        let items = loader.parse_menu_template(base, data.len() as u32);
        // With item_count=0 (use_count=false) the loop stops at MIS_END sentinel
        // (style=0 contains bit 15 clear, so !use_count && (0 & MIS_END) == 0 is
        // false, but offset+6 > size=16 after two iterations → early break).
        assert!(items.len() <= 1, "all-zero template must not iterate unboundedly");
    }

    /// parse_menu_template with item_count=0xFFFF but only ~30 bytes of data
    /// must terminate as soon as the offset exceeds the available size,
    /// not iterate 65535 times.
    #[test]
    fn test_parse_menu_template_huge_item_count_bounded_by_size() {
        let loader = Loader::new_mock();
        let base: u32 = 0x5200;
        // Header: total_size=30, codepage=850, reserved=4, item_count=0xFFFF.
        // Item data: 20 bytes of junk after the 10-byte header.
        let mut data = [0u8; 30];
        // u32 total_size = 30
        data[0] = 30;
        // u16 codepage = 850 (0x0352)
        data[4] = 0x52; data[5] = 0x03;
        // u16 reserved = 4
        data[6] = 4;
        // u16 item_count = 0xFFFF
        data[8] = 0xFF; data[9] = 0xFF;
        // Fill item bytes with non-MIS_END style so the loop doesn't early-exit
        // via the sentinel path, only via the size guard.
        for b in &mut data[10..] { *b = 0x01; }
        for (i, &b) in data.iter().enumerate() {
            loader.guest_write::<u8>(base + i as u32, b).unwrap();
        }
        let items = loader.parse_menu_template(base, data.len() as u32);
        // The size guard (offset+6 > 30) caps how many 6-byte items can fit:
        // at most (30 - 10) / 6 = 3 iterations before text-read exhausts the buffer.
        assert!(items.len() <= 4, "huge item_count must be bounded by available data (got {})", items.len());
    }



    /// WinQueryWindowText with ASCII-only text must still work after the
    /// codepage-encode path (ASCII encodes identically in all supported CPs).
    #[test]
    fn test_win_query_window_text_ascii_roundtrip() {
        let loader = Loader::new_mock();
        let hwnd = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let h = wm.create_window("WC_FRAME".to_string(), 0, 1);
            wm.get_window_mut(h).unwrap().text = "Hello".to_string();
            h
        };
        let mut vcpu = MockVcpu::new();
        let esp: u32     = 0x1000;
        let buf_ptr: u32 = 0x2000;
        vcpu.regs.rsp = esp as u64;
        write_stack(&loader, esp, &[hwnd, 16, buf_ptr]);
        let result = loader.handle_pmwin_call(&mut vcpu, 0, 841);
        assert!(matches!(result, ApiResult::Normal(5)));
        assert_eq!(&loader.guest_read::<u8>(buf_ptr).unwrap(),     &b'H');
        assert_eq!(&loader.guest_read::<u8>(buf_ptr.wrapping_add(4)).unwrap(), &b'o');
        assert_eq!(loader.guest_read::<u8>(buf_ptr.wrapping_add(5)).unwrap(),   0x00);
    }

    /// A std window with one entry field (id 7, text "ab") created through
    /// WinCreateWindow with an explicit owner. Returns `(frame, client, owner, entry)`.
    fn window_with_entry(loader: &Loader) -> (u32, u32, u32, u32) {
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
            wm.focused_hwnd = frame;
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

    const ORD_WIN_DEF_WINDOW_PROC: u32 = 911;
    const ORD_WIN_GET_MSG: u32 = 915;
    const ORD_WIN_TRANSLATE_ACCEL: u32 = 904;

    /// A key press of F3 as `WM_CHAR` (mp1, mp2).
    fn f3_press() -> (u32, u32) {
        use super::super::constants::*;
        (KC_VIRTUALKEY | KC_SCANCODE | (1 << WM_CHAR_REPEAT_SHIFT) | (0x3D << WM_CHAR_SCANCODE_SHIFT),
         VK_F3 << WM_CHAR_VKEY_SHIFT)
    }

    fn read_qmsg(loader: &Loader, p: u32) -> (u32, u32, u32, u32) {
        let r = |o| loader.guest_read::<u32>(p + o).unwrap();
        (r(0), r(4), r(8), r(12))
    }

    /// WinGetMsg delivers a keystroke that is in the frame's accelerator
    /// table as the command it stands for, addressed to the client.
    #[test]
    fn test_win_get_msg_translates_accelerators() {
        use super::super::constants::*;
        use super::super::pm_types::AccelEntry;
        let loader = Loader::new_mock();
        let (frame, client, _, entry) = window_with_entry(&loader);
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let t = wm.add_accel_table(vec![AccelEntry { flags: AF_VIRTUALKEY, key: VK_F3 as u16, cmd: 77 }]);
            wm.set_window_accel(frame, t);
            // Drop the messages queued while the window was created.
            let hmq = wm.find_hmq_for_hwnd(client).unwrap();
            wm.get_mq(hmq).unwrap().lock_or_recover().messages.clear();
        }
        let (mp1, mp2) = f3_press();
        // Sent to the focused entry field: the accelerator still applies.
        loader.post_to_window(entry, WM_CHAR, mp1, mp2);
        let mut vcpu = MockVcpu::new();
        let pqmsg = 0x13200;
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_GET_MSG, &[0, pqmsg, 0, 0, 0]), 1);
        assert_eq!(read_qmsg(&loader, pqmsg), (client, WM_COMMAND, 77, CMDSRC_ACCELERATOR));
        // The key release is not an accelerator and stays a WM_CHAR.
        loader.post_to_window(entry, WM_CHAR, mp1 | KC_KEYUP, mp2);
        call_pmwin(&loader, &mut vcpu, ORD_WIN_GET_MSG, &[0, pqmsg, 0, 0, 0]);
        assert_eq!(read_qmsg(&loader, pqmsg).1, WM_CHAR);
    }

    const ORD_WIN_PEEK_MSG: u32 = 918;

    /// WinPeekMsg never waits, leaves the message with PM_NOREMOVE, and
    /// both it and WinGetMsg honour the window and message-range filters.
    #[test]
    fn test_win_peek_msg_and_message_filters() {
        use super::super::constants::*;
        let loader = Loader::new_mock();
        let (_, client, owner, entry) = window_with_entry(&loader);
        let hmq = loader.shared.window_mgr.lock_or_recover().find_hmq_for_hwnd(client).unwrap();
        let mq = loader.shared.window_mgr.lock_or_recover().get_mq(hmq).unwrap();
        mq.lock_or_recover().messages.clear();
        let mut vcpu = MockVcpu::new();
        let q = 0x13200;
        let peek = |vcpu: &mut MockVcpu, hwnd: u32, first: u32, last: u32, fl: u32| {
            call_pmwin(&loader, vcpu, ORD_WIN_PEEK_MSG, &[0, q, hwnd, first, last, fl])
        };
        assert_eq!(peek(&mut vcpu, 0, 0, 0, PM_REMOVE), 0, "empty queue: FALSE at once");

        const WM_USER: u32 = 0x1000;
        loader.post_to_window(owner, WM_USER + 1, 11, 0);
        loader.post_to_window(entry, WM_USER + 2, 22, 0);
        loader.post_to_window(client, WM_TIMER, 33, 0);
        assert_eq!(peek(&mut vcpu, 0, 0, 0, PM_NOREMOVE), 1);
        assert_eq!(read_qmsg(&loader, q), (owner, WM_USER + 1, 11, 0));
        assert_eq!(mq.lock_or_recover().messages.len(), 3, "PM_NOREMOVE leaves it");
        // Window filter: the client and its descendants (the entry field).
        assert_eq!(peek(&mut vcpu, client, 0, 0, PM_REMOVE), 1);
        assert_eq!(read_qmsg(&loader, q).0, entry);
        // Range filter.
        assert_eq!(peek(&mut vcpu, 0, WM_TIMER, WM_TIMER, PM_REMOVE), 1);
        assert_eq!(read_qmsg(&loader, q).1, WM_TIMER);
        assert_eq!(peek(&mut vcpu, client, 0, 0, PM_REMOVE), 0, "nothing left for the client");
        // WinGetMsg takes the remaining one.
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_GET_MSG, &[0, q, 0, 0, 0]), 1);
        assert_eq!(read_qmsg(&loader, q).0, owner);
        // WM_QUIT passes any filter and makes WinGetMsg return FALSE.
        loader.post_to_window(owner, WM_QUIT, 0, 0);
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_GET_MSG, &[0, q, entry, WM_TIMER, WM_TIMER]), 0);
    }

    /// Keys wait in the system input queue: WinGetMsg / WinPeekMsg deliver
    /// them after the posted messages, to the focus window of the moment
    /// they are read, as accelerators where they are ones.
    #[test]
    fn test_win_get_msg_reads_input_after_posted_messages() {
        use super::super::constants::*;
        use super::super::pm_input::InputEvent;
        use super::super::pm_types::AccelEntry;
        let loader = Loader::new_mock();
        let (frame, client, _, entry) = window_with_entry(&loader);
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.find_hmq_for_hwnd(client).unwrap();
            wm.get_mq(hmq).unwrap().lock_or_recover().messages.clear();
            wm.set_focus(0);
            let t = wm.add_accel_table(vec![AccelEntry { flags: AF_VIRTUALKEY, key: VK_F3 as u16, cmd: 77 }]);
            wm.set_window_accel(frame, t);
            wm.post_input(InputEvent::Key { mp1: 1, mp2: 0 });
            wm.post_input(InputEvent::Char('x'));
            let (mp1, mp2) = f3_press();
            wm.post_input(InputEvent::Key { mp1, mp2 });
        }
        const WM_USER: u32 = 0x1000;
        loader.post_to_window(client, WM_USER, 0, 0);
        let mut vcpu = MockVcpu::new();
        let q = 0x13200;
        let get = |vcpu: &mut MockVcpu| {
            call_pmwin(&loader, vcpu, ORD_WIN_GET_MSG, &[0, q, 0, 0, 0]);
            read_qmsg(&loader, q)
        };
        assert_eq!(get(&mut vcpu).1, WM_USER, "posted messages first");
        // A window filter that the key's target is outside of: not taken.
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_PEEK_MSG, &[0, q, entry, 0, 0, PM_REMOVE]), 0);
        assert_eq!(get(&mut vcpu), (client, WM_CHAR, 1, 0), "no focus window: the client");
        // The first key moved the focus: the next ones go to the entry field.
        // Its notification is a posted message and comes before them.
        loader.shared.window_mgr.lock_or_recover().set_focus(entry);
        assert_eq!(get(&mut vcpu).1, WM_CONTROL);
        assert_eq!(get(&mut vcpu), (entry, WM_CHAR, KC_CHAR | (1 << WM_CHAR_REPEAT_SHIFT), b'x' as u32));
        assert_eq!(get(&mut vcpu), (client, WM_COMMAND, 77, CMDSRC_ACCELERATOR));
        assert_eq!(loader.shared.window_mgr.lock_or_recover().pending_input(), 0);
    }

    #[test]
    fn test_message_range_filter() {
        use super::msg_in_range;
        assert!(msg_in_range(5, 0, 0));
        assert!(msg_in_range(5, 5, 5) && !msg_in_range(6, 5, 5));
        assert!(msg_in_range(3, 2, 4) && !msg_in_range(1, 2, 4));
        // first > last: everything outside the gap between them.
        assert!(msg_in_range(1, 10, 2) && msg_in_range(10, 10, 2) && msg_in_range(50, 10, 2));
        assert!(!msg_in_range(5, 10, 2));
    }

    /// WinDestroyWindow sends WM_DESTROY to the client (the frame and the
    /// entry field have Warpine's default handling), then removes the
    /// windows; WinIsWindow then reports FALSE.
    #[test]
    fn test_win_destroy_window_and_is_window() {
        let loader = Loader::new_mock();
        let (frame, client, _, entry) = window_with_entry(&loader);
        let mut vcpu = MockVcpu::new();
        assert_eq!(call_pmwin(&loader, &mut vcpu, 772, &[0, entry]), 1);
        let esp: u32 = 0x1000;
        vcpu.regs.rsp = esp as u64;
        write_stack(&loader, esp, &[frame]);
        let ApiResult::DestroyWindows { mut chain, hwnd, wnd_proc } = loader.handle_pmwin_call(&mut vcpu, 0, 728)
            else { panic!("WM_DESTROY goes to the client's procedure") };
        assert_eq!((hwnd, wnd_proc), (client, 0x1234));
        assert_eq!(call_pmwin(&loader, &mut vcpu, 772, &[0, entry]), 1, "still there during WM_DESTROY");
        assert_eq!(loader.advance_destroy(&mut chain), None);
        assert_eq!(chain.result, 1);
        for h in [frame, client, entry] {
            assert_eq!(call_pmwin(&loader, &mut vcpu, 772, &[0, h]), 0);
        }
        assert_eq!(call_pmwin(&loader, &mut vcpu, 728, &[frame]), 0, "already destroyed");
    }

    /// WinTranslateAccel uses the table it is given and the window it names.
    #[test]
    fn test_win_translate_accel_rewrites_the_message() {
        use super::super::constants::*;
        use super::super::pm_types::AccelEntry;
        let loader = Loader::new_mock();
        let haccel = loader.shared.window_mgr.lock_or_recover()
            .add_accel_table(vec![AccelEntry { flags: AF_VIRTUALKEY | AF_HELP, key: VK_F3 as u16, cmd: 5 }]);
        let (mp1, mp2) = f3_press();
        let pqmsg = 0x13200;
        for (o, v) in [(0, 0x55), (4, WM_CHAR), (8, mp1), (12, mp2)] {
            loader.guest_write::<u32>(pqmsg + o, v).unwrap();
        }
        let mut vcpu = MockVcpu::new();
        // A window of the session (round three: a window that is none fails).
        let (_, w) = minmax_window(&loader);
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_TRANSLATE_ACCEL, &[0, 0x66, haccel, pqmsg]), 0,
                   "no such window");
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_TRANSLATE_ACCEL, &[0, w, haccel + 1, pqmsg]), 0,
                   "unknown table");
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_TRANSLATE_ACCEL, &[0, w, haccel, pqmsg]), 1);
        assert_eq!(read_qmsg(&loader, pqmsg), (w, WM_HELP, 5, CMDSRC_ACCELERATOR));
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_TRANSLATE_ACCEL, &[0, w, haccel, pqmsg]), 0,
                   "no longer a WM_CHAR");
    }

    /// WinDefWindowProc turns the system command Close into WM_CLOSE.
    #[test]
    fn test_win_def_window_proc_sc_close_posts_wm_close() {
        use super::super::constants::*;
        let loader = Loader::new_mock();
        let (_, client, _, _) = window_with_entry(&loader);
        let hmq = loader.shared.window_mgr.lock_or_recover().find_hmq_for_hwnd(client).unwrap();
        let mq = loader.shared.window_mgr.lock_or_recover().get_mq(hmq).unwrap();
        mq.lock_or_recover().messages.clear();
        let mut vcpu = MockVcpu::new();
        call_pmwin(&loader, &mut vcpu, ORD_WIN_DEF_WINDOW_PROC, &[client, WM_SYSCOMMAND, SC_MINIMIZE, 0]);
        assert!(mq.lock_or_recover().messages.is_empty());
        call_pmwin(&loader, &mut vcpu, ORD_WIN_DEF_WINDOW_PROC, &[client, WM_SYSCOMMAND, SC_CLOSE, CMDSRC_ACCELERATOR]);
        let msgs: Vec<_> = mq.lock_or_recover().messages.drain(..).map(|m| (m.hwnd, m.msg)).collect();
        assert_eq!(msgs, vec![(client, WM_CLOSE)]);
    }

    /// A frame passes WM_CLOSE to its client (PM Reference, "WM_CLOSE (in
    /// Frame Controls)"); a window without one posts WM_QUIT.
    #[test]
    fn test_a_frame_sends_wm_close_to_its_client() {
        use super::super::constants::*;
        let loader = Loader::new_mock();
        let (frame, client, _, _) = window_with_entry(&loader);
        let hmq = loader.shared.window_mgr.lock_or_recover().find_hmq_for_hwnd(client).unwrap();
        let mq = loader.shared.window_mgr.lock_or_recover().get_mq(hmq).unwrap();
        mq.lock_or_recover().messages.clear();
        let mut vcpu = MockVcpu::new();
        // The client's procedure is called with it; nothing is posted.
        let r = call_pmwin_raw(&loader, ORD_WIN_DEF_WINDOW_PROC, &[frame, WM_CLOSE, 0, 0]);
        assert!(matches!(r, ApiResult::Callback { wnd_proc: 0x1234, hwnd, msg: WM_CLOSE, .. } if hwnd == client), "{r:?}");
        assert!(mq.lock_or_recover().messages.is_empty());
        loader.shared.window_mgr.lock_or_recover().frame_to_client.remove(&frame);
        call_pmwin(&loader, &mut vcpu, ORD_WIN_DEF_WINDOW_PROC, &[frame, WM_CLOSE, 0, 0]);
        let msgs: Vec<_> = mq.lock_or_recover().messages.drain(..).map(|m| (m.hwnd, m.msg)).collect();
        assert_eq!(msgs, vec![(frame, WM_QUIT)], "no client: WM_QUIT");
    }

    /// Call a PMWIN API with `args` on the stack and return its result as is.
    fn call_pmwin_raw(loader: &Loader, ordinal: u32, args: &[u32]) -> ApiResult {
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
            ("WinIsWindow", "its answer is whether the window exists: FALSE is no failure"),
            // Their first HWND is HWND_DESKTOP, the one desktop (PM
            // Reference), which Warpine does not check: their answers
            // (none active, no capture, a system value) are no failure.
            ("WinAlarm", "the desktop, unchecked"), ("WinGetScreenPS", "the desktop, unchecked"),
            ("WinQueryActiveWindow", "the desktop, unchecked"), ("WinQueryCapture", "the desktop, unchecked"),
            ("WinQueryFocus", "the desktop, unchecked"), ("WinQueryQueueStatus", "the desktop, unchecked"),
            ("WinQuerySysValue", "the desktop, unchecked"), ("WinSetCapture", "the desktop, unchecked"),
            ("WinSetFocus", "the desktop, unchecked"),
        ];
        // Calls that check another argument before the handle, recording
        // that argument's error, with the reason.
        const OTHER_FIRST: &[(&str, &str)] = &[
            ("WinCreatePointer", "its HWND is the desktop, unchecked; the bitmap (0 here) fails"),
            ("WinCreatePointerIndirect", "its HWND is the desktop, unchecked; the POINTERINFO's bitmap (0 here) fails"),
            ("WinGetMsg", "the calling thread has no message queue (PMERR_NO_MSG_QUEUE), whatever the filter"),
            ("WinPeekMsg", "the calling thread has no message queue (PMERR_NO_MSG_QUEUE), whatever the filter"),
            ("WinTrackRect", "tracking needs the calling thread's message queue, which it has not"),
            ("WinMessageBox2", "its MB2INFO (zeroed here) is checked before the parent and owner"),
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

    const ORD_WIN_SET_WINDOW_POS: u32 = 875;
    const ORD_WIN_QUERY_WINDOW_USHORT: u32 = 844;
    const ORD_WIN_SET_WINDOW_USHORT: u32 = 879;
    const ORD_WIN_QUERY_WINDOW_ULONG: u32 = 843;

    /// `window_with_entry` whose 640×480 frame at (50, 60) has a sizing
    /// border and minimize / maximize buttons.
    fn minmax_window(loader: &Loader) -> (u32, u32) {
        use super::super::constants::*;
        let (frame, client, _, _) = window_with_entry(loader);
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        let w = wm.get_window_mut(frame).unwrap();
        (w.x, w.y, w.cx, w.cy) = (50, 60, 640, 480);
        w.frame_flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER | FCF_MINBUTTON | FCF_MAXBUTTON;
        wm.layout_frame(frame);
        (frame, client)
    }

    /// Switching to a minimized frame (the Window List, WinSwitchToProgram)
    /// restores it where it was (round four: it stayed minimized).
    #[test]
    fn switching_to_a_minimized_frame_restores_it() {
        use super::super::constants::*;
        let loader = Loader::new_mock();
        let (frame, _client) = minmax_window(&loader);
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        let target = wm.begin_minmax(frame, SWP_MINIMIZE, None, None).unwrap();
        wm.finish_minmax(frame, SWP_MINIMIZE, target);
        assert_eq!(wm.minmax_state(frame), WS_MINIMIZED);
        assert!(wm.switch_to_frame(frame));
        assert_eq!(wm.minmax_state(frame), 0, "restored");
        let w = wm.get_window(frame).unwrap();
        assert_eq!((w.x, w.y, w.cx, w.cy), (50, 60, 640, 480), "where it was");
    }

    /// CS_MOVENOTIFY: a move posts WM_MOVE to the window, and a frame's
    /// move to its client; a class without the style hears nothing, nor
    /// does a window put where it already is.
    #[test]
    fn a_move_tells_cs_movenotify_windows() {
        use super::super::constants::*;
        use super::super::pm_paint_style::CS_MOVENOTIFY;
        let loader = Loader::new_mock();
        let (frame, client) = minmax_window(&loader);
        drain_queue(&loader);
        let mut vcpu = MockVcpu::new();
        call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_WINDOW_POS, &[frame, 0, 70, 80, 0, 0, SWP_MOVE]);
        assert!(!drain_queue(&loader).iter().any(|m| m.1 == WM_MOVE), "no CS_MOVENOTIFY: no WM_MOVE");
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let (class, pfn) = wm.get_window(client).map(|w| (w.class_name.clone(), w.pfn_wp)).unwrap();
            wm.register_class(class, pfn, CS_MOVENOTIFY);
        }
        call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_WINDOW_POS, &[frame, 0, 90, 100, 0, 0, SWP_MOVE]);
        assert_eq!(drain_queue(&loader).into_iter().filter(|m| m.1 == WM_MOVE).collect::<Vec<_>>(),
                   vec![(client, WM_MOVE, 0, 0)], "the client of the moved frame");
        call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_WINDOW_POS, &[frame, 0, 90, 100, 0, 0, SWP_MOVE]);
        assert!(!drain_queue(&loader).iter().any(|m| m.1 == WM_MOVE), "not moved: nothing");
    }

    /// WinDefWindowProc carries out SC_MAXIMIZE / SC_MINIMIZE / SC_RESTORE
    /// for a frame with minimize / maximize buttons, asking the client with
    /// WM_MINMAXFRAME first; without the buttons nothing happens.
    #[test]
    fn test_win_def_window_proc_minmax_system_commands() {
        use super::super::constants::*;
        use super::super::pm_minmax::WinRect;
        let loader = Loader::new_mock();
        let (frame, client) = minmax_window(&loader);
        let state = || loader.shared.window_mgr.lock_or_recover().minmax_state(frame);
        let ApiResult::MinMaxFrame { wnd_proc, client: to, frame: f, op, target, ret } =
            call_pmwin_raw(&loader, ORD_WIN_DEF_WINDOW_PROC, &[client, WM_SYSCOMMAND, SC_MAXIMIZE, CMDSRC_MENU])
        else { panic!("WM_MINMAXFRAME expected") };
        assert_eq!((wnd_proc, to, f, op, ret), (0x1234, client, frame, SWP_MAXIMIZE, 0));
        let (dw, dh) = desktop_size();
        assert_eq!(target, WinRect { x: -2, y: -2, cx: dw as i32 + 4, cy: dh as i32 + 4 });
        // Not changed yet: the client may refuse.
        assert_eq!(state(), 0);
        loader.shared.window_mgr.lock_or_recover().finish_minmax(frame, op, target);
        assert_eq!(state(), WS_MAXIMIZED);
        // Already maximized: nothing to do.
        assert!(matches!(call_pmwin_raw(&loader, ORD_WIN_DEF_WINDOW_PROC, &[client, WM_SYSCOMMAND, SC_MAXIMIZE, 0]),
                         ApiResult::Normal(0)));
        let ApiResult::MinMaxFrame { op, target, .. } =
            call_pmwin_raw(&loader, ORD_WIN_DEF_WINDOW_PROC, &[client, WM_SYSCOMMAND, SC_RESTORE, 0])
        else { panic!("WM_MINMAXFRAME expected") };
        assert_eq!((op, target), (SWP_RESTORE, WinRect { x: 50, y: 60, cx: 640, cy: 480 }));
        // Without minimize / maximize buttons the commands are ignored.
        loader.shared.window_mgr.lock_or_recover().get_window_mut(frame).unwrap().frame_flags = FCF_TITLEBAR;
        assert!(matches!(call_pmwin_raw(&loader, ORD_WIN_DEF_WINDOW_PROC, &[client, WM_SYSCOMMAND, SC_MINIMIZE, 0]),
                         ApiResult::Normal(0)));
        // WM_MINMAXFRAME itself: the default answer is FALSE.
        assert!(matches!(call_pmwin_raw(&loader, ORD_WIN_DEF_WINDOW_PROC, &[client, WM_MINMAXFRAME, 0, 0]),
                         ApiResult::Normal(0)));
    }

    /// QWS_ID is the window's identity (WinSetWindowUShort changes it) and
    /// QWL_HMQ its message queue.
    #[test]
    fn test_window_words_for_identity_and_queue() {
        use super::super::constants::*;
        let loader = Loader::new_mock();
        let (frame, client) = minmax_window(&loader);
        let mut vcpu = MockVcpu::new();
        loader.shared.window_mgr.lock_or_recover().get_window_mut(client).unwrap().id = FID_CLIENT;
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_QUERY_WINDOW_USHORT, &[client, QWS_ID as u32]), FID_CLIENT);
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_WINDOW_USHORT, &[client, QWS_ID as u32, 77]), 1);
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_QUERY_WINDOW_USHORT, &[client, QWS_ID as u32]), 77);
        let wm = loader.shared.window_mgr.lock_or_recover();
        assert_eq!(wm.find_child_by_id(frame, 77), Some(client));
        let hmq = wm.get_window(client).unwrap().hmq;
        drop(wm);
        assert_ne!(hmq, 0);
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_QUERY_WINDOW_ULONG, &[client, QWL_HMQ as u32]), hmq);
    }

    /// WinSetWindowPos with SWP_MINIMIZE / SWP_RESTORE (any frame, buttons
    /// or not), the restore and icon positions in the frame's window words,
    /// and WS_MINIMIZED in QWL_STYLE.
    #[test]
    fn test_win_set_window_pos_minimize_and_restore() {
        use super::super::constants::*;
        let loader = Loader::new_mock();
        let (frame, client) = minmax_window(&loader);
        {
            // A client without a window procedure is not asked.
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            wm.get_window_mut(client).unwrap().pfn_wp = 0;
            wm.get_window_mut(frame).unwrap().frame_flags = FCF_TITLEBAR | FCF_SIZEBORDER;
        }
        let mut vcpu = MockVcpu::new();
        let ushort = |vcpu: &mut MockVcpu, i: i32| call_pmwin(&loader, vcpu, ORD_WIN_QUERY_WINDOW_USHORT, &[frame, i as u32]);
        assert_eq!(ushort(&mut vcpu, QWS_XMINIMIZE), 0xFFFF);
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_WINDOW_POS, &[frame, 0, 0, 0, 0, 0, SWP_MINIMIZE]), 1);
        let style = call_pmwin(&loader, &mut vcpu, ORD_WIN_QUERY_WINDOW_ULONG, &[frame, QWL_STYLE as u32]);
        assert_ne!(style & WS_MINIMIZED, 0);
        assert_eq!(style & WS_MAXIMIZED, 0);
        let pos = |l: &Loader| l.shared.window_mgr.lock_or_recover().get_window(frame).map(|w| (w.x, w.y, w.cx, w.cy)).unwrap();
        assert_eq!(pos(&loader), (ICON_AREA_GAP, ICON_AREA_GAP, MINIMIZED_CX, MINIMIZED_CY));
        assert_eq!(ushort(&mut vcpu, QWS_XMINIMIZE), ICON_AREA_GAP as u32);
        assert_eq!((ushort(&mut vcpu, QWS_XRESTORE), ushort(&mut vcpu, QWS_YRESTORE)), (50, 60));
        assert_eq!((ushort(&mut vcpu, QWS_CXRESTORE), ushort(&mut vcpu, QWS_CYRESTORE)), (640, 480));
        // Minimizing again has no effect; mutually exclusive flags neither.
        call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_WINDOW_POS, &[frame, 0, 0, 0, 0, 0, SWP_MINIMIZE]);
        call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_WINDOW_POS, &[frame, 0, 0, 0, 0, 0, SWP_MAXIMIZE | SWP_RESTORE]);
        assert_eq!(pos(&loader).2, MINIMIZED_CX);
        // A changed restore width is honoured.
        call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_WINDOW_USHORT, &[frame, QWS_CXRESTORE as u32, 300]);
        call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_WINDOW_POS, &[frame, 0, 0, 0, 0, 0, SWP_RESTORE]);
        assert_eq!(pos(&loader), (50, 60, 300, 480));
        let style = call_pmwin(&loader, &mut vcpu, ORD_WIN_QUERY_WINDOW_ULONG, &[frame, QWL_STYLE as u32]);
        assert_eq!(style & (WS_MINIMIZED | WS_MAXIMIZED), 0);
        // Restoring a normal window only moves it as asked.
        call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_WINDOW_POS, &[frame, 0, 7, 8, 0, 0, SWP_RESTORE | SWP_MOVE]);
        assert_eq!(pos(&loader), (7, 8, 300, 480));
        // Maximized, then restored to an explicit position and size.
        call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_WINDOW_POS, &[frame, 0, 0, 0, 0, 0, SWP_MAXIMIZE]);
        assert_eq!(pos(&loader).0, -CHROME_BORDER_W);
        call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_WINDOW_POS, &[frame, 0, 10, 20, 200, 100, SWP_RESTORE | SWP_MOVE | SWP_SIZE]);
        assert_eq!(pos(&loader), (10, 20, 200, 100));
    }

    /// The messages queued on thread 0's queue, removed from it.
    fn drain_queue(loader: &Loader) -> Vec<(u32, u32, u32, u32)> {
        let wm = loader.shared.window_mgr.lock_or_recover();
        let mq = wm.get_mq(wm.tid_to_hmq[&0]).unwrap();
        let mut mq = mq.lock_or_recover();
        mq.messages.drain(..).map(|m| (m.hwnd, m.msg, m.mp1, m.mp2)).collect()
    }

    /// WinSetWindowPos(SWP_SIZE): a frame's client is told its old and new
    /// size with WM_SIZE (then WM_PAINT); another window is told its own;
    /// a size that does not change sends nothing.
    #[test]
    fn test_win_set_window_pos_size_sends_wm_size() {
        use super::super::constants::*;
        use super::super::pm_minmax::pack_size;
        let loader = Loader::new_mock();
        let (frame, client) = minmax_window(&loader);
        let entry = loader.shared.window_mgr.lock_or_recover()
            .get_window(client).unwrap().children[0];
        drain_queue(&loader);
        let mut vcpu = MockVcpu::new();
        call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_WINDOW_POS, &[frame, 0, 0, 0, 400, 300, SWP_SIZE]);
        let title = chrome_title_height();
        // Shrunk, without CS_SIZEREDRAW: nothing uncovered to paint
        // (pm_paint_style.rs).
        assert_eq!(drain_queue(&loader), vec![
            (client, WM_SIZE, pack_size((640, 480 - title)), pack_size((400, 300 - title))),
        ]);
        // Grown: the uncovered band is painted.
        call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_WINDOW_POS, &[frame, 0, 0, 0, 500, 300, SWP_SIZE]);
        assert_eq!(drain_queue(&loader), vec![
            (client, WM_SIZE, pack_size((400, 300 - title)), pack_size((500, 300 - title))),
            (client, WM_PAINT, 0, 0),
        ]);
        assert_eq!(loader.shared.window_mgr.lock_or_recover().update_rect(client),
                   super::super::pm_rect::Rectl::new(400, 0, 500, 300 - title));
        loader.shared.window_mgr.lock_or_recover().begin_paint(client);
        call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_WINDOW_POS, &[frame, 0, 0, 0, 400, 300, SWP_SIZE]);
        drain_queue(&loader);
        // Same size again, or a move only: no WM_SIZE.
        call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_WINDOW_POS, &[frame, 0, 5, 5, 400, 300, SWP_SIZE | SWP_MOVE]);
        assert!(drain_queue(&loader).is_empty());
        // A control: WM_SIZE to itself.
        call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_WINDOW_POS, &[entry, 0, 0, 0, 100, 30, SWP_SIZE]);
        assert_eq!(drain_queue(&loader), vec![
            (entry, WM_SIZE, pack_size((200, 25)), pack_size((100, 30))),
            (entry, WM_PAINT, 0, 0),
        ]);
        // A state change sends its own WM_SIZE (after WM_MINMAXFRAME), not this one.
        assert!(matches!(call_pmwin_raw(&loader, ORD_WIN_SET_WINDOW_POS, &[frame, 0, 0, 0, 10, 10, SWP_MAXIMIZE | SWP_SIZE]),
                         ApiResult::MinMaxFrame { .. }));
        assert!(drain_queue(&loader).is_empty());
    }

    const ORD_WIN_QUERY_WINDOW_POS: u32 = 837;

    /// WinQueryWindowPos: fl holds SWP_MOVE | SWP_SIZE, SWP_MINIMIZE or
    /// SWP_MAXIMIZE for a minimized or maximized frame, and the frame's
    /// activation state.
    #[test]
    fn test_win_query_window_pos_reports_the_state() {
        use super::super::constants::*;
        let loader = Loader::new_mock();
        let (frame, client) = minmax_window(&loader);
        loader.shared.window_mgr.lock_or_recover().get_window_mut(client).unwrap().pfn_wp = 0;
        let pswp = 0x13400;
        let mut vcpu = MockVcpu::new();
        let mut fl = |hwnd: u32| {
            assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_QUERY_WINDOW_POS, &[hwnd, pswp]), 1);
            loader.guest_read::<u32>(pswp).unwrap()
        };
        assert_eq!(fl(frame), SWP_MOVE | SWP_SIZE | SWP_ACTIVATE);
        assert_eq!(fl(client), SWP_MOVE | SWP_SIZE, "not a frame");
        loader.shared.window_mgr.lock_or_recover().set_minmax(frame, SWP_MINIMIZE);
        assert_eq!(fl(frame), SWP_MOVE | SWP_SIZE | SWP_MINIMIZE | SWP_ACTIVATE, "the only frame stays active");
        loader.shared.window_mgr.lock_or_recover().set_minmax(frame, SWP_MAXIMIZE);
        assert_eq!(fl(frame), SWP_MOVE | SWP_SIZE | SWP_MAXIMIZE | SWP_ACTIVATE);
        loader.shared.window_mgr.lock_or_recover().focused_hwnd = 0;
        assert_eq!(fl(frame), SWP_MOVE | SWP_SIZE | SWP_MAXIMIZE | SWP_DEACTIVATE);
        // The whole 36-byte SWP is written: the reserved words are cleared.
        loader.guest_write::<u32>(pswp.wrapping_add(28), 0xDEAD_BEEF).unwrap();
        loader.guest_write::<u32>(pswp.wrapping_add(32), 0xDEAD_BEEF).unwrap();
        fl(frame);
        assert_eq!((loader.guest_read::<u32>(pswp.wrapping_add(28)).unwrap(), loader.guest_read::<u32>(pswp.wrapping_add(32)).unwrap()), (0, 0));
    }

    /// WinDefWindowProc(WM_SYSCOMMAND(SC_HIDE)) hides the frame; the frame
    /// below it becomes active (WM_ACTIVATE FALSE, then TRUE). WinShowWindow
    /// shows it again without activating it.
    #[test]
    fn test_win_def_window_proc_sc_hide_hides_the_frame() {
        use super::super::constants::*;
        let loader = Loader::new_mock();
        let (frame, client) = minmax_window(&loader);
        let (f2, c2) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.tid_to_hmq[&0];
            let f2 = wm.create_window("App".into(), 0, hmq);
            let c2 = wm.create_window("App".into(), f2, hmq);
            wm.frame_to_client.insert(f2, c2);
            wm.z_push_bottom(f2);
            for h in [frame, f2] { wm.get_window_mut(h).unwrap().visible = true; }
            wm.get_window_mut(frame).unwrap().frame_flags |= FCF_HIDEBUTTON;
            (f2, c2)
        };
        drain_queue(&loader);
        let mut vcpu = MockVcpu::new();
        call_pmwin(&loader, &mut vcpu, ORD_WIN_DEF_WINDOW_PROC, &[client, WM_SYSCOMMAND, SC_HIDE, CMDSRC_MENU]);
        let wm = || loader.shared.window_mgr.lock_or_recover();
        assert!(!wm().get_window(frame).unwrap().visible);
        assert_eq!(wm().focused_hwnd, f2);
        assert_eq!(wm().z_order.last(), Some(&f2));
        assert_eq!(drain_queue(&loader), vec![(client, WM_ACTIVATE, 0, f2), (c2, WM_ACTIVATE, 1, frame)]);
        // WinShowWindow(TRUE): visible again, f2 stays active.
        call_pmwin(&loader, &mut vcpu, 883, &[frame, 1]);
        assert!(wm().get_window(frame).unwrap().visible);
        assert_eq!(wm().focused_hwnd, f2);
        // WinShowWindow(FALSE) on the active frame passes activation on too.
        call_pmwin(&loader, &mut vcpu, 883, &[f2, 0]);
        assert_eq!(wm().focused_hwnd, frame);
        // Hiding a frame that is not active changes no activation.
        drain_queue(&loader);
        call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_WINDOW_POS, &[f2, 0, 0, 0, 0, 0, SWP_SHOW]);
        call_pmwin(&loader, &mut vcpu, ORD_WIN_DEF_WINDOW_PROC, &[c2, WM_SYSCOMMAND, SC_HIDE, 0]);
        assert_eq!(wm().focused_hwnd, frame);
        assert!(drain_queue(&loader).is_empty());
        // Alt+F11 (CMDSRC_ACCELERATOR) hides only a frame with a hide
        // button: f2 has none, frame has one.
        call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_WINDOW_POS, &[f2, 0, 0, 0, 0, 0, SWP_SHOW]);
        call_pmwin(&loader, &mut vcpu, ORD_WIN_DEF_WINDOW_PROC, &[c2, WM_SYSCOMMAND, SC_HIDE, CMDSRC_ACCELERATOR]);
        assert!(wm().get_window(f2).unwrap().visible, "no hide button: Alt+F11 does nothing");
        call_pmwin(&loader, &mut vcpu, ORD_WIN_DEF_WINDOW_PROC, &[client, WM_SYSCOMMAND, SC_HIDE, CMDSRC_ACCELERATOR]);
        assert!(!wm().get_window(frame).unwrap().visible, "a hide button: Alt+F11 hides");
    }

    /// WinSetFocus (860) / WinQueryFocus (817): the focus window defaults to
    /// the active frame's client, can be moved to a control and cleared, and
    /// a bad handle is rejected without changing it.
    #[test]
    fn test_win_set_focus_and_query_focus() {
        let loader = Loader::new_mock();
        let (_frame, client, _owner, entry) = window_with_entry(&loader);
        let mut vcpu = MockVcpu::new();
        let esp: u32 = 0x1000;
        vcpu.regs.rsp = esp as u64;
        // WM_SETFOCUS sent to the calling thread's windows with a procedure
        // of their own, as the chain's calls (PM sends it).
        let sent = std::cell::RefCell::new(Vec::new());
        let mut call = |ordinal: u32, args: &[u32]| {
            write_stack(&loader, esp, args);
            match loader.handle_pmwin_call(&mut vcpu, 0, ordinal) {
                ApiResult::Normal(v) => v,
                ApiResult::CallChain(c) => {
                    for step in &c.steps {
                        let CallStep::Guest { args, .. } = step else { panic!("{step:?}") };
                        assert_eq!(args[1], super::super::constants::WM_SETFOCUS);
                        sent.borrow_mut().push((args[0], args[2], args[3]));
                    }
                    assert_eq!(c.then, super::super::pm_hook::ChainThen::Return(1));
                    1
                }
                _ => panic!("expected a plain return value or WM_SETFOCUS sends"),
            }
        };
        const HWND_DESKTOP: u32 = 1;
        assert_eq!(call(817, &[HWND_DESKTOP]), client, "default focus: the client");
        assert_eq!(call(860, &[HWND_DESKTOP, entry]), 1);
        assert_eq!(call(817, &[HWND_DESKTOP]), entry);
        assert_eq!(loader.shared.window_mgr.lock_or_recover().key_target(), entry);
        assert_eq!(call(860, &[HWND_DESKTOP, 0xDEAD]), 0, "unknown window");
        assert_eq!(call(817, &[HWND_DESKTOP]), entry, "focus unchanged");
        sent.borrow_mut().clear();
        assert_eq!(call(860, &[HWND_DESKTOP, client]), 1);
        assert_eq!(sent.borrow().as_slice(), &[(client, entry, 1)], "the client told it gained the focus from the entry field");
        assert_eq!(call(817, &[HWND_DESKTOP]), client);
        sent.borrow_mut().clear();
        assert_eq!(call(860, &[HWND_DESKTOP, entry]), 1);
        assert_eq!(sent.borrow().as_slice(), &[(client, entry, 0)], "and that it lost it");
        assert_eq!(call(860, &[HWND_DESKTOP, 0]), 1, "NULLHANDLE clears the focus");
        assert_eq!(call(817, &[HWND_DESKTOP]), client);
        // A desktop window as the new focus: no window gets it.
        assert_eq!(call(860, &[HWND_DESKTOP, entry]), 1);
        assert_eq!(call(860, &[HWND_DESKTOP, HWND_DESKTOP]), 1, "the desktop clears the focus");
        assert_eq!(call(817, &[HWND_DESKTOP]), client);
    }

    /// WinSetActiveWindow posts WM_ACTIVATE to the clients of the frames
    /// (where clicks and minimizing post it): FALSE to the old active frame's
    /// client, then TRUE to the new one's.
    #[test]
    fn test_win_set_active_window_notifies_the_clients() {
        use super::super::constants::{HWND_DESKTOP, WM_ACTIVATE};
        let loader = Loader::new_mock();
        let (frame, client, _owner, _entry) = window_with_entry(&loader);
        let (frame2, client2, hmq) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = *wm.tid_to_hmq.get(&0).unwrap();
            let frame2 = wm.create_window("App".into(), 0, hmq);
            let client2 = wm.create_window("App".into(), frame2, hmq);
            wm.frame_to_client.insert(frame2, client2);
            wm.get_mq(hmq).unwrap().lock_or_recover().messages.clear();
            (frame2, client2, hmq)
        };
        let mut vcpu = MockVcpu::new();
        assert_eq!(call_pmwin(&loader, &mut vcpu, 851, &[HWND_DESKTOP, frame2]), 1);
        let wm = loader.shared.window_mgr.lock_or_recover();
        assert_eq!(wm.focused_hwnd, frame2);
        let acts: Vec<_> = wm.get_mq(hmq).unwrap().lock_or_recover().messages.iter()
            .filter(|m| m.msg == WM_ACTIVATE).map(|m| (m.hwnd, m.mp1, m.mp2)).collect();
        assert_eq!(acts, vec![(client, 0, frame2), (client2, 1, frame)]);
    }

    /// WinEnableWindow returns TRUE whenever it updates the state, whatever
    /// the state was before (PM Reference: "enabled state successfully
    /// updated"), and FALSE only for a handle that is no window.
    #[test]
    fn test_win_enable_window_returns_success() {
        use super::super::constants::WS_DISABLED;
        let loader = Loader::new_mock();
        let (_frame, _client, _owner, entry) = window_with_entry(&loader);
        let mut vcpu = MockVcpu::new();
        let disabled = || loader.shared.window_mgr.lock_or_recover()
            .get_window(entry).is_some_and(|w| w.style & WS_DISABLED != 0);
        assert_eq!(call_pmwin(&loader, &mut vcpu, 735, &[entry, 1]), 1, "already enabled");
        assert_eq!(call_pmwin(&loader, &mut vcpu, 735, &[entry, 0]), 1);
        assert!(disabled());
        assert_eq!(call_pmwin(&loader, &mut vcpu, 735, &[entry, 0]), 1, "already disabled");
        assert_eq!(call_pmwin(&loader, &mut vcpu, 735, &[entry, 1]), 1);
        assert!(!disabled());
        assert_eq!(call_pmwin(&loader, &mut vcpu, 735, &[0xDEAD, 1]), 0, "no window");
    }

    /// ADR-0184 step 5: an entry field in a queue of codepage 1208 puts a
    /// character in once its last UTF-8 byte came, a WM_CHAR a byte; the
    /// window text reads back in UTF-8. WinQueryCpList lists 1208 for an
    /// opted-in program.
    #[test]
    fn an_entry_field_assembles_utf8_bytes_typed_a_message_each() {
        use super::super::constants::{WM_CHAR, KC_CHAR};
        super::super::codepage::opt_in_utf8();
        let loader = Loader::new_mock();
        let (_frame, _client, _owner, entry) = window_with_entry(&loader);
        {
            let wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.find_hmq_for_hwnd(entry).unwrap();
            wm.get_mq(hmq).unwrap().lock_or_recover().codepage = super::super::codepage::CP_UTF8;
        }
        let mut vcpu = MockVcpu::new();
        let (qmsg, buf) = (0x2000u32, 0x2100u32);
        for b in "日é!".bytes() {
            for (i, v) in [entry, WM_CHAR, KC_CHAR, u32::from(b)].into_iter().enumerate() {
                loader.guest_write::<u32>(qmsg + i as u32 * 4, v).unwrap();
            }
            call_pmwin(&loader, &mut vcpu, 912, &[0, qmsg]);
        }
        let n = call_pmwin(&loader, &mut vcpu, 841, &[entry, 16, buf]);
        // The fixture's field holds "ab", the caret before it.
        assert_eq!(loader.guest_read_bytes(buf, n as usize).unwrap(), "日é!ab".as_bytes());
        assert!(super::super::stubs::pm_codepages().contains(&1208));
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

    /// A new text set on an entry field is shown from its start with the
    /// caret behind it: the caret, selection and scroll position of the
    /// old text are not kept (it painted the old text until its next
    /// input).
    #[test]
    fn a_text_set_on_an_entry_field_resets_its_caret_and_scroll() {
        let loader = Loader::new_mock();
        let (_frame, _client, _owner, entry) = window_with_entry(&loader);
        if let Some(w) = loader.shared.window_mgr.lock_or_recover().get_window_mut(entry) {
            w.text = "a long old text".into();
            (w.edit_anchor, w.edit_caret, w.edit_scroll) = (0, 15, 9);
        }
        loader.shared.window_mgr.lock_or_recover().dirty.clear();
        loader.set_window_text(entry, "GR".into());
        let wm = loader.shared.window_mgr.lock_or_recover();
        let w = wm.get_window(entry).unwrap();
        assert_eq!((w.text.as_str(), w.edit_anchor, w.edit_caret, w.edit_scroll), ("GR", 2, 2, 0));
    }

    /// End to end through the PMWIN API: a click and keystrokes dispatched
    /// with WinDispatchMsg (912) edit the entry field, WinQueryWindowText
    /// (841) returns the edited text, EN_CHANGE goes to the owner given to
    /// WinCreateWindow, and WinSetWindowText (877) still replaces the text.
    #[test]
    fn test_entry_field_editing_through_dispatch_and_window_text() {
        use super::super::constants::{WM_CHAR, WM_BUTTON1DOWN, WM_CONTROL, EN_CHANGE,
                                      KC_CHAR, KC_VIRTUALKEY, VK_BACKSPACE, WM_CHAR_VKEY_SHIFT};
        let loader = Loader::new_mock();
        let (_frame, _client, owner, entry) = window_with_entry(&loader);
        assert_eq!(loader.shared.window_mgr.lock_or_recover().get_window(entry).unwrap().owner, owner);

        let mut vcpu = MockVcpu::new();
        let esp: u32 = 0x1000;
        let (qmsg, buf, p_new) = (0x2000u32, 0x2100u32, 0x2200u32);
        vcpu.regs.rsp = esp as u64;
        let mut call = |ordinal: u32, args: &[u32]| {
            write_stack(&loader, esp, args);
            match loader.handle_pmwin_call(&mut vcpu, 0, ordinal) {
                ApiResult::Normal(v) => v,
                _ => panic!("expected a plain return value"),
            }
        };
        let mut dispatch = |msg: u32, mp1: u32, mp2: u32| {
            for (i, v) in [entry, msg, mp1, mp2].into_iter().enumerate() {
                loader.guest_write::<u32>(qmsg + i as u32 * 4, v).unwrap();
            }
            call(912, &[0, qmsg]);
        };
        // Click at the far right (x=190, y=12 inside the field): caret after "ab".
        dispatch(WM_BUTTON1DOWN, 190 | (12 << 16), 0);
        dispatch(WM_CHAR, KC_CHAR, b'c' as u32);
        dispatch(WM_CHAR, KC_CHAR, b'd' as u32);
        dispatch(WM_CHAR, KC_VIRTUALKEY, VK_BACKSPACE << WM_CHAR_VKEY_SHIFT);
        assert_eq!(loader.shared.window_mgr.lock_or_recover().focus_hwnd, entry);

        let text_of = |n: u32| {
            (0..n).map(|i| loader.guest_read::<u8>(buf + i).unwrap() as char).collect::<String>()
        };
        // WinQueryWindowText(hwnd, cchMax, pchBuffer)
        assert_eq!(text_of(call(841, &[entry, 16, buf])), "abc");

        // Three text changes → three EN_CHANGE notifications to the owner.
        let notes: Vec<(u32, u32, u32)> = {
            let wm = loader.shared.window_mgr.lock_or_recover();
            let mq = wm.get_mq(wm.find_hmq_for_hwnd(owner).unwrap()).unwrap();
            let mq = mq.lock_or_recover();
            mq.messages.iter().filter(|m| m.msg == WM_CONTROL && m.mp1 >> 16 == EN_CHANGE)
                .map(|m| (m.hwnd, m.mp1, m.mp2)).collect()
        };
        assert_eq!(notes, vec![(owner, (EN_CHANGE << 16) | 7, entry); 3]);

        // WinSetWindowText with a shorter text; typing continues at its end.
        for (i, b) in "x\0".bytes().enumerate() {
            loader.guest_write::<u8>(p_new + i as u32, b).unwrap();
        }
        call(877, &[entry, p_new]);
        assert_eq!(text_of(call(841, &[entry, 16, buf])), "x");
        for (i, v) in [entry, WM_CHAR, KC_CHAR, b'y' as u32].into_iter().enumerate() {
            loader.guest_write::<u32>(qmsg + i as u32 * 4, v).unwrap();
        }
        call(912, &[0, qmsg]);
        assert_eq!(text_of(call(841, &[entry, 16, buf])), "xy");
    }
}
