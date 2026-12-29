// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Host (Linux) signals Warpine uses, and nothing else of them.
//!
//! - **The vCPU kick signal** (`kick_signal()`, a real-time signal): sent to
//!   the host thread of a vCPU that runs guest code, so that `KVM_RUN`
//!   returns `EINTR` (Linux KVM API, `immediate_exit`: "In the common
//!   scenario where a signal is used to 'kick' a VCPU out of KVM_RUN …").
//!   Its handler does nothing; `SA_RESTART` restarts the system calls it
//!   might interrupt on other threads.
//! - **Requests from other processes** (`HostRequest`): the OS/2 signal
//!   exceptions `XCPT_SIGNAL_INTR`, `XCPT_SIGNAL_BREAK` and
//!   `XCPT_SIGNAL_KILLPROC` (`DosSendSignalException`, `DosKillProcess`
//!   with `DKP_PROCESS`) and "end this process and its descendants"
//!   (`DosKillProcess` with `DKP_PROCESSTREE`) travel as four other
//!   real-time signals. `SIGINT` (Ctrl+C at a terminal that is not in raw
//!   mode, `kill -INT`) arrives as `XCPT_SIGNAL_INTR`, `SIGQUIT` (Ctrl+\ at
//!   such a terminal, which has no Break key; ADR-0093) as
//!   `XCPT_SIGNAL_BREAK`, and `SIGTERM` as `XCPT_SIGNAL_KILLPROC`, so a host that ends a Warpine process the
//!   polite way runs its exit list. The handler only stores the request in
//!   an atomic and writes one byte to a pipe (both async-signal-safe); a
//!   listener thread reads the pipe and hands the request to the process
//!   (`signals.rs`).
//! - **Process flags** (`DosFlagProcess`, a 16-bit call): a flag and its
//!   16-bit argument travel as one more real-time signal, queued with a
//!   value (`SI_QUEUE`, `pidfd_send_signal`); its `SA_SIGINFO` handler
//!   keeps the argument per flag and wakes the listener as above.
//! - **Child processes by pidfd** (`ProcessHandle`): `DosKillProcess`
//!   signals a child through a pidfd taken while the child is known not to
//!   have been reaped, so the signal (and the `SIGKILL` after the grace
//!   period) can never reach another process that reused the pid.
//!
//! All `unsafe` here is a libc call whose arguments are plain values or
//! point at memory owned by this module; each block says why it is sound.

use std::io::Read;
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::sync::Once;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};
use std::time::Duration;

use super::constants::{XCPT_SIGNAL_BREAK, XCPT_SIGNAL_INTR, XCPT_SIGNAL_KILLPROC};
use super::priority::Change;

/// Offsets from `SIGRTMIN` of Warpine's signals (glibc reserves the ones
/// below its `SIGRTMIN`).
const KICK_OFFSET: i32 = 2;
const INTR_OFFSET: i32 = 3;
const BREAK_OFFSET: i32 = 4;
const KILLPROC_OFFSET: i32 = 5;
const KILL_TREE_OFFSET: i32 = 6;
const FLAG_OFFSET: i32 = 7;

/// The process flags of `DosFlagProcess` (`PFLG_A` … `PFLG_C`).
pub const PROCESS_FLAGS: u32 = 3;

/// What another process (or the host) asks of this one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostRequest {
    /// An OS/2 signal exception (`XCPT_SIGNAL_*`).
    Signal(u32),
    /// Ctrl+C or Ctrl+\\ at the terminal (`SIGINT`, `SIGQUIT`): the OS/2
    /// signal it stands for, sent by the terminal to every process of its
    /// process group, which only the session's signal focus takes
    /// (`signals.rs`, `DosSetSignalExceptionFocus`).
    Terminal(u32),
    /// `DosKillProcess(DKP_PROCESSTREE)`: end this process and its
    /// descendants.
    KillTree,
    /// `DosFlagProcess`: process flag 0 … 2 was raised; its argument is
    /// [`take_flag_arg`]'s.
    Flag(u32),
    /// `DosSetPriority` from another process: the changes are
    /// [`take_priority_changes`]'s.
    Priority,
}

/// Every request, in the order the listener hands them on.
const REQUESTS: [HostRequest; 10] = [
    HostRequest::Signal(XCPT_SIGNAL_INTR),
    HostRequest::Signal(XCPT_SIGNAL_KILLPROC),
    HostRequest::Signal(XCPT_SIGNAL_BREAK),
    HostRequest::KillTree,
    HostRequest::Terminal(XCPT_SIGNAL_INTR),
    HostRequest::Terminal(XCPT_SIGNAL_BREAK),
    HostRequest::Flag(0),
    HostRequest::Flag(1),
    HostRequest::Flag(2),
    HostRequest::Priority,
];

/// Bit of `request` in the pending set (signal numbers are 1 … 4).
const fn request_bit(request: HostRequest) -> u32 {
    match request {
        HostRequest::Signal(s) => 1 << (s & 0xF),
        HostRequest::Terminal(s) => 1 << (8 + (s & 0xF)),
        HostRequest::KillTree => 1 << 16,
        HostRequest::Flag(f) => 1 << (20 + (f & 0x3)),
        HostRequest::Priority => 1 << 24,
    }
}

/// The host signal that kicks a vCPU out of `KVM_RUN`.
pub fn kick_signal() -> i32 {
    libc::SIGRTMIN() + KICK_OFFSET
}

/// The real-time signal that carries `request` to another Warpine process.
pub fn request_signal(request: HostRequest) -> Option<i32> {
    let offset = match request {
        HostRequest::Signal(XCPT_SIGNAL_INTR) => INTR_OFFSET,
        HostRequest::Signal(XCPT_SIGNAL_BREAK) => BREAK_OFFSET,
        HostRequest::Signal(XCPT_SIGNAL_KILLPROC) => KILLPROC_OFFSET,
        HostRequest::KillTree => KILL_TREE_OFFSET,
        // These have a signal of their own, with a value ([`flag_signal`]).
        HostRequest::Signal(_) | HostRequest::Terminal(_) | HostRequest::Flag(_) | HostRequest::Priority => return None,
    };
    Some(libc::SIGRTMIN() + offset)
}

/// The real-time signal that carries a process flag, or a change of
/// priority, with its value.
pub fn flag_signal() -> i32 {
    libc::SIGRTMIN() + FLAG_OFFSET
}

/// A flag and its argument as a signal's value, and back.
fn flag_value(flag: u32, arg: u16) -> usize {
    ((flag as usize) << 16) | usize::from(arg)
}
fn flag_of_value(v: usize) -> Option<(u32, u16)> {
    let flag = u32::try_from(v >> 16).ok().filter(|&f| f < PROCESS_FLAGS)?;
    Some((flag, (v & 0xFFFF) as u16))
}

/// A change of priority as a signal's value: past the flags.
fn priority_value(change: Change) -> usize { ((PROCESS_FLAGS as usize) << 16) | usize::from(change.to_word()) }
fn priority_of_value(v: usize) -> Option<u16> {
    (v >> 16 == PROCESS_FLAGS as usize).then_some((v & 0xFFFF) as u16).filter(|&w| Change::of_word(w).is_some())
}

/// The host signal that carries OS/2 signal exception `os2_signal` to
/// another Warpine process, if there is one for it.
pub fn host_signal_for(os2_signal: u32) -> Option<i32> {
    request_signal(HostRequest::Signal(os2_signal))
}

/// The request a host signal carries: Warpine's real-time signals, and
/// `SIGINT` / `SIGQUIT` / `SIGTERM` from the host (async-signal-safe:
/// arithmetic only).
pub fn request_for(host_signal: i32) -> Option<HostRequest> {
    match host_signal {
        libc::SIGINT => return Some(HostRequest::Terminal(XCPT_SIGNAL_INTR)),
        libc::SIGQUIT => return Some(HostRequest::Terminal(XCPT_SIGNAL_BREAK)),
        libc::SIGTERM => return Some(HostRequest::Signal(XCPT_SIGNAL_KILLPROC)),
        _ => {}
    }
    REQUESTS.into_iter().find(|&r| request_signal(r) == Some(host_signal))
}

/// No-op handler of the kick signal: its only purpose is to be delivered.
extern "C" fn on_kick(_sig: libc::c_int) {}

/// Install `handler` for `sig` with `SA_SIGINFO` and `SA_RESTART`.
fn install_siginfo(sig: i32, handler: extern "C" fn(libc::c_int, *mut libc::siginfo_t, *mut libc::c_void)) -> bool {
    // SAFETY: as in `install`; the handler takes SA_SIGINFO's arguments.
    let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
    action.sa_sigaction = handler as *const () as libc::sighandler_t;
    action.sa_flags = libc::SA_RESTART | libc::SA_SIGINFO;
    // SAFETY: `sa_mask` is a field of `action`, valid to write.
    unsafe { libc::sigemptyset(&mut action.sa_mask) };
    // SAFETY: `action` is a fully initialised `sigaction`.
    unsafe { libc::sigaction(sig, &action, std::ptr::null_mut()) == 0 }
}

/// Install `handler` for `sig` with `SA_RESTART`.
fn install(sig: i32, handler: extern "C" fn(libc::c_int)) -> bool {
    // SAFETY: `sigaction` is a plain value struct; all-zero is a valid
    // initial state (empty mask, no flags) before the fields are set.
    let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
    action.sa_sigaction = handler as *const () as libc::sighandler_t;
    action.sa_flags = libc::SA_RESTART;
    // SAFETY: `action.sa_mask` is owned and initialised above;
    // `sigemptyset` only writes it.
    unsafe { libc::sigemptyset(&mut action.sa_mask) };
    // SAFETY: `action` is a fully initialised `sigaction` whose handler is
    // an `extern "C"` function that only does async-signal-safe work;
    // passing null for the old action is allowed.
    unsafe { libc::sigaction(sig, &action, std::ptr::null_mut()) == 0 }
}

/// Install the kick signal's handler (once per process).
pub fn install_kick_handler() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        if !install(kick_signal(), on_kick) {
            log::warn!("cannot install the vCPU kick signal handler: {}", std::io::Error::last_os_error());
        }
    });
}

thread_local! {
    static CACHED_TID: std::cell::Cell<i32> = const { std::cell::Cell::new(0) };
}

/// The Linux thread id of the calling thread (cached per thread).
pub fn current_tid() -> i32 {
    CACHED_TID.with(|c| {
        if c.get() == 0 {
            // `gettid` cannot fail and has no preconditions.
            // SAFETY: a plain system call without arguments.
            c.set(unsafe { libc::gettid() });
        }
        c.get()
    })
}

/// Send the kick signal to thread `tid` of this process. A thread that is
/// gone (or a reused id) is harmless: `tgkill` only reaches this process's
/// threads, and the handler does nothing.
pub fn kick_thread(tid: i32) {
    if tid <= 0 { return; }
    // SAFETY: plain values; `tgkill` restricts the signal to this process.
    unsafe { libc::tgkill(std::process::id() as i32, tid, kick_signal()); }
}

/// Send OS/2 signal exception `os2_signal` to host process `host_pid` (a
/// child Warpine process) by its pid: the caller must know it is not yet
/// reaped (holding the table of children), else a [`ProcessHandle`] is the
/// way. False: no such process, or no host signal for it.
pub fn send_to_process(host_pid: u32, os2_signal: u32) -> bool {
    let Some(sig) = host_signal_for(os2_signal) else { return false };
    let Ok(pid) = i32::try_from(host_pid) else { return false };
    if pid <= 0 { return false; }
    // SAFETY: plain values; `pid` is positive, so exactly one process.
    unsafe { libc::kill(pid, sig) == 0 }
}

/// Send OS/2 signal exception `os2_signal` to the host process `pid`
/// started at `start` (a session record, `session_threads.rs`): through a
/// pidfd, after checking that the process holding the pid is still that
/// one, so a reused pid is never signalled. False when it is not there.
pub fn send_to_identity(pid: u32, start: u64, os2_signal: u32) -> bool {
    let Some(sig) = host_signal_for(os2_signal) else { return false };
    ProcessHandle::of_identity(pid, start).is_some_and(|handle| handle.takes(sig) && handle.send(sig))
}

/// A queued signal's `siginfo_t` as the kernel reads it on x86-64 Linux:
/// `si_signo`, `si_errno`, `si_code`, then the union at 16, whose `_rt`
/// member is `si_pid`, `si_uid` and the value (`sigval`) at 24.
#[repr(C)]
struct QueuedInfo {
    signo: i32,
    errno: i32,
    code: i32,
    _pad: i32,
    pid: i32,
    uid: u32,
    value: usize,
    _rest: [u8; 128 - 32],
}
const _: () = assert!(std::mem::size_of::<QueuedInfo>() == std::mem::size_of::<libc::siginfo_t>());

/// A child process held by a pidfd (Linux 5.3+): what is sent through it
/// reaches exactly that process, never one that reused its pid.
#[derive(Debug)]
pub struct ProcessHandle {
    fd: OwnedFd,
    pid: u32,
    /// It is known to be a Warpine process: a session record named it.
    recorded: bool,
}

/// How long a Warpine process that has just started is given to take the
/// requests of others: before that, a signal would end it.
const START_GRACE: Duration = if cfg!(test) { Duration::from_millis(300) } else { Duration::from_secs(10) };
/// The time between two looks at whether it does.
const START_STEP: Duration = Duration::from_millis(5);

/// Whether a process whose `/proc/PID/status` is `status` takes `sig`: it
/// has a handler, or it blocks the signal to wait for it, as the package
/// starter's relay does (one that blocks `SIGHUP` too blocks every signal,
/// which starting a thread does for a moment).
fn takes_signal(status: &str, sig: i32) -> bool {
    let in_mask = |mask: &str, sig: i32| status.lines().find_map(|l| l.strip_prefix(mask))
        .and_then(|bits| u64::from_str_radix(bits.trim(), 16).ok()).is_some_and(|bits| bits >> (sig - 1) & 1 != 0);
    in_mask("SigCgt:", sig) || in_mask("SigBlk:", sig) && !in_mask("SigBlk:", libc::SIGHUP)
}

impl ProcessHandle {
    /// Take a pidfd of process `host_pid`. The caller must know the process
    /// has not been reaped (a child not yet waited for), so the pid is its.
    pub fn open(host_pid: u32) -> Option<Self> {
        let pid = libc::pid_t::try_from(host_pid).ok().filter(|&p| p > 0)?;
        // SAFETY: `pidfd_open(pid, 0)` takes plain values and returns a new
        // descriptor or -1.
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
        let fd = i32::try_from(fd).ok().filter(|&fd| fd >= 0)?;
        // SAFETY: `fd` was just returned by the kernel and is owned by no
        // one else.
        Some(ProcessHandle { fd: unsafe { OwnedFd::from_raw_fd(fd) }, pid: host_pid, recorded: false })
    }

    /// The host's id of it.
    pub fn host(&self) -> u32 { self.pid }

    /// Host process `pid` started at `start` (a session record), if it is
    /// that one still.
    pub fn of_identity(pid: u32, start: u64) -> Option<Self> {
        // The pidfd holds the process it was opened on; the start time says
        // it is the recorded one.
        let handle = Self { recorded: true, ..Self::open(pid)? };
        (super::session_threads::proc_start_time(pid) == Some(start)).then_some(handle)
    }

    /// Wait until the process takes `sig`, when it is a Warpine process,
    /// which soon does; another program is as it is.
    /// False: it ended, or does not get there.
    fn takes(&self, sig: i32) -> bool {
        let of = |what: &str| format!("/proc/{}/{what}", self.pid);
        // Of a process that is no descendant Landlock hides the program (ADR-0169).
        let same_program = || std::fs::read_link(of("exe")).ok().zip(std::env::current_exe().ok()).is_some_and(|(its, own)| its == own);
        let since = std::time::Instant::now();
        while (self.recorded || same_program()) && !std::fs::read_to_string(of("status")).is_ok_and(|status| takes_signal(&status, sig)) {
            if since.elapsed() > START_GRACE || self.wait_exit(START_STEP) { return false; }
        }
        true
    }

    /// Send OS/2 signal exception `os2_signal` to the process, once it
    /// takes them. False when it has ended, and for no such signal.
    pub fn send_exception(&self, os2_signal: u32) -> bool {
        host_signal_for(os2_signal).is_some_and(|sig| self.takes(sig) && self.send(sig))
    }

    /// Ask the process and its descendants to end (`DosStopSession`), once
    /// it takes that; one that does not get there ends by the signal.
    /// False when it has ended.
    pub fn end_tree(&self) -> bool {
        request_signal(HostRequest::KillTree).is_some_and(|sig| { self.takes(sig); self.send(sig) })
    }

    /// Send host signal `sig` to the process. False once it has ended.
    pub fn send(&self, sig: i32) -> bool {
        // SAFETY: plain values; the pidfd is open; no `siginfo` (null).
        unsafe {
            libc::syscall(libc::SYS_pidfd_send_signal, self.fd.as_raw_fd(), sig,
                          std::ptr::null::<libc::siginfo_t>(), 0) == 0
        }
    }

    /// Raise process flag `flag` (0 … 2) with `arg` in the process: the
    /// flag signal queued with its value. False once it has ended.
    pub fn flag(&self, flag: u32, arg: u16) -> bool {
        if flag >= PROCESS_FLAGS { return false; }
        self.takes(flag_signal()) && self.queue(flag_signal(), flag_value(flag, arg))
    }

    /// Ask the process to change its threads' priority (`priority.rs`).
    /// False once it has ended.
    pub fn ask_priority(&self, change: Change) -> bool {
        self.takes(flag_signal()) && self.queue(flag_signal(), priority_value(change))
    }

    /// Pass on host signal `sig` with its `value`, as the package starter
    /// does with what its relay received (ADR-0200). One that is no wish to
    /// end the process waits until it takes them. False once it has ended.
    pub fn pass_on(&self, sig: i32, value: usize) -> bool {
        (ends_a_process(sig) || self.takes(sig)) && self.queue(sig, value)
    }

    /// Queue host signal `sig` with `value` to the process (as
    /// `sigqueue(3)` does). False once it has ended.
    fn queue(&self, sig: i32, value: usize) -> bool {
        let info = QueuedInfo {
            signo: sig, errno: 0, code: libc::SI_QUEUE, _pad: 0,
            // SAFETY: plain calls without arguments.
            pid: unsafe { libc::getpid() }, uid: unsafe { libc::getuid() },
            value, _rest: [0; 128 - 32],
        };
        // SAFETY: plain values; the pidfd is open; `info` is a whole
        // siginfo_t-sized record living for the call, which the kernel
        // only reads.
        unsafe {
            libc::syscall(libc::SYS_pidfd_send_signal, self.fd.as_raw_fd(), sig,
                          (&info as *const QueuedInfo).cast::<libc::siginfo_t>(), 0) == 0
        }
    }

    /// How the process ended, once its parent has reaped it: also for one
    /// that is no child of ours (`PIDFD_GET_INFO` with `PIDFD_INFO_EXIT`,
    /// Linux 6.15). `None` before that, and on an older kernel.
    pub fn exit_status(&self) -> Option<std::process::ExitStatus> {
        // SAFETY: `pidfd_info` is plain integers, for which zero is a value.
        let mut info: libc::pidfd_info = unsafe { std::mem::zeroed() };
        info.mask = u64::from(libc::PIDFD_INFO_EXIT);
        // SAFETY: the pidfd is open; `info` is a whole `pidfd_info`, whose
        // size the request's number holds, valid for the call.
        let rc = unsafe { libc::ioctl(self.fd.as_raw_fd(), libc::PIDFD_GET_INFO, &mut info) };
        (rc == 0 && info.mask & u64::from(libc::PIDFD_INFO_EXIT) != 0)
            .then(|| std::os::unix::process::ExitStatusExt::from_raw(info.exit_code))
    }

    /// Wait up to `timeout` for the process to end; true when it has.
    pub fn wait_exit(&self, timeout: Duration) -> bool {
        let ms = i32::try_from(timeout.as_millis()).unwrap_or(i32::MAX);
        let mut p = libc::pollfd { fd: self.fd.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        let deadline = std::time::Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            let wait = i32::try_from(left.as_millis()).unwrap_or(ms);
            // SAFETY: `p` is one valid pollfd for the duration of the call.
            let n = unsafe { libc::poll(&mut p, 1, wait) };
            if n > 0 { return true; }
            if n == 0 { return false; }
            if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
                return false;
            }
        }
    }
}

/// Whether host signal `sig` is a wish to end a process.
pub fn ends_a_process(sig: i32) -> bool {
    [libc::SIGINT, libc::SIGQUIT, libc::SIGTERM].contains(&sig)
        || [HostRequest::Signal(XCPT_SIGNAL_KILLPROC), HostRequest::KillTree].into_iter().any(|r| request_signal(r) == Some(sig))
}

/// Whether a process with wait status `status` ended because another asked
/// it to or killed it, before it could end by itself.
pub fn ended_by_others(status: std::process::ExitStatus) -> bool {
    std::os::unix::process::ExitStatusExt::signal(&status).is_some_and(|sig| sig == libc::SIGKILL || ends_a_process(sig))
}

/// What may take up to [`START_GRACE`], done one after another on a thread
/// of its own, so that the thread that hears of requests goes on hearing.
#[derive(Default)]
pub struct InTurn(std::sync::OnceLock<Option<std::sync::mpsc::Sender<Task>>>);
type Task = Box<dyn FnOnce() + Send>;

impl InTurn {
    pub fn run(&self, what: impl FnOnce() + Send + 'static) {
        let queue = self.0.get_or_init(|| {
            let (queue, turn) = std::sync::mpsc::channel::<Task>();
            std::thread::Builder::new().name("os2-pass-on".into()).spawn(move || turn.into_iter().for_each(|what| what()))
                .inspect_err(|e| log::warn!("requests to other processes are lost: {e}")).ok().map(|_| queue)
        });
        if let Some(queue) = queue { let _ = queue.send(Box::new(what)); }
    }
}

/// Pass every request to this process on to the one `handle` holds: this
/// one is the anchor of a package, whose program is that process, with the
/// same OS/2 process id (ADR-0169). Ctrl+C at a terminal does what it did.
pub fn pass_requests_on(handle: ProcessHandle) {
    let handle = std::sync::Arc::new(handle);
    let later = InTurn::default();
    listen(false, move |request| {
        let to = std::sync::Arc::clone(&handle);
        match request {
            // At once, whether it takes it or ends by it.
            HostRequest::Signal(XCPT_SIGNAL_KILLPROC) | HostRequest::KillTree => { request_signal(request).map(|sig| to.send(sig)); }
            HostRequest::Signal(signal) => later.run(move || { to.send_exception(signal); }),
            HostRequest::Terminal(_) => {}
            HostRequest::Priority => {
                let changes: Vec<Change> = take_priority_changes().collect();
                later.run(move || for by in changes { to.ask_priority(by); });
            }
            HostRequest::Flag(flag) => if let Some(arg) = take_flag_arg(flag) { later.run(move || { to.flag(flag, arg); }) },
        }
    });
}

/// Requests received but not yet read by the listener (`request_bit`).
static RECEIVED: AtomicU32 = AtomicU32::new(0);
/// Write end of the listener's pipe (-1: none).
static WAKE_FD: AtomicI32 = AtomicI32::new(-1);

/// Handler of the request signals: async-signal-safe only (arithmetic,
/// atomic store, `write`).
extern "C" fn on_request(sig: libc::c_int) {
    if let Some(r) = request_for(sig) {
        RECEIVED.fetch_or(request_bit(r), Ordering::SeqCst);
        wake_listener(WAKE_FD.load(Ordering::SeqCst));
    }
}

/// Ctrl+C or Ctrl+\ was typed at the terminal of the built-in CMD.EXE.
static INTERRUPTED: AtomicBool = AtomicBool::new(false);

/// Handler of the shell's `SIGINT` and `SIGQUIT`: one atomic store.
extern "C" fn on_interrupt(_sig: libc::c_int) {
    INTERRUPTED.store(true, Ordering::SeqCst);
}

/// The built-in CMD.EXE reads a terminal: Ctrl+C, which the terminal sends
/// to every process of its group, is noted ([`take_interrupt`]) instead of
/// ending the shell. The programs it starts take the signal themselves (a
/// handler does not outlive `execve`).
pub fn note_interrupts() {
    for sig in [libc::SIGINT, libc::SIGQUIT] {
        if !install(sig, on_interrupt) { log::warn!("cannot install the handler of signal {sig}"); }
    }
}

/// Another process sent the shell `XCPT_SIGNAL_INTR` or `XCPT_SIGNAL_BREAK`: as when Ctrl+C is typed.
pub fn interrupt() { INTERRUPTED.store(true, Ordering::SeqCst); }

/// Whether Ctrl+C was typed since the last call ([`note_interrupts`]).
pub fn take_interrupt() -> bool { INTERRUPTED.swap(false, Ordering::SeqCst) }

/// Whether there is one for [`take_interrupt`] to take.
pub fn interrupt_waits() -> bool { INTERRUPTED.load(Ordering::SeqCst) }

/// Each process flag's argument, once raised and not yet taken: bit 16
/// set, the argument below.
static FLAG_ARGS: [AtomicU32; PROCESS_FLAGS as usize] = [AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0)];
const FLAG_RAISED: u32 = 1 << 16;

/// Changes of priority that came and were not taken yet, the oldest in the
/// highest bits (no change is 0): four, and a fifth before the listener
/// has run is lost.
static PRIORITY_CHANGES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// `queue` with `change` at its end, when there is room.
fn queued(queue: u64, change: u16) -> Option<u64> { (queue >> 48 == 0).then_some(queue << 16 | u64::from(change)) }

/// The changes of priority that came, oldest first.
pub fn take_priority_changes() -> impl Iterator<Item = Change> {
    let queue = PRIORITY_CHANGES.swap(0, Ordering::SeqCst);
    [48, 32, 16, 0].into_iter().filter_map(move |shift| Change::of_word((queue >> shift) as u16))
}

/// Handler of the flag signal (`SA_SIGINFO`): async-signal-safe only.
extern "C" fn on_flag(_sig: libc::c_int, info: *mut libc::siginfo_t, _ctx: *mut libc::c_void) {
    if info.is_null() { return; }
    // SAFETY: the kernel passes a valid siginfo_t for an SA_SIGINFO
    // handler; reading its value is plain memory.
    let value = unsafe { (*info).si_value().sival_ptr } as usize;
    if let Some(change) = priority_of_value(value) {
        let _ = PRIORITY_CHANGES.try_update(Ordering::SeqCst, Ordering::SeqCst, |queue| queued(queue, change));
        RECEIVED.fetch_or(request_bit(HostRequest::Priority), Ordering::SeqCst);
        wake_listener(WAKE_FD.load(Ordering::SeqCst));
        return;
    }
    let Some((flag, arg)) = flag_of_value(value) else { return };
    FLAG_ARGS[flag as usize].store(FLAG_RAISED | u32::from(arg), Ordering::SeqCst);
    RECEIVED.fetch_or(request_bit(HostRequest::Flag(flag)), Ordering::SeqCst);
    wake_listener(WAKE_FD.load(Ordering::SeqCst));
}

/// The argument process flag `flag` was raised with, once: `None` when it
/// was not raised since it was last taken.
pub fn take_flag_arg(flag: u32) -> Option<u16> {
    let v = FLAG_ARGS.get(flag as usize)?.swap(0, Ordering::SeqCst);
    (v & FLAG_RAISED != 0).then_some((v & 0xFFFF) as u16)
}

/// Write the listener's wake-up byte to `fd` (none when negative), from a
/// signal handler: async-signal-safe, and `errno` is left as the
/// interrupted code had it. Code review 2026-12-04: a failed `write` (a
/// full pipe, `EAGAIN`) changed `errno` under whatever thread the signal
/// interrupted, between its call and its look at `errno`.
fn wake_listener(fd: libc::c_int) {
    if fd < 0 { return; }
    // SAFETY: `__errno_location` returns this thread's `errno`, valid for
    // the thread's life; reading and writing it is async-signal-safe.
    let saved = unsafe { *libc::__errno_location() };
    let byte = 1u8;
    // SAFETY: `byte` lives on this stack frame for the call; `write` is
    // async-signal-safe; a full pipe (non-blocking) just fails, and the
    // listener reads `RECEIVED` anyway.
    unsafe { libc::write(fd, (&byte as *const u8).cast(), 1); }
    // SAFETY: as above.
    unsafe { *libc::__errno_location() = saved; }
}

/// The host signals Warpine sends between its processes and takes from
/// the host: the requests, `SIGINT`, `SIGQUIT`, `SIGTERM`, and the flag
/// signal, which the package starter's relay passes on (ADR-0200).
pub fn passed_on_signals() -> Vec<i32> {
    let mut sigs = request_host_signals();
    sigs.push(flag_signal());
    sigs
}

/// The host signals the listener takes.
fn request_host_signals() -> Vec<i32> {
    let mut sigs: Vec<i32> = REQUESTS.into_iter().filter_map(request_signal).collect();
    sigs.extend([libc::SIGINT, libc::SIGQUIT, libc::SIGTERM]);
    sigs
}

/// Start listening for requests from other processes and the host (once
/// per process): `deliver(request)` runs on a listener thread for each.
/// Without `typed` ones, Ctrl+C at a terminal does what it did.
pub fn listen(typed: bool, deliver: impl Fn(HostRequest) + Send + 'static) {
    static ONCE: Once = Once::new();
    let mut deliver = Some(deliver);
    ONCE.call_once(|| {
        let Some(deliver) = deliver.take() else { return };
        let Ok((mut reader, writer)) = UnixStream::pair() else {
            log::warn!("signal exceptions: no pipe; other processes cannot signal this one");
            return;
        };
        if writer.set_nonblocking(true).is_err() { return; }
        // The write end stays open for the life of the process.
        WAKE_FD.store(writer.into_raw_fd(), Ordering::SeqCst);
        let spawned = std::thread::Builder::new().name("os2-signals".into()).spawn(move || {
            let mut buf = [0u8; 64];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => return,
                    Err(e) if e.kind() != std::io::ErrorKind::Interrupted => return,
                    _ => {}
                }
                let bits = RECEIVED.swap(0, Ordering::SeqCst);
                for r in REQUESTS {
                    if bits & request_bit(r) != 0 { deliver(r); }
                }
            }
        });
        if spawned.is_err() { return; }
        for sig in request_host_signals().into_iter().filter(|sig| typed || ![libc::SIGINT, libc::SIGQUIT].contains(sig)) {
            if !install(sig, on_request) {
                log::warn!("cannot install the handler of signal {}", sig);
            }
        }
        if !install_siginfo(flag_signal(), on_flag) {
            log::warn!("cannot install the handler of the process flags' signal");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Code review 2026-12-04: the handler's `write` left its `errno`
    /// (here `EBADF`) for the code the signal interrupted.
    #[test]
    fn waking_the_listener_keeps_errno() {
        const MARK: libc::c_int = libc::EINTR;
        // SAFETY: this thread's errno, as in `wake_listener`.
        unsafe { *libc::__errno_location() = MARK; }
        wake_listener(i32::MAX); // no such descriptor: the write fails
        // SAFETY: as above.
        assert_eq!(unsafe { *libc::__errno_location() }, MARK);
        let (reader, writer) = UnixStream::pair().unwrap();
        writer.set_nonblocking(true).unwrap();
        wake_listener(writer.as_raw_fd());
        let mut byte = [0u8; 1];
        (&reader).read_exact(&mut byte).unwrap();
        assert_eq!(byte, [1], "the byte still arrives");
    }

    #[test]
    fn signal_numbers_are_distinct_real_time_signals() {
        let kick = kick_signal();
        let mut sigs: Vec<i32> = REQUESTS.into_iter().filter_map(request_signal).collect();
        sigs.push(kick);
        sigs.push(flag_signal());
        for (i, a) in sigs.iter().enumerate() {
            assert!(*a >= libc::SIGRTMIN() && *a <= libc::SIGRTMAX());
            assert!(sigs[i + 1..].iter().all(|b| b != a), "{sigs:?}");
        }
        // A flag or a priority comes with a value: no request of its own.
        assert_eq!(request_for(flag_signal()), None);
        for r in REQUESTS.into_iter().filter(|r| !matches!(r, HostRequest::Terminal(_) | HostRequest::Flag(_) | HostRequest::Priority)) {
            assert_eq!(request_for(request_signal(r).unwrap()), Some(r));
        }
        assert_eq!(request_for(kick), None);
        assert_eq!(request_for(libc::SIGINT), Some(HostRequest::Terminal(XCPT_SIGNAL_INTR)));
        assert_eq!(request_for(libc::SIGQUIT), Some(HostRequest::Terminal(XCPT_SIGNAL_BREAK)));
        assert_eq!(request_signal(HostRequest::Terminal(XCPT_SIGNAL_INTR)), None, "never sent between processes");
        assert_eq!(request_for(libc::SIGTERM), Some(HostRequest::Signal(XCPT_SIGNAL_KILLPROC)));
        assert_eq!(request_for(libc::SIGHUP), None);
        assert_eq!(host_signal_for(2), None);
        let bits: Vec<u32> = REQUESTS.into_iter().map(request_bit).collect();
        assert!(bits.iter().enumerate().all(|(i, b)| bits[i + 1..].iter().all(|c| c != b)));
    }

    #[test]
    fn kicking_a_thread_interrupts_a_blocking_call_only_once_handled() {
        install_kick_handler();
        // A kick to a sleeping thread must not kill the process (the
        // handler is installed) and must not cut the sleep short for good.
        let (tx, rx) = std::sync::mpsc::channel();
        let sleeper = std::thread::spawn(move || {
            tx.send(current_tid()).unwrap();
            let start = std::time::Instant::now();
            std::thread::sleep(std::time::Duration::from_millis(50));
            start.elapsed()
        });
        let tid = rx.recv().unwrap();
        kick_thread(tid);
        assert!(sleeper.join().unwrap() >= std::time::Duration::from_millis(50));
        assert_eq!(current_tid(), current_tid());
        kick_thread(0); // ignored
    }

    /// A process flag travels as the flag signal's queued value and comes
    /// back as its flag and argument, once (DosFlagProcess to another
    /// process); a value naming no flag is dropped.
    #[test]
    fn a_flag_and_its_argument_travel_as_the_signal_s_value() {
        assert_eq!(flag_of_value(flag_value(2, 0xBEEF)), Some((2, 0xBEEF)));
        assert_eq!(flag_of_value(flag_value(PROCESS_FLAGS, 1)), None, "flags 0 to 2 only");
        assert!(install_siginfo(flag_signal(), on_flag));
        let me = ProcessHandle::open(std::process::id()).expect("pidfd_open (Linux 5.3+)");
        assert!(me.flag(1, 1234), "pidfd_send_signal with a queued value");
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut got = None;
        while got.is_none() && std::time::Instant::now() < deadline {
            got = take_flag_arg(1);
            std::thread::yield_now();
        }
        assert_eq!(got, Some(1234));
        assert_eq!(take_flag_arg(1), None, "taken once");
        assert!(!me.flag(PROCESS_FLAGS, 1), "no such flag");
    }

    #[test]
    fn changes_of_priority_come_in_order() {
        let change = |delta: i32| Change::of_word(0x8000 | 0x100 | (delta + 31) as u16).unwrap();
        for c in [change(5), change(-31)] {
            assert_eq!(priority_of_value(priority_value(c)), Some(c.to_word()));
            assert_eq!(flag_of_value(priority_value(c)), None, "no flag");
        }
        assert_eq!([priority_of_value(flag_value(2, 0x8100)), priority_of_value(3 << 16)], [None; 2]);
        let mut queue = 0;
        for i in 1..=4 { queue = queued(queue, change(i).to_word()).unwrap(); }
        assert_eq!(queued(queue, change(5).to_word()), None, "full");
        PRIORITY_CHANGES.store(queue, Ordering::SeqCst);
        assert_eq!(take_priority_changes().collect::<Vec<_>>(), [change(1), change(2), change(3), change(4)]);
        assert_eq!(take_priority_changes().count(), 0);
    }

    /// A Warpine process is asked once it can answer; until then the signal
    /// would end it.
    #[test]
    fn a_handler_is_read_from_the_process_status() {
        let status = |blocked: u64| format!("Name:\twarpine\nSigBlk:\t{blocked:016x}\nSigCgt:\t0000000800000002\nThreads:\t3\n");
        assert!(takes_signal(&status(0), 2) && takes_signal(&status(0), 36));
        assert!(!takes_signal(&status(0), 1) && !takes_signal(&status(0), 64) && !takes_signal("Name:\tx\n", 2));
        assert!(takes_signal(&status(1 << 39), 40), "a relay waits for it");
        assert!(!takes_signal(&status(u64::MAX), 40), "all blocked, for a moment");
        let mut other = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let handle = ProcessHandle::open(other.id()).expect("pidfd_open (Linux 5.3+)");
        assert!(handle.takes(flag_signal()), "another program is not waited for");
        other.kill().unwrap();
        other.wait().unwrap();
    }

    /// The review of round 6b: a program that is no descendant's was not
    /// known as Warpine's, and ended by what it could not take yet.
    #[test]
    fn a_recorded_process_is_waited_for_and_then_asked_to_end_all_the_same() {
        let mut other = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let start = super::super::session_threads::proc_start_time(other.id()).unwrap();
        let handle = ProcessHandle::of_identity(other.id(), start).expect("pidfd_open (Linux 5.3+)");
        assert!(!handle.send_exception(XCPT_SIGNAL_INTR) && !handle.flag(0, 1), "it takes neither");
        assert!(other.try_wait().unwrap().is_none(), "nor does it end by them");
        assert!(handle.end_tree(), "what is to end does");
        assert!(ended_by_others(other.wait().unwrap()));
        assert!(!handle.end_tree(), "it has ended");
        let crashed = std::process::Command::new("sh").args(["-c", "kill -SEGV $$"]).status().unwrap();
        assert!(!ended_by_others(crashed));
    }

    /// Who hands something over goes on, and all is done in its order.
    #[test]
    fn what_takes_long_is_done_in_turn() {
        let (hold, held) = std::sync::mpsc::channel::<()>();
        let (done, seen) = std::sync::mpsc::channel();
        let later = InTurn::default();
        later.run(move || { let _ = held.recv(); });
        for n in 0..3 { let done = done.clone(); later.run(move || { let _ = done.send(n); }); }
        assert!(seen.try_recv().is_err(), "the first one still waits");
        hold.send(()).unwrap();
        assert_eq!(seen.iter().take(3).collect::<Vec<_>>(), [0, 1, 2]);
    }

    #[test]
    fn sending_to_no_process_fails() {
        assert!(!send_to_process(0, XCPT_SIGNAL_INTR));
        assert!(!send_to_process(u32::MAX, XCPT_SIGNAL_INTR));
        assert!(!send_to_process(std::process::id(), 2));
        assert!(ProcessHandle::open(0).is_none());
        assert!(ProcessHandle::open(u32::MAX).is_none());
    }

    #[test]
    fn a_pidfd_tells_how_its_process_ended() {
        let mut child = std::process::Command::new("sh").args(["-c", "exit 7"]).spawn().unwrap();
        let h = ProcessHandle::open(child.id()).expect("pidfd_open (Linux 5.3+)");
        child.wait().unwrap();
        // `None`: a kernel before 6.15.
        assert!(h.exit_status().is_none_or(|s| s.code() == Some(7)), "{:?}", h.exit_status());
        assert!(ProcessHandle::open(std::process::id()).unwrap().exit_status().is_none(), "this one runs");
    }

    #[test]
    fn a_pidfd_reaches_only_its_child_and_sees_it_end() {
        let mut child = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let h = ProcessHandle::open(child.id()).expect("pidfd_open (Linux 5.3+)");
        assert!(!h.wait_exit(Duration::from_millis(20)), "still running");
        assert!(h.send(libc::SIGKILL));
        assert!(h.wait_exit(Duration::from_secs(5)), "ended");
        child.wait().unwrap();
        // Reaped: nothing reaches a process that may reuse the pid.
        assert!(!h.send(libc::SIGKILL));
        assert!(h.wait_exit(Duration::from_millis(1)));
    }
}
