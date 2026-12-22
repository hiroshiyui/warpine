// SPDX-License-Identifier: GPL-3.0-or-later
//
// Starting applications (PMSHAPI), after the IBM PM Reference:
// `WinStartApp` (119) and `WinTerminateApp` (130).
//
// `WinStartApp(hwndNotify, pDetails, pszParams, pReserved, fbOptions)`
// starts the program a `PROGDETAILS` names. Every OS/2 process is a
// Warpine process of its own (ADR-0020), so, as for `DosExecPgm`
// (`process.rs`), Warpine runs itself on the program, which gets its
// command line and environment through the host `exec` (`inherit.rs`,
// ADR-0022): `WARPINE_OS2ARG0` the executable as named, `WARPINE_OS2ARGS`
// the parameters, `WARPINE_OS2ENV` this process's environment with the
// `PROGDETAILS` strings added (a name given there replaces the inherited
// value). The program runs in a session of its own: it does not inherit
// open handles (no `WARPINE_HANDLES`; the host descriptors stay
// close-on-exec), its standard input is empty and its output goes where
// this process's goes; it starts in `pszStartupDir`. A watcher thread
// polls the host process and, when it ends, posts
// `WM_APPTERMINATENOTIFY(happ, rc)` to `hwndNotify`.
//
// `WinTerminateApp(happ)` ends an application this process started (the
// host process is killed; the notification still follows).
//
// Unverified (the Reference is silent or this is a choice of Warpine's):
// the parameters are `PROGDETAILS.pszParameters` with
// `SAF_INSTALLEDCMDLINE`, otherwise `pszParams`, and those of
// `PROGDETAILS` when `pszParams` is NULL; the `PROGDETAILS` environment is
// merged into the inherited one; `Length` is not checked (the fields up
// to `pszEnvironment` are read); `SAF_MAXIMIZED` / `SAF_MINIMIZED` /
// a program started with `SAF_STARTCHILDAPP` is ended (killed, as
// `WinTerminateApp` ends one) when this process ends normally, its own
// children not followed, while one started without it runs on (round
// seven P6); a killed program's code is 1; the program categories other
// than default, full screen, windowable VIO and PM fail with
// `PMERR_INVALID_PROGRAM_CATEGORY`, a missing or non-OS/2 executable with
// `PMERR_INVALID_APPL`, a host start failure with `PMERR_CANNOT_START`.
//
// The started program's first frame takes the start options (passed as
// `WARPINE_STARTAPP`, Warpine's own): `swpInitial`'s position and size
// (when it gives a size), `pszTitle` as its switch-list title,
// `SAF_BACKGROUND` (not made active), and `SAF_MAXIMIZED` / `SAF_MINIMIZED`
// (maximized wins, PM Reference) as `WM_SYSCOMMAND(SC_MAXIMIZE /
// SC_MINIMIZE)` posted to it, which needs its min / max buttons, and
// `pszIcon`, the `.ICO` file the frame takes as its icon (`WM_SETICON`,
// over its `FCF_ICON` one; round seven P6).
// Unverified: all of it applying to the first frame only, the title to
// the switch list only, a size of 0 leaving the default, the icon winning
// over the program's own.

use std::collections::HashMap;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use log::{debug, warn};

use super::constants::*;
use super::inherit;
use super::mutex_ext::MutexExt;
use super::pm_switch::PROG_PM;

/// `WM_APPTERMINATENOTIFY` (`<pmwin.h>`): mp1 the HAPP, mp2 the return code.
pub const WM_APPTERMINATENOTIFY: u32 = 0x002E;

// fbOptions (<pmwin.h>, INCL_WINPROGRAMLIST).
pub const SAF_INSTALLEDCMDLINE: u32 = 0x0001;
pub const SAF_STARTCHILDAPP: u32 = 0x0002;
pub const SAF_MAXIMIZED: u32 = 0x0004;
pub const SAF_MINIMIZED: u32 = 0x0008;
pub const SAF_BACKGROUND: u32 = 0x0010;
/// The start options a program started by `WinStartApp` gets (Warpine's
/// own variable): `options;fl,x,y,cx,cy;title` (title escaped).
pub const START_ENV: &str = "WARPINE_STARTAPP";
pub const SAF_VALIDFLAGS: u32 = 0x001F;

// PROGCATEGORY (<pmwin.h>).
pub const PROG_DEFAULT: u32 = 0;
pub const PROG_FULLSCREEN: u32 = 1;
pub const PROG_WINDOWABLEVIO: u32 = 2;

/// `PMERR_INVALID_PROGRAM_CATEGORY` (`<pmerr.h>`).
pub const PMERR_INVALID_PROGRAM_CATEGORY: u32 = 0x152F;
/// `PMERR_INVALID_APPL` (`<pmerr.h>`).
pub const PMERR_INVALID_APPL: u32 = 0x1530;
/// `PMERR_CANNOT_START` (`<pmerr.h>`).
pub const PMERR_CANNOT_START: u32 = 0x1531;
/// `PMERR_INVALID_HAPP` (`<pmerr.h>`).
pub const PMERR_INVALID_HAPP: u32 = 0x1533;

// PROGDETAILS field offsets (<pmwin.h>): Length, PROGTYPE (progc,
// fbVisible), then pointers.
const PD_PROGC: u32 = 4;
const PD_TITLE: u32 = 12;
const PD_EXECUTABLE: u32 = 16;
const PD_PARAMETERS: u32 = 20;
const PD_STARTUP_DIR: u32 = 24;
const PD_ICON: u32 = 28;
const PD_ENVIRONMENT: u32 = 32;
/// Bytes of `PROGDETAILS` read: up to `pszEnvironment`; `swpInitial`
/// follows when `Length` covers it.
const PD_READ: usize = 36;
/// `swpInitial`: an `SWP` (fl, cy, cx, y, x, …) at 36.
const PD_SWP: u32 = 36;
const PD_WITH_SWP: u32 = 72;

/// What a started program's first frame takes (see the module comment).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StartOptions {
    pub options: u32,
    /// `swpInitial`'s fl, x, y, cx, cy.
    pub swp: Option<(u32, i32, i32, i32, i32)>,
    pub title: Option<Vec<u8>>,
    /// `pszIcon`: the icon file the first frame takes (round seven P6).
    pub icon: Option<Vec<u8>>,
}

/// `swpInitial` with its place and size bounded as `WinSetWindowPos`
/// bounds them (`bound_window_geometry`): the first frame takes them
/// directly, and `x + cx` must not overflow (code review 2026-12-08).
fn bounded_swp(fl: u32, x: i64, y: i64, cx: i64, cy: i64) -> (u32, i32, i32, i32, i32) {
    let v = |n: i64| n.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
    let (x, y, cx, cy) = super::pm_win::bound_window_geometry(v(x), v(y), v(cx), v(cy));
    (fl, x, y, cx, cy)
}

impl StartOptions {
    /// As `START_ENV` holds them.
    pub fn encode(&self) -> std::ffi::OsString {
        let mut s = std::ffi::OsString::from(format!("{};", self.options));
        if let Some((fl, x, y, cx, cy)) = self.swp { s.push(format!("{fl},{x},{y},{cx},{cy}")); }
        s.push(";");
        if let Some(i) = &self.icon { s.push(super::pm_records::hex_encode(i)); }
        s.push(";");
        if let Some(t) = &self.title { s.push(inherit::escape(t)); }
        s
    }

    /// From `START_ENV`'s value; `None` when it is not well formed.
    pub fn decode(v: &std::ffi::OsStr) -> Option<StartOptions> {
        use std::os::unix::ffi::OsStrExt;
        let text = super::pm_records::parse_start_options(v.as_bytes())?;
        let swp = text.swp.map(|[fl, x, y, cx, cy]| bounded_swp(fl as u32, x, y, cx, cy));
        let title = text.title.map(|t| inherit::unescape(std::ffi::OsStr::from_bytes(t)));
        Some(StartOptions { options: text.options, swp, title, icon: text.icon })
    }

    /// The options this process was started with, if any.
    pub fn inherited() -> Option<StartOptions> {
        std::env::var_os(START_ENV).and_then(|v| StartOptions::decode(&v))
    }
}

/// `pib_pchenv`: offset of the environment pointer in the PIB.
const PIB_ENV_OFFSET: u32 = 0x10;
/// Longest executable path or start-up directory taken.
const MAX_APP_PATH: usize = 260;
/// How often the watcher looks whether the program ended.
const APP_POLL: Duration = Duration::from_millis(50);
/// Most applications running at once from one process.
pub const MAX_APPS: usize = 64;
/// The first HAPP.
const FIRST_HAPP: u32 = 0x0002_0001;
/// Return code reported for a program that ended without one (killed).
const KILLED_RC: u32 = 1;

/// An application `WinStartApp` started.
struct App {
    child: Child,
    notify: u32,
    /// Started with `SAF_STARTCHILDAPP`: it ends with this process.
    child_app: bool,
}

/// Applications started by this process (`WindowManager::apps`).
pub struct AppTable {
    apps: HashMap<u32, App>,
    next: u32,
}

impl Default for AppTable {
    fn default() -> Self { AppTable { apps: HashMap::new(), next: FIRST_HAPP } }
}

impl std::fmt::Debug for AppTable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppTable").field("apps", &self.apps.keys().collect::<Vec<_>>()).finish()
    }
}

impl AppTable {
    /// A destroyed window is told of no application's end (ADR-0191 rule
    /// 3): a window that gets its handle later is not posted
    /// `WM_APPTERMINATENOTIFY` for it.
    pub fn forget_windows(&mut self, doomed: &[u32]) {
        for app in self.apps.values_mut() {
            if doomed.contains(&app.notify) { app.notify = 0; }
        }
    }

    fn insert(&mut self, child: Child, notify: u32, child_app: bool) -> u32 {
        let h = self.next;
        self.next += 1;
        self.apps.insert(h, App { child, notify, child_app });
        h
    }

    /// The applications started with `SAF_STARTCHILDAPP`, taken out of
    /// the table (as this process ends, [`end_child_apps`]); the others
    /// stay.
    fn take_child_apps(&mut self) -> Vec<Child> {
        let doomed: Vec<u32> = self.apps.iter().filter(|(_, a)| a.child_app).map(|(&h, _)| h).collect();
        doomed.into_iter().filter_map(|h| self.apps.remove(&h)).map(|a| a.child).collect()
    }

    /// Whether application `happ` ended: its host pid and status (`None`:
    /// it cannot be known) and the window to notify, the application then
    /// forgotten.
    fn poll(&mut self, happ: u32) -> Option<(u32, Option<std::process::ExitStatus>, u32)> {
        let app = self.apps.get_mut(&happ)?;
        let host = app.child.id();
        match app.child.try_wait() {
            Ok(Some(status)) => {
                let notify = app.notify;
                self.apps.remove(&happ);
                Some((host, Some(status), notify))
            }
            Ok(None) => None,
            Err(e) => {
                warn!("WinStartApp: cannot wait for application {happ:#x}: {e}");
                let notify = self.apps.remove(&happ).map_or(0, |a| a.notify);
                Some((host, None, notify))
            }
        }
    }

    /// Whether `happ` is still running.
    pub fn contains(&self, happ: u32) -> bool { self.apps.contains_key(&happ) }

    pub fn len(&self) -> usize { self.apps.len() }

    pub fn is_empty(&self) -> bool { self.apps.is_empty() }

    /// `WinTerminateApp`: kill the application's host process.
    fn kill(&mut self, happ: u32) -> Result<(), u32> {
        let app = self.apps.get_mut(&happ).ok_or(PMERR_INVALID_HAPP)?;
        app.child.kill().map_err(|_| PMERR_INVALID_HAPP)
    }
}

/// Spawn a `SAF_STARTCHILDAPP` application so that it ends however this
/// process does (round eight R7): killed, or ended by a fault, as well as
/// at the normal end, where [`end_child_apps`] ends it. The child asks the
/// kernel for `SIGKILL` when its parent goes (`PR_SET_PDEATHSIG`), and as
/// that follows the thread that forked it, not the process, every child
/// application is forked by one thread that lives as long as the process;
/// a child whose parent had already gone before it asked ends at once. Its
/// own child applications follow it the same way.
fn spawn_child_app(mut cmd: Command) -> std::io::Result<std::process::Child> {
    use std::os::unix::process::CommandExt;
    use std::sync::mpsc;
    type Request = (Command, mpsc::Sender<std::io::Result<std::process::Child>>);
    static SPAWNER: std::sync::Mutex<Option<mpsc::Sender<Request>>> = std::sync::Mutex::new(None);
    let parent = std::process::id();
    // SAFETY: the closure runs in the forked child before exec and makes
    // only async-signal-safe calls (prctl, getppid, _exit) on plain values.
    unsafe {
        cmd.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL as libc::c_ulong, 0, 0, 0) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            // The parent went before the request was made: end now.
            if u32::try_from(libc::getppid()).ok() != Some(parent) { libc::_exit(KILLED_EXIT); }
            Ok(())
        });
    }
    // The thread, started at the first child application and again when it
    // could not be (code review of round eight: a failure once refused
    // every later one).
    let mut spawner = SPAWNER.lock_or_recover();
    if spawner.is_none() {
        let (tx, rx) = mpsc::channel::<Request>();
        // Never joined: it ends with the process, which is what the
        // children's death signal follows.
        std::thread::Builder::new().name("child-apps".into()).spawn(move || {
            for (mut cmd, answer) in rx { let _ = answer.send(cmd.spawn()); }
        })?;
        *spawner = Some(tx);
    }
    let (answer, result) = mpsc::channel();
    let sent = spawner.as_ref().is_some_and(|s| s.send((cmd, answer)).is_ok());
    // A thread that has gone is started again next time.
    if !sent { *spawner = None; }
    drop(spawner);
    if !sent { return Err(std::io::Error::other("no thread for child applications")); }
    result.recv().map_err(|_| std::io::Error::other("no thread for child applications"))?
}

/// The host exit status of a child application whose starter had gone
/// before it could ask to follow it.
const KILLED_EXIT: i32 = 137;

/// This process ends: the applications it started with `SAF_STARTCHILDAPP`
/// are killed and reaped, after the window manager's lock is let go (round
/// seven P6); those started without it run on. How many were ended.
pub fn end_child_apps(shared: &super::SharedState) -> usize {
    let children = shared.window_mgr.lock_or_recover().apps.take_child_apps();
    let n = children.len();
    for mut child in children {
        if let Err(e) = child.kill() { warn!("WinStartApp: cannot end child application {}: {e}", child.id()); }
        let _ = child.wait();
    }
    n
}

/// The parameters an application gets (see the module comment).
pub fn app_parameters(options: u32, installed: Option<Vec<u8>>, given: Option<Vec<u8>>) -> Vec<u8> {
    if options & SAF_INSTALLEDCMDLINE != 0 {
        installed.unwrap_or_default()
    } else {
        given.or(installed).unwrap_or_default()
    }
}

/// The environment `base` with the strings of `extra` added; a name in
/// `extra` (compared without regard to ASCII case) replaces the one in
/// `base`.
pub fn merge_env(base: Vec<Vec<u8>>, extra: Vec<Vec<u8>>) -> Vec<Vec<u8>> {
    let name = |s: &[u8]| -> Vec<u8> {
        s.split(|&b| b == b'=').next().unwrap_or(&[]).to_ascii_uppercase()
    };
    let mut out = base;
    for s in extra {
        let n = name(&s);
        match out.iter_mut().find(|o| name(o) == n) {
            Some(o) => *o = s,
            None => out.push(s),
        }
    }
    out
}

/// Whether program file `file` is a file that starts like an OS/2
/// executable (an MZ stub, or a bare LX header) and is no 16-bit program
/// (ADR-0220), or a package
/// (ADR-0165: a `.WAP` file, a ZIP file's signature), which a child
/// `warpine` runs as its program.
fn is_executable(shared: &super::SharedState, file: &super::process::ProgramFile) -> bool {
    let package = match file {
        super::process::ProgramFile::Host(p) => {
            if !p.is_file() { return false; }
            p.extension().is_some_and(|e| e.eq_ignore_ascii_case("wap"))
        }
        super::process::ProgramFile::Packaged { .. } | super::process::ProgramFile::InPackage { .. } => false,
    };
    let mut sig = [0u8; 2];
    file.module().open(shared).and_then(|mut f| f.read_exact(&mut sig)).is_ok()
        && (matches!(&sig, b"MZ" | b"LX") && !super::process::is_16_bit(shared, file) || package && &sig == b"PK")
}

impl super::Loader {
    /// `pszIcon` fully qualified by the starter's current directory, as
    /// the program it names reads it from its own (`pszStartupDir`; code
    /// review 2026-12-16); as given when it cannot be, or would grow past
    /// the record's bound.
    fn qualified_icon(&self, icon: Vec<u8>) -> Vec<u8> {
        let cp = self.shared.active_codepage.load(std::sync::atomic::Ordering::Relaxed);
        let name = super::codepage::cp_decode(&icon, cp);
        let Ok(full) = self.shared.drive_mgr.lock_or_recover().qualified_name(&name) else { return icon };
        let bytes = super::codepage::cp_encode(&full, cp);
        if bytes.len() <= super::pm_records::MAX_START_ICON { bytes } else { icon }
    }

    /// The bytes of a NUL-terminated string field of a structure (none for
    /// a NULL pointer), bounded.
    fn app_string(&self, ptr: u32, max: usize) -> Result<Option<Vec<u8>>, u32> {
        if ptr == 0 { return Ok(None); }
        self.guest_cstr(ptr, max).map(Some).ok_or(PMERR_INVALID_PARM)
    }

    /// `WinStartApp(hwndNotify, pDetails, pszParams, pReserved, fbOptions)`
    /// → HAPP (NULLHANDLE on failure).
    pub fn win_start_app(&self, tid: u32, notify: u32, p_details: u32, psz_params: u32,
                         options: u32) -> u32 {
        match self.start_app(tid, notify, p_details, psz_params, options) {
            Ok(h) => h,
            Err(code) => { self.pm_error(tid, code); 0 }
        }
    }

    fn start_app(&self, tid: u32, notify: u32, p_details: u32, psz_params: u32, options: u32)
        -> Result<u32, u32>
    {
        // check only: the notify window gets its messages later, posted,
        // which looks it up then.
        if notify != 0 && !self.pm_check_hwnd(tid, notify, false) {
            return Err(PMERR_INVALID_HWND);
        }
        if options & !SAF_VALIDFLAGS != 0 {
            return Err(PMERR_INVALID_FLAG);
        }
        if p_details == 0 { return Err(PMERR_INVALID_PARM); }
        let pd = self.guest_read_bytes(p_details, PD_READ).ok_or(PMERR_INVALID_PARM)?;
        let field = |at: u32| u32::from_le_bytes(pd[at as usize..at as usize + 4].try_into().unwrap_or([0; 4]));
        let category = field(PD_PROGC);
        if !matches!(category, PROG_DEFAULT | PROG_FULLSCREEN | PROG_WINDOWABLEVIO | PROG_PM) {
            return Err(PMERR_INVALID_PROGRAM_CATEGORY);
        }
        let exe = self.app_string(field(PD_EXECUTABLE), MAX_APP_PATH)?
            .filter(|e| !e.is_empty()).ok_or(PMERR_INVALID_APPL)?;
        let installed = self.app_string(field(PD_PARAMETERS), inherit::MAX_ARGS)?;
        let given = self.app_string(psz_params, inherit::MAX_ARGS)?;
        let params = app_parameters(options, installed, given);
        let start_dir = self.app_string(field(PD_STARTUP_DIR), MAX_APP_PATH)?;
        let title = self.app_string(field(PD_TITLE), inherit::MAX_ARGS)?.filter(|t| !t.is_empty());
        let icon = self.app_string(field(PD_ICON), super::pm_records::MAX_START_ICON)?.filter(|i| !i.is_empty())
            .map(|i| self.qualified_icon(i));
        let length = field(0);
        let swp = (length >= PD_WITH_SWP).then(|| self.guest_read_bytes(p_details.wrapping_add(PD_SWP), 20)).flatten().map(|b| {
            let w = |i: usize| u32::from_le_bytes(b[4 * i..4 * i + 4].try_into().unwrap_or([0; 4]));
            bounded_swp(w(0), i64::from(w(4) as i32), i64::from(w(3) as i32), i64::from(w(2) as i32),
                        i64::from(w(1) as i32))
        });
        let start = StartOptions { options: options & (SAF_MAXIMIZED | SAF_MINIMIZED | SAF_BACKGROUND | SAF_STARTCHILDAPP),
                                   swp, title, icon };
        let env_ptr = field(PD_ENVIRONMENT);
        let extra_env = if env_ptr != 0 { self.read_env_block(env_ptr) } else { Vec::new() };
        self.launch_app(AppLaunch { notify, category, exe, params, start_dir, start, extra_env })
    }

    /// Start the program `app` describes (the host part of `WinStartApp`):
    /// its `HAPP`, or a `PMERR_*` code.
    pub(super) fn launch_app(&self, app: AppLaunch) -> Result<u32, u32> {
        let AppLaunch { notify, category, exe, params, start_dir, start, extra_env } = app;
        let cp = self.shared.active_codepage.load(std::sync::atomic::Ordering::Relaxed);
        let exe_name = super::codepage::cp_decode(&exe, cp);
        let prog_path = self.resolve_program(&exe_name)
            .filter(|p| is_executable(&self.shared, p)).ok_or(PMERR_INVALID_APPL)?;
        // The child's OS/2 current drive and directories: this process's,
        // with the start directory (if it resolves) as the current one.
        let start_dir = start_dir.filter(|d| !d.is_empty()).map(|d| super::codepage::cp_decode(&d, cp));
        let cwd = inherit::cwd_strings(&self.shared.drive_mgr.lock_or_recover(), start_dir.as_deref());

        if self.shared.window_mgr.lock_or_recover().apps.len() >= MAX_APPS {
            return Err(PMERR_CANNOT_START);
        }
        let warpine = std::env::current_exe().map_err(|_| PMERR_CANNOT_START)?;
        let mut cmd = Command::new(warpine);
        // Started by a confined Warpine process (ADR-0169 addendum):
        // a package it starts may run without namespaces.
        cmd.env(crate::namespace::STARTED_CONFINED_ENV, "1");
        // Bounded nesting and number of children (inherit.rs).
        // A slot of the session's THREADS= limit too (no PM error of its
        // own in <pmerr.h>: PMERR_CANNOT_START).
        let slot = self.admit_child(&mut cmd).map_err(|_| PMERR_CANNOT_START)?;
        prog_path.command_arg(&mut cmd);
        // A session of its own: nothing of this process's start-up or
        // handles, only what is set here.
        inherit::clear_parent_vars(&mut cmd);
        // A session of its own is not detached, whoever starts it.
        cmd.env_remove(super::signals::DETACHED_ENV);
        // A scripted session (tests) drives this process's desktop only.
        cmd.env_remove(crate::gui::gui_script::SCRIPT_ENV);
        // Nor writes its host-pixel dump (code review 2026-12-09).
        cmd.env_remove(crate::gui::sdl_renderer::HOST_DUMP_ENV);
        cmd.env(START_ENV, start.encode());
        cmd.env(inherit::ARG0_ENV, inherit::escape(&exe));
        cmd.env(inherit::ARGS_ENV, inherit::escape(&params));
        let own_env_ptr = self.guest_read::<u32>(PIB_BASE + PIB_ENV_OFFSET).unwrap_or(0);
        let own_env = if own_env_ptr != 0 { self.read_env_block(own_env_ptr) } else { Vec::new() };
        let mut block = inherit::join_env(&merge_env(own_env, extra_env));
        block.pop(); // the strings with their NULs; the reader adds the end
        cmd.env(inherit::ENV_ENV, inherit::escape(&block));
        match self.shared.npipes.lock_or_recover().dir.path() {
            Some(dir) => { cmd.env(super::npipe::PIPE_DIR_ENV, dir); }
            None => { cmd.env_remove(super::npipe::PIPE_DIR_ENV); }
        }
        // A text program opens a window, whatever this process's own
        // standard output is.
        crate::text_screen::window_for(&mut cmd);
        if category == PROG_FULLSCREEN { cmd.env(crate::text_screen::VIO_ENV, "fullscreen"); }
        cmd.env(inherit::CWD_ENV, inherit::escape(&cwd));
        cmd.stdin(Stdio::null());
        // A session of its own: its own host process group, so its own
        // screen group and signal focus, apart from its starter's
        // (ADR-0093 addendum 2026-12-10); the terminal's Ctrl+C is not its.
        std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
        debug!("WinStartApp: {} {:?}", prog_path.module(), String::from_utf8_lossy(&params));
        let child_app = start.options & SAF_STARTCHILDAPP != 0;
        let spawned = if child_app { spawn_child_app(cmd) } else { cmd.spawn() };
        self.child_started(slot, spawned.as_ref().ok().map(std::process::Child::id));
        let child = spawned.map_err(|e| {
            warn!("WinStartApp: cannot start {}: {e}", prog_path.module());
            PMERR_CANNOT_START
        })?;
        let happ = self.shared.window_mgr.lock_or_recover().apps.insert(child, notify, child_app);
        let shared = Arc::clone(&self.shared);
        std::thread::Builder::new().name(format!("app-{happ:x}")).spawn(move || loop {
            std::thread::sleep(APP_POLL);
            let mut wm = shared.window_mgr.lock_or_recover();
            if !wm.apps.contains(happ) { break; }
            if let Some((host, status, hwnd)) = wm.apps.poll(happ) {
                // Its whole return code (exit_report.rs); the report's pipe closes either way.
                let rc = match status {
                    Some(s) => shared.child_exit_code(host, s).unwrap_or(KILLED_RC),
                    None => { shared.exit_reports.lock_or_recover().remove(&host); KILLED_RC }
                };
                if hwnd != 0 && wm.get_window(hwnd).is_some() {
                    wm.post_msg(hwnd, WM_APPTERMINATENOTIFY, happ, rc);
                }
                break;
            }
        }).map_err(|_| PMERR_CANNOT_START)?;
        Ok(happ)
    }

    /// `WinTerminateApp(happ)` → BOOL.
    pub fn win_terminate_app(&self, tid: u32, happ: u32) -> u32 {
        match self.shared.window_mgr.lock_or_recover().apps.kill(happ) {
            Ok(()) => 1,
            Err(code) => { self.pm_error(tid, code); 0 }
        }
    }
}

/// A program to start (`WinStartApp`'s `PROGDETAILS`, read).
pub(super) struct AppLaunch {
    /// The window told when it ends (`WM_APPTERMINATENOTIFY`; 0: none).
    pub notify: u32,
    /// `PROG_*`.
    pub category: u32,
    /// Its executable and parameters, start directory (codepage text).
    pub exe: Vec<u8>,
    pub params: Vec<u8>,
    pub start_dir: Option<Vec<u8>>,
    pub start: StartOptions,
    /// Environment strings added to this process's.
    pub extra_env: Vec<Vec<u8>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Vec<u8> { s.as_bytes().to_vec() }

    #[test]
    fn start_options_round_trip_through_the_environment() {
        let all = StartOptions { options: SAF_MAXIMIZED | SAF_BACKGROUND, swp: Some((3, -5, 10, 300, 200)),
                                 title: Some(b"A; title\0".to_vec()), icon: Some(b"C:\\A;B.ICO".to_vec()) };
        assert_eq!(StartOptions::decode(&all.encode()), Some(all));
        let none = StartOptions::default();
        assert_eq!(StartOptions::decode(&none.encode()), Some(none));
        assert_eq!(StartOptions::decode(std::ffi::OsStr::new("x;;;")), None);
        assert_eq!(StartOptions::decode(std::ffi::OsStr::new("1;2,3;;")), None);
    }

    /// Code review 2026-12-08: an inherited `swpInitial` far out of range
    /// is bounded, so the first frame's `x + cx` cannot overflow.
    #[test]
    fn an_inherited_initial_place_is_bounded() {
        use super::super::constants::MAX_WINDOW_COORD as M;
        let text = format!("0;3,{},{},{},{};;", i64::from(i32::MAX), i64::MIN, i64::from(i32::MAX), -7);
        let s = StartOptions::decode(std::ffi::OsStr::new(&text)).unwrap();
        assert_eq!(s.swp, Some((3, M, -M, M, 0)));
        let (_, x, _, cx, _) = s.swp.unwrap();
        assert!(x.checked_add(cx).is_some());
    }

    /// Round seven P6: as the process ends, the applications started with
    /// SAF_STARTCHILDAPP are ended and taken out; the others stay.
    #[test]
    fn child_apps_end_with_their_starter() {
        let sleeper = || std::process::Command::new("sleep").arg("30").spawn().expect("sleep");
        let loader = super::super::Loader::new_mock();
        let (child, other) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            (wm.apps.insert(sleeper(), 0, true), wm.apps.insert(sleeper(), 0, false))
        };
        assert_eq!(end_child_apps(&loader.shared), 1);
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        assert!(!wm.apps.contains(child), "the child application ended");
        assert!(wm.apps.contains(other), "the other runs on");
        assert!(wm.apps.poll(other).is_none(), "still running");
        wm.apps.kill(other).unwrap();
        let _ = wm.apps.apps.get_mut(&other).map(|a| a.child.wait());
    }

    #[test]
    fn parameters_follow_the_options() {
        assert_eq!(app_parameters(0, Some(v("inst")), Some(v("given"))), v("given"));
        assert_eq!(app_parameters(0, Some(v("inst")), None), v("inst"));
        assert_eq!(app_parameters(0, None, None), v(""));
        assert_eq!(app_parameters(SAF_INSTALLEDCMDLINE, Some(v("inst")), Some(v("given"))), v("inst"));
        assert_eq!(app_parameters(SAF_INSTALLEDCMDLINE, None, Some(v("given"))), v(""));
    }

    #[test]
    fn program_environment_overrides_by_name() {
        let base = vec![v("PATH=C:\\OS2"), v("Mode=old")];
        let merged = merge_env(base, vec![v("MODE=new"), v("EXTRA=1")]);
        assert_eq!(merged, vec![v("PATH=C:\\OS2"), v("MODE=new"), v("EXTRA=1")]);
    }

    #[test]
    fn executables_are_recognised_by_their_signature() {
        use super::super::process::ProgramFile::Host;
        let l = super::super::Loader::new_mock();
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("a.exe");
        std::fs::write(&exe, b"MZ\x90\0").unwrap();
        assert!(is_executable(&l.shared, &Host(exe)));
        let txt = dir.path().join("a.txt");
        std::fs::write(&txt, b"hello").unwrap();
        assert!(!is_executable(&l.shared, &Host(txt)));
        assert!(!is_executable(&l.shared, &Host(dir.path().join("missing"))));
        // A 16-bit program (ADR-0220), told by its new header.
        let mut ne = vec![0u8; 0x90];
        ne[..2].copy_from_slice(b"MZ");
        ne[0x3C] = 0x80;
        ne[0x80..0x82].copy_from_slice(b"NE");
        let old = dir.path().join("old.exe");
        std::fs::write(&old, &ne).unwrap();
        assert!(!is_executable(&l.shared, &Host(old)), "a 16-bit program");
        assert!(!is_executable(&l.shared, &Host(dir.path().to_path_buf())), "a folder");
        // A package (ADR-0165), by its extension and signature.
        let wap = dir.path().join("App.Wap");
        std::fs::write(&wap, b"PK\x03\x04").unwrap();
        assert!(is_executable(&l.shared, &Host(wap)));
        let zip = dir.path().join("a.zip");
        std::fs::write(&zip, b"PK\x03\x04").unwrap();
        assert!(!is_executable(&l.shared, &Host(zip)), "another ZIP file");
    }

    #[test]
    fn the_table_reports_ended_applications_once() {
        let mut t = AppTable::default();
        let child = Command::new("true").spawn().unwrap();
        let h = t.insert(child, 0x1234, false);
        assert!(t.contains(h));
        let mut ended = None;
        for _ in 0..200 {
            if let Some(r) = t.poll(h) { ended = Some(r); break; }
            std::thread::sleep(Duration::from_millis(10));
        }
        let (_, status, notify) = ended.unwrap();
        assert_eq!((status.and_then(|s| s.code()), notify), (Some(0), 0x1234));
        assert!(!t.contains(h));
        assert_eq!(t.poll(h), None);
        assert_eq!(t.kill(h), Err(PMERR_INVALID_HAPP));
        assert!(t.is_empty());
    }

    #[test]
    fn a_killed_application_reports_the_killed_code() {
        let mut t = AppTable::default();
        let child = Command::new("sleep").arg("30").spawn().unwrap();
        let h = t.insert(child, 0, false);
        assert_eq!(t.kill(h), Ok(()));
        let mut ended = None;
        for _ in 0..200 {
            if let Some(r) = t.poll(h) { ended = Some(r); break; }
            std::thread::sleep(Duration::from_millis(10));
        }
        let (_, status, _) = ended.unwrap();
        assert_eq!(status.and_then(|s| s.code()), None, "killed: no exit code, so KILLED_RC");
    }

    const TID: u32 = 1;
    const PD: u32 = 0x0010_0000;
    const EXE: u32 = 0x0010_1000;

    #[test]
    fn start_app_checks_its_arguments() {
        let l = crate::loader::Loader::new_mock();
        let err = |l: &crate::loader::Loader| l.shared.pm_errors.take(TID) & 0xFFFF;
        assert_eq!(l.win_start_app(TID, 0, 0, 0, 0), 0);
        assert_eq!(err(&l), PMERR_INVALID_PARM);
        assert_eq!(l.win_start_app(TID, 0x7777, PD, 0, 0), 0);
        assert_eq!(err(&l), PMERR_INVALID_HWND);
        assert_eq!(l.win_start_app(TID, 0, PD, 0, 0x100), 0);
        assert_eq!(err(&l), PMERR_INVALID_FLAG);
        let mut pd = [0u8; 72];
        pd[0..4].copy_from_slice(&72u32.to_le_bytes());
        pd[4..8].copy_from_slice(&4u32.to_le_bytes()); // PROG_REAL (DOS)
        l.guest_write_bytes(PD, &pd).unwrap();
        assert_eq!(l.win_start_app(TID, 0, PD, 0, 0), 0);
        assert_eq!(err(&l), PMERR_INVALID_PROGRAM_CATEGORY);
        pd[4..8].copy_from_slice(&0u32.to_le_bytes());
        l.guest_write_bytes(PD, &pd).unwrap();
        assert_eq!(l.win_start_app(TID, 0, PD, 0, 0), 0, "no executable");
        assert_eq!(err(&l), PMERR_INVALID_APPL);
        l.guest_write_bytes(EXE, b"C:\\NOWHERE\\MISSING.EXE\0").unwrap();
        pd[16..20].copy_from_slice(&EXE.to_le_bytes());
        l.guest_write_bytes(PD, &pd).unwrap();
        assert_eq!(l.win_start_app(TID, 0, PD, 0, 0), 0);
        assert_eq!(err(&l), PMERR_INVALID_APPL);
        assert_eq!(l.win_terminate_app(TID, FIRST_HAPP), 0);
        assert_eq!(err(&l), PMERR_INVALID_HAPP);
    }
}
