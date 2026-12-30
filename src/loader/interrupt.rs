// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Interrupting a thread blocked in an API call.
//!
//! A signal exception for thread 1 (`signals.rs`), a request that the
//! process end (`signals::request_termination`) and `DosKillThread` must
//! reach a thread that waits inside Warpine — in `DosSleep`, a semaphore
//! wait, a read of the keyboard or a pipe, `WinGetMsg` … —, not only one
//! that runs guest code (that one is kicked, ADR-0023).
//!
//! The vCPU loop marks the host thread as being in an API call
//! (`begin_call` / `end_call`, thread-local state). A blocking call looks
//! at `Loader::interrupted` where it already looks at the process end
//! (every wait wakes at least every 100 ms), and then either
//! - returns `ERROR_INTERRUPT`, for the calls whose reference lists it
//!   (`DosSleep`, `DosWaitEventSem`, `DosRequestMutexSem`,
//!   `DosWaitMuxWaitSem`, `DosWaitThread`, `DosWaitChild`): the signal is
//!   delivered as the call returns, and a handler that continues sees the
//!   call fail with `ERROR_INTERRUPT`; or
//! - gives up through `Loader::interrupt_restart`: the call's result is
//!   dropped and the guest is left at the API thunk with its stack as at
//!   the call, so the signal is delivered "at the call" and the call is made
//!   again when a handler continues. Such a call must not have changed
//!   anything before it blocked (reads that took no data, `WinGetMsg` that
//!   removed no message, a pipe connect or wait).
//!
//! Signals only interrupt thread 1 while it can take the handler call
//! (room on its stack, decided at `begin_call`), and not
//! while it runs the exit list — the same rules `signal_action` applies,
//! so an interrupted call always finds the signal delivered and is not
//! interrupted again at once.

use std::cell::Cell;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use super::mutex_ext::MutexExt;
use super::threads::MAIN_TID;

/// The shortest and the longest pause of [`pause_between_looks`].
const FIRST_PAUSE: Duration = Duration::from_millis(10);
const LONGEST_PAUSE: Duration = Duration::from_millis(100);
/// A wait's pause is this part of the time it has lasted.
const PAUSE_PART: u32 = 10;

/// How long a wait that can only look (at a child process, at a stream of
/// keys) pauses before its next look, having waited since `since`: a tenth
/// of that time, so what it waits for is seen soon after it happens and a
/// wait of hours wakes ten times a second, as every other one (ADR-0222).
pub fn pause_between_looks(since: Instant) -> Duration {
    (since.elapsed() / PAUSE_PART).clamp(FIRST_PAUSE, LONGEST_PAUSE)
}

/// The API call the calling host thread is in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct CallState {
    /// OS/2 thread id (0: not in a call the vCPU loop knows).
    tid: u32,
    /// Thread 1 can take a signal-handler call (stack room).
    signals: bool,
    /// The call gave up to be made again.
    restart: bool,
}

thread_local! {
    static CALL: Cell<CallState> = const { Cell::new(CallState { tid: 0, signals: false, restart: false }) };
}

thread_local! {
    static OWN_VCPU: Cell<Option<u32>> = const { Cell::new(None) };
}

thread_local! {
    /// Set when a message is sent to the calling thread, which waits in a
    /// call that ends for one (`pm_send.rs`'s semaphore waits).
    static SENT: std::cell::RefCell<Option<std::sync::Arc<std::sync::atomic::AtomicBool>>> = const { std::cell::RefCell::new(None) };
}

/// Run `wait`, which `sent` interrupts too once it is set.
pub(crate) fn ended_by<R>(sent: &std::sync::Arc<std::sync::atomic::AtomicBool>, wait: impl FnOnce() -> R) -> R {
    SENT.with(|s| *s.borrow_mut() = Some(sent.clone()));
    let r = wait();
    SENT.with(|s| *s.borrow_mut() = None);
    r
}

/// Thread `tid` enters an API call; `signals`: a signal may interrupt it.
pub(crate) fn begin_call(tid: u32, signals: bool) {
    CALL.with(|c| c.set(CallState { tid, signals, restart: false }));
}

/// The vCPU of the API call this host thread is in (`None`: not in a
/// call), the key of per-thread state such as `WinGetLastError`'s.
pub(crate) fn current_vcpu() -> Option<u32> {
    match CALL.with(Cell::get).tid {
        0 => None,
        MAIN_TID => Some(super::threads::MAIN_VCPU_ID),
        tid => Some(tid),
    }
}

/// This host thread runs vCPU `vcpu`.
pub(crate) fn runs_vcpu(vcpu: u32) { OWN_VCPU.with(|c| c.set(Some(vcpu))); }

/// The vCPU of this host thread, in a call or between two (after a window
/// procedure has returned); `None` on a thread that runs none, as the GUI
/// thread.
pub(crate) fn own_vcpu() -> Option<u32> { current_vcpu().or(OWN_VCPU.with(Cell::get)) }

/// The call is over: whether it gave up to be made again.
pub(crate) fn end_call() -> bool {
    CALL.with(|c| c.replace(CallState::default()).restart)
}

/// Whether the call gave up to be made again, before it is over.
pub(crate) fn is_made_again() -> bool { CALL.with(Cell::get).restart }

/// The call had done part of its work when a wait inside it gave up to be
/// made again: it answers with that part instead, and is not made again.
pub(crate) fn keep_result() {
    CALL.with(|c| c.set(CallState { restart: false, ..c.get() }));
}

/// Whether the call the calling thread is blocked in should stop (see
/// [`super::Loader::interrupted`]), for code that holds only the shared
/// state.
pub(crate) fn call_interrupted(shared: &super::SharedState) -> bool {
    let call = CALL.with(Cell::get);
    if call.tid == 0 {
        return false;
    }
    let threads = &shared.threads;
    if threads.table.lock_or_recover().is_killed(call.tid)
        || SENT.with(|s| s.borrow().as_ref().is_some_and(|s| s.load(Ordering::Acquire))) {
        return true;
    }
    if call.tid != MAIN_TID
        || !threads.signal_pending.load(Ordering::Acquire)
        || threads.exit_list_active.load(Ordering::Acquire)
        || threads.must_complete.load(Ordering::Acquire) != 0 {
        return false;
    }
    let signals = threads.signals.lock_or_recover();
    signals.termination_pending() || (call.signals && signals.deliverable())
}

/// Whether the calling thread's call should stop because its thread was
/// killed (`DosKillThread`), signals aside: for a call that cannot give up
/// to be made again once it changed something.
pub(crate) fn call_killed(shared: &super::SharedState) -> bool {
    let call = CALL.with(Cell::get);
    call.tid != 0 && shared.threads.table.lock_or_recover().is_killed(call.tid)
}

impl super::Loader {
    /// The calling thread was killed or the process ends: what stops a call
    /// that signals may not interrupt (a write already partly done, a
    /// request another process may already have taken).
    pub(crate) fn killed_or_ending(&self) -> bool {
        self.shutting_down() || call_killed(&self.shared)
    }

    /// Whether the call the calling thread is blocked in should stop: its
    /// thread was killed, or — thread 1 — a signal or a termination waits
    /// (not inside a must-complete section).
    pub(crate) fn interrupted(&self) -> bool {
        call_interrupted(&self.shared)
    }

    /// `interrupted`, for a call that is then made again: its result is
    /// dropped (see the module documentation).
    pub(crate) fn interrupt_restart(&self) -> bool {
        let stop = self.interrupted();
        if stop {
            CALL.with(|c| c.set(CallState { restart: true, ..c.get() }));
        }
        stop
    }

    /// A blocking wait that is made again when interrupted gives up: the
    /// process ends, or `interrupt_restart`.
    pub(crate) fn stop_or_restart(&self) -> bool {
        self.shutting_down() || self.interrupt_restart()
    }
}

#[cfg(test)]
mod tests {
    /// A wait looks every 10 ms at first and every 100 ms in the end.
    #[test]
    fn a_long_wait_looks_less_often() {
        use super::{pause_between_looks, FIRST_PAUSE, LONGEST_PAUSE};
        use std::time::{Duration, Instant};
        let now = Instant::now();
        assert_eq!(pause_between_looks(now), FIRST_PAUSE);
        let half_a_second = pause_between_looks(now - Duration::from_millis(500));
        assert!((50..LONGEST_PAUSE.as_millis()).contains(&half_a_second.as_millis()), "{half_a_second:?}");
        assert_eq!(pause_between_looks(now - Duration::from_secs(60)), LONGEST_PAUSE);
    }

    use super::*;
    use super::super::Loader;
    use super::super::constants::*;
    use super::super::threads::ThreadMemory;

    #[test]
    fn the_current_vcpu_follows_the_call() {
        assert_eq!(current_vcpu(), None, "not in a call");
        begin_call(MAIN_TID, false);
        assert_eq!(current_vcpu(), Some(super::super::threads::MAIN_VCPU_ID));
        end_call();
        begin_call(3, false);
        assert_eq!(current_vcpu(), Some(3));
        end_call();
        assert_eq!(current_vcpu(), None);
    }

    #[test]
    fn nothing_interrupts_outside_a_call() {
        let loader = Loader::new_mock();
        loader.dos_set_signal_exception_focus(SIG_SETFOCUS, 0);
        loader.post_signal(XCPT_SIGNAL_INTR);
        assert!(!loader.interrupted(), "not in a call");
        begin_call(MAIN_TID, true);
        assert!(loader.interrupted());
        assert!(!end_call());
        assert!(!loader.interrupted());
    }

    #[test]
    fn a_signal_interrupts_thread_1_only_when_it_can_take_it() {
        let loader = Loader::new_mock();
        loader.dos_set_signal_exception_focus(SIG_SETFOCUS, 0);
        begin_call(MAIN_TID, true);
        assert!(!loader.interrupted(), "nothing pending");
        loader.post_signal(XCPT_SIGNAL_BREAK);
        assert!(loader.interrupted());
        // No stack room: the signal waits for the call.
        begin_call(MAIN_TID, false);
        assert!(!loader.interrupted());
        // Other threads never take signals.
        begin_call(2, true);
        assert!(!loader.interrupted());
        // Nor does the exit-list thread.
        begin_call(MAIN_TID, true);
        loader.shared.threads.exit_list_active.store(true, Ordering::Release);
        assert!(!loader.interrupted());
        loader.shared.threads.exit_list_active.store(false, Ordering::Release);
        // Held (delivered, not acknowledged): nothing interrupts.
        loader.shared.threads.signals.lock_or_recover().take();
        assert!(!loader.interrupted());
        end_call();
    }

    /// Each call has its own error for it (ADR-0247).
    #[test]
    fn a_call_that_a_signal_ends_says_so() {
        let loader = Loader::new_mock();
        loader.shared.threads.table.lock_or_recover().start(2, ThreadMemory { stack: 0x1000, tib: 0x2000, paging: 0 });
        let child = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let pid = loader.shared.process_mgr.lock_or_recover().add_child(child);
        loader.dos_set_signal_exception_focus(SIG_SETFOCUS, 0);
        loader.post_signal(XCPT_SIGNAL_BREAK);
        begin_call(MAIN_TID, true);
        assert_eq!(loader.dos_sleep(30_000), ERROR_TS_WAKEUP);
        loader.guest_write::<u32>(0x3000, 2).unwrap();
        assert_eq!(loader.dos_wait_thread(MAIN_VCPU_FOR_TEST, 0x3000, 0), ERROR_INTERRUPT);
        assert_eq!(loader.dos_wait_child(0, 0, 0x3000, 0x3010, pid), ERROR_INTERRUPT);
        end_call();
        let mut child = loader.shared.process_mgr.lock_or_recover().children.remove(&pid).unwrap();
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[test]
    fn a_wait_for_a_semaphore_ends_with_a_signal() {
        let loader = Loader::new_mock();
        loader.dos_set_signal_exception_focus(SIG_SETFOCUS, 0);
        let handle = || loader.guest_read::<u32>(0x3000).unwrap();
        assert_eq!(loader.dos_create_event_sem(0, 0x3000, 0, 0), NO_ERROR);
        let event = handle();
        assert_eq!(loader.dos_create_mutex_sem(5, 0, 0x3000, 0, 1), NO_ERROR);
        let mutex = handle();
        loader.guest_write::<u32>(0x3010, event).unwrap();
        assert_eq!(loader.dos_create_mux_wait_sem(0, 0x3000, 1, 0x3010, DCMW_WAIT_ANY), NO_ERROR);
        let list = handle();
        loader.post_signal(XCPT_SIGNAL_BREAK);
        begin_call(MAIN_TID, true);
        assert_eq!(loader.dos_wait_event_sem(event, 30_000), ERROR_INTERRUPT);
        assert_eq!(loader.dos_request_mutex_sem(MAIN_VCPU_FOR_TEST, mutex, 30_000), ERROR_INTERRUPT);
        assert_eq!(loader.dos_wait_mux_wait_sem(MAIN_VCPU_FOR_TEST, list, 30_000, 0), ERROR_INTERRUPT);
        end_call();
    }

    #[test]
    fn a_wait_on_a_pipe_ends_with_a_signal() {
        let loader = Loader::new_mock();
        let dir = tempfile::tempdir().unwrap();
        *loader.shared.npipes.lock().unwrap() = super::super::npipe::NamedPipes::new(super::super::npipe::PipeDir::at(dir.path().join("p")));
        const NAME: u32 = 0x3100;
        loader.guest_write_bytes(NAME, b"\\PIPE\\SIGNAL\0").unwrap();
        loader.dos_set_signal_exception_focus(SIG_SETFOCUS, 0);
        assert_eq!(loader.dos_create_npipe(NAME, 0x3000, NP_ACCESS_DUPLEX, NP_TYPE_MESSAGE | NP_READMODE_MESSAGE | 1, 512, 512, 0), NO_ERROR);
        let server = loader.guest_read::<u32>(0x3000).unwrap();
        loader.post_signal(XCPT_SIGNAL_BREAK);
        begin_call(MAIN_TID, true);
        // Nobody listens yet, so both of these wait.
        assert_eq!(loader.dos_wait_npipe(NAME, 30_000), ERROR_INTERRUPT);
        assert_eq!(loader.dos_call_npipe(NAME, 0x3200, 1, 0x3300, 16, 0x3010, 30_000), ERROR_INTERRUPT);
        assert_eq!(loader.dos_connect_npipe(server), ERROR_INTERRUPT);
        // It listens now: the question goes out, and no answer comes.
        assert_eq!(loader.dos_call_npipe(NAME, 0x3200, 1, 0x3300, 16, 0x3010, 30_000), ERROR_INTERRUPT);
        end_call();
    }

    #[test]
    fn a_wait_on_a_queue_ends_with_a_signal() {
        let loader = Loader::new_mock();
        loader.guest_write_bytes(0x3100, b"\\QUEUES\\SIGNAL\0").unwrap();
        loader.dos_set_signal_exception_focus(SIG_SETFOCUS, 0);
        assert_eq!(loader.dos_create_queue(0x3000, 0, 0x3100), NO_ERROR);
        let queue = loader.guest_read::<u32>(0x3000).unwrap();
        loader.post_signal(XCPT_SIGNAL_BREAK);
        begin_call(MAIN_TID, true);
        loader.guest_write::<u32>(0x3010, 0).unwrap();
        assert_eq!(loader.dos_read_queue(queue, 0, 0x3004, 0x3008, 0, 0, 0, 0), ERROR_INTERRUPT);
        assert_eq!(loader.dos_peek_queue(queue, 0, 0x3004, 0x3008, 0x3010, 0, 0, 0), ERROR_INTERRUPT);
        end_call();
    }

    #[test]
    fn a_termination_interrupts_thread_1_whatever_its_code() {
        let loader = Loader::new_mock();
        begin_call(MAIN_TID, false);
        assert!(!loader.interrupted());
        super::super::signals::request_termination(&loader.shared, 3, TC_EXIT);
        assert!(loader.interrupted());
        assert!(loader.interrupt_restart());
        assert!(end_call(), "the call is made again");
        assert!(!end_call(), "the flag is reset");
    }

    #[test]
    fn a_killed_thread_is_interrupted() {
        let loader = Loader::new_mock();
        loader.shared.threads.table.lock_or_recover().start(2, ThreadMemory { stack: 0x1000, tib: 0x2000, paging: 0 });
        begin_call(2, false);
        assert!(!loader.stop_or_restart());
        assert!(!end_call());
        begin_call(2, false);
        assert_eq!(loader.dos_kill_thread(MAIN_VCPU_FOR_TEST, 2), NO_ERROR);
        assert!(loader.stop_or_restart());
        assert!(end_call());
    }

    /// A write to a full host pipe waits in steps a signal stops: with
    /// nothing written the call gives up to be made again; after a chunk
    /// went, an anonymous pipe's write ends short with what went.
    #[test]
    fn a_signal_stops_a_write_to_a_full_pipe() {
        use std::io::Read;
        use std::os::fd::AsRawFd;
        let loader = Loader::new_mock();
        let (mut r, w) = std::io::pipe().unwrap();
        let wfd = w.as_raw_fd();
        // Fill it: non-blocking for the moment.
        // SAFETY: fcntl on a descriptor owned by this test.
        let fl = unsafe { libc::fcntl(wfd, libc::F_GETFL) };
        unsafe { libc::fcntl(wfd, libc::F_SETFL, fl | libc::O_NONBLOCK) };
        let block = [7u8; 4096];
        let mut filled = 0;
        // SAFETY: writes from a buffer owned here.
        while unsafe { libc::write(wfd, block.as_ptr() as *const libc::c_void, block.len()) } > 0 { filled += 1; }
        unsafe { libc::fcntl(wfd, libc::F_SETFL, fl) };
        assert!(filled > 0);
        loader.dos_set_signal_exception_focus(SIG_SETFOCUS, 0);
        begin_call(MAIN_TID, true);
        loader.post_signal(XCPT_SIGNAL_INTR);
        let data = vec![1u8; 3 * 4096];
        assert_eq!(loader.write_fd_steps(wfd, &data, true), Err(None), "nothing went: made again");
        assert!(end_call());
        // Room for one chunk: it goes, then the signal ends the write short.
        let mut buf = vec![0u8; 4096];
        r.read_exact(&mut buf).unwrap();
        // A fresh process: the first signal is held until acknowledged.
        let loader = Loader::new_mock();
        loader.dos_set_signal_exception_focus(SIG_SETFOCUS, 0);
        begin_call(MAIN_TID, true);
        loader.post_signal(XCPT_SIGNAL_INTR);
        // The first chunk goes before the first wait finds the pipe full.
        assert_eq!(loader.write_fd_steps(wfd, &data, true), Ok(4096));
        assert!(!end_call(), "not made again: it wrote");
        // A reader gone: a broken pipe.
        drop(r);
        assert_eq!(loader.write_fd_steps(wfd, &data, true), Err(Some(libc::EPIPE)));
    }

    /// Fill pipe `wfd` (non-blocking for the moment).
    fn fill_pipe(wfd: std::os::fd::RawFd) {
        // SAFETY: fcntl and write on a descriptor owned by the caller, from
        // a buffer owned here.
        unsafe {
            let fl = libc::fcntl(wfd, libc::F_GETFL);
            libc::fcntl(wfd, libc::F_SETFL, fl | libc::O_NONBLOCK);
            let block = [7u8; 4096];
            while libc::write(wfd, block.as_ptr() as *const libc::c_void, block.len()) > 0 {}
            libc::fcntl(wfd, libc::F_SETFL, fl);
        }
    }

    /// Code review 2026-12-08: a console write (no short writes) still
    /// stops once its thread is killed after its first chunk went, rather
    /// than waiting for ever for a reader that stopped reading.
    #[test]
    fn a_killed_thread_stops_a_write_after_its_first_chunk() {
        use std::io::Read;
        use std::os::fd::AsRawFd;
        let loader = Loader::new_mock();
        let (mut r, w) = std::io::pipe().unwrap();
        fill_pipe(w.as_raw_fd());
        // Room for one chunk.
        let mut buf = vec![0u8; 4096];
        r.read_exact(&mut buf).unwrap();
        loader.shared.threads.table.lock_or_recover().start(2, ThreadMemory { stack: 0x1000, tib: 0x2000, paging: 0 });
        begin_call(2, false);
        assert_eq!(loader.dos_kill_thread(MAIN_VCPU_FOR_TEST, 2), NO_ERROR);
        assert!(loader.killed_or_ending());
        let data = vec![1u8; 3 * 4096];
        assert_eq!(loader.write_fd_steps(w.as_raw_fd(), &data, false), Ok(4096), "the chunk that went, then stopped");
        end_call();
        assert!(!loader.killed_or_ending(), "outside the call");
    }

    /// Code review 2026-12-08: a chunk is written without waiting, so a
    /// pipe another writer filled after `poll` found room never holds the
    /// thread: the write fails with `EAGAIN` (or, where the host has no
    /// such write for pipes, `EOPNOTSUPP`, and a plain write is used).
    #[test]
    fn a_full_pipe_is_never_written_to_blocking() {
        use std::os::fd::AsRawFd;
        let (_r, w) = std::io::pipe().unwrap();
        fill_pipe(w.as_raw_fd());
        let chunk = [1u8; 512];
        assert_eq!(super::super::doscalls::write_nowait(w.as_raw_fd(), &chunk), -1);
        let err = std::io::Error::last_os_error().raw_os_error();
        assert!(err == Some(libc::EAGAIN) || err == Some(libc::EOPNOTSUPP), "{err:?}");
    }

    /// Code review 2026-12-08, round 2: only pipes and sockets are written
    /// without waiting; a regular file (`warpine prog.exe > log`) takes
    /// plain writes, as `RWF_NOWAIT` there can give `EAGAIN` for ever
    /// (XFS, btrfs) while `poll` finds it ready: the write would spin.
    #[test]
    fn a_write_to_a_regular_file_is_plain_and_completes() {
        use std::io::{Read, Seek};
        use std::os::fd::AsRawFd;
        use super::super::doscalls::nowait_suits;
        let (r, w) = std::io::pipe().unwrap();
        assert!(nowait_suits(w.as_raw_fd()) && nowait_suits(r.as_raw_fd()), "a pipe");
        let (a, _b) = std::os::unix::net::UnixStream::pair().unwrap();
        assert!(nowait_suits(a.as_raw_fd()), "a socket");
        let mut file = tempfile::tempfile().unwrap();
        assert!(!nowait_suits(file.as_raw_fd()), "a regular file");
        assert!(!nowait_suits(-1), "no descriptor");
        let loader = Loader::new_mock();
        let data: Vec<u8> = (0..3 * libc::PIPE_BUF + 17).map(|i| i as u8).collect();
        assert_eq!(loader.write_fd_steps(file.as_raw_fd(), &data, false), Ok(data.len()));
        file.rewind().unwrap();
        let mut back = Vec::new();
        file.read_to_end(&mut back).unwrap();
        assert_eq!(back, data, "every byte, once, in order");
    }

    const MAIN_VCPU_FOR_TEST: u32 = super::super::threads::MAIN_VCPU_ID;
}
