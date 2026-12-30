// SPDX-License-Identifier: GPL-3.0-or-later
//
// The switch list (PMSHAPI, after the IBM PM Reference "Switch List
// Functions"): `WinAddSwitchEntry` (120), `WinCreateSwitchEntry` (121),
// `WinChangeSwitchEntry` (123), `WinQuerySwitchEntry` (124),
// `WinQuerySwitchHandle` (125), `WinQuerySwitchList` (126),
// `WinRemoveSwitchEntry` (129) and `WinSwitchToProgram` (131).
//
// The switch list ("Window List") holds an `SWCNTRL` per program window
// the user can switch to. A frame created with `FCF_TASKLIST` gets an entry
// titled with the frame's title, removed when the frame is destroyed;
// programs add, change and remove their own entries.
//
// Scope: on the session's desktop (ADR-0052) the switch list is the
// session's, kept by the desktop server (`desktop/services.rs`, ADR-0056):
// every program sees every entry, changes and removes its own, and a
// program's entries go when it ends. With the desktop in the process
// (`WARPINE_DESKTOP=local`, no session) each process keeps its own list.
//
// The window list: Ctrl+Esc (`SYSTEM_ACCELS`) is `WM_SYSCOMMAND(
// SC_TASKMANAGER)`, for which `WinDefWindowProc` shows the visible entries
// in a pop-up menu (`show_window_list`); the item chosen comes back as one
// of Warpine's own `SC_WINDOWLIST_FIRST + n` and switches to that program.
//
// Unverified (the Reference is silent): handles numbered from
// `FIRST_SWITCH_HANDLE`; `idProcess` 0 meaning the calling process; a title
// cut to `MAXNAMEL` bytes; `WinQuerySwitchList` with a buffer returning the
// number of entries it wrote; `WinQuerySwitchHandle` also finding the entry
// of a client's frame; `PMERR_NO_HANDLE` when no entry is found;
// `WinSwitchToProgram`
// showing and activating the frame without restoring a minimized one;
// entries a program added staying after their window is destroyed.

use std::collections::BTreeMap;

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::pm_types::WindowManager;
use crate::desktop::proto::{SwitchEntry, WinCall, WinReply, MAX_HANDLES, SERVER_ADDRESS};

/// The first of Warpine's own `WM_SYSCOMMAND` codes for the window list's
/// items (`SC_WINDOWLIST_FIRST + n`: the `n`th entry shown); PM's `SC_*`
/// codes end well below.
pub const SC_WINDOWLIST_FIRST: u32 = 0x8F00;
/// Most entries the window list shows.
pub const MAX_WINDOW_LIST_ITEMS: usize = 64;
/// About half the pop-up's width, to centre it.
const WINDOW_LIST_HALF_WIDTH: i32 = 100;

/// `PMERR_NO_SPACE` (`<pmerr.h>`).
pub const PMERR_NO_SPACE: u32 = 0x1201;
/// `PMERR_INVALID_SWITCH_HANDLE` (`<pmerr.h>`).
pub const PMERR_INVALID_SWITCH_HANDLE: u32 = 0x1202;
/// `PMERR_NO_HANDLE` (`<pmerr.h>`).
pub const PMERR_NO_HANDLE: u32 = 0x1203;
/// `PMERR_INVALID_WINDOW` (`<pmerr.h>`).
pub const PMERR_INVALID_WINDOW: u32 = 0x1206;

/// `SWL_VISIBLE` (`<pmwin.h>`).
pub const SWL_VISIBLE: u32 = 4;
/// `SWL_JUMPABLE` (`<pmwin.h>`).
pub const SWL_JUMPABLE: u32 = 2;
/// `SWL_INVISIBLE` and `SWL_NOTJUMPABLE` (`<pmwin.h>`).
const SWL_INVISIBLE: u32 = 1;
const SWL_NOTJUMPABLE: u32 = 1;
/// `MAXNAMEL`, `SWCNTRL`'s size and its codec are `pm_structs.rs`'s
/// (fuzzed as `pm_structs`).
pub use super::pm_structs::{MAXNAMEL, SWCNTRL_SIZE, SwControl};
#[cfg(test)]
use super::pm_structs::{field, SWC_PROG_TYPE, SWC_TITLE};
/// `PROG_PM` (`<pmshl.h>` / `<pmwin.h>`): the program type of a PM frame.
pub const PROG_PM: u32 = 3;

/// `sizeof(SWENTRY)`: the handle, then the `SWCNTRL`.
pub const SWENTRY_SIZE: usize = 4 + SWCNTRL_SIZE;
/// `SWBLOCK.cswentry` before the entries.
const SWBLOCK_HEADER: usize = 4;

/// Most entries in a process's switch list.
pub const MAX_SWITCH_ENTRIES: usize = 256;
/// The first switch handle.
const FIRST_SWITCH_HANDLE: u32 = 0x0001_0001;

#[derive(Debug, Clone)]
struct Entry {
    ctl: SwControl,
    /// Made for a `FCF_TASKLIST` frame: removed with it.
    auto: bool,
}

/// Why a switch-list call failed: the `PMERR_*` code.
pub type SwitchResult<T> = Result<T, u32>;

/// The process's switch list (`WindowManager::switch_list`), in the order
/// the entries were added.
#[derive(Debug)]
pub struct SwitchList {
    entries: BTreeMap<u32, Entry>,
    next: u32,
    /// This process's id (`idProcess` 0 means it).
    pub own_process: u32,
    /// And its session's (`idSession` 0 means it).
    pub own_session: u32,
    /// What the window manager has for the session's switch list (frames'
    /// entries added and forgotten), sent once its lock is let go
    /// ([`send_switch_notes`]): the desktop link is never used under it
    /// (code review 2026-12-08).
    notes: Vec<WinCall>,
    /// The `FCF_TASKLIST` frames whose entries are the session's (their
    /// handles are the server's, not known here).
    auto_frames: std::collections::HashSet<u32>,
    /// New titles for those frames' entries (`WinSetWindowText`), the last
    /// one per frame, made after the notes before them are sent
    /// ([`send_switch_notes`]; round five P2).
    retitles: Vec<(u32, String)>,
}

impl Default for SwitchList {
    fn default() -> Self {
        SwitchList { entries: BTreeMap::new(), next: FIRST_SWITCH_HANDLE, own_process: PROCESS_ID, own_session: PROCESS_ID, notes: Vec::new(),
                     auto_frames: std::collections::HashSet::new(), retitles: Vec::new() }
    }
}

/// Send what the window manager kept for the session's switch list
/// ([`WindowManager::take_switch_notes`]), outside its lock. Called after
/// every API call (`Loader::report_activation`) and where the GUI thread
/// or another program's call changed windows.
pub fn send_switch_notes(shared: &super::SharedState) {
    let (notes, retitles) = {
        let mut wm = shared.window_mgr.lock_or_recover();
        (wm.take_switch_notes(), std::mem::take(&mut wm.switch_list.retitles))
    };
    if notes.is_empty() && retitles.is_empty() { return; }
    let Some(link) = shared.desktop_link.get() else { return };
    for n in notes { link.notify(SERVER_ADDRESS, n); }
    // A frame's entry retitled after its add, which the server resolves by
    // the frame (protocol 25): notified, never waited for, as this runs on
    // the desktop link's reader thread and the GUI thread too (code
    // review, round five: two calls waited out their timeout there).
    for (hwnd, title) in retitles {
        link.notify(SERVER_ADDRESS, WinCall::SwitchRetitle { hwnd, title });
    }
}

impl SwitchList {
    /// Add an entry (`idProcess` 0: this process).
    pub fn add(&mut self, mut ctl: SwControl, auto: bool) -> SwitchResult<u32> {
        if self.entries.len() >= MAX_SWITCH_ENTRIES {
            return Err(PMERR_NO_SPACE);
        }
        if ctl.process == 0 { ctl.process = self.own_process; }
        if ctl.session == 0 { ctl.session = self.own_session; }
        ctl.title.truncate(MAXNAMEL);
        let h = self.next;
        self.next += 1;
        self.entries.insert(h, Entry { ctl, auto });
        Ok(h)
    }

    /// The entry of a `FCF_TASKLIST` frame.
    pub fn add_frame(&mut self, frame: u32, title: Vec<u8>, prog_type: u32) -> SwitchResult<u32> {
        self.add(SwControl { hwnd: frame, visibility: SWL_VISIBLE, jump: SWL_JUMPABLE, title,
                             prog_type, ..Default::default() }, true)
    }

    pub fn remove(&mut self, h: u32) -> SwitchResult<()> {
        self.entries.remove(&h).map(|_| ()).ok_or(PMERR_INVALID_SWITCH_HANDLE)
    }

    pub fn change(&mut self, h: u32, mut ctl: SwControl) -> SwitchResult<()> {
        let e = self.entries.get_mut(&h).ok_or(PMERR_INVALID_SWITCH_HANDLE)?;
        if ctl.process == 0 { ctl.process = self.own_process; }
        if ctl.session == 0 { ctl.session = self.own_session; }
        ctl.title.truncate(MAXNAMEL);
        e.ctl = ctl;
        Ok(())
    }

    pub fn query(&self, h: u32) -> SwitchResult<&SwControl> {
        self.entries.get(&h).map(|e| &e.ctl).ok_or(PMERR_INVALID_SWITCH_HANDLE)
    }

    /// The entry of window `hwnd` (the first of the windows `hwnds`, in
    /// order, that has one), or else of process `pid`.
    pub fn handle_for(&self, hwnds: &[u32], pid: u32) -> Option<u32> {
        if hwnds.is_empty() {
            return self.entries.iter().find(|(_, e)| e.ctl.process == pid).map(|(&h, _)| h);
        }
        hwnds.iter().find_map(|&w| self.entries.iter().find(|(_, e)| e.ctl.hwnd == w).map(|(&h, _)| h))
    }

    /// All entries, in the order they were added.
    pub fn list(&self) -> impl Iterator<Item = (u32, &SwControl)> {
        self.entries.iter().map(|(&h, e)| (h, &e.ctl))
    }

    pub fn len(&self) -> usize { self.entries.len() }

    pub fn is_empty(&self) -> bool { self.entries.is_empty() }

    /// Windows `doomed` are destroyed: their `FCF_TASKLIST` entries go.
    pub fn forget_windows(&mut self, doomed: &[u32]) {
        self.entries.retain(|_, e| !(e.auto && doomed.contains(&e.ctl.hwnd)));
        self.auto_frames.retain(|f| !doomed.contains(f));
        self.retitles.retain(|(f, _)| !doomed.contains(f));
    }

    /// The `FCF_TASKLIST` entry of `frame` takes title `title` (bytes in the
    /// thread's codepage, this process's list) or `text` (the session's,
    /// after the notes before it). Entries a program added keep theirs.
    pub fn retitle_frame(&mut self, frame: u32, title: Vec<u8>, text: String) {
        if self.auto_frames.contains(&frame) {
            self.retitles.retain(|(f, _)| *f != frame);
            self.retitles.push((frame, text));
            return;
        }
        if let Some(e) = self.entries.values_mut().find(|e| e.auto && e.ctl.hwnd == frame) {
            let mut title = title;
            title.truncate(MAXNAMEL);
            e.ctl.title = title;
        }
    }
}

/// `SWBLOCK` bytes holding as many of `entries` as fit in `cb` bytes, and
/// how many that is.
pub fn switch_block<'a>(entries: impl Iterator<Item = (u32, &'a SwControl)>, cb: usize) -> (Vec<u8>, u32) {
    let fit = cb.saturating_sub(SWBLOCK_HEADER) / SWENTRY_SIZE;
    let mut out = vec![0u8; SWBLOCK_HEADER];
    let mut n = 0u32;
    for (h, ctl) in entries.take(fit) {
        out.extend_from_slice(&h.to_le_bytes());
        out.extend_from_slice(&ctl.to_bytes());
        n += 1;
    }
    out[..SWBLOCK_HEADER].copy_from_slice(&n.to_le_bytes());
    (out, n)
}

/// The window list's entries for the GUI thread (a VIO window's Ctrl+Esc,
/// which has no guest thread to ask): the visible entries of the switch
/// list — the session's, or this process's with titles decoded from
/// `codepage` — as `(window, title)`.
pub fn window_list_entries(shared: &super::SharedState, codepage: u32) -> Vec<(u32, String)> {
    let entries: Vec<(u32, u32, u32, String)> = match shared.desktop_link.get() {
        Some(link) => match link.call(SERVER_ADDRESS, WinCall::SwitchList) {
            Some(WinReply::Switches(es)) => es.into_iter().map(|e| (e.hwnd, e.visibility, e.session, e.title)).collect(),
            _ => Vec::new(),
        },
        None => shared.window_mgr.lock_or_recover().switch_list.list()
            .map(|(_, c)| (c.hwnd, c.visibility, c.session, super::codepage::cp_decode(&c.title, codepage))).collect(),
    };
    let left_out = shared.sessions_not_listed();
    entries.into_iter().filter(|e| e.1 & SWL_VISIBLE != 0 && !left_out.contains(&e.2)).take(MAX_WINDOW_LIST_ITEMS)
        .map(|(h, _, _, t)| (h, t)).collect()
}

/// The user chose window `hwnd` in a VIO window's window list: it comes
/// forward, or the window of the session bonded to its own
/// (`sessions.rs`). Returns whether one did.
pub fn user_switch_to(shared: &super::SharedState, hwnd: u32) -> bool {
    let session = match shared.desktop_link.get() {
        Some(link) => match link.call(SERVER_ADDRESS, WinCall::SwitchList) {
            Some(WinReply::Switches(es)) => es.into_iter().find(|e| e.hwnd == hwnd).map(|e| e.session),
            _ => None,
        },
        None => shared.window_mgr.lock_or_recover().switch_list.list().find(|(_, c)| c.hwnd == hwnd).map(|(_, c)| c.session),
    };
    shared.window_for_user(session.unwrap_or(0), hwnd).is_some_and(|hwnd| host_switch_to(shared, hwnd))
}

/// Bring window `hwnd` forward from outside the program's threads: a frame of this process is shown and activated
/// and the change reported to the desktop server; another program's frame
/// is shown and activated through the server. Returns whether it worked.
pub fn host_switch_to(shared: &super::SharedState, hwnd: u32) -> bool {
    if shared.window_mgr.lock_or_recover().is_foreign(hwnd) {
        return switch_to_other_program(shared, hwnd);
    }
    let switched = shared.window_mgr.lock_or_recover().switch_to_frame(hwnd);
    report_host_change(shared);
    switched
}

/// Ctrl+Esc's window list goes to the session's Task Bar when there is one
/// (ADR-0192): `WM_WRPWINDOWLIST` posted to its frame, in this program or
/// another. Whether it went; else the caller shows its own list (no Task
/// Bar, or a package's program, which may post only DDE's messages to
/// other programs).
pub fn window_list_to_taskbar(shared: &super::SharedState) -> bool {
    use super::pm_minmax::WM_WRPWINDOWLIST;
    let remote = {
        let wm = shared.window_mgr.lock_or_recover();
        if wm.taskbar_frame != 0 {
            return wm.post_msg(wm.frame_msg_target(wm.taskbar_frame), WM_WRPWINDOWLIST, 0, 0);
        }
        wm.session_taskbar
    };
    if remote == 0 { return false; }
    let Some(link) = shared.desktop_link.get() else { return false };
    matches!(link.call(remote, WinCall::Post { msg: WM_WRPWINDOWLIST, mp1: 0, mp2: 0 }), Some(WinReply::Value(1)))
}

/// Show and activate `hwnd`, another program's frame, through the desktop
/// server; false without one or when the program does not answer.
pub fn switch_to_other_program(shared: &super::SharedState, hwnd: u32) -> bool {
    shared.desktop_link.get().is_some_and(|link| show_and_activate(link, hwnd))
}

/// Show and activate frame `hwnd` of another program over `link`.
pub(super) fn show_and_activate(link: &crate::desktop::client::DesktopLink, hwnd: u32) -> bool {
    matches!(link.call(hwnd, WinCall::Show { show: true }), Some(WinReply::Value(_)))
        && matches!(link.call(hwnd, WinCall::Activate), Some(WinReply::Value(_)))
}

/// Tell the desktop server what the GUI thread changed in this program's
/// activation or stacking (as `Loader::report_activation` does after an
/// API call), without waiting; the link is not used under the window
/// manager's lock.
pub fn report_host_change(shared: &super::SharedState) {
    send_switch_notes(shared);
    let report = shared.window_mgr.lock_or_recover().take_report();
    if let (Some(report), Some(link)) = (report, shared.desktop_link.get()) {
        link.notify(SERVER_ADDRESS, report);
    }
}

impl WindowManager {
    /// Bring the frame of switch entry `hwnd` forward: shown, on top,
    /// active, `WM_ACTIVATE` to the old and the new frame (as
    /// `WinSetActiveWindow`). False when it is no frame of this process.
    pub(super) fn switch_to_frame(&mut self, hwnd: u32) -> bool {
        let frame = {
            let c = self.client_to_frame(hwnd);
            if self.frame_to_client.contains_key(&c) { c } else { hwnd }
        };
        let is_frame = self.is_frame(frame);
        if !is_frame { return false; }
        // A minimized frame is restored to where it was, as the Window
        // List's Restore does (round four: it was shown still minimized).
        let minimized = self.get_window(frame).is_some_and(|w| w.style & WS_MINIMIZED != 0);
        if minimized && let Some(target) = self.begin_minmax(frame, SWP_RESTORE, None, None) {
            self.finish_minmax(frame, SWP_RESTORE, target);
        }
        if let Some(w) = self.get_window_mut(frame) { w.visible = true; }
        self.activate_frame(frame, true);
        self.mark_all_dirty();
        true
    }
}

impl WindowManager {
    /// The `FCF_TASKLIST` entry of a new frame: its title as bytes in the
    /// thread's codepage (this process's list) or as text (the session's,
    /// told without waiting). A full list leaves the frame without one.
    pub fn add_frame_switch(&mut self, frame: u32, title: Vec<u8>, text: String) {
        self.add_frame_switch_of(frame, title, text, PROG_PM);
    }

    /// [`Self::add_frame_switch`] for a session of program type `prog_type`
    /// (a VIO window's is `PROG_WINDOWABLEVIO`, round eight C1).
    pub fn add_frame_switch_of(&mut self, frame: u32, title: Vec<u8>, text: String, prog_type: u32) {
        match &self.session_link {
            Some(_) => {
                let entry = SwitchEntry {
                    hwnd: frame, visibility: SWL_VISIBLE, jump: SWL_JUMPABLE, prog_type,
                    process: self.switch_list.own_process, session: self.switch_list.own_session, title: text, ..Default::default()
                };
                self.switch_list.notes.push(WinCall::SwitchAdd { entry, auto: true });
                self.switch_list.auto_frames.insert(frame);
            }
            None => { let _ = self.switch_list.add_frame(frame, title, prog_type); }
        }
    }

    /// Windows `doomed` are destroyed: their `FCF_TASKLIST` entries go.
    pub fn forget_switch_windows(&mut self, doomed: &[u32]) {
        self.switch_list.forget_windows(doomed);
        if self.session_link.is_some() {
            // An entry noted and not sent yet goes without a word.
            let notes = &mut self.switch_list.notes;
            notes.retain(|n| !matches!(n, WinCall::SwitchAdd { entry, .. } if doomed.contains(&entry.hwnd)));
            for chunk in doomed.chunks(MAX_HANDLES) {
                notes.push(WinCall::SwitchForget { hwnds: chunk.to_vec() });
            }
        }
    }

    /// What the session's switch list is to be told, oldest first
    /// ([`send_switch_notes`]).
    pub fn take_switch_notes(&mut self) -> Vec<WinCall> {
        std::mem::take(&mut self.switch_list.notes)
    }
}

impl super::Loader {
    /// The session's desktop link, when the switch list is the session's.
    fn session(&self) -> Option<&std::sync::Arc<crate::desktop::client::DesktopLink>> {
        self.shared.desktop_link.get()
    }

    /// Make `call` on the session's services: the reply, or the error code
    /// (`lost` when the server does not answer).
    fn session_call(&self, link: &crate::desktop::client::DesktopLink, call: WinCall, lost: u32)
        -> SwitchResult<WinReply> {
        match link.call(SERVER_ADDRESS, call) {
            Some(WinReply::Error(code)) => Err(code),
            Some(WinReply::Failed) | None => Err(lost),
            Some(r) => Ok(r),
        }
    }

    /// The session's entry for `ctl` (title decoded from the thread's
    /// codepage; `idProcess` and `idSession` 0 are this process's).
    fn to_entry(&self, tid: u32, handle: u32, ctl: &SwControl) -> SwitchEntry {
        let process = if ctl.process == 0 { self.shared.process_id() } else { ctl.process };
        let session = if ctl.session == 0 { self.shared.session_id() } else { ctl.session };
        SwitchEntry {
            handle, hwnd: ctl.hwnd, hwnd_icon: ctl.hwnd_icon, hprog: ctl.hprog, process, session,
            visibility: ctl.visibility, jump: ctl.jump, prog_type: ctl.prog_type,
            title: super::codepage::cp_decode(&ctl.title, self.thread_codepage(tid)),
        }
    }

    /// The `SWCNTRL` of a session entry, its title in the thread's
    /// codepage cut to `MAXNAMEL` bytes.
    fn swcntrl_of(&self, tid: u32, e: &SwitchEntry) -> SwControl {
        let mut title = super::codepage::cp_encode(&e.title, self.thread_codepage(tid));
        title.truncate(MAXNAMEL);
        SwControl {
            hwnd: e.hwnd, hwnd_icon: e.hwnd_icon, hprog: e.hprog, process: e.process, session: e.session,
            visibility: e.visibility, jump: e.jump, title, prog_type: e.prog_type,
        }
    }

    /// The session's switch list, as `(handle, SWCNTRL)`s in the thread's
    /// codepage.
    fn session_switches(&self, tid: u32, link: &crate::desktop::client::DesktopLink)
        -> SwitchResult<Vec<(u32, SwControl)>> {
        match self.session_call(link, WinCall::SwitchList, PMERR_NO_HANDLE)? {
            WinReply::Switches(es) => Ok(es.iter().map(|e| (e.handle, self.swcntrl_of(tid, e))).collect()),
            _ => Err(PMERR_NO_HANDLE),
        }
    }

    /// The switch list as `(handle, SWCNTRL)`s: the session's, or this
    /// process's.
    ///
    /// The entries of a session the user may not choose (`DosSetSession`)
    /// are invisible, so that no list shows them.
    pub(super) fn switch_entries(&self, tid: u32) -> SwitchResult<Vec<(u32, SwControl)>> {
        let mut entries = match self.session() {
            Some(link) => self.session_switches(tid, link)?,
            None => self.shared.window_mgr.lock_or_recover().switch_list.list().map(|(h, c)| (h, c.clone())).collect(),
        };
        let left_out = self.shared.sessions_not_listed();
        for (_, c) in entries.iter_mut().filter(|(_, c)| left_out.contains(&c.session)) {
            (c.visibility, c.jump) = (SWL_INVISIBLE, SWL_NOTJUMPABLE);
        }
        Ok(entries)
    }

    /// Entry `h`.
    fn switch_query(&self, tid: u32, h: u32) -> SwitchResult<SwControl> {
        match self.session() {
            Some(link) => match self.session_call(link, WinCall::SwitchQuery { handle: h }, PMERR_INVALID_SWITCH_HANDLE)? {
                WinReply::Switches(es) if !es.is_empty() => Ok(self.swcntrl_of(tid, &es[0])),
                _ => Err(PMERR_INVALID_SWITCH_HANDLE),
            },
            None => self.shared.window_mgr.lock_or_recover().switch_list.query(h).cloned(),
        }
    }

    /// The `SWCNTRL` at `p`: its window must be a frame (of any program on
    /// the session's desktop; another program's window is not looked at
    /// closer), and its session one there is.
    fn read_swcntrl(&self, tid: u32, p: u32) -> SwitchResult<SwControl> {
        if p == 0 { return Err(PMERR_INVALID_PARM); }
        let bytes = self.guest_read_bytes(p, SWCNTRL_SIZE).ok_or(PMERR_INVALID_PARM)?;
        let arr: [u8; SWCNTRL_SIZE] = bytes.try_into().map_err(|_| PMERR_INVALID_PARM)?;
        let ctl = SwControl::from_bytes(&arr);
        let own_session = {
            let wm = self.shared.window_mgr.lock_or_recover();
            if ctl.hwnd != 0 && !wm.is_frame_window(ctl.hwnd) && !wm.is_foreign(ctl.hwnd) { return Err(PMERR_INVALID_WINDOW); }
            wm.switch_list.own_session
        };
        let known = ctl.session == 0 || ctl.session == own_session || self.shared.is_related_session(ctl.session)
            || self.switch_entries(tid).unwrap_or_default().iter().any(|(_, c)| c.session == ctl.session);
        if known { Ok(ctl) } else { Err(PMERR_INVALID_SESSION_ID) }
    }

    /// A handle, or NULLHANDLE with the error recorded.
    fn switch_handle(&self, tid: u32, r: SwitchResult<u32>) -> u32 {
        r.unwrap_or_else(|code| { self.pm_error(tid, code); 0 })
    }

    /// 0, or the error code (also recorded for `WinGetLastError`).
    fn switch_rc(&self, tid: u32, r: SwitchResult<()>) -> u32 {
        match r {
            Ok(()) => 0,
            Err(code) => { self.pm_error(tid, code); code }
        }
    }

    /// `WinAddSwitchEntry(pswctl)` / `WinCreateSwitchEntry(hab, pswctl)` →
    /// HSWITCH.
    pub fn win_add_switch_entry(&self, tid: u32, p: u32) -> u32 {
        let r = self.read_swcntrl(tid, p).and_then(|ctl| match self.session() {
            Some(link) => {
                let call = WinCall::SwitchAdd { entry: self.to_entry(tid, 0, &ctl), auto: false };
                match self.session_call(link, call, PMERR_NO_SPACE)? {
                    WinReply::Value(h) => Ok(h),
                    _ => Err(PMERR_NO_SPACE),
                }
            }
            None => self.shared.window_mgr.lock_or_recover().switch_list.add(ctl, false),
        });
        self.switch_handle(tid, r)
    }

    /// `WinRemoveSwitchEntry(hsw)` → 0 or the error.
    pub fn win_remove_switch_entry(&self, tid: u32, h: u32) -> u32 {
        let r = match self.session() {
            Some(link) => self.session_call(link, WinCall::SwitchRemove { handle: h }, PMERR_INVALID_SWITCH_HANDLE)
                .map(|_| ()),
            None => self.shared.window_mgr.lock_or_recover().switch_list.remove(h),
        };
        self.switch_rc(tid, r)
    }

    /// `WinChangeSwitchEntry(hsw, pswctl)` → 0 or the error: "leading and
    /// trailing blanks are removed from the title".
    pub fn win_change_switch_entry(&self, tid: u32, h: u32, p: u32) -> u32 {
        // Each lock is released before the next is taken (read_swcntrl
        // locks the window manager too).
        let r = (|| {
            self.switch_query(tid, h)?;
            let mut ctl = self.read_swcntrl(tid, p)?;
            ctl.title = ctl.title.trim_ascii().to_vec();
            match self.session() {
                Some(link) => self.session_call(link, WinCall::SwitchChange { entry: self.to_entry(tid, h, &ctl) },
                                                PMERR_INVALID_SWITCH_HANDLE).map(|_| ()),
                None => self.shared.window_mgr.lock_or_recover().switch_list.change(h, ctl),
            }
        })();
        self.switch_rc(tid, r)
    }

    /// `WinQuerySwitchEntry(hsw, pswctl)` → 0 or the error.
    pub fn win_query_switch_entry(&self, tid: u32, h: u32, p: u32) -> u32 {
        let r = (|| {
            let bytes = self.switch_query(tid, h)?.to_bytes();
            if p == 0 { return Err(PMERR_INVALID_PARM); }
            self.guest_write_bytes(p, &bytes).ok_or(PMERR_INVALID_PARM)
        })();
        self.switch_rc(tid, r)
    }

    /// `WinQuerySwitchHandle(hwnd, pid)` → the entry of `hwnd` (or of its
    /// frame), or for NULLHANDLE the first of process `pid` (0: this one).
    pub fn win_query_switch_handle(&self, tid: u32, hwnd: u32, pid: u32) -> u32 {
        let (hwnds, pid) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let hwnds = if hwnd == 0 { Vec::new() } else { vec![hwnd, wm.find_frame_for_hwnd(hwnd)] };
            (hwnds, if pid == 0 { wm.switch_list.own_process } else { pid })
        };
        let r = match self.session() {
            Some(link) => match self.session_call(link, WinCall::SwitchHandle { hwnds, pid }, PMERR_NO_HANDLE) {
                Ok(WinReply::Value(h)) => Ok(h),
                Ok(_) => Err(PMERR_NO_HANDLE),
                Err(e) => Err(e),
            },
            None => self.shared.window_mgr.lock_or_recover().switch_list.handle_for(&hwnds, pid).ok_or(PMERR_NO_HANDLE),
        };
        self.switch_handle(tid, r)
    }

    /// `WinQuerySwitchList(hab, pswblk, cbDataLength)` → the number of
    /// entries; with a buffer, the number written to its `SWBLOCK`. A
    /// buffer smaller than the `SWBLOCK` header (1–3 bytes) fails with
    /// `PMERR_INVALID_PARM`: the header alone would overrun it.
    pub fn win_query_switch_list(&self, tid: u32, p: u32, cb: u32) -> u32 {
        let entries = match self.switch_entries(tid) {
            Ok(e) => e,
            Err(code) => { self.pm_error(tid, code); return 0; }
        };
        if p == 0 || cb == 0 {
            return entries.len() as u32;
        }
        if (cb as usize) < SWBLOCK_HEADER {
            self.pm_error(tid, PMERR_INVALID_PARM);
            return 0;
        }
        let (bytes, n) = switch_block(entries.iter().map(|(h, c)| (*h, c)), cb as usize);
        match self.guest_write_bytes(p, &bytes) {
            Some(()) => n,
            None => { self.pm_error(tid, PMERR_INVALID_PARM); 0 }
        }
    }

    /// The task-list title of session `sid` (0: the caller's; its own
    /// switch entry's when it has one).
    fn session_title(&self, tid: u32, sid: u32) -> SwitchResult<Vec<u8>> {
        let (process, session) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            (wm.switch_list.own_process, wm.switch_list.own_session)
        };
        let mut entries = self.switch_entries(tid)?;
        let at = entries.iter().position(|(_, c)| sid == 0 && c.process == process)
            .or_else(|| entries.iter().position(|(_, c)| c.session == if sid == 0 { session } else { sid }));
        at.map(|at| entries.swap_remove(at).1.title).ok_or(PMERR_INVALID_SESSION_ID)
    }

    /// `WinQuerySessionTitle(hab, sid, pszTitle, cbTitle)` /
    /// `WinQueryTaskTitle(sid, pszTitle, cbTitle)` → 0, or the error: the
    /// title, cut to `cb - 1` bytes and a NUL.
    pub fn win_query_session_title(&self, tid: u32, sid: u32, psz: u32, cb: u32) -> u32 {
        let r = (|| {
            if psz == 0 || cb == 0 { return Err(PMERR_INVALID_PARAMETERS); }
            let mut title = self.session_title(tid, sid)?;
            title.truncate(cb as usize - 1);
            title.push(0);
            self.guest_write_bytes(psz, &title).ok_or(PMERR_INVALID_PARAMETERS)
        })();
        self.switch_rc(tid, r)
    }

    /// `WinQueryTaskSizePos(hab, sid, pswp)` → 0 or the error: where the session's
    /// next window goes — `WinStartApp`'s `swpInitial` while the first
    /// frame has not taken it, else the next frame's default place and
    /// size (`SWP_SIZE | SWP_MOVE`).
    pub fn win_query_task_size_pos(&self, tid: u32, sid: u32, pswp: u32) -> u32 {
        if pswp == 0 { return self.switch_rc(tid, Err(PMERR_INVALID_PARAMETERS)); }
        if sid != 0 && self.session_title(tid, sid).is_err() { return self.switch_rc(tid, Err(PMERR_INVALID_SESSION_ID)); }
        let (x, y, cx, cy) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            match wm.start_options.as_ref().and_then(|s| s.swp).filter(|s| s.3 > 0 && s.4 > 0) {
                Some((_, x, y, cx, cy)) => (x, y, cx, cy),
                None => {
                    let (x, y) = default_frame_pos(wm.frame_to_client.len(), FRAME_DEFAULT_CX, FRAME_DEFAULT_CY,
                                                   wm.work_area());
                    (x, y, FRAME_DEFAULT_CX, FRAME_DEFAULT_CY)
                }
            }
        };
        let words = [SWP_SIZE | SWP_MOVE, cy as u32, cx as u32, y as u32, x as u32, HWND_TOP, 0, 0, 0];
        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        self.switch_rc(tid, self.guest_write_bytes(pswp, &bytes).ok_or(PMERR_INVALID_PARAMETERS))
    }

    /// `WinSwitchToProgram(hsw)` → 0 or the error. Another program's frame
    /// is shown and activated through the desktop server. The window of a
    /// session that is bonded to the entry's comes instead, and one the user
    /// may not choose does not come (`DosSetSession`).
    pub fn win_switch_to_program(&self, tid: u32, h: u32) -> u32 {
        let r = (|| {
            let entry = self.switch_query(tid, h)?;
            let hwnd = self.shared.window_for_user(entry.session, entry.hwnd).ok_or(PMERR_INVALID_WINDOW)?;
            if self.shared.window_mgr.lock_or_recover().is_foreign(hwnd) {
                return if self.switch_to_other_program(hwnd) { Ok(()) } else { Err(PMERR_INVALID_WINDOW) };
            }
            if self.shared.window_mgr.lock_or_recover().switch_to_frame(hwnd) { Ok(()) } else { Err(PMERR_INVALID_WINDOW) }
        })();
        self.switch_rc(tid, r)
    }

    /// The window list (`SC_TASKMANAGER`, Ctrl+Esc) for window `hwnd`: the
    /// visible entries of the switch list in a pop-up menu in the middle
    /// of the desktop; the item chosen comes back to `hwnd` as
    /// `WM_SYSCOMMAND(SC_WINDOWLIST_FIRST + n)` ([`Self::window_list_pick`]).
    pub(super) fn show_window_list(&self, tid: u32, hwnd: u32) {
        if window_list_to_taskbar(&self.shared) { return; }
        let Ok(entries) = self.switch_entries(tid) else { return };
        let shown: Vec<(u32, SwControl)> = entries.into_iter()
            .filter(|(_, c)| c.visibility & SWL_VISIBLE != 0)
            .take(MAX_WINDOW_LIST_ITEMS).collect();
        if shown.is_empty() { return; }
        let cp = self.thread_codepage(tid);
        let items: Vec<super::pm_types::MenuItem> = shown.iter().enumerate().map(|(i, (_, c))| {
            super::pm_types::MenuItem {
                id: (SC_WINDOWLIST_FIRST + i as u32) as u16, style: MIS_TEXT | MIS_SYSCOMMAND,
                attr: 0, text: super::codepage::cp_decode(&c.title, cp), children: Vec::new(), image: None, row_h: 0, col_w: 0, handle: 0,
            }
        }).collect();
        let (dw, dh) = desktop_size();
        let mut wm = self.shared.window_mgr.lock_or_recover();
        wm.window_list = shown.iter().map(|(h, _)| *h).collect();
        let Some(tx) = wm.gui_tx.as_ref() else { return };
        let request = crate::gui::message::PopupRequest {
            owner: hwnd, items, face: crate::gui::font::FontSpec::system(), x: dw as i32 / 2 - WINDOW_LIST_HALF_WIDTH, y: dh as i32 / 2,
            position_on_item: false, item: Some(SC_WINDOWLIST_FIRST), default: None, menu: 0, buttons: 1, button_down: false, drops_down: false,
        };
        let _ = tx.send(crate::gui::GUIMessage::PopupMenu(request));
    }

    /// `WM_SYSCOMMAND(cmd)` default processing for an item of the window
    /// list: switch to its program. Returns whether `cmd` was one.
    pub(super) fn window_list_pick(&self, tid: u32, cmd: u32) -> bool {
        if !(SC_WINDOWLIST_FIRST..SC_WINDOWLIST_FIRST + MAX_WINDOW_LIST_ITEMS as u32).contains(&cmd) {
            return false;
        }
        let h = self.shared.window_mgr.lock_or_recover().window_list.get((cmd - SC_WINDOWLIST_FIRST) as usize).copied();
        if let Some(h) = h {
            self.win_switch_to_program(tid, h);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::Loader;

    fn ctl(hwnd: u32, title: &str) -> SwControl {
        SwControl { hwnd, title: title.as_bytes().to_vec(), visibility: SWL_VISIBLE, jump: SWL_JUMPABLE,
                    ..Default::default() }
    }

    /// Code review 2026-12-08: a frame's session switch entry was sent on
    /// the desktop link under the window manager's lock. It is kept and
    /// sent once the lock is let go; one forgotten before it went is
    /// dropped.
    #[test]
    fn session_switch_entries_go_out_after_the_lock() {
        use crate::desktop::client::DesktopLink;
        use crate::desktop::proto::{ClientMsg, ServerMsg, PROTOCOL_VERSION};
        use crate::desktop::transport::Conn;
        let (client, server) = Conn::pair().unwrap();
        let t = std::thread::spawn(move || {
            let _ = server.recv().unwrap().unwrap(); // Hello
            server.send(&ServerMsg::Welcome { version: PROTOCOL_VERSION, slot: 4, width: 800, height: 600,
                                              frame_ns: 16_666_667, scale: 1000, text_scale: 1000 }.encode(), None).unwrap();
            server
        });
        let link = DesktopLink::handshake(client).unwrap();
        let server = t.join().unwrap();
        server.set_recv_timeout(Some(std::time::Duration::from_millis(100))).unwrap();
        let l = Loader::new_mock();
        let _ = l.shared.desktop_link.set(link.clone());
        {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            wm.session_link = Some(link);
            wm.add_frame_switch(0x4_1000, b"gone".to_vec(), "gone".into());
            wm.add_frame_switch(0x4_2000, b"kept".to_vec(), "kept".into());
            wm.forget_switch_windows(&[0x4_1000]);
        }
        assert!(server.recv().is_err(), "nothing sent under the lock");
        send_switch_notes(&l.shared);
        let mut got = Vec::new();
        while let Ok(Some((p, _))) = server.recv() {
            if let Ok(ClientMsg::Call { call, .. }) = ClientMsg::decode(&p) { got.push(call); }
        }
        assert!(matches!(&got[..], [WinCall::SwitchAdd { entry, .. }, WinCall::SwitchForget { hwnds }]
                         if entry.title == "kept" && hwnds == &[0x4_1000]), "{got:?}");
        assert!(l.shared.window_mgr.lock_or_recover().take_switch_notes().is_empty());
    }

    #[test]
    fn swcntrl_layout_round_trips() {
        assert_eq!(SWCNTRL_SIZE, 96);
        assert_eq!(SWENTRY_SIZE, 100);
        let c = SwControl { hwnd: 1, hwnd_icon: 2, hprog: 3, process: 4, session: 5, visibility: 6,
                            jump: 7, title: b"Title".to_vec(), prog_type: 9 };
        let b = c.to_bytes();
        assert_eq!(&b[SWC_TITLE..SWC_TITLE + 6], b"Title\0");
        assert_eq!(field(&b, SWC_PROG_TYPE), 9);
        assert_eq!(SwControl::from_bytes(&b), c);
        // An unterminated title is cut to MAXNAMEL.
        let mut long = [b'x'; SWCNTRL_SIZE];
        long[..SWC_TITLE].fill(0);
        assert_eq!(SwControl::from_bytes(&long).title.len(), MAXNAMEL);
    }

    #[test]
    fn entries_of_this_process_carry_its_own_id() {
        let mut list = SwitchList { own_process: 123, ..Default::default() };
        let a = list.add(ctl(0x1000, "A"), false).unwrap();
        assert_eq!(list.query(a).unwrap().process, 123);
        list.change(a, ctl(0x1000, "A2")).unwrap();
        assert_eq!(list.query(a).unwrap().process, 123);
        assert_eq!(list.handle_for(&[], 123), Some(a));
        assert_eq!(list.handle_for(&[], PROCESS_ID), None);
    }

    #[test]
    fn entries_are_added_changed_queried_and_removed() {
        let mut list = SwitchList::default();
        let a = list.add(ctl(0x1000, "A"), false).unwrap();
        let b = list.add(ctl(0x2000, "B"), false).unwrap();
        assert_ne!(a, b);
        assert_eq!(list.query(a).unwrap().process, PROCESS_ID);
        list.change(a, ctl(0x1000, "A2")).unwrap();
        assert_eq!(list.query(a).unwrap().title, b"A2");
        assert_eq!(list.handle_for(&[0x2000], 0), Some(b));
        assert_eq!(list.handle_for(&[0x3000, 0x1000], 0), Some(a));
        assert_eq!(list.handle_for(&[], PROCESS_ID), Some(a));
        assert_eq!(list.handle_for(&[], 7), None);
        list.remove(a).unwrap();
        assert_eq!(list.remove(a), Err(PMERR_INVALID_SWITCH_HANDLE));
        assert_eq!(list.query(a), Err(PMERR_INVALID_SWITCH_HANDLE));
        assert_eq!(list.change(a, ctl(0, "")), Err(PMERR_INVALID_SWITCH_HANDLE));
        assert_eq!(list.len(), 1);
    }

    #[test]
    fn the_list_is_bounded() {
        let mut list = SwitchList::default();
        for _ in 0..MAX_SWITCH_ENTRIES { list.add(ctl(0, "x"), false).unwrap(); }
        assert_eq!(list.add(ctl(0, "x"), false), Err(PMERR_NO_SPACE));
    }

    #[test]
    fn frame_entries_go_with_their_frame() {
        let mut list = SwitchList::default();
        let auto = list.add_frame(0x1000, b"Frame".to_vec(), PROG_PM).unwrap();
        let own = list.add(ctl(0x1000, "Own"), false).unwrap();
        assert_eq!(list.query(auto).unwrap().prog_type, PROG_PM);
        list.forget_windows(&[0x1000]);
        assert!(list.query(auto).is_err());
        assert!(list.query(own).is_ok());
    }

    #[test]
    fn switch_blocks_hold_what_fits() {
        let mut list = SwitchList::default();
        let a = list.add(ctl(1, "A"), false).unwrap();
        list.add(ctl(2, "B"), false).unwrap();
        let (b, n) = switch_block(list.list(), SWBLOCK_HEADER + SWENTRY_SIZE + 10);
        assert_eq!(n, 1);
        assert_eq!(b.len(), SWBLOCK_HEADER + SWENTRY_SIZE);
        assert_eq!(field(&b, 0), 1);
        assert_eq!(field(&b, 4), a);
        assert_eq!(field(&b, 8), 1);
        let (b, n) = switch_block(list.list(), 2);
        assert_eq!((b.len(), n), (SWBLOCK_HEADER, 0));
    }

    const TID: u32 = 1;
    const CTL: u32 = 0x0010_0000;
    const BLOCK: u32 = 0x0010_1000;

    #[test]
    fn session_titles_and_the_next_window_place() {
        let l = Loader::new_mock();
        let title = 0x0010_0800;
        // The caller's session: its own entry's title, cut to the buffer.
        assert_eq!(l.win_query_session_title(TID, 0, title, 16), PMERR_INVALID_SESSION_ID, "no entry yet");
        l.guest_write_bytes(CTL, &ctl(0, "My program").to_bytes()).unwrap();
        assert_ne!(l.win_add_switch_entry(TID, CTL), 0);
        assert_eq!(l.win_query_session_title(TID, 0, title, 16), 0);
        assert_eq!(l.guest_read_bytes(title, 11).unwrap(), b"My program\0");
        assert_eq!(l.win_query_session_title(TID, 0, title, 3), 0);
        assert_eq!(l.guest_read_bytes(title, 3).unwrap(), b"My\0");
        assert_eq!(l.win_query_session_title(TID, 0, 0, 3), PMERR_INVALID_PARAMETERS);
        // Another session by its id.
        let mut other = ctl(0, "Other");
        other.session = 9;
        l.guest_write_bytes(CTL, &other.to_bytes()).unwrap();
        assert_eq!(l.win_add_switch_entry(TID, CTL), 0, "no such session yet");
        assert_eq!(l.shared.pm_errors.take(TID) & 0xFFFF, PMERR_INVALID_SESSION_ID);
        l.shared.window_mgr.lock_or_recover().switch_list.add(other, false).unwrap();
        assert_ne!(l.win_add_switch_entry(TID, CTL), 0, "a session of the list");
        assert_eq!(l.win_query_session_title(TID, 9, title, 16), 0);
        assert_eq!(l.guest_read_bytes(title, 6).unwrap(), b"Other\0");
        assert_eq!(l.win_query_session_title(TID, 8, title, 16), PMERR_INVALID_SESSION_ID);
        // The next window's place: the default, or WinStartApp's swpInitial.
        let swp = 0x0010_0900;
        let word = |i: u32| l.guest_read::<u32>(swp + 4 * i).unwrap();
        assert_eq!(l.win_query_task_size_pos(TID, 0, swp), 0);
        assert_eq!((word(0), word(2), word(1)), (SWP_SIZE | SWP_MOVE, FRAME_DEFAULT_CX as u32, FRAME_DEFAULT_CY as u32));
        l.shared.window_mgr.lock_or_recover().start_options = Some(super::super::pm_startapp::StartOptions {
            options: 0, swp: Some((SWP_SIZE | SWP_MOVE, 10, 20, 300, 200)), title: None, icon: None });
        assert_eq!(l.win_query_task_size_pos(TID, 0, swp), 0);
        assert_eq!((word(4), word(3), word(2), word(1)), (10, 20, 300, 200));
        assert_eq!(l.win_query_task_size_pos(TID, 8, swp), PMERR_INVALID_SESSION_ID, "no such session");
        assert_eq!(l.shared.pm_errors.take(TID) & 0xFFFF, PMERR_INVALID_SESSION_ID);
    }

    #[test]
    fn api_calls_read_and_write_guest_structures() {
        let l = Loader::new_mock();
        l.guest_write_bytes(CTL, &ctl(0, "Mine").to_bytes()).unwrap();
        let h = l.win_add_switch_entry(TID, CTL);
        assert_ne!(h, 0);
        assert_eq!(l.win_query_switch_list(TID, 0, 0), 1);
        assert_eq!(l.win_query_switch_list(TID, BLOCK, 4096), 1);
        assert_eq!(l.guest_read::<u32>(BLOCK), Some(1));
        assert_eq!(l.guest_read::<u32>(BLOCK + 4), Some(h));
        assert_eq!(l.win_query_switch_handle(TID, 0, 0), h);
        l.guest_write_bytes(CTL, &ctl(0, "  Changed ").to_bytes()).unwrap();
        assert_eq!(l.win_change_switch_entry(TID, h, CTL), 0);
        l.guest_write_bytes(CTL, &[0u8; SWCNTRL_SIZE]).unwrap();
        assert_eq!(l.win_query_switch_entry(TID, h, CTL), 0);
        assert_eq!(l.guest_read_bytes(CTL + SWC_TITLE as u32, 8).unwrap(), b"Changed\0");
        // A window handle that is no window.
        l.guest_write_bytes(CTL, &ctl(0x7777, "Bad").to_bytes()).unwrap();
        assert_eq!(l.win_add_switch_entry(TID, CTL), 0);
        assert_eq!(l.shared.pm_errors.take(TID) & 0xFFFF, PMERR_INVALID_WINDOW);
        assert_eq!(l.win_add_switch_entry(TID, 0), 0);
        // A window that is no frame.
        let plain = l.shared.window_mgr.lock_or_recover().create_window("ANY".into(), 0, 0);
        l.guest_write_bytes(CTL, &ctl(plain, "Bad").to_bytes()).unwrap();
        assert_eq!(l.win_add_switch_entry(TID, CTL), 0);
        assert_eq!(l.shared.pm_errors.take(TID) & 0xFFFF, PMERR_INVALID_WINDOW);
        // The entry has no frame to switch to.
        assert_eq!(l.win_switch_to_program(TID, h), PMERR_INVALID_WINDOW);
        assert_eq!(l.win_remove_switch_entry(TID, h), 0);
        assert_eq!(l.win_remove_switch_entry(TID, h), PMERR_INVALID_SWITCH_HANDLE);
        assert_eq!(l.win_query_switch_handle(TID, 0, 0), 0);
        assert_eq!(l.shared.pm_errors.take(TID) & 0xFFFF, PMERR_NO_HANDLE);
    }

    #[test]
    fn a_list_the_desktop_does_not_give_is_no_handle() {
        use crate::desktop::client::DesktopLink;
        use crate::desktop::proto::{ServerMsg, PROTOCOL_VERSION};
        let (client, server) = crate::desktop::transport::Conn::pair().unwrap();
        let t = std::thread::spawn(move || {
            let _ = server.recv().unwrap().unwrap(); // Hello
            server.send(&ServerMsg::Welcome { version: PROTOCOL_VERSION, slot: 4, width: 800, height: 600,
                                              frame_ns: 16_666_667, scale: 1000, text_scale: 1000 }.encode(), None).unwrap();
        });
        let l = Loader::new_mock();
        let _ = l.shared.desktop_link.set(DesktopLink::handshake(client).unwrap());
        t.join().unwrap(); // the server is gone
        assert_eq!(l.win_query_switch_list(TID, 0, 0), 0);
        assert_eq!(l.shared.pm_errors.take(TID) & 0xFFFF, PMERR_NO_HANDLE);
        assert_eq!(l.win_query_session_title(TID, 0, BLOCK, 16), PMERR_NO_HANDLE);
    }

    /// Code review 2026-12-04: a buffer of 1–3 bytes still got the 4-byte
    /// SWBLOCK header, writing past its end. It now fails untouched.
    #[test]
    fn a_switch_list_buffer_smaller_than_its_header_is_refused() {
        let l = Loader::new_mock();
        l.guest_write_bytes(CTL, &ctl(0, "Mine").to_bytes()).unwrap();
        assert_ne!(l.win_add_switch_entry(TID, CTL), 0);
        for cb in 1..SWBLOCK_HEADER as u32 {
            l.guest_write_bytes(BLOCK, &[0xEE; 8]).unwrap();
            assert_eq!(l.win_query_switch_list(TID, BLOCK, cb), 0, "cb {cb}");
            assert_eq!(l.shared.pm_errors.take(TID) & 0xFFFF, PMERR_INVALID_PARM);
            assert_eq!(l.guest_read_bytes(BLOCK, 8).unwrap(), [0xEE; 8], "nothing written");
        }
        assert_eq!(l.win_query_switch_list(TID, BLOCK, SWBLOCK_HEADER as u32), 0, "room for no entry");
        assert_eq!(l.guest_read::<u32>(BLOCK), Some(0));
    }

    #[test]
    fn the_window_list_shows_visible_entries_and_switches_to_the_one_chosen() {
        use crate::gui::{create_gui_channel, GUIMessage};
        let l = Loader::new_mock();
        let (tx, rx) = create_gui_channel();
        let (frame, other) = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            wm.gui_tx = Some(tx);
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(TID, hmq);
            wm.register_class("App".into(), 0x1234, 0);
            let mut std = || {
                let f = wm.create_window("App".into(), HWND_DESKTOP, hmq);
                let c = wm.create_window("App".into(), f, hmq);
                wm.frame_to_client.insert(f, c);
                f
            };
            let (a, b) = (std(), std());
            wm.add_frame_switch(a, b"Program A".to_vec(), "Program A".into());
            wm.add_frame_switch(b, b"Program B".to_vec(), "Program B".into());
            let hidden = wm.switch_list.add(SwControl { hwnd: b, visibility: 0, ..ctl(b, "hidden") }, false).unwrap();
            assert_ne!(hidden, 0);
            wm.z_push_top(a);
            wm.start_active(a);
            (a, b)
        };
        l.show_window_list(TID, frame);
        let Some(GUIMessage::PopupMenu(r)) = rx.try_iter().next() else { panic!("a pop-up menu") };
        assert_eq!(r.owner, frame);
        let titles: Vec<&str> = r.items.iter().map(|i| i.text.as_str()).collect();
        assert_eq!(titles, vec!["Program A", "Program B"], "the hidden entry left out");
        assert_eq!(r.items[1].id as u32, SC_WINDOWLIST_FIRST + 1);
        assert_ne!(r.items[1].style & MIS_SYSCOMMAND, 0, "comes back as WM_SYSCOMMAND");
        // Choosing "Program B" makes it the active frame.
        assert!(l.window_list_pick(TID, SC_WINDOWLIST_FIRST + 1));
        assert_eq!(l.shared.window_mgr.lock_or_recover().focused_hwnd(), other);
        assert!(!l.window_list_pick(TID, SC_CLOSE), "other commands are not the list's");
    }

    /// Round five P2: a FCF_TASKLIST frame's entry follows its title
    /// (WinSetWindowText): this process's list at once, the session's as
    /// a retitle made after the notes before it, the last title per frame,
    /// dropped with the frame; an entry the program added keeps its own.
    #[test]
    fn a_frames_entry_follows_its_title() {
        let l = Loader::new_mock();
        let (frame, other) = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            let f = wm.create_window("WC_FRAME".into(), HWND_DESKTOP, hmq);
            let o = wm.create_window("WC_FRAME".into(), HWND_DESKTOP, hmq);
            wm.add_frame_switch(f, b"Old".to_vec(), "Old".into());
            wm.switch_list.add(ctl(o, "mine"), false).unwrap();
            (f, o)
        };
        l.set_window_text(frame, "New title".into());
        l.set_window_text(other, "Changed".into());
        let wm = l.shared.window_mgr.lock_or_recover();
        let titles: Vec<Vec<u8>> = wm.switch_list.list().map(|(_, c)| c.title.clone()).collect();
        assert_eq!(titles, vec![b"New title".to_vec(), b"mine".to_vec()]);
        drop(wm);
        // The session's: queued, the last title per frame, gone with it.
        let mut list = SwitchList::default();
        list.auto_frames.insert(7);
        list.retitle_frame(7, Vec::new(), "one".into());
        list.retitle_frame(7, Vec::new(), "two".into());
        list.retitle_frame(9, Vec::new(), "not an entry of ours".into());
        assert_eq!(list.retitles, vec![(7, "two".to_string())]);
        list.forget_windows(&[7]);
        assert!(list.retitles.is_empty() && list.auto_frames.is_empty());
    }

    /// ADR-0192: with a Task Bar in this program, the window list is the
    /// bar's (`WM_WRPWINDOWLIST` posted to it), not the built-in pop-up;
    /// without one, nor a session's, it stays the built-in.
    #[test]
    fn the_window_list_goes_to_the_task_bar() {
        use crate::gui::{create_gui_channel, GUIMessage};
        use super::super::pm_minmax::WM_WRPWINDOWLIST;
        let l = Loader::new_mock();
        let (tx, rx) = create_gui_channel();
        let (frame, bar_client) = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            wm.gui_tx = Some(tx);
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(TID, hmq);
            wm.register_class("App".into(), 0x1234, 0);
            let mut std = || {
                let f = wm.create_window("App".into(), HWND_DESKTOP, hmq);
                let c = wm.create_window("App".into(), f, hmq);
                wm.frame_to_client.insert(f, c);
                (f, c)
            };
            let ((a, _), (bar, bar_client)) = (std(), std());
            wm.add_frame_switch(a, b"Program A".to_vec(), "Program A".into());
            wm.set_taskbar_frame(bar);
            (a, bar_client)
        };
        l.show_window_list(TID, frame);
        assert!(rx.try_iter().next().is_none(), "no built-in pop-up");
        {
            let wm = l.shared.window_mgr.lock_or_recover();
            let mq = wm.get_mq(wm.find_hmq_for_hwnd(bar_client).unwrap()).unwrap();
            assert!(mq.lock_or_recover().messages.iter().any(|m| m.hwnd == bar_client && m.msg == WM_WRPWINDOWLIST),
                    "posted to the bar's window");
        }
        l.shared.window_mgr.lock_or_recover().set_taskbar_frame(0);
        l.show_window_list(TID, frame);
        assert!(matches!(rx.try_iter().next(), Some(GUIMessage::PopupMenu(_))), "the built-in one again");
    }

    #[test]
    fn ctrl_esc_is_the_window_list() {
        use super::super::pm_dialog::{accel_matches, SYSTEM_ACCELS};
        // WM_CHAR: KC_VIRTUALKEY | KC_CTRL, VK_ESC in mp2's high word.
        let (mp1, mp2) = (KC_VIRTUALKEY | KC_CTRL, VK_ESC << 16);
        let hit = SYSTEM_ACCELS.iter().find(|e| accel_matches(e, mp1, mp2)).expect("Ctrl+Esc");
        assert_eq!(u32::from(hit.cmd), SC_TASKMANAGER);
    }
}
