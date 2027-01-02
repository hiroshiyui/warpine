// SPDX-License-Identifier: GPL-3.0-or-later
//
// What a child process started by `DosExecPgm` gets from its parent: the
// command line, the environment and the inheritable handles. A child
// is a separate Warpine process, so these go through the host `exec`:
//
// - `WARPINE_OS2ARG0` / `WARPINE_OS2ARGS` — the two strings of DosExecPgm's
//   argument block (program name, arguments), escaped (`escape`);
// - `WARPINE_OS2ENV` — the environment block (DosExecPgm's, or the
//   parent's own for a NULL `pEnv`), its strings separated by escaped NULs;
// - `WARPINE_HANDLES` — the handles the child inherits:
//   `handle,fd,a,fhstate` for an anonymous pipe or NUL,
//   `handle,fd,c,fhstate,openmode,pipemode,cbout,cbin,timeout,instances,namehex`
//   for the client end of a named pipe, and
//   `handle,fd,f,fhstate,drive,file,pathhex` for a file, `file` the same
//   for duplicates (`vfs::ChildFile`; taken once the drives are mounted,
//   `take_inherited_files`). The host descriptors stay
//   close-on-exec in the parent; only the child being started gets them
//   (`pre_exec` clears the flag in the forked child just before `exec`), so
//   no other process — and no other child started at the same time —
//   receives them. Standard handles 0–2 also go to the child's host
//   standard streams.
//
// - `WARPINE_PID` / `WARPINE_PPID` — the child's process id, which the
//   parent chose (`admit_child`), and the parent's own: the child reports
//   them in `pib_ulpid` / `pib_ulppid`, and the parent uses the same id in
//   `DosExecPgm`'s result, `DosWaitChild`, `DosKillProcess` and
//   `DosSendSignalException`. A process without them (the first of a
//   session) is `PROCESS_ID` with parent `NO_PARENT_PROCESS_ID`. Ids come
//   from a counter in the session's private directory
//   (`session_threads.rs`), so they are unique within the session.
// - `WARPINE_KBD_LAYOUT` — the keyboard layout `KEYB` chose (`US`, `FR189`
//   …), so programs started afterwards translate with it (ADR-0139).
// - `WARPINE_PRIORITY` — the class and level of the thread that starts it
//   (`priority.rs`).
// - `WARPINE_CLOCK_OFFSET` — the parent's clock offset (`clock.rs`), so a
//   `DosSetDateTime` before the start reaches the child (ADR-0039).
//
// The server end of a named pipe is not passed on (unverified whether OS/2
// lets a child serve its parent's instance; Warpine keeps it in the
// process that created it).

use std::ffi::{OsStr, OsString};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::sync::Arc;

use log::{debug, warn};

use super::managers::{PipeHandle, PipeObject};
use super::mutex_ext::MutexExt;
use super::npipe::{self, PipeSpec};
use super::npipe_unread::Unread;
use super::constants::{FIRST_CHILD_PROCESS_ID, MAX_PROCESS_ID, NO_PARENT_PROCESS_ID, PROCESS_ID};
use super::session_threads::Reservation;

pub const HANDLES_ENV: &str = "WARPINE_HANDLES";
pub const ARG0_ENV: &str = "WARPINE_OS2ARG0";
pub const ARGS_ENV: &str = "WARPINE_OS2ARGS";
pub const ENV_ENV: &str = "WARPINE_OS2ENV";
/// The keyboard layout a child starts with (ADR-0139).
pub const KBD_LAYOUT_ENV: &str = "WARPINE_KBD_LAYOUT";
/// The child's process id (decimal).
pub const PID_ENV: &str = "WARPINE_PID";
/// The parent's process id (decimal).
pub const PPID_ENV: &str = "WARPINE_PPID";
/// The OS/2 current drive and directories a child starts with
/// (`cwd_strings`, escaped).
pub const CWD_ENV: &str = "WARPINE_OS2CWD";
/// A program a package's process starts from the package (ADR-0165): its
/// path in the package; the child runs the package's file with it.
pub const PACKAGE_PROGRAM_ENV: &str = "WARPINE_PACKAGE_PROGRAM";
/// The identity (`<device>:<inode>`) of a `.WAP` named from outside its
/// package, as the starter checked it beneath the drive's root: the child
/// runs it only if the file it opens is that one (ADR-0009 addendum
/// 2026-12-13: a link swapped in after the check is refused).
pub const PACKAGE_IDENTITY_ENV: &str = "WARPINE_PACKAGE_IDENTITY";

/// [`PACKAGE_IDENTITY_ENV`]'s value for `(device, inode)`.
pub fn package_identity_value((dev, ino): (u64, u64)) -> String {
    format!("{dev}:{ino}")
}

/// [`PACKAGE_IDENTITY_ENV`]'s value read back; `None` for junk.
pub fn parse_package_identity(v: &str) -> Option<(u64, u64)> {
    let (d, i) = v.split_once(':')?;
    Some((d.parse().ok()?, i.parse().ok()?))
}
/// The SHA-256 of the package file its anchor read, judged and asked the
/// user about, for the process inside the namespaces, which reads the file
/// again: another file there by then is refused (ADR-0226 addendum).
pub const PACKAGE_SHA256_ENV: &str = "WARPINE_PACKAGE_SHA256";

/// [`PACKAGE_SHA256_ENV`]'s value for the package file's contents.
pub fn package_sha256(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    super::package_keys::hex(&Sha256::digest(data))
}
/// Folders a package's process keeps its guest from changing (its
/// `C:\OS2`, ADR-0165 addendum), OS/2 paths separated by `;`: every process
/// it starts, and theirs, keeps them (`DriveManager::protect_from_guest`),
/// as they keep its Landlock rules.
pub const GUEST_READ_ONLY_ENV: &str = "WARPINE_GUEST_READ_ONLY";
/// Marks a folder of `GUEST_READ_ONLY_ENV` the guest may change, inside
/// one it may not.
pub const GUEST_WRITABLE_MARK: char = '+';
/// Marks a folder of `GUEST_READ_ONLY_ENV` whose contents the guest may
/// not even read, but for the folders marked writable.
pub const GUEST_HIDDEN_MARK: char = '!';
/// Set (to `1`) for a package's process without the `sound` grant and
/// every process it starts, and theirs (ADR-0165 addendum): no sound. `0`
/// is sound on, as the settings' `sound.enabled` writes it (ADR-0225).
pub const NO_SOUND_ENV: &str = "WARPINE_NO_SOUND";
/// This process set `NO_SOUND_ENV` itself (a package's process): its
/// children get it; one that inherited it passes it on by inheriting.
static NO_SOUND: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// This process keeps Vulkan from itself and its children (a package
/// without the `gpu` grant, ADR-0217): they get `WARPINE_GPU=off`, as the
/// settings' `graphics.vulkan` writes it.
static NO_GPU: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Set (to `1`) for a package with `network = "client"` and every process
/// it starts (code review 2026-12-06): no socket bound to a port of its
/// choosing, so none waits for others to reach it, UDP included (the
/// network filter refuses `listen` only).
pub const CLIENT_NETWORK_ENV: &str = "WARPINE_CLIENT_NETWORK";
/// This process set `CLIENT_NETWORK_ENV` itself (a package's process).
static CLIENT_NETWORK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Set (to `1`) for a package with `network = "none"` and every process
/// it starts (round nine K3, ADR-0165 addendum 2026-12-17): the host's
/// hardware addresses are shown to them as zeros.
pub const NO_NETWORK_ENV: &str = "WARPINE_NO_NETWORK";
/// This process set `NO_NETWORK_ENV` itself (a package's process).
static NO_NETWORK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Most folders read from `GUEST_READ_ONLY_ENV`.
const MAX_GUEST_READ_ONLY: usize = 8;
/// This process's `GUEST_READ_ONLY_ENV` for its children, when it set the
/// folders itself (a package's process); one that read them from its
/// parent passes them on by inheriting the variable.
static GUEST_READ_ONLY: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
/// Most bytes of `CWD_ENV` read: 26 drives with a full path each.
const MAX_CWD_BLOCK: usize = 26 * 262;
/// Largest environment block passed on or built (an OS/2 environment
/// segment is at most 64 KiB).
pub const MAX_ENV_BLOCK: usize = 64 * 1024;
/// Largest argument string passed on.
pub const MAX_ARGS: usize = 32 * 1024;
/// Most handles passed to a child.
const MAX_INHERITED: usize = 1024;
/// The longest `WARPINE_HANDLES`: the host takes no string of 128 KB. The
/// handles past it (the highest numbers) are not passed.
const MAX_HANDLES_TEXT: usize = 100 * 1024;
/// Escape byte of `escape`.
const ESC: u8 = 0x01;

/// The command line and environment the process was started with.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct StartupInfo {
    /// The program-name string of the command line (else the program's
    /// OS/2 path).
    pub arg0: Option<Vec<u8>>,
    /// The argument string.
    pub args: Vec<u8>,
    /// The environment's strings (else Warpine's default environment).
    pub env: Option<Vec<Vec<u8>>>,
    /// The process id the parent chose (else `PROCESS_ID`).
    pub pid: Option<u32>,
    /// The parent's process id (else `NO_PARENT_PROCESS_ID`).
    pub ppid: Option<u32>,
    /// The current drive and directories the parent had (`cwd_strings`),
    /// else the root of drive C.
    pub cwd: Option<Vec<u8>>,
}

impl StartupInfo {
    /// From the variables a parent Warpine process set.
    pub fn from_env() -> Self {
        let get = |name: &str| std::env::var_os(name).map(|v| unescape(&v));
        StartupInfo {
            arg0: get(ARG0_ENV).filter(|a| !a.is_empty()),
            args: get(ARGS_ENV).map(|mut a| { a.truncate(MAX_ARGS); a }).unwrap_or_default(),
            env: get(ENV_ENV).map(|e| split_env(&e)),
            pid: parse_process_id(std::env::var_os(PID_ENV).as_deref()),
            ppid: parse_process_id(std::env::var_os(PPID_ENV).as_deref()),
            cwd: get(CWD_ENV).map(|mut c| { c.truncate(MAX_CWD_BLOCK); c }),
        }
    }

    /// This process's id.
    pub fn process_id(&self) -> u32 {
        self.pid.unwrap_or(PROCESS_ID)
    }

    /// The parent's id: only with an id of its own from that parent.
    pub fn parent_process_id(&self) -> u32 {
        self.pid.and(self.ppid).unwrap_or(NO_PARENT_PROCESS_ID)
    }

    /// Whether a parent passed the command line (else the host's own
    /// arguments are used).
    pub fn from_parent() -> bool {
        std::env::var_os(ARGS_ENV).is_some()
    }
}

/// A process id passed in `WARPINE_PID` / `WARPINE_PPID`: decimal numbers
/// only, 1 … `MAX_PROCESS_ID`; anything else is ignored.
pub fn parse_process_id(value: Option<&OsStr>) -> Option<u32> {
    let s = value?.to_str()?;
    if s.is_empty() || s.len() > 5 || !s.bytes().all(|b| b.is_ascii_digit()) { return None; }
    s.parse::<u32>().ok().filter(|&p| (1..=MAX_PROCESS_ID).contains(&p))
}

/// The id after `id` in a session's numbering (`FIRST_CHILD_PROCESS_ID` …
/// `MAX_PROCESS_ID`, then from the start again).
pub fn next_process_id(id: u32) -> u32 {
    if (FIRST_CHILD_PROCESS_ID..MAX_PROCESS_ID).contains(&id) { id + 1 } else { FIRST_CHILD_PROCESS_ID }
}

// ── Process nesting guard ───────────────────────────────────────────────────
//
// Every child is a whole Warpine process (a VM and its guest memory, some
// hundreds of MB), so a program that starts itself — on purpose or because
// it misreads its command line — could exhaust the host. Each child gets
// its depth in `WARPINE_DEPTH` (the first process is depth 0, its children
// 1, …); a process at `MAX_PROCESS_DEPTH` starts no more children, and a
// process started deeper (or with a malformed value) refuses to run guest
// code at all. A process also has at most `MAX_LIVE_CHILDREN` children it
// keeps track of at once (`DosExecPgm` asynchronous children not yet waited
// for, and `WinStartApp` applications). The starting call fails:
// `DosExecPgm` with `ERROR_NO_PROC_SLOTS`, `WinStartApp` with
// `PMERR_CANNOT_START`, CMD.EXE with a message.

/// Environment variable carrying a child process's nesting depth.
pub const DEPTH_ENV: &str = "WARPINE_DEPTH";
/// The extended LIBPATHs (`DosSetExtLIBPATH`) a child starts with: the
/// parent's as they were when it was started (Control Program Reference:
/// "Every process inherits the settings of BeginLIBPATH and EndLIBPATH
/// from the process that starts it").
pub const BEGINLIBPATH_ENV: &str = "WARPINE_BEGINLIBPATH";
pub const ENDLIBPATH_ENV: &str = "WARPINE_ENDLIBPATH";
/// Longest extended LIBPATH (`DosSetExtLIBPATH`'s 1024-byte buffer).
pub const MAX_EXT_LIBPATH: usize = 1024;

/// The extended LIBPATH a parent passed in `var` (empty without one; at
/// most `MAX_EXT_LIBPATH` bytes, a longer one is dropped).
pub fn inherited_libpath(var: &str) -> String {
    std::env::var_os(var)
        .map(|v| unescape(&v))
        .filter(|b| b.len() <= MAX_EXT_LIBPATH)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default()
}
/// Deepest process nesting: a process at this depth starts no children.
pub const MAX_PROCESS_DEPTH: u32 = 8;
/// Most children a process keeps track of at once.
pub const MAX_LIVE_CHILDREN: usize = 16;
/// `ERROR_NO_PROC_SLOTS` (`<bseerr.h>`): `DosExecPgm`'s error at a limit.
pub const ERROR_NO_PROC_SLOTS: u32 = 89;
/// Exit code of a Warpine process started past `MAX_PROCESS_DEPTH`.
pub const EXIT_NESTING_LIMIT: i32 = 89;

/// The nesting depth in `value` (the `WARPINE_DEPTH` of this process):
/// none is depth 0; a malformed value counts as past the limit.
pub fn parse_depth(value: Option<&OsStr>) -> u32 {
    match value {
        None => 0,
        Some(v) => v.to_str().and_then(|s| s.parse::<u32>().ok())
            .map_or(MAX_PROCESS_DEPTH + 1, |d| d.min(MAX_PROCESS_DEPTH + 1)),
    }
}

/// This process's nesting depth.
pub fn own_depth() -> u32 {
    parse_depth(std::env::var_os(DEPTH_ENV).as_deref())
}

/// The depth a child of a process at `depth` gets, or `None` when it may
/// not start one.
pub fn child_depth(depth: u32) -> Option<u32> {
    (depth < MAX_PROCESS_DEPTH).then_some(depth + 1)
}

/// Whether a process at `depth` may run at all.
pub fn depth_allowed(depth: u32) -> bool {
    depth <= MAX_PROCESS_DEPTH
}

/// Why a child cannot be started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChildLimit {
    /// This process is at `MAX_PROCESS_DEPTH`.
    Depth,
    /// It already has `MAX_LIVE_CHILDREN` children.
    Live,
    /// The session runs as many threads as `THREADS=` allows
    /// (`session_threads.rs`): no slot for the child's thread 1.
    Threads,
}

/// Check both limits for a process at `depth` with `live` children and set
/// the child's depth on `cmd`.
pub fn set_child_depth(cmd: &mut std::process::Command, depth: u32, live: usize) -> Result<(), ChildLimit> {
    if live >= MAX_LIVE_CHILDREN {
        return Err(ChildLimit::Live);
    }
    let d = child_depth(depth).ok_or(ChildLimit::Depth)?;
    cmd.env(DEPTH_ENV, d.to_string());
    Ok(())
}

/// Children the process of `shared` keeps track of now (`DosExecPgm`
/// asynchronous children still running, `WinStartApp` applications).
/// Ended children whose result is discarded are reaped first, and
/// forgotten by the kill table too (code review 2026-12-04: a killed one
/// stayed there, and a later child given its id would have been reported
/// killed to `DosWaitChild`).
pub(crate) fn live_children(shared: &super::SharedState) -> usize {
    let (ended, execs) = shared.process_mgr.lock_or_recover().reap_discarded();
    for child in ended {
        let _ = shared.child_exit_code(child.host, child.status);
        shared.kills.lock_or_recover().reaped(child.pid);
    }
    execs + shared.window_mgr.lock_or_recover().apps.len() + shared.sessions.lock_or_recover().running()
}

/// A child allowed to start: its slot in the session's thread accounting
/// and the process id it gets.
#[derive(Debug)]
#[must_use = "an admission is settled with child_started"]
pub struct Admission {
    slot: Reservation,
    /// The pipe the child reports its exit code on (`exit_report.rs`).
    exit: Option<super::exit_report::ExitPipe>,
    /// The child's link to the bus: kept open until the child started, then
    /// this process's copy closes with the admission.
    _bus: Option<std::os::fd::OwnedFd>,
    /// And its link to its package's anchor (`package_starter::LINK_FD_ENV`).
    _start: Option<std::os::fd::OwnedFd>,
    /// The child's OS/2 process id (`WARPINE_PID`).
    pub pid: u32,
}

/// Allow a new child of the process of `shared` (see the nesting guard
/// above), give `cmd` its depth, reserve the slot of its thread 1 in the
/// session's thread accounting (`session_threads.rs`) and choose its process
/// id (`WARPINE_PID`, with this process's own in `WARPINE_PPID`). The
/// admission is settled with [`child_started`] once the spawn succeeded or
/// failed.
pub(crate) fn admit_child(shared: &super::SharedState, cmd: &mut std::process::Command)
    -> Result<Admission, ChildLimit>
{
    let r = set_child_depth(cmd, own_depth(), live_children(shared));
    if let Err(limit) = r {
        warn!("not starting a child process: {limit:?} limit (depth {} of {MAX_PROCESS_DEPTH}, \
               at most {MAX_LIVE_CHILDREN} children)", own_depth());
        return Err(limit);
    }
    let pid = shared.allocate_process_id();
    let slot = shared.thread_slots.lock_or_recover().reserve_for(cmd, pid).map_err(|_| {
        warn!("not starting a child process: the session is at its THREADS= limit");
        ChildLimit::Threads
    })?;
    cmd.env(PID_ENV, pid.to_string());
    cmd.env(PPID_ENV, shared.process_id().to_string());
    // It joins this process's session, unless its starter begins one for it.
    cmd.env(super::sessions::SESSION_ID_ENV, shared.session_id().to_string());
    crate::settings::pass_to_child(cmd);
    // Set again by `ProgramFile::command` for a program of a package.
    cmd.env_remove(PACKAGE_PROGRAM_ENV);
    cmd.env_remove(PACKAGE_IDENTITY_ENV);
    cmd.env_remove(PACKAGE_SHA256_ENV);
    // A START title names that session alone (set again by `cmd_start`).
    cmd.env_remove(crate::gui::vio_window::SESSION_TITLE_ENV);
    // It runs on the streams it is given; what starts a session of its own
    // (`START`, `WinStartApp`) says so after this.
    crate::text_screen::streams_for(cmd);
    // The folders a package's process holds from its guest, for each
    // descendant (one that inherited the variable passes it on unchanged).
    cmd.envs(restrictions());
    cmd.env_remove(crate::package_starter::FROM_PACKAGE_ENV);
    // A process inside a package's sandbox gets a link the broker made for
    // it, bound to the package's policy (ADR-0167 amendment): it cannot
    // reach the broker's address itself.
    let bus = link_for_child(shared, cmd);
    // And one to its package's anchor, to start other packages.
    let start = crate::package_starter::link_for_child();
    pass_socket(cmd, crate::package_starter::LINK_FD_ENV, start.as_ref());
    // The extended LIBPATHs as they are now: later changes stay here.
    for (var, path) in [(BEGINLIBPATH_ENV, &shared.begin_libpath), (ENDLIBPATH_ENV, &shared.end_libpath)] {
        let path = path.lock_or_recover();
        if path.is_empty() { cmd.env_remove(var); } else { cmd.env(var, escape(path.as_bytes())); }
    }
    // The keyboard layout this process uses, once chosen (`KEYB`).
    match shared.console_mgr.lock_or_recover().kbd.layout {
        Some(l) => { cmd.env(KBD_LAYOUT_ENV, l.name()); }
        None => { cmd.env_remove(KBD_LAYOUT_ENV); }
    }
    // The child's clock starts where this process's is (`clock.rs`); it also
    // overrides a `WARPINE_CLOCK` start date the child would otherwise reread.
    cmd.env(super::clock::CLOCK_OFFSET_ENV, shared.clock.offset_ms().to_string());
    // The priority of the thread that starts it (`priority.rs`).
    cmd.env(super::priority::PRIORITY_ENV, shared.child_starts(pid).word().to_string());
    // The session's shared arena (`shared_arena.rs`).
    match shared.arena.get() {
        Some(arena) => arena.pass_to(cmd),
        None => { cmd.env_remove(super::shared_arena::ARENA_FD_ENV); }
    }
    match shared.shared_sems.get() {
        Some(sems) => super::shared_sem::pass_to(sems, cmd),
        None => { cmd.env_remove(super::shared_sem::SEM_FD_ENV); }
    }
    // Its whole exit code comes back on a pipe (`exit_report.rs`).
    let exit = super::exit_report::ExitPipe::new().ok();
    match &exit {
        Some(p) => p.pass_to(cmd),
        None => { cmd.env_remove(super::exit_report::EXIT_FD_ENV); }
    }
    Ok(Admission { slot, pid, exit, _bus: bus, _start: start })
}

/// This OS/2 process run again in a package's namespaces (ADR-0169), by
/// its anchor: the process inside is this one going on, not a child. It
/// keeps this process's OS/2 id (`WARPINE_PID`) and takes over its thread
/// 1's slot in the session's thread accounting (this process keeps a
/// record of no threads, so the session's directory stays until it ends);
/// it gets the session's shared arena and semaphores, and reports its whole
/// exit code here, which this process passes on to its own parent.
/// `None` when the session has no slot left for it (a race: this process
/// had just given one back).
pub(crate) fn admit_self(shared: &super::SharedState, cmd: &mut std::process::Command) -> Option<Admission> {
    let pid = shared.process_id();
    let slot = {
        let mut slots = shared.thread_slots.lock_or_recover();
        slots.release_thread();
        match slots.reserve_for(cmd, pid) {
            Ok(slot) => slot,
            Err(_) => {
                warn!("the session's THREADS= limit left no slot for the package's namespace");
                let _ = slots.acquire_thread();
                return None;
            }
        }
    };
    cmd.env(PID_ENV, pid.to_string());
    match shared.arena.get() {
        Some(arena) => arena.pass_to(cmd),
        None => { cmd.env_remove(super::shared_arena::ARENA_FD_ENV); }
    }
    match shared.shared_sems.get() {
        Some(sems) => super::shared_sem::pass_to(sems, cmd),
        None => { cmd.env_remove(super::shared_sem::SEM_FD_ENV); }
    }
    let exit = super::exit_report::ExitPipe::new().ok();
    match &exit {
        Some(p) => p.pass_to(cmd),
        None => { cmd.env_remove(super::exit_report::EXIT_FD_ENV); }
    }
    Some(Admission { slot, pid, exit, _bus: None, _start: None })
}

/// The child of `adm` started as host process `pid` (`None`: it did not
/// start): its reserved slot becomes its own, or is given back.
pub(crate) fn child_started(shared: &super::SharedState, adm: Admission, pid: Option<u32>) {
    shared.thread_slots.lock_or_recover().settle(adm.slot, pid);
    // Keep the read end of its exit report until it is reaped.
    if let (Some(host), Some(pipe)) = (pid, adm.exit) {
        shared.exit_reports.lock_or_recover().insert(host, pipe.into_read());
    }
}

impl super::SharedState {
    /// The exit code of child host process `host` that ended with
    /// `status`: its whole report when it sent one (`exit_report.rs`), else
    /// the host status; `None` when killed by a host signal. Every reaping
    /// path calls it, so the report's pipe is closed, and the session's
    /// shared blocks and semaphores are swept at once: a child killed
    /// before it could let them go leaves nothing behind (ADR-0049 and
    /// ADR-0050 addenda).
    pub(crate) fn child_exit_code(&self, host: u32, status: std::process::ExitStatus) -> Option<u32> {
        self.child_end(host, status).map(|end| end.code)
    }

    /// [`child_exit_code`](Self::child_exit_code) with how the child ended.
    pub(crate) fn child_end(&self, host: u32, status: std::process::ExitStatus) -> Option<super::exit_report::End> {
        let read = self.exit_reports.lock_or_recover().remove(&host);
        let end = super::exit_report::end_of(read, status);
        self.sweep_after_child();
        end
    }

    /// Drop the holders and openers of the session's shared blocks and
    /// semaphores that are gone (a child just reaped among them).
    pub(crate) fn sweep_after_child(&self) {
        if self.arena.get().is_some() {
            let _ = self.with_arena_table(|_, _, _| ());
        }
        if let Some(sems) = self.shared_sems.get() {
            sems.with_lock(|l| l.sweep());
        }
    }

    /// The process ends: its named pipes do, and nobody waits for what it
    /// took from one that another process has too.
    pub fn end_pipes(&self) {
        self.pipe_sems.lock_or_recover().stop_all();
        let connections = self.handle_mgr.lock_or_recover().connections();
        for c in connections { c.process_ends(); }
        self.npipes.lock_or_recover().close_all();
    }

    /// How this process ends, for its parent.
    pub fn end(&self) -> super::exit_report::End {
        use std::sync::atomic::Ordering;
        super::exit_report::End { code: self.exit_code.load(Ordering::Relaxed) as u32, tc: self.threads.termination.load(Ordering::Acquire) }
    }

    /// This process's OS/2 id (`pib_ulpid`).
    pub fn process_id(&self) -> u32 {
        self.startup.lock_or_recover().process_id()
    }

    /// This process's OS/2 id in the login session (ADR-0163 addendum): a
    /// process a Warpine parent started records the id it was given; one
    /// without a parent takes `PROCESS_ID` unless another live program of
    /// the session has it, else the session's next free id. Called once,
    /// before the id is recorded anywhere else.
    pub fn claim_process_id(&self) {
        let given = self.startup.lock_or_recover().pid;
        match given {
            Some(id) => self.npipes.lock_or_recover().set_process_id(id),
            None => {
                let claimed = self.npipes.lock_or_recover().claim_first_process_id();
                if let Some(id) = claimed.filter(|&id| id != PROCESS_ID) {
                    self.startup.lock_or_recover().pid = Some(id);
                }
            }
        }
        // Its switch entries name the id it has now, not the one it had
        // before claiming one (found with the desktop's Shut down, ADR-0190:
        // a program started beside another named itself 42 there).
        let id = self.process_id();
        let session = self.session_id();
        let mut wm = self.window_mgr.lock_or_recover();
        (wm.switch_list.own_process, wm.switch_list.own_session) = (id, session);
    }

    /// The parent's OS/2 id (`pib_ulppid`).
    pub fn parent_process_id(&self) -> u32 {
        self.startup.lock_or_recover().parent_process_id()
    }

    /// A new id for a child: the session's next one, or — when the session
    /// directory cannot be used — the next one this process has not given
    /// out (unique among its own children only).
    pub(crate) fn allocate_process_id(&self) -> u32 {
        // The login session's next id (ADR-0163 addendum), unique among
        // every Warpine program of the session, avoiding the ids this
        // process tree still uses.
        let busy = self.thread_slots.lock_or_recover().busy_process_ids();
        let login = busy.and_then(|busy| self.npipes.lock_or_recover().next_process_id(&busy));
        if let Some(id) = login { return id; }
        let session = self.thread_slots.lock_or_recover().next_process_id();
        session.unwrap_or_else(|| {
            let avoid = [self.process_id(), self.parent_process_id()];
            self.process_mgr.lock_or_recover().alloc_pid(&avoid)
        })
    }
}

impl super::Loader {
    /// Put this process's id and its parent's into the PIB (`pib_ulpid`,
    /// `pib_ulppid`).
    pub(crate) fn write_pib_process_ids(&self) {
        use super::constants::{PIB_BASE, PIB_PID_OFFSET, PIB_PPID_OFFSET};
        self.guest_write::<u32>(PIB_BASE + PIB_PID_OFFSET, self.shared.process_id())
            .expect("PIB pib_ulpid out of guest memory");
        self.guest_write::<u32>(PIB_BASE + PIB_PPID_OFFSET, self.shared.parent_process_id())
            .expect("PIB pib_ulppid out of guest memory");
    }
}

/// Remove the variables a parent passed to this process alone from `cmd`:
/// its command line, environment, handles and keyboard relay, and the
/// options `WinStartApp` started it with.
pub fn clear_parent_vars(cmd: &mut std::process::Command) {
    for var in [HANDLES_ENV, ARG0_ENV, ARGS_ENV, ENV_ENV, CWD_ENV, super::key_relay::KBD_RELAY_ENV,
                super::key_relay::KBD_RELAY_NOECHO_ENV, super::kbd_reading::KBD_REPORT_ENV, super::pm_startapp::START_ENV] {
        cmd.env_remove(var);
    }
}

/// Escape `bytes` for an environment variable: NUL → `01 30`, `01` → `01 31`.
pub fn escape(bytes: &[u8]) -> OsString {
    let mut out = Vec::with_capacity(bytes.len() + 8);
    for &b in bytes {
        match b {
            0 => out.extend_from_slice(&[ESC, b'0']),
            ESC => out.extend_from_slice(&[ESC, b'1']),
            _ => out.push(b),
        }
    }
    OsString::from_vec(out)
}

/// Undo `escape` (a stray escape byte is kept as it is).
pub fn unescape(s: &OsStr) -> Vec<u8> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match (bytes[i], bytes.get(i + 1)) {
            (ESC, Some(b'0')) => { out.push(0); i += 2; }
            (ESC, Some(b'1')) => { out.push(ESC); i += 2; }
            (b, _) => { out.push(b); i += 1; }
        }
    }
    out
}

// ── Current drive and directories ─────────────────────────────────────────
//
// OS/2 starts a child with its parent's current drive and the current
// directory of every drive. Each Warpine process has its own DriveManager,
// so the parent passes them in `CWD_ENV`: `X:\dir` strings separated by
// NULs, the current drive first. The child sets each through its own VFS
// (which checks that the directory exists inside its drive) and drops what
// fails. The host's working directory has nothing to do with it.

/// The `CWD_ENV` value for a child of a process with `dm`. `start`, an
/// OS/2 directory, replaces the current drive and its directory (the
/// start directory of `WinStartApp`); one that does not resolve is ignored.
pub fn cwd_strings(dm: &super::vfs::DriveManager, start: Option<&str>) -> Vec<u8> {
    let entry = |drive: u8, rel: &str| format!("{}:\\{}", (b'A' + drive) as char, rel.replace('/', "\\"));
    let start = start.and_then(|s| {
        let (drive, rel) = dm.resolve_path(s).ok()?;
        Some((drive, super::vfs::normalize_rel_path(&rel)?))
    });
    let first = start.as_ref().map_or(dm.current_disk(), |(d, _)| *d);
    let mut entries = vec![match &start {
        Some((d, rel)) => entry(*d, rel),
        None => entry(first, dm.current_dir(first)),
    }];
    let mounted = dm.logical_drive_map();
    for drive in (0..26u8).filter(|&d| d != first && mounted & (1 << d) != 0) {
        entries.push(entry(drive, dm.current_dir(drive)));
    }
    entries.join("\0").into_bytes()
}

/// Set `dm`'s current directories and drive from a `cwd_strings` value.
/// A directory that is gone, or a drive this process lacks, is skipped.
/// Keep this process's guest, and its descendants' (`admit_child`), from
/// changing `folders` (`;`-separated OS/2 paths); one marked with
/// [`GUEST_WRITABLE_MARK`] is a folder inside them it may change after
/// all (a package's own data folder).
pub fn protect_from_guest(dm: &mut super::vfs::DriveManager, folders: &str) -> Result<(), String> {
    let mut stored = GUEST_READ_ONLY.lock_or_recover();
    // `CONFIG.SYS` with them, whatever was granted (a whole drive C to
    // write): its `RUN=` lines are started outside every package (code
    // review of ADR-0211's group A). A drive C without one keeps nothing.
    let _ = dm.keep_from_guest(super::vfs_package::CONFIG_SYS);
    let new = merge_guest_folders(stored.as_deref().unwrap_or(""), folders);
    // A writable folder named here replaces one inherited: a package that
    // another package started keeps its own data folder, not its
    // starter's (code review 2026-12-06).
    if folders.split(';').any(|f| f.starts_with(GUEST_WRITABLE_MARK)) { dm.forget_guest_writable(); }
    for folder in folders.split(';').filter(|f| !f.is_empty()).take(MAX_GUEST_READ_ONLY) {
        if let Some(writable) = folder.strip_prefix(GUEST_WRITABLE_MARK) {
            dm.allow_guest(writable).map_err(|e| format!("cannot leave {writable} to the program: {e}"))?;
        } else if let Some(hidden) = folder.strip_prefix(GUEST_HIDDEN_MARK) {
            dm.hide_from_guest(hidden).map_err(|e| format!("cannot hide {hidden} from the program: {e}"))?;
        } else {
            dm.protect_from_guest(folder).map_err(|e| format!("cannot keep {folder} from the program: {e}"))?;
        }
    }
    *stored = Some(new);
    Ok(())
}

/// The folders kept from the guest after `added` joins `kept`: every
/// folder kept stays kept; a writable folder in `added` replaces those in
/// `kept`; at most [`MAX_GUEST_READ_ONLY`].
fn merge_guest_folders(kept: &str, added: &str) -> String {
    let writable = |f: &&str| f.starts_with(GUEST_WRITABLE_MARK);
    let replaces = added.split(';').any(|f| writable(&f));
    let mut all: Vec<&str> = kept.split(';').filter(|f| !f.is_empty() && !(replaces && writable(f))).collect();
    for f in added.split(';').filter(|f| !f.is_empty()) {
        if !all.iter().any(|k| k.eq_ignore_ascii_case(f)) { all.push(f); }
    }
    all.truncate(MAX_GUEST_READ_ONLY);
    all.join(";")
}

/// Keep sound from this process and every process it starts (a package
/// without the `sound` grant, ADR-0165 addendum).
pub fn keep_from_sound() {
    NO_SOUND.store(true, std::sync::atomic::Ordering::Release);
}

/// Whether this process may play no sound: it was kept from it, or its
/// parent was (`NO_SOUND_ENV`).
pub fn sound_kept() -> bool {
    NO_SOUND.load(std::sync::atomic::Ordering::Acquire) || std::env::var_os(NO_SOUND_ENV).is_some_and(|v| v != "0")
}

/// Keep Vulkan from this process and every process it starts (a package
/// without the `gpu` grant, ADR-0217).
pub fn keep_from_gpu() { NO_GPU.store(true, std::sync::atomic::Ordering::Release); }

/// Whether this process gets no Vulkan: it was kept from it, or the user
/// turned it off.
pub fn gpu_kept() -> bool {
    use crate::gpu::{enabled_by, GPU_ENV};
    NO_GPU.load(std::sync::atomic::Ordering::Acquire) || !enabled_by(std::env::var_os(GPU_ENV).as_deref())
}

/// A link to the bus for the child `cmd` starts, when this process is
/// inside a package's sandbox and on the bus (ADR-0167 amendment): the
/// broker makes it (`NewLink`), bound to the package's policy; the child
/// finds it in `LINK_FD_ENV` (`<fd>:<parent pid>`), the descriptor passed
/// to it alone (`pre_exec` clears close-on-exec in the forked child).
fn link_for_child(shared: &super::SharedState, cmd: &mut std::process::Command) -> Option<std::os::fd::OwnedFd> {
    let link = || shared.bus.lock_or_recover().link.clone().filter(|l| !l.lost());
    let fd = if guest_read_only() { link().and_then(|l| l.new_link().map_err(|e| warn!("[bus] no link for a child: {e}")).ok()) } else { None };
    pass_socket(cmd, crate::bus::client::LINK_FD_ENV, fd.as_ref());
    fd
}

/// A package's grants `p` within what its starter may use itself: a package
/// without a network, sound or Vulkan gets none by starting another.
/// A network of its own alone (`loopback`) reaches nobody.
pub fn narrow(p: &mut crate::wap::manifest::Permissions, no_sound: bool, no_gpu: bool, client_only: bool, no_network: bool) {
    use crate::wap::manifest::Network;
    if no_sound { p.devices.retain(|d| d != "sound"); }
    if no_gpu { p.devices.retain(|d| d != crate::wap::manifest::GPU); }
    p.network = match p.network {
        Network::Client | Network::Server if no_network => Network::None,
        Network::Server if client_only => Network::Client,
        n => n,
    };
}

/// The variables [`restrictions`] gives: what the package starter takes a
/// package's restrictions by.
pub const RESTRICTIONS: [&str; 5] = [GUEST_READ_ONLY_ENV, NO_SOUND_ENV, CLIENT_NETWORK_ENV, NO_NETWORK_ENV, crate::gpu::GPU_ENV];

/// What a package's process, and every one it started, passes to each it
/// starts: the folders kept from its guest, and what it may not use.
pub fn restrictions() -> Vec<(&'static str, String)> {
    // Its own, and those it was started with.
    let set = |b: bool| b.then(|| "1".to_string());
    RESTRICTIONS.into_iter().zip([GUEST_READ_ONLY.lock_or_recover().clone(), set(sound_kept()), set(client_network_only()),
                                  set(no_network()), gpu_kept().then(|| "off".to_string())])
        .filter_map(|(name, value)| Some((name, value?))).collect()
}

/// Pass `fd`, if any, to the child `cmd` starts, and to it alone, named by
/// `variable` (`<fd>:<parent pid>:<socket's number>`), which is taken away
/// otherwise. The caller keeps it open until the child started.
fn pass_socket(cmd: &mut std::process::Command, variable: &str, fd: Option<&std::os::fd::OwnedFd>) {
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;
    cmd.env_remove(variable);
    let Some(raw) = fd.map(AsRawFd::as_raw_fd) else { return };
    let Some(number) = socket_number(raw) else { return };
    cmd.env(variable, format!("{raw}:{}:{number}", std::process::id()));
    // SAFETY: the hook runs in the forked child before `exec` and only
    // calls fcntl (async-signal-safe) on a descriptor the admission keeps
    // open until the child started.
    unsafe {
        cmd.pre_exec(move || {
            if libc::fcntl(raw, libc::F_SETFD, 0) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

/// The link to the bus this process's parent passed (`LINK_FD_ENV`): its
/// descriptor, when the variable names a socket and this process's parent.
pub fn inherited_bus_link() -> Option<std::os::fd::OwnedFd> {
    inherited_socket(&std::env::var(crate::bus::client::LINK_FD_ENV).ok()?)
}

/// The number the kernel gave the socket that descriptor `fd` is; `None` for
/// another or none.
fn socket_number(fd: i32) -> Option<u64> {
    // SAFETY: fstat writes one stat into `st`, plain old data.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    let socket = unsafe { libc::fstat(fd, &mut st) } == 0 && st.st_mode & libc::S_IFMT == libc::S_IFSOCK;
    socket.then_some(st.st_ino)
}

/// The socket a variable's value `text` names, when it is the very one that
/// was passed (its number says so; a parent may have ended meanwhile, as
/// `CMD /C START` does) or, without a number, this process's parent passed
/// it; no child of this one inherits it.
pub(crate) fn inherited_socket(text: &str) -> Option<std::os::fd::OwnedFd> {
    // SAFETY: getppid has no preconditions.
    let parent = unsafe { libc::getppid() } as u32;
    let fd = match text.rsplit_once(':').filter(|(rest, _)| rest.contains(':')) {
        Some((rest, number)) => {
            let from = rest.split_once(':')?.1.parse().ok()?;
            inherited_link_fd(rest, from).filter(|&fd| socket_number(fd).is_some_and(|n| Ok(n) == number.parse()))?
        }
        None => inherited_link_fd(text, parent).filter(|&fd| socket_number(fd).is_some())?,
    };
    // SAFETY: fcntl on a descriptor checked open above.
    unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC); }
    // SAFETY: the parent passed this descriptor to this process alone, a
    // socket checked open above; nothing else here owns it.
    Some(unsafe { std::os::fd::FromRawFd::from_raw_fd(fd) })
}

/// The descriptor a `LINK_FD_ENV` value names, when it names `parent` as
/// the process that passed it, and not a standard handle.
pub(crate) fn inherited_link_fd(text: &str, parent: u32) -> Option<i32> {
    let (fd, from) = text.split_once(':')?;
    let (fd, from): (i32, u32) = (fd.parse().ok()?, from.parse().ok()?);
    (fd >= 3 && from == parent).then_some(fd)
}

/// Keep this process and every process it starts to a client's network:
/// no socket bound to a chosen port (a package with `network = "client"`).
pub fn keep_to_client_network() {
    CLIENT_NETWORK.store(true, std::sync::atomic::Ordering::Release);
}

/// Whether this process may bind no socket to a chosen port: it was kept
/// to a client's network, or its parent was (`CLIENT_NETWORK_ENV`).
pub fn client_network_only() -> bool {
    CLIENT_NETWORK.load(std::sync::atomic::Ordering::Acquire) || std::env::var_os(CLIENT_NETWORK_ENV).is_some()
}

/// Keep this process and every process it starts to no network (a package
/// with `network = "none"`): the host's hardware addresses read as zeros.
pub fn keep_to_no_network() {
    NO_NETWORK.store(true, std::sync::atomic::Ordering::Release);
}

/// Whether this process was kept to no network, or its parent was
/// (`NO_NETWORK_ENV`).
pub fn no_network() -> bool {
    NO_NETWORK.load(std::sync::atomic::Ordering::Acquire) || std::env::var_os(NO_NETWORK_ENV).is_some()
}

/// Whether this process keeps folders from its guest: a package's process
/// or one it started (ADR-0165 addendum).
pub fn guest_read_only() -> bool {
    GUEST_READ_ONLY.lock_or_recover().is_some()
}

/// The package this process is confined to (a package's process or one
/// it started, [`guest_read_only`]): `Some` of its ID, taken from its data
/// folder, or `Some("")` when that cannot be told; `None` outside packages.
/// Queues and the signal focus keep a package's processes apart from other
/// programs with it (code review 2026-12-08).
pub fn confining_package() -> Option<String> {
    let folders = GUEST_READ_ONLY.lock_or_recover().clone()?;
    Some(super::vfs_package::starter_package(&folders).unwrap_or_default())
}

/// The folders a parent kept from its guest (`GUEST_READ_ONLY_ENV`),
/// kept from this process's too. A process that cannot keep them ends
/// before running guest code.
pub fn apply_guest_read_only(dm: &mut super::vfs::DriveManager) {
    let Some(folders) = std::env::var_os(GUEST_READ_ONLY_ENV) else { return };
    let folders = folders.to_string_lossy();
    if let Err(e) = protect_from_guest(dm, &folders) {
        eprintln!("warpine: {e}");
        std::process::exit(1);
    }
}

pub fn apply_cwd(dm: &mut super::vfs::DriveManager, block: &[u8]) {
    let block = &block[..block.len().min(MAX_CWD_BLOCK)];
    let mut first_drive = None;
    for entry in block.split(|&b| b == 0).take(26) {
        let Ok(entry) = std::str::from_utf8(entry) else { continue };
        let Some(letter) = entry.bytes().next().filter(u8::is_ascii_alphabetic) else { continue };
        if !entry[1..].starts_with(":\\") { continue; }
        match dm.set_current_dir(entry) {
            Ok(()) => {}
            Err(e) => debug!("inherited current directory {entry} not set: {e:?}"),
        }
        first_drive.get_or_insert(letter.to_ascii_uppercase() - b'A' + 1);
    }
    if let Some(disk) = first_drive && dm.set_current_disk(disk).is_err() {
        debug!("inherited current drive {disk} is not mounted");
    }
}

/// The strings of an environment block (`NAME=value\0…\0`), up to the
/// empty string or the end.
pub fn split_env(block: &[u8]) -> Vec<Vec<u8>> {
    let block = &block[..block.len().min(MAX_ENV_BLOCK)];
    block.split(|&b| b == 0).take_while(|s| !s.is_empty()).map(<[u8]>::to_vec).collect()
}

/// An environment block for `strings` (each NUL-terminated, then a NUL).
pub fn join_env(strings: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::new();
    for s in strings {
        if out.len() + s.len() + 2 > MAX_ENV_BLOCK { break; }
        out.extend_from_slice(s);
        out.push(0);
    }
    out.push(0);
    out
}

/// The process block the guest finds at `pib_pchenv`: the environment,
/// then the program's full name, then the command line (`arg0\0args\0\0`)
/// at the returned offset (`pib_pchcmd`). OS/2 programs find their full
/// name as the string before the command line (4OS2 does).
pub fn process_block(env: &[Vec<u8>], program: &[u8], arg0: &[u8], args: &[u8]) -> (Vec<u8>, usize) {
    let mut block = join_env(env);
    block.extend_from_slice(program);
    block.push(0);
    let cmd = block.len();
    block.extend_from_slice(arg0);
    block.push(0);
    block.extend_from_slice(&args[..args.len().min(MAX_ARGS)]);
    block.push(0);
    block.push(0);
    (block, cmd)
}

/// One handle passed to a child.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inherited {
    pub handle: u32,
    pub fd: RawFd,
    pub fh_state: u32,
    pub of: Passed,
}

/// What a passed handle is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Passed {
    /// An end of an anonymous pipe, or NUL.
    Pipe,
    /// The client end of a named pipe, its instance, and the descriptor of
    /// its counter of unread data.
    Client(PipeSpec, u32, RawFd),
    /// A file: its drive, which open file it is, and its path.
    File { drive: u8, file: u64, path: String },
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) { return None; }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

fn encode_handle(i: &Inherited) -> String {
    let (handle, fd, state) = (i.handle, i.fd, i.fh_state);
    match &i.of {
        Passed::Pipe => format!("{handle},{fd},a,{state}"),
        Passed::Client(s, cur, count) => format!("{handle},{fd},c,{state},{},{},{},{},{},{cur},{count},{}",
            s.open_mode, s.pipe_mode, s.cb_out, s.cb_in, s.timeout, hex(s.name.as_bytes())),
        Passed::File { drive, file, path } => format!("{handle},{fd},f,{state},{drive},{file},{}", hex(path.as_bytes())),
    }
}

/// `WARPINE_HANDLES` for `list`.
pub fn encode_handles(list: &[Inherited]) -> String {
    list.iter().map(encode_handle).collect::<Vec<_>>().join(";")
}

/// Parse `WARPINE_HANDLES`; malformed entries are left out.
pub fn decode_handles(s: &str) -> Vec<Inherited> {
    s.split(';').filter(|e| !e.is_empty()).take(MAX_INHERITED).filter_map(|e| {
        let f: Vec<&str> = e.split(',').collect();
        let n = |i: usize| f.get(i).and_then(|v| v.parse::<u32>().ok());
        let handle = n(0)?;
        let fd: RawFd = f.get(1)?.parse().ok().filter(|&fd: &RawFd| fd >= 0)?;
        let fh_state = n(3)?;
        let of = match *f.get(2)? {
            "a" if f.len() == 4 => Passed::Pipe,
            "f" if f.len() == 7 => Passed::File { drive: u8::try_from(n(4)?).ok()?, file: f[5].parse().ok()?, path: String::from_utf8(unhex(f[6])?).ok()? },
            "c" if f.len() == 12 => {
                let name = String::from_utf8(unhex(f[11])?).ok().filter(|n| npipe::is_pipe_name(n))?;
                Passed::Client(PipeSpec { name, open_mode: n(4)?, pipe_mode: n(5)?, cb_out: n(6)?,
                                          cb_in: n(7)?, timeout: n(8)? }, n(9)?, n(10)? as RawFd)
            }
            _ => return None,
        };
        Some(Inherited { handle, fd, fh_state, of })
    }).collect()
}

/// Whether `fd` is an open pipe, socket or `/dev/null` (what a parent
/// passes for a pipe's handle).
fn is_pipe_fd(fd: RawFd) -> bool {
    // SAFETY: `st` is a plain struct fstat fills in; an invalid fd fails.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd, &mut st) } != 0 {
        return false;
    }
    let kind = st.st_mode & libc::S_IFMT;
    let null = || std::fs::metadata("/dev/null").is_ok_and(|m| std::os::unix::fs::MetadataExt::rdev(&m) == st.st_rdev);
    kind == libc::S_IFIFO || kind == libc::S_IFSOCK || (kind == libc::S_IFCHR && null())
}

/// The descriptor passed as `fd`, for this process alone (close-on-exec). A
/// standard stream stays the host's, and one taken already its handle's:
/// the caller gets a duplicate.
fn own_descriptor(fd: RawFd, taken: &mut std::collections::HashSet<RawFd>) -> Option<OwnedFd> {
    if fd <= 2 || !taken.insert(fd) {
        // SAFETY: F_DUPFD_CLOEXEC on a number: a descriptor that is not
        // open is an error.
        let d = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) };
        // SAFETY: `d` is a new descriptor nothing else owns.
        return (d >= 0).then(|| unsafe { OwnedFd::from_raw_fd(d) });
    }
    // SAFETY: fcntl on a number, as above.
    if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 { return None; }
    // SAFETY: open, as the call above says; the parent passed this
    // descriptor for this handle only, and nothing else in this process
    // owns it.
    Some(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// The handles a child process inherits, with their descriptors.
pub struct ChildHandles {
    /// Duplicates owned until the child has started.
    owned: Vec<OwnedFd>,
    list: Vec<Inherited>,
}

impl ChildHandles {
    /// The value of `WARPINE_HANDLES`.
    pub fn spec(&self) -> String {
        encode_handles(&self.list)
    }

    /// Descriptors the child keeps across `exec` (standard ones excluded:
    /// the command's standard streams carry those).
    pub fn passed_fds(&self) -> Vec<RawFd> {
        self.owned.iter().map(|f| f.as_raw_fd()).collect()
    }

    /// Set up `cmd` to pass the handles: the variable, and a `pre_exec`
    /// hook that clears close-on-exec on the passed descriptors in the
    /// forked child only.
    pub fn apply(&self, cmd: &mut std::process::Command) {
        use std::os::unix::process::CommandExt;
        if self.list.is_empty() {
            cmd.env_remove(HANDLES_ENV);
            return;
        }
        cmd.env(HANDLES_ENV, self.spec());
        let fds = self.passed_fds();
        if fds.is_empty() {
            return;
        }
        // SAFETY: the hook runs in the forked child before `exec`; it only
        // calls fcntl, which is async-signal-safe, on descriptors the
        // parent owns for the whole spawn (`self.owned`).
        unsafe {
            cmd.pre_exec(move || {
                for &fd in &fds {
                    if libc::fcntl(fd, libc::F_SETFD, 0) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                }
                Ok(())
            });
        }
    }
}

impl super::Loader {
    /// Collect the inheritable handles for a child (`DosExecPgm`): the
    /// pipes, and with `files` the files. An anonymous pipe or a file at a
    /// standard handle goes as the child's host standard stream (`fd` 0–2);
    /// everything else as a duplicate. Duplicates of the console are not
    /// passed.
    pub(crate) fn child_handles(&self, files: bool) -> ChildHandles { self.handles_from(0, files) }

    /// [`Self::child_handles`], those below `first` left out.
    fn handles_from(&self, first: u32, files: bool) -> ChildHandles {
        let hm = self.shared.handle_mgr.lock_or_recover();
        let mut out = ChildHandles { owned: Vec::new(), list: Vec::new() };
        let mut entries: Vec<(u32, PipeHandle)> = hm.iter()
            .filter(|(h, e)| *h >= first && e.inheritable())
            .map(|(h, e)| (h, e.clone())).collect();
        drop(hm);
        entries.sort_by_key(|(h, _)| *h);
        for (h, e) in entries.into_iter().take(MAX_INHERITED) {
            let (dup, of): (std::io::Result<OwnedFd>, Passed) = match &e.obj {
                PipeObject::Host(_) if h <= 2 => {
                    out.list.push(Inherited { handle: h, fd: h as RawFd, fh_state: e.fh_state, of: Passed::Pipe });
                    continue;
                }
                PipeObject::Host(f) => (f.try_clone().map(OwnedFd::from), Passed::Pipe),
                PipeObject::Client(c) => match c.conn.try_clone_end() {
                    Ok((sock, unread)) => {
                        let unread = unread.into_fd();
                        let of = Passed::Client(c.spec.clone(), c.cur_inst, unread.as_raw_fd());
                        out.owned.push(unread);
                        (Ok(sock.into()), of)
                    }
                    Err(e) => (Err(e), Passed::Pipe),
                },
                // The server end stays in its process.
                PipeObject::Server(_) => continue,
            };
            match dup {
                Ok(fd) => {
                    out.list.push(Inherited { handle: h, fd: fd.as_raw_fd(), fh_state: e.fh_state, of });
                    out.owned.push(fd);
                }
                Err(err) => warn!("handle {h} not passed to the child: {err}"),
            }
        }
        if files { self.add_child_files(first, &mut out); }
        out
    }

    /// The handles of a new session's program: its standard ones are its own.
    /// A file at one of this program's goes by its other numbers, which are
    /// not the new one's standard streams.
    pub(crate) fn session_handles(&self, files: bool) -> ChildHandles { self.handles_from(3, files) }

    /// Add the files a child inherits: one descriptor for all duplicates of
    /// one.
    fn add_child_files(&self, first: u32, out: &mut ChildHandles) {
        let dm = self.shared.drive_mgr.lock_or_recover();
        let mut text = encode_handles(&out.list).len();
        let mut passed: std::collections::HashMap<(u8, u64), RawFd> = std::collections::HashMap::new();
        for f in dm.files_for_child().into_iter().filter(|f| f.handle >= first) {
            let which = (f.drive, f.file);
            let fd = match passed.get(&which) {
                // The command's own standard stream is this file.
                _ if f.handle <= 2 => f.handle as RawFd,
                Some(&fd) => fd,
                None => {
                    let Some(file) = dm.clone_host_file(f.handle) else { continue };
                    out.owned.push(OwnedFd::from(file));
                    out.owned.last().map_or(-1, |o| o.as_raw_fd())
                }
            };
            let one = Inherited { handle: f.handle, fd, fh_state: f.state, of: Passed::File { drive: f.drive, file: f.file, path: f.path } };
            text += encode_handle(&one).len() + 1;
            if text > MAX_HANDLES_TEXT || out.list.len() >= MAX_INHERITED {
                warn!("handle {} and those after it are not passed to the child: too many", one.handle);
                break;
            }
            passed.entry(which).or_insert(fd);
            out.list.push(one);
        }
    }

    /// Give the program the files its parent passed on, now that its drives
    /// are there. One of a drive it has not stays closed.
    pub(crate) fn take_inherited_files(&self) {
        let files = std::mem::take(&mut *self.shared.inherited_files.lock_or_recover());
        let mut dm = self.shared.drive_mgr.lock_or_recover();
        let mut first: std::collections::HashMap<(u8, u64), u32> = std::collections::HashMap::new();
        for (from, file) in files {
            let which = (from.drive, from.file);
            let taken = match (first.get(&which), file) {
                (Some(&h), _) => dm.dup_file(h, Some(from.handle)).map(|_| dm.set_fh_state(from.handle, from.state)),
                (None, Some(file)) => dm.inherit_file(&from, file),
                (None, None) => continue,
            };
            match taken {
                Ok(()) => { first.entry(which).or_insert(from.handle); }
                Err(e) => warn!("inherited handle {}: {e}", from.handle),
            }
        }
    }

    /// Take over the handles a parent passed (`WARPINE_HANDLES`); its files
    /// wait for the drives ([`Self::take_inherited_files`]).
    pub(crate) fn adopt_inherited_handles(&self) {
        let Some(spec) = std::env::var_os(HANDLES_ENV) else { return };
        let list = decode_handles(&spec.to_string_lossy());
        self.adopt_handles(&list);
    }

    pub(crate) fn adopt_handles(&self, list: &[Inherited]) {
        let mut taken = std::collections::HashSet::new();
        for i in list {
            if let Passed::File { drive, file, path } = &i.of {
                let from = super::vfs::ChildFile { handle: i.handle, state: i.fh_state, drive: *drive, path: path.clone(), file: *file };
                // Duplicates come with one descriptor.
                let own = if i.fd > 2 && taken.contains(&i.fd) { None } else { own_descriptor(i.fd, &mut taken).map(std::fs::File::from) };
                self.shared.inherited_files.lock_or_recover().push((from, own));
                continue;
            }
            if !is_pipe_fd(i.fd) {
                warn!("inherited handle {}: descriptor {} is not a pipe", i.handle, i.fd);
                continue;
            }
            let Some(fd) = own_descriptor(i.fd, &mut taken) else { continue };
            let obj = match &i.of {
                Passed::File { .. } => continue,
                Passed::Pipe => PipeObject::Host(Arc::new(std::fs::File::from(fd))),
                Passed::Client(spec, cur, count) => {
                    let unread = own_descriptor(*count, &mut taken).and_then(|fd| Unread::of(fd).ok());
                    let Some(Ok(conn)) = unread.map(|u| npipe::Conn::inherited(std::os::unix::net::UnixStream::from(fd), u)) else {
                        warn!("inherited handle {}: no counter with the pipe", i.handle);
                        continue;
                    };
                    PipeObject::Client(Arc::new(npipe::client_end(spec.clone(), *cur, conn)))
                }
            };
            debug!("inherited pipe handle {} (fd {})", i.handle, i.fd);
            self.put_pipe_handle_at(i.handle, PipeHandle { obj, fh_state: i.fh_state });
        }
    }

    /// The process block for `pib_pchenv` / `pib_pchcmd` (see
    /// `process_block`): the parent's environment or `default_env`, the
    /// program's OS/2 name, and the command line the parent gave (else
    /// the program name and the arguments from the host command line).
    pub(crate) fn startup_block(&self) -> (Vec<u8>, usize) {
        let os2_exe = self.os2_exe_path();
        let st = self.shared.startup.lock_or_recover().clone();
        let env = st.env.unwrap_or_else(|| self.shared.initial_environment());
        let arg0 = st.arg0.unwrap_or_else(|| os2_exe.as_bytes().to_vec());
        process_block(&env, os2_exe.as_bytes(), &arg0, &st.args)
    }

    /// This program's environment as it is now (`pib_pchenv`).
    pub(crate) fn own_environment(&self) -> Vec<Vec<u8>> {
        use super::constants::{PIB_BASE, PIB_ENV_OFFSET};
        match self.guest_read::<u32>(PIB_BASE + PIB_ENV_OFFSET) { None | Some(0) => Vec::new(), Some(env) => self.read_env_block(env) }
    }

    /// Read an environment block from guest memory (bounded): what there
    /// is of it.
    pub(crate) fn read_env_block(&self, ptr: u32) -> Vec<Vec<u8>> { split_env(&self.env_block_bytes(ptr).0) }

    /// As [`Self::read_env_block`], or `None` when the memory or
    /// [`MAX_ENV_BLOCK`] ends before the block does.
    pub(crate) fn whole_env_block(&self, ptr: u32) -> Option<Vec<Vec<u8>>> {
        let (block, whole) = self.env_block_bytes(ptr);
        whole.then(|| split_env(&block))
    }

    /// An environment block's strings, and whether its end was found.
    fn env_block_bytes(&self, ptr: u32) -> (Vec<u8>, bool) {
        let mut block = Vec::new();
        let mut prev = 1u8;
        for off in 0..MAX_ENV_BLOCK as u32 {
            let Some(b) = ptr.checked_add(off).and_then(|a| self.guest_read::<u8>(a)) else { break };
            if b == 0 && (prev == 0 || off == 0) { return (block, true); }
            block.push(b);
            prev = b;
        }
        (block, false)
    }

    /// The two strings of a DosExecPgm argument block (bounded), as bytes.
    pub(crate) fn read_arg_block(&self, ptr: u32) -> (Vec<u8>, Vec<u8>) {
        let read = |start: u32| -> (Vec<u8>, u32) {
            let mut s = Vec::new();
            let mut off = 0u32;
            while (off as usize) < MAX_ARGS {
                match start.checked_add(off).and_then(|a| self.guest_read::<u8>(a)) {
                    Some(0) | None => break,
                    Some(b) => s.push(b),
                }
                off += 1;
            }
            (s, off)
        };
        if ptr == 0 { return (Vec::new(), Vec::new()); }
        let (arg0, len) = read(ptr);
        let (args, _) = ptr.checked_add(len + 1).map(read).unwrap_or_default();
        (arg0, args)
    }
}

#[cfg(test)]
mod tests {
    /// Found before 0.4.1: a link passed by a process that ended before its
    /// child looked was refused. The socket itself says that it is the one.
    #[test]
    fn a_passed_socket_outlives_its_parent() {
        use std::os::fd::IntoRawFd;
        let (a, b) = std::os::unix::net::UnixStream::pair().unwrap();
        let (a, b) = (a.into_raw_fd(), b.into_raw_fd());
        let number = super::socket_number(a).unwrap();
        // Of a process that is not this one's parent.
        assert!(super::inherited_socket(&format!("{b}:1:{number}")).is_none(), "another socket");
        assert!(super::inherited_socket(&format!("{a}:1:x")).is_none());
        assert!(super::inherited_socket(&format!("{a}:1")).is_none(), "without its number");
        assert!(super::inherited_socket(&format!("{a}:1:{number}")).is_some());
    }

    /// ADR-0200 addendum 2026-12-25: a started package has no more of the
    /// network and the sound than its starter.
    #[test]
    fn a_started_package_is_narrowed_to_its_starter() {
        use crate::wap::manifest::{Network::*, Permissions};
        let of = |network, no_sound, client, none| {
            let mut p = Permissions { network, devices: vec!["sound".into(), "gpu".into()], ..Default::default() };
            super::narrow(&mut p, no_sound, false, client, none);
            (p.network, p.devices.len())
        };
        for n in [None, Loopback, Client, Server] { assert_eq!(of(n, false, false, false), (n, 2)); }
        assert_eq!([of(Server, true, true, false), of(Client, true, true, false), of(Loopback, true, true, false)], [(Client, 1), (Client, 1), (Loopback, 1)]);
        let mut p = Permissions { devices: vec!["sound".into(), "gpu".into()], ..Default::default() };
        super::narrow(&mut p, false, true, false, false);
        assert_eq!(p.devices, ["sound"]);
        assert_eq!([of(Server, false, true, true), of(Client, false, false, true), of(Loopback, false, false, true)], [(None, 2), (None, 2), (Loopback, 2)]);
    }

    use super::*;

    /// A child is given the extended LIBPATHs as they are when it starts
    /// (escaped); none when they are empty; a value over 1024 bytes passed
    /// in is not taken.
    /// The folders kept from a guest (ADR-0165 addendum): what a parent
    /// kept stays kept; a package started by another package keeps its own
    /// data folder writable, not its starter's.
    #[test]
    fn kept_folders_merge_and_a_package_brings_its_own_data_folder() {
        let a = "C:\\OS2;C:\\WARPINE;+C:\\WARPINE\\DATA\\a.app";
        assert_eq!(merge_guest_folders("", a), a);
        assert_eq!(merge_guest_folders(a, "C:\\OS2;C:\\WARPINE;+C:\\WARPINE\\DATA\\b.app"),
                   "C:\\OS2;C:\\WARPINE;+C:\\WARPINE\\DATA\\b.app");
        assert_eq!(merge_guest_folders(a, "C:\\OTHER"), format!("{a};C:\\OTHER"), "no writable folder named: kept");
        assert_eq!(merge_guest_folders("C:\\OS2", "c:\\os2"), "C:\\OS2", "once");
        let many: Vec<String> = (0..12).map(|i| format!("C:\\F{i}")).collect();
        assert_eq!(merge_guest_folders("", &many.join(";")).split(';').count(), MAX_GUEST_READ_ONLY);
    }

    #[test]
    fn children_inherit_the_extended_libpaths() {
        let l = super::super::Loader::new_mock();
        *l.shared.begin_libpath.lock().unwrap() = "C:\\A;C:\\B".into();
        let mut cmd = std::process::Command::new("true");
        let _adm = admit_child(&l.shared, &mut cmd).unwrap();
        let envs: Vec<_> = cmd.get_envs().map(|(k, v)| (k.to_owned(), v.map(|v| v.to_owned()))).collect();
        let get = |name: &str| envs.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());
        assert_eq!(get(BEGINLIBPATH_ENV), Some(Some(escape(b"C:\\A;C:\\B"))));
        assert_eq!(get(ENDLIBPATH_ENV), Some(None), "empty: removed, not left from a grandparent");
        assert_eq!(unescape(&escape(b"C:\\A")), b"C:\\A");
        assert_eq!(inherited_libpath("WARPINE_TEST_NO_SUCH_VARIABLE"), "");
    }
    use super::super::Loader;
    use super::super::constants::*;
    use std::io::{Read, Write};

    #[test]
    fn depth_parses_and_bounds() {
        assert_eq!(parse_depth(None), 0);
        assert_eq!(parse_depth(Some(OsStr::new("3"))), 3);
        assert_eq!(parse_depth(Some(OsStr::new("junk"))), MAX_PROCESS_DEPTH + 1);
        assert_eq!(parse_depth(Some(OsStr::new("-1"))), MAX_PROCESS_DEPTH + 1);
        assert_eq!(parse_depth(Some(OsStr::new("99999999999"))), MAX_PROCESS_DEPTH + 1);
        assert_eq!(parse_depth(Some(OsStr::new("1000"))), MAX_PROCESS_DEPTH + 1);
        assert!(depth_allowed(MAX_PROCESS_DEPTH));
        assert!(!depth_allowed(MAX_PROCESS_DEPTH + 1));
        assert_eq!(child_depth(0), Some(1));
        assert_eq!(child_depth(MAX_PROCESS_DEPTH - 1), Some(MAX_PROCESS_DEPTH));
        assert_eq!(child_depth(MAX_PROCESS_DEPTH), None);
    }

    #[test]
    fn children_get_their_depth_within_the_limits() {
        let depth_of = |cmd: &std::process::Command| cmd.get_envs()
            .find(|(k, _)| *k == OsStr::new(DEPTH_ENV)).and_then(|(_, v)| v).map(|v| v.to_owned());
        let mut cmd = std::process::Command::new("true");
        assert_eq!(set_child_depth(&mut cmd, 2, 0), Ok(()));
        assert_eq!(depth_of(&cmd).as_deref(), Some(OsStr::new("3")));
        let mut cmd = std::process::Command::new("true");
        assert_eq!(set_child_depth(&mut cmd, MAX_PROCESS_DEPTH, 0), Err(ChildLimit::Depth));
        assert_eq!(depth_of(&cmd), None);
        assert_eq!(set_child_depth(&mut cmd, 0, MAX_LIVE_CHILDREN), Err(ChildLimit::Live));
        assert_eq!(set_child_depth(&mut cmd, 0, MAX_LIVE_CHILDREN - 1), Ok(()));
        // Clearing what the parent passed keeps the depth.
        clear_parent_vars(&mut cmd);
        assert!(depth_of(&cmd).is_some());
    }

    #[test]
    fn a_loader_counts_its_children() {
        let l = Loader::new_mock();
        assert_eq!(live_children(&l.shared), 0);
        let mut cmd = std::process::Command::new("true");
        assert!(admit_child(&l.shared, &mut cmd).is_ok() || own_depth() >= MAX_PROCESS_DEPTH);
    }

    #[test]
    fn process_ids_are_parsed_strictly() {
        let p = |s: &str| parse_process_id(Some(OsStr::new(s)));
        assert_eq!(p("100"), Some(100));
        assert_eq!(p("65535"), Some(MAX_PROCESS_ID));
        for bad in ["", "0", "65536", "-1", "+5", " 5", "5 ", "1e3", "999999999999", "\u{663}"] {
            assert_eq!(p(bad), None, "{bad:?}");
        }
        assert_eq!(parse_process_id(None), None);
        assert_eq!(next_process_id(FIRST_CHILD_PROCESS_ID), FIRST_CHILD_PROCESS_ID + 1);
        assert_eq!(next_process_id(MAX_PROCESS_ID), FIRST_CHILD_PROCESS_ID);
        assert_eq!(next_process_id(PROCESS_ID), FIRST_CHILD_PROCESS_ID, "below the range");
        assert_eq!(next_process_id(u32::MAX), FIRST_CHILD_PROCESS_ID);
    }

    #[test]
    fn a_process_reports_the_ids_its_parent_gave() {
        let first = StartupInfo::default();
        assert_eq!((first.process_id(), first.parent_process_id()), (PROCESS_ID, NO_PARENT_PROCESS_ID));
        let child = StartupInfo { pid: Some(105), ppid: Some(101), ..Default::default() };
        assert_eq!((child.process_id(), child.parent_process_id()), (105, 101));
        // A parent id without an own id is not believed.
        let odd = StartupInfo { ppid: Some(101), ..Default::default() };
        assert_eq!(odd.parent_process_id(), NO_PARENT_PROCESS_ID);

        let l = Loader::new_mock();
        l.shared.startup.lock_or_recover().pid = Some(105);
        l.shared.startup.lock_or_recover().ppid = Some(101);
        l.write_pib_process_ids();
        use super::super::constants::{PIB_BASE, PIB_PID_OFFSET, PIB_PPID_OFFSET};
        assert_eq!(l.guest_read::<u32>(PIB_BASE + PIB_PID_OFFSET), Some(105));
        assert_eq!(l.guest_read::<u32>(PIB_BASE + PIB_PPID_OFFSET), Some(101));
    }

    #[test]
    fn an_admitted_child_gets_its_id_and_its_parents() {
        if own_depth() >= MAX_PROCESS_DEPTH { return; }
        let l = Loader::new_mock();
        l.shared.startup.lock_or_recover().pid = Some(PROCESS_ID + 1);
        let env_of = |cmd: &std::process::Command, name: &str| cmd.get_envs()
            .find(|(k, _)| *k == OsStr::new(name)).and_then(|(_, v)| v)
            .and_then(|v| v.to_str()).map(str::to_owned);
        let mut cmd = std::process::Command::new("true");
        let a = admit_child(&l.shared, &mut cmd).unwrap();
        assert_eq!(a.pid, FIRST_CHILD_PROCESS_ID);
        assert_eq!(env_of(&cmd, PID_ENV), Some(a.pid.to_string()));
        assert_eq!(env_of(&cmd, PPID_ENV), Some((PROCESS_ID + 1).to_string()));
        assert_eq!(env_of(&cmd, super::super::clock::CLOCK_OFFSET_ENV), Some("0".into()));
        assert_eq!(env_of(&cmd, KBD_LAYOUT_ENV), None, "no layout chosen");
        l.shared.console_mgr.lock_or_recover().kbd.layout = super::super::kbd_layout::find("GR", None).ok();
        let mut cmd2 = std::process::Command::new("true");
        let _child = admit_child(&l.shared, &mut cmd2).unwrap();
        assert_eq!(env_of(&cmd2, KBD_LAYOUT_ENV), Some("GR".into()), "KEYB's layout");
        l.shared.clock.set_now_ms(4_102_444_800_000); // 2100-01-01 UTC
        let mut cmd3 = std::process::Command::new("true");
        let c = admit_child(&l.shared, &mut cmd3).unwrap();
        let offset: i64 = env_of(&cmd3, super::super::clock::CLOCK_OFFSET_ENV).unwrap().parse().unwrap();
        assert!((offset - l.shared.clock.offset_ms()).abs() < 1000, "the child gets the offset");
        child_started(&l.shared, c, None);
        let mut cmd2 = std::process::Command::new("true");
        let b = admit_child(&l.shared, &mut cmd2).unwrap();
        assert_ne!(a.pid, b.pid);
        child_started(&l.shared, a, None);
        child_started(&l.shared, b, None);
    }

    #[test]
    fn fallback_ids_avoid_this_process_and_its_children() {
        let l = Loader::new_mock();
        // Without a session (unit-test loaders) ids come from this process.
        l.shared.startup.lock_or_recover().pid = Some(FIRST_CHILD_PROCESS_ID);
        l.shared.startup.lock_or_recover().ppid = Some(FIRST_CHILD_PROCESS_ID + 1);
        let child = std::process::Command::new("true").spawn().unwrap();
        l.shared.process_mgr.lock_or_recover().insert_child(FIRST_CHILD_PROCESS_ID + 2, child);
        assert_eq!(l.shared.allocate_process_id(), FIRST_CHILD_PROCESS_ID + 3);
        assert_eq!(l.shared.allocate_process_id(), FIRST_CHILD_PROCESS_ID + 4);
        let mut child = l.shared.process_mgr.lock_or_recover().take_child(FIRST_CHILD_PROCESS_ID + 2).unwrap();
        let _ = child.wait();
    }

    /// Code review 2026-12-04: a killed child whose result is discarded
    /// (EXEC_ASYNC) was reaped by `live_children` but stayed in the kill
    /// table, so a later child under its id was reported TC_KILLPROCESS.
    #[test]
    fn reaped_discarded_children_leave_the_kill_table() {
        let l = Loader::new_mock();
        let pid = FIRST_CHILD_PROCESS_ID + 7;
        let child = std::process::Command::new("true").spawn().unwrap();
        l.shared.process_mgr.lock_or_recover().insert_child_discarding(pid, child);
        l.shared.kills.lock_or_recover().mark_killed(pid);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while l.shared.process_mgr.lock_or_recover().children.contains_key(&pid) {
            assert!(std::time::Instant::now() < deadline, "the child did not end");
            live_children(&l.shared);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(!l.shared.kills.lock_or_recover().reaped(pid), "forgotten with the child");
    }

    #[test]
    fn escape_round_trip() {
        let raw = b"A=1\0B=\x01x\0\0\xff".to_vec();
        let e = escape(&raw);
        assert!(!e.as_bytes().contains(&0));
        assert_eq!(unescape(&e), raw);
        assert_eq!(unescape(OsStr::new("a\x01")), b"a\x01", "stray escape");
    }

    #[test]
    fn env_blocks() {
        let env = split_env(b"A=1\0PATH=C:\\\0\0junk");
        assert_eq!(env, vec![b"A=1".to_vec(), b"PATH=C:\\".to_vec()]);
        assert_eq!(join_env(&env), b"A=1\0PATH=C:\\\0\0");
        assert_eq!(join_env(&[]), b"\0");
        let huge = vec![vec![b'x'; MAX_ENV_BLOCK]];
        assert_eq!(join_env(&huge), b"\0", "an oversized string is left out");
    }

    /// The program's full name sits right before the command line.
    #[test]
    fn process_block_layout() {
        let (block, cmd) = process_block(&[b"A=1".to_vec()], b"C:\\P.EXE", b"P", b"x y");
        assert_eq!(block, b"A=1\0\0C:\\P.EXE\0P\0x y\0\0");
        assert_eq!(&block[cmd..cmd + 2], b"P\0");
        // 4OS2's way: back from the command line to the NUL before the name.
        let mut i = cmd - 1;
        while block[i - 1] != 0 { i -= 1; }
        assert_eq!(&block[i..cmd - 1], b"C:\\P.EXE");
    }

    #[test]
    fn handle_specs_round_trip() {
        let list = vec![
            Inherited { handle: 0, fd: 0, fh_state: 0, of: Passed::Pipe },
            Inherited { handle: 0x1003, fd: 7, fh_state: 2, of: Passed::Client(PipeSpec {
                name: "\\PIPE\\A,B".into(), open_mode: 2, pipe_mode: 0x401, cb_out: 1, cb_in: 2, timeout: 50,
            }, 1, 9) },
            Inherited { handle: 5, fd: 8, fh_state: 0x42, of: Passed::File { drive: 2, file: 1 << 40, path: "a;b,ü".into() } },
        ];
        assert_eq!(decode_handles(&encode_handles(&list)), list);
        assert!(decode_handles("x;1,-1,a,0;1,3,a;2,3,z,0;3,4,c,0,0,0,0,0,0,0,zz").is_empty());
        assert_eq!(decode_handles("").len(), 0);
    }

    #[test]
    fn parent_vars_are_cleared() {
        let mut cmd = std::process::Command::new("true");
        cmd.env(HANDLES_ENV, "x").env(ARGS_ENV, "y");
        clear_parent_vars(&mut cmd);
        let set: Vec<_> = cmd.get_envs().filter(|(_, v)| v.is_some()).collect();
        assert!(set.is_empty(), "{set:?}");
    }

    /// A child gets its parent's current drive and directories; one that
    /// is gone, a path out of the drive or junk is dropped, never applied.
    #[test]
    fn current_directories_pass_to_a_child() {
        use super::super::vfs::DriveManager;
        use super::super::vfs_hostdir::HostDirBackend;
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("work/src")).unwrap();
        let drive = || Box::new(HostDirBackend::new(root.path().to_path_buf()).unwrap());
        let mut parent = DriveManager::new();
        parent.mount(2, drive());
        parent.mount(3, drive());
        parent.set_current_disk(4).unwrap();
        parent.set_current_dir("C:\\WORK\\SRC").unwrap();
        parent.set_current_dir("D:\\WORK").unwrap();
        let block = cwd_strings(&parent, None);
        assert_eq!(block, b"D:\\WORK\0C:\\WORK\\SRC");
        assert_eq!(unescape(&escape(&block)), block);

        let mut child = DriveManager::new();
        child.mount(2, drive());
        child.mount(3, drive());
        apply_cwd(&mut child, &block);
        assert_eq!(child.current_disk(), 3, "the parent's current drive");
        assert_eq!(child.current_dir(2), "WORK/SRC");
        assert_eq!(child.current_dir(3), "WORK");

        // WinStartApp's start directory replaces the current drive's.
        assert_eq!(cwd_strings(&parent, Some("C:\\WORK")), b"C:\\WORK\0D:\\WORK");
        assert_eq!(cwd_strings(&parent, Some("Q:\\NONE")), block, "an unknown drive is ignored");

        let mut other = DriveManager::new();
        other.mount(2, drive());
        apply_cwd(&mut other, b"C:\\GONE\0C:\\..\\..\0Z:\\X\0junk\0\xff\xfe");
        assert_eq!((other.current_disk(), other.current_dir(2)), (2, ""), "nothing applied");
        apply_cwd(&mut other, b"Z:\\X\0C:\\WORK");
        assert_eq!((other.current_disk(), other.current_dir(2)), (2, "WORK"), "a missing drive stays unchosen");
    }

    /// Arguments and environment from a parent (`from_env` reads them).
    #[test]
    fn startup_from_parent_strings() {
        let info = StartupInfo {
            arg0: Some(unescape(&escape(b"FIND"))),
            args: unescape(&escape(b"\"Warp\"")),
            env: Some(split_env(&unescape(&escape(b"A=1\0B=2\0")))),
            ..Default::default()
        };
        assert_eq!(info.env.as_ref().unwrap().len(), 2);
        assert_eq!(info.args, b"\"Warp\"");
    }

    /// Guest blocks are read with bounds.
    #[test]
    fn guest_blocks() {
        let l = Loader::new_mock();
        l.guest_write_bytes(0x3000, b"PROG\0a b\0\0").unwrap();
        assert_eq!(l.read_arg_block(0x3000), (b"PROG".to_vec(), b"a b".to_vec()));
        assert_eq!(l.read_arg_block(0), (vec![], vec![]));
        l.guest_write_bytes(0x3100, b"X=1\0Y=2\0\0").unwrap();
        assert_eq!(l.read_env_block(0x3100), vec![b"X=1".to_vec(), b"Y=2".to_vec()]);
        assert!(l.read_env_block(u32::MAX - 1).is_empty());
        assert!(l.read_arg_block(u32::MAX - 2).0.is_empty(), "outside guest memory");
    }

    /// Inheritable anonymous pipes are collected; non-inheritable ones and
    /// server ends are not; adopted handles work in the "child".
    #[test]
    fn collect_and_adopt() {
        let parent = Loader::new_mock();
        assert_eq!(parent.dos_create_pipe(0x4000, 0x4004, 0), 0);
        let hr = parent.guest_read::<u32>(0x4000).unwrap();
        let hw = parent.guest_read::<u32>(0x4004).unwrap();
        parent.shared.handle_mgr.lock().unwrap().entry_mut(hr).unwrap().fh_state |= OPEN_FLAGS_NOINHERIT;
        let ch = parent.child_handles(true);
        assert_eq!(ch.list.len(), 1, "only the write end");
        assert_eq!(ch.list[0].handle, hw);
        assert_eq!(ch.passed_fds().len(), 1);
        // Adopt a duplicate in another loader (as the child would).
        let child = Loader::new_mock();
        let dup = ch.owned[0].try_clone().unwrap();
        let fd = dup.as_raw_fd();
        std::mem::forget(dup); // ownership moves to the adopting loader
        child.adopt_handles(&[Inherited { handle: hw, fd, fh_state: 1, of: Passed::Pipe }]);
        child.guest_write_bytes(0x5000, b"from child").unwrap();
        assert_eq!(child.dos_write(hw, 0x5000, 10, 0x5100), 0);
        drop(child);
        drop(ch);
        assert_eq!(parent.dos_close(hw), 0);
        let mut got = Vec::new();
        let f = parent.shared.handle_mgr.lock().unwrap().host_file(hr).unwrap();
        (&*f).read_to_end(&mut got).unwrap();
        assert_eq!(got, b"from child", "all write ends closed: end of data");
        // Not a pipe: refused.
        let file = tempfile::tempfile().unwrap();
        let l = Loader::new_mock();
        l.adopt_handles(&[Inherited { handle: 0x1000, fd: file.as_raw_fd(), fh_state: 0, of: Passed::Pipe }]);
        assert!(!l.shared.handle_mgr.lock().unwrap().contains(0x1000));
    }

    /// ADR-0247: a child has its parent's files under their numbers: one
    /// position, duplicates still duplicates, the state without the bits a
    /// child does not inherit; not one kept back, protected or Warpine's.
    #[test]
    fn files_go_to_the_child() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Data.txt"), b"0123456789").unwrap();
        let loader = || {
            let l = Loader::new_mock();
            l.shared.drive_mgr.lock_or_recover().mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(dir.path().into()).unwrap()));
            l.guest_write_bytes(0x3000, b"C:\\DATA.TXT\0").unwrap();
            l
        };
        const RW: u32 = OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE;
        let parent = loader();
        let open = |mode| {
            assert_eq!(parent.dos_open(0x3000, 0x3100, 0x3104, 0x01, mode), 0);
            parent.guest_read::<u32>(0x3100).unwrap()
        };
        let (a, kept, _) = (open(RW | OPEN_FLAGS_WRITE_THROUGH), open(RW | OPEN_FLAGS_NOINHERIT), open(RW | OPEN_FLAGS_PROTECTED_HANDLE));
        let own = parent.shared.drive_mgr.lock_or_recover().open_file("C:\\DATA.TXT", super::super::vfs::OpenMode::ReadOnly,
            super::super::vfs::SharingMode::DenyNone, super::super::vfs::OpenFlags::from_raw(1), super::super::vfs::FileAttribute::NORMAL).unwrap().0;
        parent.guest_write::<u32>(0x3200, 0xFFFF_FFFF).unwrap();
        assert_eq!(parent.dos_dup_handle(a, 0x3200), 0);
        let twin = parent.guest_read::<u32>(0x3200).unwrap();
        assert_eq!(parent.dos_set_file_ptr(a, 3, 0, 0x3204), 0);
        assert_eq!(parent.child_handles(false).list, [], "none for a package");
        let ch = parent.child_handles(true);
        assert_eq!(ch.list.iter().map(|i| i.handle).collect::<Vec<_>>(), [a, twin]);
        assert_eq!((ch.list[0].fd, ch.owned.len()), (ch.list[1].fd, 1), "one descriptor for both");
        // As the child has it: descriptors of its own.
        let child = loader();
        let fd = std::os::fd::IntoRawFd::into_raw_fd(ch.owned[0].try_clone().unwrap());
        child.adopt_handles(&ch.list.iter().cloned().map(|i| Inherited { fd, ..i }).collect::<Vec<_>>());
        assert_eq!(child.dos_read(a, 0x4000, 2, 0x4100), ERROR_INVALID_HANDLE, "not before its drives are there");
        child.take_inherited_files();
        assert_eq!(child.fh_state(a), Some(RW));
        assert_eq!(child.dos_read(twin, 0x4000, 2, 0x4100), 0);
        assert_eq!(child.guest_read_bytes(0x4000, 2).unwrap(), b"34");
        assert_eq!(child.dos_close(twin), 0);
        assert_eq!(parent.dos_read(a, 0x4000, 2, 0x4100), 0);
        assert_eq!(parent.guest_read_bytes(0x4000, 2).unwrap(), b"56", "read on where the child stopped");
        for h in [kept, own] { assert_eq!(child.dos_close(h), ERROR_INVALID_HANDLE); }
        // Each has its own ranges: the child's locks are not the parent's,
        // which it cannot use, and it lets go of none of them.
        let range = |l: &Loader, at: u32| { for (i, v) in [0u32, 4].into_iter().enumerate() { l.guest_write::<u32>(at + 4 * i as u32, v).unwrap(); } at };
        let locks = |l: &Loader, unlock: bool, lock: bool| {
            let at = range(l, 0x3300);
            l.dos_set_file_locks(a, if unlock { at } else { 0 }, if lock { at } else { 0 }, 0, 0)
        };
        assert_eq!(locks(&parent, false, true), 0);
        assert_eq!((locks(&child, false, true), locks(&child, true, false)), (ERROR_LOCK_VIOLATION, ERROR_LOCK_VIOLATION));
        assert_eq!(child.dos_set_file_ptr(a, 0, 0, 0x3204), 0);
        assert_eq!(child.dos_read(a, 0x4000, 2, 0x4100), ERROR_LOCK_VIOLATION);
        assert_eq!((locks(&parent, true, false), locks(&child, false, true), locks(&parent, false, true)), (0, 0, ERROR_LOCK_VIOLATION));
        assert_eq!((locks(&child, true, false), locks(&parent, false, true)), (0, 0));
        // Open as long as one of the two has it.
        drop(ch);
        for h in [a, twin, kept, own] { parent.dos_close(h); }
        assert!(!crate::loader::file_sharing::allows(&std::fs::File::open(dir.path().join("Data.txt")).unwrap(), crate::loader::file_sharing::PathUse::Remove));
        assert_eq!(child.dos_close(a), 0);
    }

    /// A new session's program has standard streams of its own: a file the
    /// parent has at one of its goes by its other numbers, as itself.
    #[test]
    fn a_session_gets_no_standard_stream_for_a_file() {
        use std::io::Read;
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Data.txt"), b"0123456789").unwrap();
        let l = Loader::new_mock();
        l.shared.drive_mgr.lock_or_recover().mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(dir.path().into()).unwrap()));
        l.guest_write_bytes(0x3000, b"C:\\DATA.TXT\0").unwrap();
        assert_eq!(l.dos_open(0x3000, 0x3100, 0x3104, 0x01, OPEN_ACCESS_READONLY | OPEN_SHARE_DENYNONE), 0);
        let h = l.guest_read::<u32>(0x3100).unwrap();
        l.guest_write::<u32>(0x3200, 1).unwrap();
        assert_eq!(l.dos_dup_handle(h, 0x3200), 0);
        let child = l.child_handles(true);
        assert_eq!(child.list.iter().map(|i| (i.handle, i.fd)).collect::<Vec<_>>(), [(1, 1), (h, 1)], "a child's standard stream is the file");
        let session = l.session_handles(true);
        assert_eq!(session.list.iter().map(|i| i.handle).collect::<Vec<_>>(), [h]);
        assert_eq!((session.list[0].fd, session.owned.len()), (session.owned[0].as_raw_fd(), 1));
        let mut text = String::new();
        std::fs::File::from(session.owned[0].try_clone().unwrap()).read_to_string(&mut text).unwrap();
        assert_eq!(text, "0123456789");
    }

    /// `apply` passes the descriptor to the started process only.
    #[test]
    fn apply_passes_descriptors() {
        let parent = Loader::new_mock();
        assert_eq!(parent.dos_create_pipe(0x4000, 0x4004, 0), 0);
        let hr = parent.guest_read::<u32>(0x4000).unwrap();
        let hw = parent.guest_read::<u32>(0x4004).unwrap();
        parent.shared.handle_mgr.lock().unwrap().entry_mut(hr).unwrap().fh_state |= OPEN_FLAGS_NOINHERIT;
        let ch = parent.child_handles(true);
        let fd = ch.passed_fds()[0];
        let mut cmd = std::process::Command::new("sh");
        // Through /proc: dash, /bin/sh on Debian, takes only single-digit
        // descriptors in `>&N`, and with other tests running the duplicate
        // is often 10 or more.
        cmd.args(["-c", &format!("printf passed > /proc/self/fd/{fd}; echo \"${HANDLES_ENV}\"")]);
        cmd.stdout(std::process::Stdio::piped());
        ch.apply(&mut cmd);
        let out = cmd.output().unwrap();
        assert!(out.status.success());
        assert!(String::from_utf8_lossy(&out.stdout).starts_with(&format!("{hw},{fd},a,")));
        drop(ch);
        assert_eq!(parent.dos_close(hw), 0);
        let f = parent.shared.handle_mgr.lock().unwrap().host_file(hr).unwrap();
        let mut got = String::new();
        (&*f).read_to_string(&mut got).unwrap();
        assert_eq!(got, "passed");
        // Without handles the variable is removed.
        let empty = ChildHandles { owned: vec![], list: vec![] };
        let mut cmd = std::process::Command::new("sh");
        cmd.env(HANDLES_ENV, "stale").args(["-c", &format!("printf \"${{{HANDLES_ENV}:-none}}\"")]);
        empty.apply(&mut cmd);
        assert_eq!(cmd.output().unwrap().stdout, b"none");
        let _ = std::io::stdout().flush();
    }

    /// A package's bus policy (ADR-0166) passes to what it starts as text,
    /// read back whole or not at all.
    #[test]
    fn a_bus_link_is_taken_only_from_the_parent() {
        assert_eq!(inherited_link_fd("7:42", 42), Some(7));
        for (bad, why) in [("7:41", "another parent"), ("2:42", "a standard handle"), ("x:42", "no number"), ("7", "no parent")] {
            assert_eq!(inherited_link_fd(bad, 42), None, "{why}");
        }
    }
}
