// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Signal exceptions: `DosSendSignalException` (DOSCALLS 379),
//! `DosSetSignalExceptionFocus` (378), `DosAcknowledgeSignalException` (418)
//! and the delivery of `XCPT_SIGNAL` to thread 1; `DosKillProcess` (235);
//! the end of a process asked for from outside (a closed session, the end
//! of piped keyboard input, a fault no handler can see).
//!
//! Behaviour from IBM's *Control Program Programming Reference* and
//! *Programming Guide* (OS/2 Warp 4 Toolkit, "Signal Exceptions",
//! "Handling Signal Exceptions", "XCPT_SIGNAL", "DosKillProcess"):
//! - `XCPT_SIGNAL` (`ExceptionInfo[0]` = `XCPT_SIGNAL_INTR` 1 Ctrl+C,
//!   `XCPT_SIGNAL_KILLPROC` 3, `XCPT_SIGNAL_BREAK` 4) goes only to thread 1
//!   of the receiving process, through its exception handlers; its default
//!   action — no handler returns `XCPT_CONTINUE_EXECUTION` — ends the process;
//! - INTR and BREAK are delivered only while the process's focus counter
//!   (`DosSetSignalExceptionFocus`: +1 for `SIG_SETFOCUS`, −1 for
//!   `SIG_UNSETFOCUS`, `ERROR_ALREADY_RESET` at 0, `ERROR_NESTING_TOO_DEEP`
//!   above 65535) is above 0; otherwise the process is ended;
//! - after a signal of a type was delivered, further ones of that type are
//!   held until a handler returns `XCPT_CONTINUE_EXECUTION` or the process
//!   calls `DosAcknowledgeSignalException`; only one is held, they are not
//!   queued;
//! - `DosSendSignalException(pid, ulException)` sends INTR or BREAK to
//!   another process (`ERROR_INVALID_SIGNAL_NUMBER` for other numbers,
//!   `ERROR_INVALID_PROCID` for an unknown process);
//! - `DosKillProcess(ulAction, pid)` flags the process (`DKP_PROCESS`) or
//!   it and its descendants (`DKP_PROCESSTREE`) for termination: it gets
//!   `XCPT_SIGNAL_KILLPROC`, and its exit-list routines run with
//!   `TC_KILLPROCESS`; the call returns without waiting; errors
//!   `ERROR_INVALID_DATA` (bad action), `ERROR_ZOMBIE_PROCESS` (ended, not
//!   yet waited for), `ERROR_INVALID_PROCID`; the parent's `DosWaitChild`
//!   reports `TC_KILLPROCESS` in `codeTerminate`.
//!
//! In Warpine a child process is another host process running Warpine; a
//! signal reaches it as a host real-time signal (`host_signal.rs`). The
//! process itself (its own PID) can also be signalled.
//!
//! Warpine's choices where the documents say nothing:
//! - a signal reaches thread 1 when it next leaves guest code: at once if
//!   it runs guest code (it is kicked); a blocking call it waits in is
//!   interrupted (`interrupt.rs`) — the calls documented with
//!   `ERROR_INTERRUPT` return it after the handler continued, the others
//!   are started again;
//! - it is held while thread 1 runs 16-bit code, while its stack has no
//!   room for the handler frame, and while the exit list runs;
//! - a process ended by a signal ends with exit code 1, its exit-list
//!   routines get `TC_KILLPROCESS`;
//! - with thread 1 ended (other threads still running) a signal whose
//!   default action applies ends the process at once;
//! - a process asked to end from outside (`XCPT_SIGNAL_KILLPROC` from
//!   `DosKillProcess` or the host's `SIGTERM`, its session closed) gets
//!   `KILL_GRACE` to do so; then it ends without waiting for its handlers
//!   or exit list. A parent's `DosKillProcess` also ends the child's host
//!   process (`SIGKILL` through a pidfd) if it is still there
//!   `KILL_GRACE_PARENT_MARGIN` later. A second request to end a session
//!   ends it at once. The built-in `CMD.EXE` is no guest code: it looks at
//!   [`asked_to_end`] itself, asks the program it runs to end, and ends;
//! - `DosKillProcess(DKP_PROCESSTREE)` on a child is passed on by that
//!   child to its own children before it handles its own signal; a
//!   grandchild cannot be named (`ERROR_INVALID_PROCID`), so
//!   `ERROR_NOT_DESCENDANT` is never returned.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use super::constants::*;
use super::host_signal::{HostRequest, InTurn, ProcessHandle};
use super::mutex_ext::MutexExt;
use super::threads::MAIN_TID;
use super::vm_backend::VcpuBackend;
use super::{ApiResult, FaultContext, SharedState};
use log::{debug, warn};

/// The session table naming each screen group's signal focus (ADR-0093
/// addendum): lines `<process group> <package> <host pid> <start time>`.
pub const SIGNAL_FOCUS_TABLE: &str = "sigfocus";
/// Most screen groups the table names (the oldest are dropped beyond).
pub const MAX_FOCUS_ENTRIES: usize = 256;
/// The table's largest size: a line is at most three 20-digit numbers and
/// a package ID.
const MAX_FOCUS_TABLE: usize = MAX_FOCUS_ENTRIES * (64 + crate::wap::manifest::MAX_ID);
/// Set for a detached process (`DosExecPgm`'s `EXEC_BACKGROUND`) and what
/// it starts: it belongs to no screen group, so it never takes the
/// terminal's signal focus (code review 2026-12-08).
pub const DETACHED_ENV: &str = "WARPINE_DETACHED";

/// A screen group, as the focus table names it: the host process group
/// (which a terminal sends Ctrl+C to as a whole and `DosExecPgm`'s
/// children share) and the package of its processes (`-` outside
/// packages): a package's processes are a screen group of their own,
/// apart from the program that started them (code review 2026-12-08: a
/// package took Ctrl+C from the terminal's program).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FocusKey {
    pub group: i32,
    pub package: String,
}

/// The entries of a signal-focus table (malformed lines skipped, at most
/// `MAX_FOCUS_ENTRIES`; it is read from a file other processes write).
pub fn parse_focus_table(bytes: &[u8]) -> Vec<(FocusKey, super::session_threads::Identity)> {
    let text = String::from_utf8_lossy(bytes);
    text.lines().filter_map(|l| {
        let mut f = l.split(' ');
        let group = f.next()?.parse().ok()?;
        let package = f.next().filter(|p| !p.is_empty())?.to_string();
        let pid = f.next()?.parse().ok()?;
        let start = f.next()?.parse().ok()?;
        f.next().is_none().then_some((FocusKey { group, package }, super::session_threads::Identity { pid, start }))
    }).take(MAX_FOCUS_ENTRIES).collect()
}

/// The table holding `entries`.
pub fn format_focus_table(entries: &[(FocusKey, super::session_threads::Identity)]) -> Vec<u8> {
    entries.iter().map(|(k, w)| format!("{} {} {} {}\n", k.group, k.package, w.pid, w.start))
        .collect::<String>().into_bytes()
}

/// Whether a process of process group `own` is in the background of its
/// controlling terminal, `foreground` being the terminal's foreground
/// process group (`None` without one): the terminal's Ctrl+C does not
/// reach it, so a `SIGINT` it gets was sent to it alone (`terminal_signal`).
/// Only that test looks at the foreground (code review 2026-12-08, round 2:
/// a background job, `warpine cmd.exe &`, keeps its screen group, its
/// signal focus and typed Ctrl+C).
pub fn in_background(own: i32, foreground: Option<i32>) -> bool {
    matches!(foreground, Some(fg) if fg != own)
}

/// Whether this process is in the background of its terminal.
fn this_in_background() -> bool {
    #[cfg(test)]
    if let Some(b) = TEST_BACKGROUND.with(|b| b.get()) { return b; }
    // SAFETY: getpgrp takes no arguments and cannot fail.
    in_background(unsafe { libc::getpgrp() }, terminal_foreground())
}

/// The foreground process group of this process's controlling terminal,
/// as one of its standard handles shows it (`None`: none is a terminal).
fn terminal_foreground() -> Option<i32> {
    (0..=2).find_map(|fd| {
        // SAFETY: tcgetpgrp takes a plain descriptor; one that is not this
        // process's controlling terminal gives -1.
        let g = unsafe { libc::tcgetpgrp(fd) };
        (g > 0).then_some(g)
    })
}

#[cfg(test)]
thread_local! {
    /// The screen group a test's mock processes are in (`screen_group`).
    static TEST_SCREEN_GROUP: std::cell::RefCell<Option<FocusKey>> = const { std::cell::RefCell::new(None) };
    /// Whether a test's mock process is in its terminal's background.
    static TEST_BACKGROUND: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// How a `DosSetSignalExceptionFocus` that left the count at `count`
/// changes the screen group's focus: a set takes it (`Some(true)`), the
/// unset that brings the count to 0 lets it go (`Some(false)`), another
/// unset leaves it where it is (`None`).
pub fn focus_change(setting: bool, count: u32) -> Option<bool> {
    if setting { Some(true) } else if count == 0 { Some(false) } else { None }
}

/// This process's screen group: `None` for a detached process or a
/// package's process whose package cannot be told. Taken once, so a job
/// moved between the terminal's foreground and background keeps the focus
/// it recorded (code review 2026-12-08, round 2).
fn screen_group() -> Option<FocusKey> {
    #[cfg(test)]
    if let Some(key) = TEST_SCREEN_GROUP.with(|k| k.borrow().clone()) { return Some(key); }
    static GROUP: std::sync::OnceLock<Option<FocusKey>> = std::sync::OnceLock::new();
    GROUP.get_or_init(|| {
        let package = match super::inherit::confining_package() {
            None => "-".to_string(),
            Some(id) if id.is_empty() => return None,
            Some(id) => id,
        };
        // SAFETY: getpgrp takes no arguments and cannot fail.
        let group = unsafe { libc::getpgrp() };
        group_key(std::env::var_os(DETACHED_ENV).is_some(), group, package)
    }).clone()
}

/// The screen group of a process of host process group `group` and
/// package `package` (`-` outside packages): none when `detached`.
pub fn group_key(detached: bool, group: i32, package: String) -> Option<FocusKey> {
    (!detached).then_some(FocusKey { group, package })
}

/// Highest signal-focus count (`DosSetSignalExceptionFocus`).
pub const MAX_SIGNAL_FOCUS: u32 = 65535;
/// Exit code of a process ended by a signal exception.
pub const SIGNAL_EXIT_CODE: u32 = 1;
/// The exit code of a process that gave none.
pub const NO_RESULT_CODE: u32 = u32::MAX;
/// How long a process asked to end from outside has to do so (its
/// handlers and exit list run meanwhile).
pub const KILL_GRACE: Duration = Duration::from_secs(5);
/// How much longer a parent waits before it ends a killed child's host
/// process itself.
pub const KILL_GRACE_PARENT_MARGIN: Duration = Duration::from_secs(2);
/// How long a killed child's watcher waits for its host process to end
/// after `SIGKILL`, before the sweep.
const KILLED_CHILD_EXIT_WAIT: Duration = Duration::from_secs(2);
/// How often the end-of-grace watcher looks at the process.
const GRACE_POLL: Duration = Duration::from_millis(50);
/// Bytes the handler call frame needs below thread 1's stack pointer.
const HANDLER_FRAME_BYTES: u32 = 20;

fn signal_bit(signal: u32) -> Option<u32> {
    matches!(signal, XCPT_SIGNAL_INTR | XCPT_SIGNAL_KILLPROC | XCPT_SIGNAL_BREAK).then(|| 1 << signal)
}

/// The process's signal-exception state (pure bookkeeping).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SignalState {
    focus: u32,
    /// Signals waiting for delivery (bit = signal number).
    pending: u32,
    /// Signals delivered and not yet acknowledged.
    held: u32,
    /// The process is to end without handlers (exit code, termination
    /// code for the exit list): thread 1 runs the exit list.
    terminate: Option<(u32, u32)>,
}

impl SignalState {
    pub fn focus(&self) -> u32 { self.focus }

    /// `DosSetSignalExceptionFocus`: the new count, or the error.
    pub fn set_focus(&mut self, on: bool) -> Result<u32, u32> {
        if on {
            if self.focus >= MAX_SIGNAL_FOCUS { return Err(ERROR_NESTING_TOO_DEEP); }
            self.focus += 1;
        } else {
            if self.focus == 0 { return Err(ERROR_ALREADY_RESET); }
            self.focus -= 1;
        }
        Ok(self.focus)
    }

    /// A signal arrived. One per type waits; a second one is dropped.
    pub fn post(&mut self, signal: u32) -> bool {
        let Some(bit) = signal_bit(signal) else { return false };
        self.pending |= bit;
        true
    }

    /// Whether a signal can be delivered now.
    pub fn deliverable(&self) -> bool {
        self.pending & !self.held != 0
    }

    /// The next signal to deliver (lowest number first); it is held until
    /// acknowledged.
    pub fn take(&mut self) -> Option<u32> {
        let ready = self.pending & !self.held;
        if ready == 0 { return None; }
        let signal = ready.trailing_zeros();
        self.pending &= !(1 << signal);
        self.held |= 1 << signal;
        Some(signal)
    }

    /// `DosAcknowledgeSignalException`, or a handler continuing execution.
    pub fn acknowledge(&mut self, signal: u32) -> u32 {
        let Some(bit) = signal_bit(signal) else { return ERROR_INVALID_SIGNAL_NUMBER };
        self.held &= !bit;
        NO_ERROR
    }

    /// Whether `signal` ends the process without reaching its handlers
    /// (a PM program's handlers always get it: callers check `pm_app`):
    /// INTR and BREAK without the focus.
    pub fn ends_process(&self, signal: u32) -> bool {
        matches!(signal, XCPT_SIGNAL_INTR | XCPT_SIGNAL_BREAK) && self.focus == 0
    }

    /// Ask thread 1 to end the process (exit code `rc`, exit-list routines
    /// get `tc`). The first request wins.
    pub fn request_termination(&mut self, rc: u32, tc: u32) -> bool {
        if self.terminate.is_some() { return false; }
        self.terminate = Some((rc, tc));
        true
    }

    /// The termination asked for, taken.
    pub fn take_termination(&mut self) -> Option<(u32, u32)> {
        self.terminate.take()
    }

    /// Whether a termination waits for thread 1.
    pub fn termination_pending(&self) -> bool {
        self.terminate.is_some()
    }

    /// Whether thread 1 has something to do: a signal or a termination.
    pub fn wants_thread_1(&self) -> bool {
        self.deliverable() || self.terminate.is_some()
    }
}

/// Children `DosKillProcess` was used on, and whether the process is
/// being ended from outside.
#[derive(Debug, Default)]
pub struct KillTable {
    /// Killed children not yet waited for (their `codeTerminate` is
    /// `TC_KILLPROCESS`).
    killed: HashSet<u32>,
    /// Killed children a grace-period watcher looks after.
    watched: HashSet<u32>,
    /// A request to end this process (session closed, `SIGTERM`) came.
    ending: bool,
}

impl KillTable {
    /// Child `pid` was killed; true when no watcher looks after it yet.
    pub fn mark_killed(&mut self, pid: u32) -> bool {
        self.killed.insert(pid);
        self.watched.insert(pid)
    }

    /// The grace-period watcher of `pid` is done.
    pub fn unwatch(&mut self, pid: u32) {
        self.watched.remove(&pid);
    }

    /// Child `pid` was waited for: whether it had been killed.
    pub fn reaped(&mut self, pid: u32) -> bool {
        self.killed.remove(&pid)
    }

    /// A request to end this process; true for the first one.
    pub fn begin_ending(&mut self) -> bool {
        !std::mem::replace(&mut self.ending, true)
    }
}

/// Whether the process ends, or was asked to from outside ([`end_session`]):
/// for the built-in `CMD.EXE`, which has no thread 1 in guest code to get
/// the signal, so that it stops by itself instead of being ended after
/// [`KILL_GRACE`].
pub(crate) fn asked_to_end(shared: &SharedState) -> bool {
    shared.exit_requested.load(Ordering::Relaxed) || shared.kills.lock_or_recover().ending
}

/// The character Ctrl+C gives (ASCII ETX).
pub const CTRL_C: u8 = 0x03;
/// The character Ctrl+\ gives (ASCII FS): a terminal's quit character,
/// Ctrl+Break at a terminal (ADR-0093).
pub const CTRL_BACKSLASH: u8 = 0x1C;

/// The signal a byte typed at the keyboard raises (the KBD subsystem's
/// ASCII mode, the only one Warpine has: `KbdSetStatus` binary mode is not
/// implemented): Ctrl+C is `XCPT_SIGNAL_INTR`; a terminal has no Break
/// key, so its quit character Ctrl+\ stands for Ctrl+Break,
/// `XCPT_SIGNAL_BREAK` (Warpine's choice, unverified).
pub fn keyboard_byte_signal(byte: u8) -> Option<u32> {
    match byte {
        CTRL_C => Some(XCPT_SIGNAL_INTR),
        CTRL_BACKSLASH => Some(XCPT_SIGNAL_BREAK),
        _ => None,
    }
}

/// The signal a key pressed in a VIO window raises:
/// Ctrl+C is `XCPT_SIGNAL_INTR`, Ctrl+Break (`ctrl` with Pause, or a
/// Break key) `XCPT_SIGNAL_BREAK`; `None` for any other key.
pub fn key_signal(ctrl: bool, is_c: bool, is_pause: bool, is_break: bool) -> Option<u32> {
    if is_break || (ctrl && is_pause) {
        Some(XCPT_SIGNAL_BREAK)
    } else if ctrl && is_c {
        Some(XCPT_SIGNAL_INTR)
    } else {
        None
    }
}

/// What thread 1 does about a pending signal at the top of its vCPU loop.
pub(crate) enum SignalAction {
    /// Nothing to deliver now.
    None,
    /// Call the handler chain (an `ApiResult::ExceptionDispatch`).
    Dispatch(ApiResult),
    /// The default action: end the process.
    EndProcess,
    /// End the process with exit code `rc`; the exit list runs with `tc`
    Terminate { rc: u32, tc: u32 },
    /// Call a WE program's handlers with `XCPT_SIGNAL` for this signal
    /// (`we_xcpt.rs`, ADR-0180 addendum, robustness part 9).
    We(u32),
}

/// End the process with `rc` now, without an exit list (unless it is
/// already ending: the first result code wins). Wakes the threads that
/// wait for it, stops the DOS timers and kicks threads out of guest code.
pub(crate) fn request_exit(shared: &SharedState, rc: u32) {
    if !shared.exit_requested.load(Ordering::Relaxed) {
        shared.exit_code.store(rc as i32, Ordering::Relaxed);
        shared.exit_requested.store(true, Ordering::Relaxed);
    }
    shared.threads.ended.notify_all();
    shared.threads.wake_crit_waiters();
    shared.dos_timers.lock_or_recover().stop_all();
    shared.kbd_cond.notify_all();
    shared.mou_cond.notify_all();
    // Threads blocked on semaphores see the process end at once.
    shared.sem_mgr.lock_or_recover().wake_all();
    // Threads spinning in guest code stop too.
    shared.threads.table.lock_or_recover().kick_all_but(0);
    // And one waiting for a debugger's command (`--gdb`): a `SIGTERM` left
    // a stub waiting for its first client running for good.
    if let Some(gdb) = shared.gdb_state.as_ref() { gdb.end_waits(); }
}

/// Tell thread 1 to look at its signals (and wake the waits it may be in).
fn wake_thread_1(shared: &SharedState) {
    let threads = &shared.threads;
    if threads.signals.lock_or_recover().wants_thread_1() {
        threads.signal_pending.store(true, Ordering::Release);
        threads.table.lock_or_recover().kick(MAIN_TID);
        // Blocking calls poll their interruption at least every 100 ms;
        // these waits are woken at once, the semaphore waits through
        // `SemaphoreManager::wake_all` (event and mutex condition
        // variables, the muxwait generation counter).
        shared.sem_mgr.lock_or_recover().wake_all();
        shared.kbd_cond.notify_all();
        shared.mou_cond.notify_all();
        threads.ended.notify_all();
        threads.resumed.notify_all();
    }
}

/// A signal exception for this process arrived (from itself, from another
/// Warpine process, from the keyboard): thread 1 gets it when it next
/// leaves the guest or the call it is blocked in.
pub(crate) fn post_signal(shared: &SharedState, signal: u32) {
    let ends = {
        let mut signals = shared.threads.signals.lock_or_recover();
        if !signals.post(signal) { return; }
        (signals.ends_process(signal) && !shared.pm_app.load(Ordering::Relaxed)) || signal == XCPT_SIGNAL_KILLPROC
    };
    let main_runs = shared.threads.table.lock_or_recover().is_running(MAIN_TID);
    if !main_runs {
        // No thread 1 to run handlers or the exit list.
        if ends {
            shared.threads.ends_with(TC_KILLPROCESS);
            request_exit(shared, SIGNAL_EXIT_CODE);
        }
        return;
    }
    wake_thread_1(shared);
}

/// End the process the way `DosExit(EXIT_PROCESS, rc)` would, from outside
/// thread 1: thread 1 runs the exit list (routines get `tc`) and ends the
/// process; without thread 1 the process ends at once.
pub(crate) fn request_termination(shared: &SharedState, rc: u32, tc: u32) {
    if shared.exit_requested.load(Ordering::Relaxed)
        || shared.threads.exit_list_active.load(Ordering::Acquire) {
        return; // already ending
    }
    let main_runs = shared.threads.table.lock_or_recover().is_running(MAIN_TID);
    if !main_runs {
        shared.threads.ends_with(tc);
        request_exit(shared, rc);
        return;
    }
    shared.threads.signals.lock_or_recover().request_termination(rc, tc);
    wake_thread_1(shared);
}

/// Whether the process was asked to end from outside ([`end_session`]).
pub(crate) fn ended_from_outside(shared: &SharedState) -> bool { shared.kills.lock_or_recover().ending }

/// End the process `grace` from now if it has not ended by then.
pub(crate) fn exit_after(shared: &Arc<SharedState>, grace: Duration) {
    let watched = Arc::clone(shared);
    let spawned = std::thread::Builder::new().name("os2-kill-grace".into()).spawn(move || {
        let deadline = std::time::Instant::now() + grace;
        while std::time::Instant::now() < deadline {
            if watched.exit_requested.load(Ordering::Relaxed) { return; }
            std::thread::sleep(GRACE_POLL);
        }
        if !watched.exit_requested.load(Ordering::Relaxed) {
            warn!("the process did not end within {:?} of being asked to; ending it", grace);
            watched.threads.ends_with(TC_KILLPROCESS);
            request_exit(&watched, SIGNAL_EXIT_CODE);
        }
    });
    if spawned.is_err() {
        // No watcher: do not wait for the process at all.
        shared.threads.ends_with(TC_KILLPROCESS);
        request_exit(shared, SIGNAL_EXIT_CODE);
    }
}

/// The process is asked to end from outside: its session (desktop, VIO
/// window) was closed, or `XCPT_SIGNAL_KILLPROC` came from
/// another process or the host's `SIGTERM`. Thread 1 gets
/// `XCPT_SIGNAL_KILLPROC` (its exit list runs with `TC_KILLPROCESS` unless
/// a handler goes on); after `KILL_GRACE` the process ends regardless.
/// A second request ends the process at once.
pub(crate) fn end_session(shared: &Arc<SharedState>) {
    let first = shared.kills.lock_or_recover().begin_ending();
    if !first {
        shared.threads.ends_with(TC_KILLPROCESS);
        request_exit(shared, SIGNAL_EXIT_CODE);
        return;
    }
    debug!("  the process is asked to end (XCPT_SIGNAL_KILLPROC)");
    post_signal(shared, XCPT_SIGNAL_KILLPROC);
    exit_after(shared, KILL_GRACE);
}

/// The watcher of child `pid` that `DosKillProcess` asked to end: after
/// `grace` its host process is ended if still there; once it has ended, the
/// session's shared blocks and semaphores are swept at once, so a killed
/// child whose parent never waits for it leaves nothing behind (ADR-0049
/// addendum).
pub(crate) fn watch_killed_child(shared: &SharedState, handle: &ProcessHandle, pid: u32, grace: Duration) {
    let mut ended = handle.wait_exit(grace);
    if !ended {
        warn!("  killed child {} did not end within the grace period; ending it", pid);
        handle.send(libc::SIGKILL);
        ended = handle.wait_exit(KILLED_CHILD_EXIT_WAIT);
    }
    shared.kills.lock_or_recover().unwatch(pid);
    if ended {
        shared.sweep_after_child();
    }
}

impl super::SharedState {
    /// The session's record of live process `pid`, if this process may know
    /// of it: a package's only of its own package's (`queue_remote::may_touch`).
    pub(super) fn reachable_process(&self, pid: u32) -> Option<super::session_records::Identity> {
        let (who, guarded) = {
            let slots = self.thread_slots.lock_or_recover();
            let session = slots.session()?;
            let who = session.tables().ok()?.host_of(pid).ok()??;
            (who, super::session_threads::guarded_of_session(session.dir_path()))
        };
        if !super::queue_remote::may_touch(&guarded, who.pid) {
            debug!("  process {pid} is no process of this one's package");
            return None;
        }
        Some(who)
    }
}

impl super::Loader {
    /// DosSetSignalExceptionFocus (ordinal 378). A Presentation Manager
    /// program cannot take the signal focus: it gets `ERROR_INVALID_PROCID`
    /// (Control Program Reference) and the focus count stays unchanged. A
    /// flag other than its two values is `ERROR_INVALID_FUNCTION`.
    pub fn dos_set_signal_exception_focus(&self, flag: u32, pul_times: u32) -> u32 {
        if self.shared.pm_app.load(Ordering::Relaxed) {
            debug!("  DosSetSignalExceptionFocus({}) from a PM program -> ERROR_INVALID_PROCID", flag);
            return ERROR_INVALID_PROCID;
        }
        if flag > SIG_SETFOCUS { return ERROR_INVALID_FUNCTION; }
        let mut signals = self.shared.threads.signals.lock_or_recover();
        let mut next = *signals;
        let setting = flag != SIG_UNSETFOCUS;
        let count = match next.set_focus(setting) {
            Ok(c) => c,
            Err(e) => return e,
        };
        if pul_times != 0 && self.guest_write::<u32>(pul_times, count).is_none() {
            return ERROR_INVALID_PARAMETER;
        }
        *signals = next;
        drop(signals);
        debug!("  DosSetSignalExceptionFocus({}) -> count {}", flag, count);
        // The Programming Guide: "it remains the signal focus for its
        // screen group until ... or until another process in the screen
        // group makes a call to the same function with Flag set to ON".
        // Each SIG_SETFOCUS takes the focus; only the SIG_UNSETFOCUS that
        // brings the count to 0 lets it go (code review 2026-12-08: an
        // unset leaving the count above 0 took it back from the process
        // that had set it since).
        if let Some(holds) = focus_change(setting, count) {
            self.record_signal_focus(holds);
        }
        NO_ERROR
    }

    /// Record in the session's table that this process holds its screen
    /// group's signal focus (`holds`) or no longer does; nothing without a
    /// shared session directory.
    fn record_signal_focus(&self, holds: bool) {
        let Some(group) = screen_group() else { return };
        let slots = self.shared.thread_slots.lock_or_recover();
        let Some(t) = slots.session().and_then(|s| s.tables().ok()) else { return };
        let me = t.me();
        // A table that cannot be read is left as it is: written over as
        // empty, it would drop other groups' holders.
        let all = match t.read(SIGNAL_FOCUS_TABLE, MAX_FOCUS_TABLE) {
            Ok(b) => b.map(|b| parse_focus_table(&b)).unwrap_or_default(),
            Err(e) => { debug!("the signal focus table cannot be read: {e}"); return; }
        };
        // Other groups' live holders stay; gone ones go.
        let mut entries: Vec<_> = all.iter().filter(|(g, w)| *g != group && t.is_alive(*w)).cloned().collect();
        let held = all.into_iter().find(|(g, _)| *g == group);
        if holds {
            entries.push((group, me));
            if entries.len() > MAX_FOCUS_ENTRIES { entries.remove(0); }
        } else if let Some((g, w)) = held && w != me && t.is_alive(w) {
            // Another process of the group took the focus since: it keeps it.
            entries.push((g, w));
        }
        if let Err(e) = t.write(SIGNAL_FOCUS_TABLE, &format_focus_table(&entries)) {
            debug!("the signal focus could not be recorded: {e}");
        }
    }

    /// The live process other than this one that holds this process's
    /// screen group's signal focus, if any.
    pub(crate) fn signal_focus_elsewhere(&self) -> Option<super::session_threads::Identity> {
        let slots = self.shared.thread_slots.lock_or_recover();
        let group = screen_group()?;
        let t = slots.session()?.tables().ok()?;
        let (_, holder) = parse_focus_table(&t.read(SIGNAL_FOCUS_TABLE, MAX_FOCUS_TABLE).ok()??).into_iter()
            .find(|(g, _)| *g == group)?;
        (holder != t.me() && t.is_alive(holder)).then_some(holder)
    }

    /// Ctrl+C / Ctrl+Break from the terminal, which every process of the
    /// screen group heard: only the group's signal focus takes it; without
    /// one, each process does (as before: the signal, or the end of a
    /// process without the focus).
    ///
    /// A process in the background of its terminal was not sent it by the
    /// terminal (which signals only its foreground group) but by someone
    /// naming it: it takes it itself.
    pub(crate) fn terminal_signal(&self, signal: u32) {
        if !this_in_background() && self.signal_focus_elsewhere().is_some() {
            debug!("  Ctrl+C at the terminal: another process of the screen group has the signal focus");
            return;
        }
        self.post_signal(signal);
    }

    /// DosAcknowledgeSignalException (ordinal 418).
    pub fn dos_acknowledge_signal_exception(&self, signal: u32) -> u32 {
        let rc = self.shared.threads.signals.lock_or_recover().acknowledge(signal);
        if rc == NO_ERROR {
            wake_thread_1(&self.shared);
        }
        rc
    }

    /// DosSendSignalException (ordinal 379).
    pub fn dos_send_signal_exception(&self, pid: u32, signal: u32) -> u32 {
        debug!("  DosSendSignalException(pid={}, signal={})", pid, signal);
        if signal != XCPT_SIGNAL_INTR && signal != XCPT_SIGNAL_BREAK {
            return ERROR_INVALID_SIGNAL_NUMBER;
        }
        if pid == self.shared.process_id() {
            self.post_signal(signal);
            return NO_ERROR;
        }
        let child = {
            let mut procs = self.shared.process_mgr.lock_or_recover();
            // A child that has ended cannot be signalled (its status stays
            // for DosWaitChild). The signal goes through a pidfd taken
            // while the child is known not to be reaped, so it never
            // reaches a process that reused its pid after the lock is let
            // go (code review 2026-12-08); without pidfds (Linux before
            // 5.3) it is sent at once, under the lock.
            procs.children.get_mut(&pid).map(|child| match child.try_wait() {
                Ok(None) => match ProcessHandle::open(child.id()) {
                    Some(handle) => Ok(handle),
                    None => Err(super::host_signal::send_to_process(child.id(), signal)),
                },
                _ => Err(false),
            })
        };
        match child {
            Some(Ok(handle)) => {
                if handle.send_exception(signal) { NO_ERROR } else { ERROR_INVALID_PROCID }
            }
            Some(Err(true)) => NO_ERROR,
            Some(Err(false)) => ERROR_INVALID_PROCID,
            // Another process of the session: the parent or any other
            // (ADR-0090), found by its session record.
            None => {
                if self.other_process(pid).is_some_and(|p| p.send_exception(signal)) { NO_ERROR } else { ERROR_INVALID_PROCID }
            }
        }
    }

    /// Live process `pid` of the session, not a child of this one, by its
    /// session record: any for a program outside packages, for a package's
    /// only its own package's (`queue_remote::may_touch`).
    fn other_process(&self, pid: u32) -> Option<ProcessHandle> {
        let who = self.shared.reachable_process(pid)?;
        ProcessHandle::of_identity(who.pid, who.start)
    }

    /// Live process `pid`: a child, or another that
    /// [`other_process`](Self::other_process) finds.
    pub(crate) fn handle_of_process(&self, pid: u32) -> Option<ProcessHandle> {
        let child = self.shared.process_mgr.lock_or_recover().children.get_mut(&pid).map(|child| match child.try_wait() {
            // Taken while the child is known not to be reaped.
            Ok(None) => ProcessHandle::open(child.id()),
            _ => None,
        });
        child.unwrap_or_else(|| self.other_process(pid))
    }

    /// DosKillProcess (ordinal 235): `XCPT_SIGNAL_KILLPROC` to process
    /// `pid` (`DKP_PROCESS`: any of the session, from a package any of the
    /// package), or to it and its descendants (`DKP_PROCESSTREE`: itself or
    /// a child, else `ERROR_NOT_DESCENDANT`). Returns at once; the process
    /// ends in its own time (within `KILL_GRACE`).
    pub fn dos_kill_process(&self, action: u32, pid: u32) -> u32 {
        debug!("  DosKillProcess(action={}, pid={})", action, pid);
        if action != DKP_PROCESS && action != DKP_PROCESSTREE {
            return ERROR_INVALID_DATA;
        }
        if pid == self.shared.process_id() {
            if action == DKP_PROCESSTREE {
                self.kill_children();
            }
            self.post_signal(XCPT_SIGNAL_KILLPROC);
            return NO_ERROR;
        }
        if self.shared.process_mgr.lock_or_recover().children.contains_key(&pid) { return self.kill_child(pid, action); }
        let Some(other) = self.other_process(pid) else { return ERROR_INVALID_PROCID };
        if action == DKP_PROCESSTREE { return ERROR_NOT_DESCENDANT; }
        // It ends itself after the grace period (`end_session`).
        let sent = super::host_signal::host_signal_for(XCPT_SIGNAL_KILLPROC).is_some_and(|sig| other.send(sig));
        if sent { NO_ERROR } else { ERROR_INVALID_PROCID }
    }

    /// `DosKillProcess(DKP_PROCESSTREE)` for every running child, those
    /// that a call waits for from their start among them.
    pub(crate) fn kill_children(&self) {
        let (pids, waited_for) = {
            let mut processes = self.shared.process_mgr.lock_or_recover();
            (processes.children.keys().copied().collect::<Vec<u32>>(), processes.end_foreground())
        };
        if let Some(sig) = super::host_signal::request_signal(HostRequest::KillTree) { for (_, child) in waited_for { child.send(sig); } }
        for pid in pids {
            self.kill_child(pid, DKP_PROCESSTREE);
        }
    }

    /// Kill child `pid`: the request goes through a pidfd taken while the
    /// child is known to be unreaped; a watcher ends its host process if
    /// it is still there after the grace period.
    fn kill_child(&self, pid: u32, action: u32) -> u32 {
        let request = if action == DKP_PROCESSTREE { HostRequest::KillTree } else {
            HostRequest::Signal(XCPT_SIGNAL_KILLPROC)
        };
        let Some(sig) = super::host_signal::request_signal(request) else { return ERROR_INVALID_DATA };
        let handle = {
            let mut procs = self.shared.process_mgr.lock_or_recover();
            let Some(child) = procs.children.get_mut(&pid) else { return ERROR_INVALID_PROCID };
            match child.try_wait() {
                Ok(None) => {}
                Ok(Some(_)) => return ERROR_ZOMBIE_PROCESS,
                Err(_) => return ERROR_INVALID_PROCID,
            }
            match ProcessHandle::open(child.id()) {
                Some(h) => h,
                None => {
                    // No pidfd (Linux before 5.3): end the host process at
                    // once, without the child's handlers and exit list.
                    warn!("  DosKillProcess: no pidfd; ending child {} at once", pid);
                    let killed = child.kill().is_ok();
                    drop(procs);
                    if killed { self.shared.kills.lock_or_recover().mark_killed(pid); }
                    return if killed { NO_ERROR } else { ERROR_ZOMBIE_PROCESS };
                }
            }
        };
        if !handle.send(sig) {
            return ERROR_ZOMBIE_PROCESS; // it ended meanwhile
        }
        if self.shared.kills.lock_or_recover().mark_killed(pid) {
            let shared = Arc::clone(&self.shared);
            let watcher = std::thread::Builder::new().name("os2-kill-watch".into()).spawn(move || {
                watch_killed_child(&shared, &handle, pid, KILL_GRACE + KILL_GRACE_PARENT_MARGIN);
            });
            if watcher.is_err() {
                self.shared.kills.lock_or_recover().unwatch(pid);
            }
        }
        NO_ERROR
    }

    /// The two codes of `RESULTCODES` for child `pid`, whose host process
    /// `host` ended with `status`: as the child reported them; for one that
    /// could not, the exit code -1 (the reference: "If no process furnishes
    /// a result code") and what ended it.
    pub(crate) fn child_result(&self, pid: u32, host: u32, status: std::process::ExitStatus) -> super::exit_report::End {
        use super::exit_report::End;
        let killed = self.shared.kills.lock_or_recover().reaped(pid) || super::host_signal::ended_by_others(status);
        self.shared.child_end(host, status)
            .unwrap_or(End { code: NO_RESULT_CODE, tc: if killed { TC_KILLPROCESS } else { TC_EXCEPTION } })
    }

    /// A signal exception for this process arrived.
    pub(crate) fn post_signal(&self, signal: u32) {
        post_signal(&self.shared, signal);
    }

    /// A byte read from the keyboard (a terminal, or piped input standing
    /// for it): Ctrl+C is `XCPT_SIGNAL_INTR`, not a character. True when
    /// it was one.
    pub(crate) fn keyboard_signal(&self, byte: u8) -> bool {
        let Some(signal) = keyboard_byte_signal(byte) else { return false };
        debug!("  Ctrl+C typed: XCPT_SIGNAL_INTR");
        // Typed to this process, it goes to the screen group's signal
        // focus when another process holds it.
        match self.signal_focus_elsewhere() {
            Some(w) if super::host_signal::send_to_identity(w.pid, w.start, signal) => {}
            _ => self.post_signal(signal),
        }
        true
    }

    /// Raise process flag `flag` with `arg` in OS/2 process `pid`, another
    /// than this one (`DosFlagProcess`), found as
    /// [`dos_send_signal_exception`](Self::dos_send_signal_exception)
    /// finds it: a child through a pidfd, another process of the session by
    /// its record. `ERROR_INVALID_PROCID` when it is not there (or the
    /// host has no pidfds, which carry the flag's value).
    pub(crate) fn flag_process(&self, pid: u32, flag: u32, arg: u16) -> u32 {
        let sent = self.handle_of_process(pid).is_some_and(|p| p.flag(flag, arg));
        if sent { NO_ERROR } else { ERROR_INVALID_PROCID }
    }

    /// Start taking signal exceptions and kill requests from other Warpine
    /// processes and from the host.
    pub(crate) fn listen_for_signals(&self) {
        let shared = Arc::clone(&self.shared);
        let vm = Arc::clone(&self.vm);
        let later = InTurn::default();
        super::host_signal::listen(true, move |request| {
            let loader = super::Loader { vm: Arc::clone(&vm), shared: Arc::clone(&shared) };
            match request {
                HostRequest::Signal(XCPT_SIGNAL_KILLPROC) => end_session(&shared),
                HostRequest::Signal(signal) => loader.post_signal(signal),
                HostRequest::Terminal(signal) => loader.terminal_signal(signal),
                HostRequest::KillTree => {
                    // The descendants first: this process may be gone soon.
                    loader.kill_children();
                    end_session(&shared);
                }
                // No program has a handler for OS/2 1.x's process flags
                // that Warpine calls: the default, to ignore one.
                HostRequest::Priority => loader.take_priority_changes(&later),
                HostRequest::Flag(flag) => { let _ = super::host_signal::take_flag_arg(flag); }
            }
        });
    }

    /// Change the priorities as others asked, and have the children asked in turn.
    fn take_priority_changes(&self, later: &InTurn) {
        for by in super::host_signal::take_priority_changes() {
            let children = self.change_priorities(by);
            if !children.is_empty() { later.run(move || children.iter().for_each(|child| { child.ask_priority(by); })); }
        }
    }

    /// The same for the built-in `CMD.EXE`, which has no thread in guest
    /// code: asked to end, it stops at its next command in a window
    /// ([`asked_to_end`]), and at once on its standard streams, where it may
    /// wait for input for good: the program it runs is asked too then.
    pub(crate) fn shell_listens(&self, on_streams: bool) {
        let shared = Arc::clone(&self.shared);
        let vm = Arc::clone(&self.vm);
        let later = InTurn::default();
        super::host_signal::listen(false, move |request| {
            let loader = super::Loader { vm: Arc::clone(&vm), shared: Arc::clone(&shared) };
            match request {
                HostRequest::Signal(XCPT_SIGNAL_KILLPROC) => {}
                HostRequest::KillTree => loader.kill_children(),
                HostRequest::Priority => { loader.take_priority_changes(&later); return; }
                HostRequest::Flag(flag) => { let _ = super::host_signal::take_flag_arg(flag); return; }
                HostRequest::Signal(_) | HostRequest::Terminal(_) => { super::host_signal::interrupt(); return; }
            }
            end_session(&shared);
            if on_streams {
                let runs = shared.process_mgr.lock_or_recover().end_foreground();
                if let Some(sig) = super::host_signal::request_signal(HostRequest::Signal(XCPT_SIGNAL_KILLPROC)) {
                    for (_, program) in runs { program.send(sig); }
                }
                shared.threads.ends_with(TC_KILLPROCESS);
                shared.leave_thread_session();
                super::exit_report::report(super::exit_report::End { code: SIGNAL_EXIT_CODE, ..shared.end() });
                std::process::exit(SIGNAL_EXIT_CODE as i32);
            }
        });
    }

    /// Whether thread 1, now at `vcpu`'s registers, can take a handler
    /// call: room on its stack, or for a WE program's 64-bit code at ring 3
    /// below its red zone for the records. In the 16-bit code of a Far16
    /// thunk too: the handler runs flat on the same stack, as after a fault
    /// there (`enter_flat_for_handler`), and the context record brings the
    /// 16-bit registers back.
    pub(crate) fn can_take_signal(&self, vcpu: &dyn VcpuBackend) -> bool {
        let (Ok(regs), Ok(sregs)) = (vcpu.get_regs(), vcpu.get_sregs()) else { return false };
        if sregs.cs.l != 0 {
            return sregs.cs.selector != KERNEL_CODE_SEL
                && u32::try_from(regs.rsp).ok()
                    .and_then(|rsp| rsp.checked_sub(super::we_xcpt::FRAME_BYTES))
                    .is_some_and(|low| self.guest_read::<u64>(low).is_some());
        }
        // The stack seen flat: a 16-bit one is SS's base and SP.
        let offset = if sregs.ss.db != 0 { regs.rsp as u32 } else { u32::from(regs.rsp as u16) };
        let esp = (sregs.ss.base as u32).wrapping_add(offset);
        esp.checked_sub(HANDLER_FRAME_BYTES)
            .is_some_and(|low| self.guest_read::<u32>(low).is_some() && self.guest_read::<u32>(esp - 4).is_some())
    }

    /// Whether thread 1, waiting in a loop Warpine runs on its behalf (a
    /// modal dialog's) on `vcpu_id`, has a signal or a termination to take
    /// now: [`Self::signal_action`]'s conditions that do not depend on the
    /// registers. A held signal does not count, so the loop is not left
    /// for nothing.
    pub(crate) fn signal_waits_for(&self, vcpu_id: u32) -> bool {
        let threads = &self.shared.threads;
        super::threads::tid_of_vcpu(vcpu_id) == MAIN_TID
            && threads.signal_pending.load(Ordering::Acquire)
            && !self.runs_exit_list(vcpu_id)
            && threads.must_complete.load(Ordering::Acquire) == 0
            && threads.signals.lock_or_recover().wants_thread_1()
    }

    /// Thread 1 at the top of its vCPU loop: deliver a pending signal.
    pub(crate) fn signal_action(&self, vcpu: &dyn VcpuBackend, vcpu_id: u32) -> SignalAction {
        let threads = &self.shared.threads;
        if super::threads::tid_of_vcpu(vcpu_id) != MAIN_TID
            || !threads.signal_pending.load(Ordering::Acquire)
            || self.runs_exit_list(vcpu_id)
            // A must-complete section holds signals and asynchronous
            // termination until it ends (DosExitMustComplete).
            || threads.must_complete.load(Ordering::Acquire) != 0
            // A thread kicked inside an exception stub (ring 0's code
            // selector, ADR-0113) takes nothing there: the stub exits at
            // once, and the next round finds the thread at ring 3.
            || vcpu.get_sregs().is_ok_and(|s| s.cs.selector == KERNEL_CODE_SEL) {
            return SignalAction::None;
        }
        // A termination asked for from outside comes before signals.
        let termination = threads.signals.lock_or_recover().take_termination();
        if let Some((rc, tc)) = termination {
            debug!("  [VCPU {}] the process is to end (rc={}, tc={})", vcpu_id, rc, tc);
            return SignalAction::Terminate { rc, tc };
        }
        // Only a thread with room on its stack can take a handler call.
        if !self.can_take_signal(vcpu) {
            return SignalAction::None;
        }
        let (Ok(regs), Ok(sregs)) = (vcpu.get_regs(), vcpu.get_sregs()) else { return SignalAction::None };
        let (signal, ends) = {
            let mut signals = threads.signals.lock_or_recover();
            let Some(signal) = signals.take() else {
                threads.signal_pending.store(false, Ordering::Release);
                return SignalAction::None;
            };
            if !signals.wants_thread_1() {
                threads.signal_pending.store(false, Ordering::Release);
            }
            // A PM program cannot take the focus: its handlers get the
            // signals sent to it (unverified).
            (signal, signals.ends_process(signal) && !self.shared.pm_app.load(Ordering::Relaxed))
        };
        debug!("  [VCPU {}] XCPT_SIGNAL {} for thread 1", vcpu_id, signal);
        if ends {
            return SignalAction::EndProcess;
        }
        if sregs.cs.l != 0 {
            return SignalAction::We(signal);
        }
        let fault = FaultContext {
            eax: regs.rax as u32, ebx: regs.rbx as u32, ecx: regs.rcx as u32, edx: regs.rdx as u32,
            esi: regs.rsi as u32, edi: regs.rdi as u32, ebp: regs.rbp as u32,
            esp: regs.rsp as u32, eip: regs.rip as u32, eflags: regs.rflags as u32,
            cs: sregs.cs.selector, ds: sregs.ds.selector, es: sregs.es.selector,
            fs: sregs.fs.selector, gs: sregs.gs.selector, ss: sregs.ss.selector,
        };
        match self.chain_dispatch(vcpu_id, fault, XCPT_SIGNAL, 0, &[signal]) {
            Some(dispatch) => SignalAction::Dispatch(dispatch),
            None => SignalAction::EndProcess,
        }
    }

    /// A handler returned from an exception: an `XCPT_SIGNAL` it continued
    /// counts as acknowledged.
    pub(crate) fn signal_continued(&self, exc_report: u32) {
        if self.guest_read::<u32>(exc_report.wrapping_add(ERR_NUM)) == Some(XCPT_SIGNAL)
            && let Some(signal) = self.guest_read::<u32>(exc_report.wrapping_add(ERR_PARAMS)) {
            self.dos_acknowledge_signal_exception(signal);
        }
    }

    /// The termination code an unhandled exception gives exit-list routines.
    pub(crate) fn termination_code(&self, exc_report: u32) -> u32 {
        if self.guest_read::<u32>(exc_report.wrapping_add(ERR_NUM)) == Some(XCPT_SIGNAL) {
            TC_KILLPROCESS
        } else {
            TC_EXCEPTION
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::Loader;
    use super::super::threads::{MAIN_VCPU_ID, ThreadMemory};
    use super::super::vm_backend::mock::MockVcpu;

    /// A mock loader that is process `who` of the session at `dir`.
    fn in_session(dir: &std::path::Path, who: super::super::session_threads::Identity) -> Loader {
        with_process_id(dir, who, who.pid)
    }

    /// [`in_session`] with the OS/2 process id `os2pid`: one a call names
    /// is at most `MAX_PROCESS_ID`, which a host pid may be past.
    fn with_process_id(dir: &std::path::Path, who: super::super::session_threads::Identity, os2pid: u32) -> Loader {
        use super::super::session_threads::{ThreadSession, ThreadSlots, SessionDir};
        let l = Loader::new_mock();
        let mut s = ThreadSession::new(SessionDir::at(dir.join("s")), 64, who, Arc::new(super::super::session_threads::proc_life))
            .with_os2pid(os2pid);
        s.join(None).unwrap();
        *l.shared.thread_slots.lock_or_recover() = ThreadSlots::Session(Box::new(s));
        l
    }

    /// The test's mock processes are in screen group `key` from now on
    /// (this thread only; the real one depends on how the tests run).
    fn in_group(key: Option<FocusKey>) {
        TEST_SCREEN_GROUP.with(|k| *k.borrow_mut() = key);
    }

    fn key(group: i32, package: &str) -> FocusKey {
        FocusKey { group, package: package.into() }
    }

    /// How the second of [`two_processes`] ends when interrupted.
    const INTERRUPTED: i32 = 9;

    /// This process's identity, and a second live process's (a `sleep`
    /// child, to be killed by the caller).
    fn two_processes() -> (super::super::session_threads::Identity, super::super::session_threads::Identity, std::process::Child) {
        use super::super::session_threads::{Identity, proc_start_time};
        let pid = std::process::id();
        let a_id = Identity { pid, start: proc_start_time(pid).unwrap() };
        // One that takes `XCPT_SIGNAL_INTR`, as a program that runs does.
        let taken = super::super::host_signal::host_signal_for(XCPT_SIGNAL_INTR).unwrap();
        let child = std::process::Command::new("sh")
            .args(["-c", &format!("trap 'exit {INTERRUPTED}' {taken}; while :; do sleep 0.02; done")]).spawn().unwrap();
        let cpid = child.id();
        let b_id = (0..100).find_map(|_| proc_start_time(cpid).or_else(|| {
            std::thread::sleep(std::time::Duration::from_millis(10)); None
        })).map(|start| Identity { pid: cpid, start }).unwrap();
        (a_id, b_id, child)
    }

    #[test]
    fn the_focus_table_reads_what_it_writes_and_skips_the_rest() {
        use super::super::session_threads::Identity;
        let e = vec![(key(12, "-"), Identity { pid: 34, start: 56 }), (key(-1, "org.example.a"), Identity { pid: 7, start: 8 })];
        assert_eq!(parse_focus_table(&format_focus_table(&e)), e);
        assert_eq!(parse_focus_table(b"1 - 2\nx - 1 2\n1 - 2 3 4\n1 2 3\n5 - 6 7\n"), [(key(5, "-"), Identity { pid: 6, start: 7 })]);
        let many: String = (0..1000).map(|i| format!("{i} - 1 1\n")).collect();
        assert_eq!(parse_focus_table(many.as_bytes()).len(), MAX_FOCUS_ENTRIES);
    }

    /// The screen group's signal focus (ADR-0093 addendum): the process
    /// that last set it holds it while its count is above 0; Ctrl+C from
    /// the terminal, which every process of the group hears, is taken only
    /// by the holder; another process setting it takes it over; a holder
    /// that unsets it or ends leaves the group without one, and then every
    /// process takes Ctrl+C as before.
    #[test]
    fn only_the_screen_groups_focus_takes_ctrl_c_from_the_terminal() {
        let dir = tempfile::tempdir().unwrap();
        let (a_id, b_id, mut child) = two_processes();
        in_group(Some(key(77, "-")));
        let (a, b) = (in_session(dir.path(), a_id), in_session(dir.path(), b_id));
        let pending = |l: &Loader| l.shared.threads.signal_pending.swap(false, Ordering::AcqRel);
        assert_eq!(a.signal_focus_elsewhere(), None, "nobody holds it");
        b.terminal_signal(XCPT_SIGNAL_INTR);
        assert!(pending(&b), "without a focus every process takes it");

        assert_eq!(a.dos_set_signal_exception_focus(SIG_SETFOCUS, 0), NO_ERROR);
        assert_eq!(b.signal_focus_elsewhere(), Some(a_id));
        assert_eq!(a.signal_focus_elsewhere(), None, "its own");
        b.terminal_signal(XCPT_SIGNAL_INTR);
        assert!(!pending(&b), "the holder's, not B's");
        a.terminal_signal(XCPT_SIGNAL_INTR);
        assert!(pending(&a));
        a.shared.threads.signals.lock_or_recover().take();

        // B takes it over; A letting go of its own leaves B's.
        assert_eq!(b.dos_set_signal_exception_focus(SIG_SETFOCUS, 0), NO_ERROR);
        assert_eq!(a.signal_focus_elsewhere(), Some(b_id));
        assert_eq!(a.dos_set_signal_exception_focus(SIG_UNSETFOCUS, 0), NO_ERROR);
        assert_eq!(a.signal_focus_elsewhere(), Some(b_id));
        // B ends: nobody holds it any more.
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(a.signal_focus_elsewhere(), None);
        // A holds it again, then lets go: none.
        assert_eq!(a.dos_set_signal_exception_focus(SIG_SETFOCUS, 0), NO_ERROR);
        assert_eq!(a.dos_set_signal_exception_focus(SIG_UNSETFOCUS, 0), NO_ERROR);
        let t = a.shared.thread_slots.lock_or_recover();
        let table = t.session().unwrap().tables().unwrap().read(SIGNAL_FOCUS_TABLE, MAX_FOCUS_TABLE).unwrap();
        assert_eq!(table.map(|b| parse_focus_table(&b)), Some(vec![]));
        in_group(None);
    }

    /// Code review 2026-12-08: only a set takes the focus and only the
    /// unset that brings the count to 0 lets it go. A process whose count
    /// was 2 and that unsets once, after another took the focus, leaves it
    /// with the other (it took it back before).
    #[test]
    fn nested_focus_counts_do_not_take_the_focus_back() {
        assert_eq!(focus_change(true, 1), Some(true));
        assert_eq!(focus_change(true, 2), Some(true));
        assert_eq!(focus_change(false, 1), None);
        assert_eq!(focus_change(false, 0), Some(false));
        let dir = tempfile::tempdir().unwrap();
        let (a_id, b_id, mut child) = two_processes();
        in_group(Some(key(78, "-")));
        let (a, b) = (in_session(dir.path(), a_id), in_session(dir.path(), b_id));
        assert_eq!(a.dos_set_signal_exception_focus(SIG_SETFOCUS, 0), NO_ERROR);
        assert_eq!(a.dos_set_signal_exception_focus(SIG_SETFOCUS, 0), NO_ERROR);
        assert_eq!(b.dos_set_signal_exception_focus(SIG_SETFOCUS, 0), NO_ERROR);
        assert_eq!(a.signal_focus_elsewhere(), Some(b_id));
        assert_eq!(a.dos_set_signal_exception_focus(SIG_UNSETFOCUS, 0), NO_ERROR);
        assert_eq!(a.signal_focus_elsewhere(), Some(b_id), "count 1: B keeps it");
        assert_eq!(a.dos_set_signal_exception_focus(SIG_UNSETFOCUS, 0), NO_ERROR);
        assert_eq!(a.signal_focus_elsewhere(), Some(b_id), "count 0: B keeps it");
        assert_eq!(b.dos_set_signal_exception_focus(SIG_UNSETFOCUS, 0), NO_ERROR);
        assert_eq!(a.signal_focus_elsewhere(), None, "B let it go");
        // A sets it twice and unsets once: it still holds it.
        assert_eq!(a.dos_set_signal_exception_focus(SIG_SETFOCUS, 0), NO_ERROR);
        assert_eq!(a.dos_set_signal_exception_focus(SIG_SETFOCUS, 0), NO_ERROR);
        assert_eq!(a.dos_set_signal_exception_focus(SIG_UNSETFOCUS, 0), NO_ERROR);
        assert_eq!(b.signal_focus_elsewhere(), Some(a_id));
        child.kill().unwrap();
        child.wait().unwrap();
        in_group(None);
    }

    /// Code review 2026-12-08: a package's processes, and detached ones,
    /// are not in the screen group of the terminal's program. A package
    /// holding its focus keeps Ctrl+C from no program outside it; a
    /// process in the background of its terminal has no screen group.
    #[test]
    fn a_package_takes_no_focus_from_the_terminals_program() {
        let dir = tempfile::tempdir().unwrap();
        let (a_id, p_id, mut child) = two_processes();
        let (a, p) = (in_session(dir.path(), a_id), in_session(dir.path(), p_id));
        in_group(Some(key(79, "org.example.p")));
        assert_eq!(p.dos_set_signal_exception_focus(SIG_SETFOCUS, 0), NO_ERROR);
        in_group(Some(key(79, "-")));
        assert_eq!(a.signal_focus_elsewhere(), None, "the package's focus is not the program's");
        a.terminal_signal(XCPT_SIGNAL_INTR);
        assert!(a.shared.threads.signal_pending.swap(false, Ordering::AcqRel), "the program takes Ctrl+C");
        in_group(Some(key(79, "org.example.p")));
        assert_eq!(a.signal_focus_elsewhere(), Some(p_id), "its own package's processes see it");
        child.kill().unwrap();
        child.wait().unwrap();
        in_group(None);
        // A detached process is in no screen group.
        assert_eq!(group_key(true, 5, "-".into()), None);
        assert_eq!(group_key(false, 5, "-".into()), Some(key(5, "-")));
    }

    /// Code review 2026-12-08, round 2: a job in the background of its
    /// terminal (`warpine cmd.exe &`) keeps its screen group: it records
    /// the signal focus, its holder is found, and typed Ctrl+C goes on to
    /// it. Only a `SIGINT` it gets in the background (not the terminal's,
    /// which reaches the foreground alone) it takes itself.
    #[test]
    fn a_background_job_keeps_its_focus_and_typed_ctrl_c() {
        assert!(!in_background(5, Some(5)));
        assert!(in_background(5, Some(6)));
        assert!(!in_background(5, None), "no terminal: not in a background");
        let dir = tempfile::tempdir().unwrap();
        let (a_id, b_id, mut child) = two_processes();
        in_group(Some(key(81, "-")));
        TEST_BACKGROUND.with(|b| b.set(Some(true)));
        let (a, b) = (in_session(dir.path(), a_id), in_session(dir.path(), b_id));
        assert_eq!(b.dos_set_signal_exception_focus(SIG_SETFOCUS, 0), NO_ERROR);
        assert_eq!(a.signal_focus_elsewhere(), Some(b_id), "recorded in the background");
        a.terminal_signal(XCPT_SIGNAL_INTR);
        assert!(a.shared.threads.signal_pending.swap(false, Ordering::AcqRel), "sent to it alone: its own");
        a.shared.threads.signals.lock_or_recover().take();
        TEST_BACKGROUND.with(|b| b.set(Some(false)));
        a.terminal_signal(XCPT_SIGNAL_INTR);
        assert!(!a.shared.threads.signal_pending.swap(false, Ordering::AcqRel), "the foreground's: the holder's");
        child.kill().unwrap();
        child.wait().unwrap();
        TEST_BACKGROUND.with(|b| b.set(None));
        in_group(None);
    }

    /// ADR-0247: any program of the session is ended, a tree only when its
    /// root is a child; here a `sleep` stands for the other program, which
    /// the host signal ends.
    #[test]
    fn any_program_of_the_session_is_ended() {
        use std::os::unix::process::ExitStatusExt;
        let dir = tempfile::tempdir().unwrap();
        let (a_id, b_id, mut child) = two_processes();
        const B: u32 = 3;
        let (a, _b) = (with_process_id(dir.path(), a_id, 2), with_process_id(dir.path(), b_id, B));
        assert_eq!(a.dos_kill_process(DKP_PROCESSTREE, B), ERROR_NOT_DESCENDANT);
        assert_eq!(a.dos_set_priority(0, 1, 3, 0, B), ERROR_NOT_DESCENDANT);
        assert!(child.try_wait().unwrap().is_none(), "nothing sent");
        assert_eq!([a.dos_verify_pid_tid(B, 1), a.dos_verify_pid_tid(B, 99)], [NO_ERROR, ERROR_INVALID_THREADID]);
        assert_eq!(a.dos_kill_process(DKP_PROCESS, B), NO_ERROR);
        assert_eq!(child.wait().unwrap().signal(), super::super::host_signal::host_signal_for(XCPT_SIGNAL_KILLPROC));
        assert_eq!(a.dos_kill_process(DKP_PROCESS, B), ERROR_INVALID_PROCID, "gone");
        assert_eq!(a.dos_verify_pid_tid(B, 1), ERROR_INVALID_PROCID);
    }

    /// `RESULTCODES` of a child that could not report its end.
    #[test]
    fn a_child_the_host_ended_has_no_result_code() {
        use std::os::unix::process::ExitStatusExt;
        use super::super::exit_report::End;
        let l = Loader::new_mock();
        let result = |raw| l.child_result(7, 7, std::process::ExitStatus::from_raw(raw));
        assert_eq!(result(libc::SIGKILL), End { code: NO_RESULT_CODE, tc: TC_KILLPROCESS });
        assert_eq!(result(libc::SIGSEGV), End { code: NO_RESULT_CODE, tc: TC_EXCEPTION });
        assert_eq!(result(5 << 8), End { code: 5, tc: TC_EXIT });
    }

    /// Ctrl+C typed to a process (its console, a VIO window) goes on to the
    /// screen group's signal focus when another process holds it: here a
    /// shell, which ends by the host signal for `XCPT_SIGNAL_INTR`; this
    /// process takes none.
    #[test]
    fn typed_ctrl_c_goes_on_to_the_focus() {
        let dir = tempfile::tempdir().unwrap();
        let (a_id, b_id, mut child) = two_processes();
        in_group(Some(key(80, "-")));
        let (a, b) = (in_session(dir.path(), a_id), in_session(dir.path(), b_id));
        assert_eq!(b.dos_set_signal_exception_focus(SIG_SETFOCUS, 0), NO_ERROR);
        assert!(a.keyboard_signal(0x03), "Ctrl+C");
        let status = child.wait().unwrap();
        assert_eq!(status.code(), Some(INTERRUPTED), "sent on to the focus");
        assert!(!a.shared.threads.signal_pending.load(Ordering::Acquire), "not taken here");
        // The holder gone: typed Ctrl+C is this process's again.
        assert!(a.keyboard_signal(0x03));
        assert!(a.shared.threads.signal_pending.swap(false, Ordering::AcqRel));
        in_group(None);
    }

    #[test]
    fn focus_counts_and_its_limits() {
        let mut s = SignalState::default();
        assert_eq!(s.set_focus(false), Err(ERROR_ALREADY_RESET));
        assert_eq!(s.set_focus(true), Ok(1));
        assert_eq!(s.set_focus(true), Ok(2));
        assert_eq!(s.set_focus(false), Ok(1));
        for _ in 1..MAX_SIGNAL_FOCUS { s.set_focus(true).unwrap(); }
        assert_eq!(s.focus(), MAX_SIGNAL_FOCUS);
        assert_eq!(s.set_focus(true), Err(ERROR_NESTING_TOO_DEEP));
        assert_eq!(s.focus(), MAX_SIGNAL_FOCUS);
    }

    #[test]
    fn one_signal_per_type_is_held_until_acknowledged() {
        let mut s = SignalState::default();
        assert!(!s.post(2), "not a signal number");
        assert!(s.post(XCPT_SIGNAL_BREAK));
        assert!(s.post(XCPT_SIGNAL_INTR));
        assert_eq!(s.take(), Some(XCPT_SIGNAL_INTR));
        assert_eq!(s.take(), Some(XCPT_SIGNAL_BREAK));
        assert_eq!(s.take(), None);
        // Two more INTRs while the first is unacknowledged: one is kept.
        s.post(XCPT_SIGNAL_INTR);
        s.post(XCPT_SIGNAL_INTR);
        assert!(!s.deliverable());
        assert_eq!(s.acknowledge(XCPT_SIGNAL_INTR), NO_ERROR);
        assert_eq!(s.take(), Some(XCPT_SIGNAL_INTR));
        s.acknowledge(XCPT_SIGNAL_INTR);
        assert_eq!(s.take(), None);
        assert_eq!(s.acknowledge(0), ERROR_INVALID_SIGNAL_NUMBER);
        assert_eq!(s.acknowledge(XCPT_SIGNAL_KILLPROC), NO_ERROR);
    }

    #[test]
    fn without_focus_intr_and_break_end_the_process() {
        let mut s = SignalState::default();
        assert!(s.ends_process(XCPT_SIGNAL_INTR));
        assert!(s.ends_process(XCPT_SIGNAL_BREAK));
        assert!(!s.ends_process(XCPT_SIGNAL_KILLPROC));
        s.set_focus(true).unwrap();
        assert!(!s.ends_process(XCPT_SIGNAL_INTR));
    }

    #[test]
    fn pm_programs_cannot_take_the_focus() {
        let loader = Loader::new_mock();
        loader.shared.pm_app.store(true, Ordering::Relaxed);
        let p = 0x3000;
        assert!(loader.guest_write::<u32>(p, 0x5555).is_some());
        assert_eq!(loader.dos_set_signal_exception_focus(SIG_SETFOCUS, p), ERROR_INVALID_PROCID);
        assert_eq!(loader.dos_set_signal_exception_focus(SIG_UNSETFOCUS, p), ERROR_INVALID_PROCID);
        assert_eq!(loader.guest_read::<u32>(p), Some(0x5555));
        assert_eq!(loader.shared.threads.signals.lock_or_recover().focus(), 0);
    }

    #[test]
    fn set_focus_writes_the_count() {
        let loader = Loader::new_mock();
        let p = 0x3000;
        assert_eq!(loader.dos_set_signal_exception_focus(SIG_UNSETFOCUS, p), ERROR_ALREADY_RESET);
        assert_eq!(loader.dos_set_signal_exception_focus(SIG_SETFOCUS, p), NO_ERROR);
        assert_eq!(loader.guest_read::<u32>(p), Some(1));
        assert_eq!(loader.dos_set_signal_exception_focus(SIG_SETFOCUS, 0), NO_ERROR);
        assert_eq!(loader.dos_set_signal_exception_focus(SIG_UNSETFOCUS, p), NO_ERROR);
        assert_eq!(loader.guest_read::<u32>(p), Some(1));
        // A bad pointer changes nothing.
        assert_eq!(loader.dos_set_signal_exception_focus(SIG_SETFOCUS, 0xFFFF_FFF0), ERROR_INVALID_PARAMETER);
        assert_eq!(loader.shared.threads.signals.lock_or_recover().focus(), 1);
    }

    #[test]
    fn send_checks_signal_and_process() {
        let loader = Loader::new_mock();
        assert_eq!(loader.dos_send_signal_exception(PROCESS_ID, XCPT_SIGNAL_KILLPROC), ERROR_INVALID_SIGNAL_NUMBER);
        assert_eq!(loader.dos_send_signal_exception(PROCESS_ID, 0), ERROR_INVALID_SIGNAL_NUMBER);
        assert_eq!(loader.dos_send_signal_exception(12345, XCPT_SIGNAL_INTR), ERROR_INVALID_PROCID);
        // An ended child cannot be signalled.
        let mut child = std::process::Command::new("true").spawn().unwrap();
        child.wait().unwrap();
        let pid = loader.shared.process_mgr.lock_or_recover().add_child(child);
        assert_eq!(loader.dos_send_signal_exception(pid, XCPT_SIGNAL_BREAK), ERROR_INVALID_PROCID);
    }

    /// Code review 2026-12-08: a running child gets the signal through a
    /// pidfd taken while it is known not to be reaped (a reused pid is
    /// never reached); here a `sleep`, which the host signal ends.
    #[test]
    fn a_child_is_signalled_through_its_pidfd() {
        use std::os::unix::process::ExitStatusExt;
        let loader = Loader::new_mock();
        let child = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let pid = loader.shared.process_mgr.lock_or_recover().add_child(child);
        assert_eq!(loader.dos_send_signal_exception(pid, XCPT_SIGNAL_INTR), NO_ERROR);
        let status = loader.shared.process_mgr.lock_or_recover().children.get_mut(&pid).unwrap().wait().unwrap();
        assert_eq!(status.signal(), super::super::host_signal::host_signal_for(XCPT_SIGNAL_INTR));
        assert_eq!(loader.dos_send_signal_exception(pid, XCPT_SIGNAL_INTR), ERROR_INVALID_PROCID, "it ended");
    }

    /// A vCPU of thread 1 in 32-bit code with a stack at `esp`.
    fn main_vcpu(esp: u64) -> MockVcpu {
        let mut v = MockVcpu::new();
        v.regs.rsp = esp;
        v.regs.rip = 0x10000;
        v.sregs.cs.db = 1;
        v.sregs.ss.db = 1;
        v
    }

    #[test]
    fn a_signal_to_itself_reaches_thread_1_and_kicks_it() {
        let loader = Loader::new_mock();
        let vcpu = main_vcpu(0x8000);
        loader.shared.threads.table.lock_or_recover().set_kicker(MAIN_TID, vcpu.kick.clone());
        loader.dos_set_signal_exception_focus(SIG_SETFOCUS, 0);
        assert_eq!(loader.dos_send_signal_exception(PROCESS_ID, XCPT_SIGNAL_INTR), NO_ERROR);
        assert_eq!(vcpu.kick.kicks.load(Ordering::SeqCst), 1, "thread 1 was kicked");
        // No handler on the chain: the default action ends the process.
        loader.guest_write::<u32>(TIB_BASE + TIB_EXCHAIN_OFFSET, XCPT_CHAIN_END).unwrap();
        assert!(matches!(loader.signal_action(&vcpu, MAIN_VCPU_ID), SignalAction::EndProcess));
        // Other threads never take signals.
        loader.post_signal(XCPT_SIGNAL_BREAK);
        assert!(matches!(loader.signal_action(&vcpu, 2), SignalAction::None));
    }

    #[test]
    fn a_handler_gets_xcpt_signal_with_the_interrupted_context() {
        let loader = Loader::new_mock();
        let vcpu = main_vcpu(0x8000);
        let (rec, handler) = (0x6000u32, 0x0001_2340u32);
        loader.guest_write::<u32>(rec, XCPT_CHAIN_END).unwrap();
        loader.guest_write::<u32>(rec.wrapping_add(4), handler).unwrap();
        loader.guest_write::<u32>(TIB_BASE + TIB_EXCHAIN_OFFSET, rec).unwrap();
        loader.dos_set_signal_exception_focus(SIG_SETFOCUS, 0);
        loader.post_signal(XCPT_SIGNAL_BREAK);
        let SignalAction::Dispatch(ApiResult::ExceptionDispatch { handler_addr, exc_report, ctx_record, saved, .. })
            = loader.signal_action(&vcpu, MAIN_VCPU_ID) else { panic!("no dispatch") };
        assert_eq!(handler_addr, handler);
        assert_eq!(loader.guest_read::<u32>(exc_report.wrapping_add(ERR_NUM)), Some(XCPT_SIGNAL));
        assert_eq!(loader.guest_read::<u32>(exc_report.wrapping_add(ERR_PARAMS)), Some(XCPT_SIGNAL_BREAK));
        assert_eq!((saved.eip, saved.esp), (0x10000, 0x8000));
        assert_eq!(loader.guest_read::<u32>(ctx_record.wrapping_add(CTX_EIP)), Some(0x10000));
        assert_eq!(loader.termination_code(exc_report), TC_KILLPROCESS);
        // Held: a second BREAK waits for the handler to continue.
        loader.post_signal(XCPT_SIGNAL_BREAK);
        assert!(matches!(loader.signal_action(&vcpu, MAIN_VCPU_ID), SignalAction::None));
        loader.signal_continued(exc_report);
        assert!(matches!(loader.signal_action(&vcpu, MAIN_VCPU_ID), SignalAction::Dispatch(_)));
    }

    #[test]
    fn a_signal_waits_for_a_usable_stack() {
        let loader = Loader::new_mock();
        loader.dos_set_signal_exception_focus(SIG_SETFOCUS, 0);
        loader.post_signal(XCPT_SIGNAL_INTR);
        let vcpu = main_vcpu(8);
        assert!(matches!(loader.signal_action(&vcpu, MAIN_VCPU_ID), SignalAction::None));
        let vcpu = main_vcpu(0xFFFF_FFF0);
        assert!(matches!(loader.signal_action(&vcpu, MAIN_VCPU_ID), SignalAction::None));
        assert!(loader.shared.threads.signals.lock_or_recover().deliverable(), "still pending");
    }

    #[test]
    fn with_thread_1_gone_a_signal_ends_the_process() {
        let loader = Loader::new_mock();
        {
            let mut t = loader.shared.threads.table.lock_or_recover();
            t.start(2, ThreadMemory { stack: 0x1000, tib: 0x2000, paging: 0 });
            t.end(MAIN_TID);
        }
        loader.post_signal(XCPT_SIGNAL_INTR);
        assert!(loader.shared.exit_requested.load(Ordering::Relaxed));
        assert_eq!(loader.shared.exit_code.load(Ordering::Relaxed), SIGNAL_EXIT_CODE as i32);
    }
}

#[cfg(test)]
mod kill_tests {
    use super::*;
    use super::super::Loader;
    use super::super::interrupt;
    use super::super::threads::{MAIN_VCPU_ID, ThreadMemory};
    use super::super::vm_backend::mock::MockVcpu;

    fn main_vcpu() -> MockVcpu {
        let mut v = MockVcpu::new();
        v.regs.rsp = 0x8000;
        v.sregs.cs.db = 1;
        v.sregs.ss.db = 1;
        v
    }

    #[test]
    fn keys_and_bytes_that_are_signals() {
        assert_eq!(keyboard_byte_signal(CTRL_C), Some(XCPT_SIGNAL_INTR));
        assert_eq!(keyboard_byte_signal(b'c'), None);
        assert_eq!(keyboard_byte_signal(CTRL_BACKSLASH), Some(XCPT_SIGNAL_BREAK), "Ctrl+\\ is Ctrl+Break at a terminal");
        assert_eq!(keyboard_byte_signal(b'\\'), None);
        assert_eq!(key_signal(true, true, false, false), Some(XCPT_SIGNAL_INTR));
        assert_eq!(key_signal(false, true, false, false), None, "plain c");
        assert_eq!(key_signal(true, false, true, false), Some(XCPT_SIGNAL_BREAK));
        assert_eq!(key_signal(false, false, true, false), None, "plain Pause");
        assert_eq!(key_signal(false, false, false, true), Some(XCPT_SIGNAL_BREAK));
        assert_eq!(key_signal(true, false, false, false), None);
    }

    #[test]
    fn kill_process_checks_action_and_process() {
        let loader = Loader::new_mock();
        assert_eq!(loader.dos_kill_process(2, 12345), ERROR_INVALID_DATA);
        assert_eq!(loader.dos_kill_process(DKP_PROCESS, 12345), ERROR_INVALID_PROCID);
        assert_eq!(loader.dos_kill_process(DKP_PROCESSTREE, 12345), ERROR_INVALID_PROCID);
        // An ended child not yet waited for is a zombie.
        let mut child = std::process::Command::new("true").spawn().unwrap();
        child.wait().unwrap();
        let pid = loader.shared.process_mgr.lock_or_recover().add_child(child);
        assert_eq!(loader.dos_kill_process(DKP_PROCESS, pid), ERROR_ZOMBIE_PROCESS);
    }

    #[test]
    fn killing_itself_sends_killproc_to_thread_1() {
        let loader = Loader::new_mock();
        assert_eq!(loader.dos_kill_process(DKP_PROCESS, PROCESS_ID), NO_ERROR);
        // KILLPROC needs no focus; with no handler it ends the process
        // (the vCPU loop runs the exit list with TC_KILLPROCESS).
        let vcpu = main_vcpu();
        loader.guest_write::<u32>(TIB_BASE + TIB_EXCHAIN_OFFSET, XCPT_CHAIN_END).unwrap();
        assert!(matches!(loader.signal_action(&vcpu, MAIN_VCPU_ID), SignalAction::EndProcess));
    }

    #[test]
    fn a_killed_child_ends_and_reports_tc_killprocess() {
        let loader = Loader::new_mock();
        // A host process standing for a child: the real-time signal's
        // default action ends it, as the grace period's SIGKILL would.
        let child = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let pid = loader.shared.process_mgr.lock_or_recover().add_child(child);
        assert_eq!(loader.dos_kill_process(DKP_PROCESS, pid), NO_ERROR);
        let (res, ppid) = (0x3000u32, 0x3010u32);
        assert_eq!(loader.dos_wait_child(0, 0, res, ppid, pid), NO_ERROR);
        assert_eq!(loader.guest_read::<u32>(res), Some(TC_KILLPROCESS));
        assert_eq!(loader.guest_read::<u32>(ppid), Some(pid));
        // Waited for: no longer a child.
        assert_eq!(loader.dos_kill_process(DKP_PROCESS, pid), ERROR_INVALID_PROCID);
    }

    #[test]
    fn a_child_ending_normally_reports_tc_exit() {
        let loader = Loader::new_mock();
        let child = std::process::Command::new("sh").args(["-c", "exit 1"]).spawn().unwrap();
        let pid = loader.shared.process_mgr.lock_or_recover().add_child(child);
        let res = 0x3000u32;
        assert_eq!(loader.dos_wait_child(0, 0, res, 0x3010, pid), NO_ERROR);
        assert_eq!(loader.guest_read::<u32>(res), Some(TC_EXIT));
        assert_eq!(loader.guest_read::<u32>(res.wrapping_add(4)), Some(1));
    }

    #[test]
    fn a_signal_interrupts_dos_wait_child() {
        let loader = Loader::new_mock();
        let child = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let pid = loader.shared.process_mgr.lock_or_recover().add_child(child);
        loader.dos_set_signal_exception_focus(SIG_SETFOCUS, 0);
        loader.post_signal(XCPT_SIGNAL_INTR);
        interrupt::begin_call(MAIN_TID, true);
        assert_eq!(loader.dos_wait_child(0, 0, 0x3000, 0x3010, pid), ERROR_INTERRUPT);
        assert_eq!(loader.dos_wait_child(1, 0, 0x3000, 0x3010, 0), ERROR_INTERRUPT);
        interrupt::end_call();
        // The child is still there to be waited for (or killed).
        assert_eq!(loader.dos_wait_child(0, 1, 0x3000, 0x3010, pid), ERROR_CHILD_NOT_COMPLETE);
        let mut child = loader.shared.process_mgr.lock_or_recover().take_child(pid).unwrap();
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[test]
    fn a_termination_runs_on_thread_1_once() {
        let loader = Loader::new_mock();
        let vcpu = main_vcpu();
        request_termination(&loader.shared, 7, TC_TRAP);
        // The first request wins.
        request_termination(&loader.shared, 8, TC_EXIT);
        assert!(matches!(loader.signal_action(&vcpu, 2), SignalAction::None), "not thread 1");
        assert!(matches!(loader.signal_action(&vcpu, MAIN_VCPU_ID),
                         SignalAction::Terminate { rc: 7, tc: TC_TRAP }));
        assert!(matches!(loader.signal_action(&vcpu, MAIN_VCPU_ID), SignalAction::None));
    }

    /// Thread 1 in a Far16 thunk's 16-bit code takes signals and
    /// terminations as in 32-bit code (review of round 47b: a signal was
    /// left pending there while the blocking call it interrupted was made
    /// again at once, for ever).
    #[test]
    fn thread_1_takes_a_signal_in_16_bit_code() {
        let vcpu16 = |sp: u64| {
            let mut v = main_vcpu();
            v.sregs.cs.db = 0;
            v.sregs.ss.db = 0;
            v.sregs.ss.base = 0x2_0000;
            v.regs.rsp = sp;
            v
        };
        let loader = Loader::new_mock();
        // The upper half of RSP is no part of a 16-bit stack pointer.
        assert!(loader.can_take_signal(&vcpu16(0xFFFF_8000)));
        assert!(!loader.can_take_signal(&{ let mut v = vcpu16(8); v.sregs.ss.base = 0; v }), "no room below SP");
        // Without the focus, Ctrl+C ends the process.
        loader.post_signal(XCPT_SIGNAL_INTR);
        assert!(matches!(loader.signal_action(&vcpu16(0x8000), MAIN_VCPU_ID), SignalAction::EndProcess));
        let loader = Loader::new_mock();
        request_termination(&loader.shared, 2, TC_EXIT);
        assert!(matches!(loader.signal_action(&vcpu16(0x8000), MAIN_VCPU_ID),
                         SignalAction::Terminate { rc: 2, tc: TC_EXIT }));
    }

    #[test]
    fn without_thread_1_a_termination_or_killproc_ends_at_once() {
        let loader = Loader::new_mock();
        {
            let mut t = loader.shared.threads.table.lock_or_recover();
            t.start(2, ThreadMemory { stack: 0x1000, tib: 0x2000, paging: 0 });
            t.end(MAIN_TID);
        }
        request_termination(&loader.shared, 4, TC_EXIT);
        assert!(loader.shared.exit_requested.load(Ordering::Relaxed));
        assert_eq!(loader.shared.exit_code.load(Ordering::Relaxed), 4);
        let loader = Loader::new_mock();
        loader.shared.threads.table.lock_or_recover().end(MAIN_TID);
        loader.post_signal(XCPT_SIGNAL_KILLPROC);
        assert!(loader.shared.exit_requested.load(Ordering::Relaxed));
    }

    #[test]
    fn ending_a_session_twice_ends_it_at_once() {
        let loader = Loader::new_mock();
        end_session(&loader.shared);
        assert!(!loader.shared.exit_requested.load(Ordering::Relaxed), "thread 1 is asked first");
        assert!(loader.shared.threads.signals.lock_or_recover().deliverable(), "KILLPROC waits");
        end_session(&loader.shared);
        assert!(loader.shared.exit_requested.load(Ordering::Relaxed));
        assert_eq!(loader.shared.exit_code.load(Ordering::Relaxed), SIGNAL_EXIT_CODE as i32);
    }

    #[test]
    fn the_grace_period_ends_a_process_that_does_not_end() {
        let loader = Loader::new_mock();
        exit_after(&loader.shared, Duration::from_millis(60));
        std::thread::sleep(Duration::from_millis(20));
        assert!(!loader.shared.exit_requested.load(Ordering::Relaxed));
        let start = std::time::Instant::now();
        while !loader.shared.exit_requested.load(Ordering::Relaxed) && start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(loader.shared.exit_requested.load(Ordering::Relaxed));
    }

    #[test]
    fn kill_table_bookkeeping() {
        let mut k = KillTable::default();
        assert!(k.mark_killed(5), "first: a watcher starts");
        assert!(!k.mark_killed(5), "watched already");
        k.unwatch(5);
        assert!(k.mark_killed(5));
        assert!(k.reaped(5));
        assert!(!k.reaped(5));
        assert!(k.begin_ending());
        assert!(!k.begin_ending());
    }

    /// Inside a must-complete section signals wait: blocked calls are not
    /// interrupted and none is delivered until the section ends.
    #[test]
    fn a_must_complete_section_holds_signals() {
        use super::super::interrupt::{begin_call, end_call};
        use super::super::threads::MAIN_VCPU_ID;
        let loader = Loader::new_mock();
        let nest = 0x3000;
        assert_eq!(loader.dos_must_complete(MAIN_VCPU_ID, nest, false), ERROR_ALREADY_RESET);
        assert_eq!(loader.dos_must_complete(MAIN_VCPU_ID, nest, true), NO_ERROR);
        assert_eq!(loader.dos_must_complete(MAIN_VCPU_ID, nest, true), NO_ERROR);
        assert_eq!(loader.guest_read::<u32>(nest), Some(2));
        loader.dos_set_signal_exception_focus(SIG_SETFOCUS, 0);
        loader.post_signal(XCPT_SIGNAL_INTR);
        begin_call(MAIN_TID, true);
        assert!(!loader.interrupted(), "held in the section");
        assert_eq!(loader.dos_must_complete(MAIN_VCPU_ID, nest, false), NO_ERROR);
        assert!(!loader.interrupted(), "still one level");
        assert_eq!(loader.dos_must_complete(MAIN_VCPU_ID, nest, false), NO_ERROR);
        assert_eq!(loader.guest_read::<u32>(nest), Some(0));
        assert!(loader.interrupted(), "delivered once it ends");
        end_call();
        // Another thread's sections are its own; a thread that ends leaves them.
        assert_eq!(loader.dos_must_complete(7, nest, true), NO_ERROR);
        assert_eq!(loader.shared.threads.must_complete.load(Ordering::Acquire), 0);
        loader.shared.threads.forget_must_complete(super::super::threads::tid_of_vcpu(7));
        assert_eq!(loader.dos_must_complete(7, nest, false), ERROR_ALREADY_RESET);
    }
}
