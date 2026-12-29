// SPDX-License-Identifier: GPL-3.0-or-later

//! The session's launcher (ADR-0167, decision 3): `warpine --bus-launcher
//! <services dir>`, started with the broker by the same starter and given
//! the other end of their private socket pair. It starts the providers of
//! well-known names the broker asks for, and nothing else.
//!
//! - **Its input** is the broker's `Start { name }` on that pair, decoded
//!   strictly ([`LaunchMsg`], fuzzed with the rest of the protocol); any
//!   other packet ends it. It never takes a path, an argument or an
//!   environment from a caller.
//! - **Which provider:** the Workplace Shell for its services; else the
//!   first package in `C:\WARPINE\APPS`, by file name, whose manifest's
//!   `[bus] provides` lists the name ([`provider_in`], shared with the
//!   caller-side fallback of `loader::bus_api`).
//! - **How:** `warpine <program>` with no arguments, in the session's
//!   environment without the variables a parent passes its child
//!   ([`PROCESS_ENV`]), as if opened from the Workplace Shell; a package
//!   started so goes through the usual checks of a start, with no starter.
//! - **Limits** ([`Limits`]): a provider that still runs is not started
//!   again; at most [`SESSION_STARTS`] starts in any [`START_WINDOW`].
//! - **Confinement:** none of its own (what it starts needs `/dev/kvm` and
//!   the drives); it ends when the broker does (their pair closes).

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::proto::{self, LaunchMsg};
use crate::desktop::transport::Conn;

/// `warpine --bus-launcher <services dir>`.
pub const LAUNCHER_SWITCH: &str = "--bus-launcher";
/// The descriptor of the broker's or the launcher's end of their pair, as
/// `<fd>:<starter's pid>`.
pub const LAUNCH_FD_ENV: &str = "WARPINE_BUS_LAUNCH_FD";
/// `off`: the starter starts no launcher, and callers outside packages
/// start providers themselves (the fallback; tests).
pub const LAUNCHER_ENV: &str = "WARPINE_BUS_LAUNCHER";
/// Where packages are installed.
pub const APPS_DIR: &str = "C:\\WARPINE\\APPS";
/// The names the Workplace Shell provides.
pub const SHELL_SERVICES: [&str; 2] = ["org.warpine.Shell", "org.warpine.Notifications"];
/// The most packages looked at for a provider.
pub const MAX_PROVIDER_SCAN: usize = 256;
/// The most starts in the session within [`START_WINDOW`], whoever asks.
pub const SESSION_STARTS: usize = 4;
/// The window of [`SESSION_STARTS`].
pub const START_WINDOW: Duration = Duration::from_secs(15);

/// The variables a Warpine parent passes to its child (its command line,
/// handles, shared memory, links, a package's limits): a provider starts
/// without them, as a program started from a terminal would.
pub const PROCESS_ENV: [&str; 30] = {
    use crate::loader::inherit as i;
    [
        i::HANDLES_ENV, i::ARG0_ENV, i::ARGS_ENV, i::ENV_ENV, i::CWD_ENV, i::KBD_LAYOUT_ENV, i::PID_ENV, i::PPID_ENV,
        crate::loader::priority::PRIORITY_ENV, crate::loader::sessions::SESSION_ID_ENV,
        i::PACKAGE_PROGRAM_ENV, i::GUEST_READ_ONLY_ENV, i::NO_SOUND_ENV, i::CLIENT_NETWORK_ENV, i::NO_NETWORK_ENV, i::DEPTH_ENV,
        i::BEGINLIBPATH_ENV, i::ENDLIBPATH_ENV, crate::loader::shared_arena::ARENA_FD_ENV,
        crate::loader::shared_sem::SEM_FD_ENV, crate::loader::exit_report::EXIT_FD_ENV, super::client::LINK_FD_ENV,
        crate::loader::pm_startapp::START_ENV, crate::loader::session_threads::SLOT_ENV, crate::namespace::INSIDE_ENV,
        crate::text_screen::STREAMS_ENV, crate::input::engine::MARK_ENV,
        crate::package_starter::LINK_FD_ENV, crate::package_starter::FROM_PACKAGE_ENV, i::PACKAGE_SHA256_ENV,
    ]
};

/// Whether `file` is a package by its name (`.WAP`, any case).
pub fn is_package_file(file: &str) -> bool {
    file.len() > 4 && file.is_char_boundary(file.len() - 4) && file[file.len() - 4..].eq_ignore_ascii_case(".wap")
}

/// The packages installed in [`APPS_DIR`]: their file names, sorted, at
/// most [`MAX_PROVIDER_SCAN`], listed through the drive (ADR-0009 addendum
/// 2026-12-10: no host path is opened).
pub fn package_files(drives: &mut crate::loader::vfs::DriveManager) -> Vec<String> {
    use crate::loader::vfs::FileAttribute;
    let mut files = Vec::new();
    let Ok((handle, first)) = drives.find_first(&format!("{APPS_DIR}\\*"), FileAttribute::NORMAL, 1) else { return files };
    let mut entry = Some(first);
    while let Some(e) = entry.take() {
        if is_package_file(&e.name) && !e.name.contains(['\\', ';']) { files.push(e.name); }
        if files.len() >= MAX_PROVIDER_SCAN { break; }
        entry = drives.find_next(handle).ok();
    }
    let _ = drives.find_close(handle);
    files.sort();
    files
}

/// The OS/2 path of the program that provides `name`: the Workplace Shell
/// for its services, else the first of the installed packages `files` (by
/// file name, [`package_files`]; the newest version of each) whose manifest's `[bus] provides` lists
/// it, each read through the drive by `read` (an OS/2 path, at most a
/// package's largest size).
pub fn provider_in(files: &[String], read: impl Fn(&str, usize) -> Option<Vec<u8>>, name: &str) -> Option<String> {
    if SHELL_SERVICES.contains(&name) { return Some(crate::loader::pmwp_objects::SHELL_PROGRAM.to_string()); }
    let max = crate::wap::zip::MAX_TOTAL_SIZE as usize;
    let packages = files.iter().map(|f| format!("{APPS_DIR}\\{f}"))
        .filter_map(|path| Some((crate::loader::vfs_package::manifest_of(read(&path, max)?).ok()?, path))).map(|(m, path)| (path, m));
    crate::package_update::newest_of_each(packages).into_iter()
        .find(|(_, m)| m.bus.provides.iter().any(|p| p == name)).map(|(path, _)| path)
}

/// What the launcher may start.
#[derive(Debug, Default)]
pub struct Limits {
    /// Each provider started, whether it still runs.
    running: HashMap<String, Arc<AtomicBool>>,
    /// When the session's recent starts were.
    recent: VecDeque<Instant>,
}

/// What [`Limits::admit`] decided.
#[derive(Debug, PartialEq, Eq)]
pub enum Admit {
    /// Start it.
    Start,
    /// It runs already: the broker waits for it to own the name.
    Running,
    /// The session's starts are used up for now.
    Refused,
}

impl Limits {
    /// Whether `program` may start at `now`.
    pub fn admit(&mut self, program: &str, now: Instant) -> Admit {
        if self.running.get(program).is_some_and(|a| a.load(Ordering::SeqCst)) { return Admit::Running; }
        while self.recent.front().is_some_and(|&t| now.duration_since(t) >= START_WINDOW) { self.recent.pop_front(); }
        if self.recent.len() >= SESSION_STARTS { return Admit::Refused; }
        Admit::Start
    }

    /// `program` started at `now`; `alive` turns false when it ends.
    pub fn started(&mut self, program: &str, now: Instant, alive: Arc<AtomicBool>) {
        self.recent.push_back(now);
        self.running.insert(program.to_string(), alive);
    }
}

/// The launcher of session directory `session` on its end of the pair,
/// until the broker closes it; the process's exit code.
pub fn run(session: &Path, conn: Conn) -> i32 {
    let conn = Arc::new(conn);
    let mut drives = drive_c(crate::loader::vfs::DriveManager::default_drive_c_path());
    let Ok(exe) = std::env::current_exe() else { return 1 };
    let mut limits = Limits::default();
    loop {
        let packet = match conn.recv() {
            Ok(Some((p, None))) => p,
            Ok(Some((_, Some(_)))) => return 1,
            _ => return 0,
        };
        let Ok(LaunchMsg::Start { name }) = LaunchMsg::decode(&packet) else { return 1 };
        // Looked up at each request: packages come and go while it runs.
        let code = launch(&name, &mut drives, &exe, session, &mut limits, Some(&conn));
        if conn.send(&LaunchMsg::Result { name, code }.encode(), None).is_err() { return 0; }
    }
}

/// A drive manager with the user's drive C mounted (the session's), where
/// the Shell and the packages are installed.
fn drive_c(path: PathBuf) -> crate::loader::vfs::DriveManager {
    let mut drives = crate::loader::vfs::DriveManager::with_drive_c(path.clone());
    match crate::loader::vfs_hostdir::HostDirBackend::new(path) {
        Ok(backend) => drives.mount(2, Box::new(backend)),
        Err(e) => log::warn!("[bus] the launcher has no drive C: {e}"),
    }
    drives
}

/// Start the provider of `name`; the answer's code.
fn launch(name: &str, drives: &mut crate::loader::vfs::DriveManager, exe: &Path, session: &Path,
          limits: &mut Limits, broker: Option<&Arc<Conn>>) -> u32 {
    if !proto::valid_bus_name(name) { return proto::LAUNCH_NONE; }
    let files = if SHELL_SERVICES.contains(&name) { Vec::new() } else { package_files(drives) };
    let Some(program) = provider_in(&files, |p, max| drives.read_whole_file(p, max).ok(), name) else {
        // The service manager, or a service of C:\WARPINE\SERVICES that
        // provides the name, started by it (ADR-0186).
        return match service_provider(name, drives) {
            Some(service) => launch_manager(name, service, exe, session, limits, broker),
            None => proto::LAUNCH_NONE,
        };
    };
    let Some(host) = drives.resolve_to_host_path(&program).filter(|p| p.is_file()) else { return proto::LAUNCH_NONE };
    let now = Instant::now();
    match limits.admit(&program, now) {
        Admit::Running => return proto::LAUNCH_STARTED,
        Admit::Refused => {
            log::warn!("[bus] not starting {program} for {name}: too many starts");
            return proto::LAUNCH_LIMIT;
        }
        Admit::Start => {}
    }
    // Its end is told to the broker, which asks again while calls wait.
    let (to, ended) = (broker.cloned(), name.to_string());
    let on_end = move || if let Some(c) = to { let _ = c.send(&LaunchMsg::Result { name: ended, code: proto::LAUNCH_ENDED }.encode(), None); };
    match start(exe, &host, &program, session, on_end) {
        Some(alive) => {
            log::debug!("[bus] started {program} for {name}");
            limits.started(&program, now, alive);
            proto::LAUNCH_STARTED
        }
        None => proto::LAUNCH_FAILED,
    }
}

/// Whether the service manager provides `name` (ADR-0186): `Some(None)`
/// for its own name, `Some(Some(service))` for the service whose file's
/// `provides` lists it.
fn service_provider(name: &str, drives: &mut crate::loader::vfs::DriveManager) -> Option<Option<String>> {
    use crate::services::manager;
    if name == manager::SERVICES_NAME { return Some(None); }
    let services = manager::load_services(drives, &mut |m| log::warn!("[bus] {m}"));
    manager::provider_of(&services, name).map(|s| Some(s.name.clone()))
}

/// Start the service manager for `name` (with `--start service` when a
/// service provides it); the answer's code.
fn launch_manager(name: &str, service: Option<String>, exe: &Path, session: &Path, limits: &mut Limits,
                  broker: Option<&Arc<Conn>>) -> u32 {
    use crate::services::manager::{SERVICES_SWITCH, START_SWITCH};
    let key = format!("{SERVICES_SWITCH} {}", service.as_deref().unwrap_or(""));
    let now = Instant::now();
    match limits.admit(&key, now) {
        Admit::Running => return proto::LAUNCH_STARTED,
        Admit::Refused => return proto::LAUNCH_LIMIT,
        Admit::Start => {}
    }
    let (to, ended) = (broker.cloned(), name.to_string());
    let on_end = move || if let Some(c) = to { let _ = c.send(&LaunchMsg::Result { name: ended, code: proto::LAUNCH_ENDED }.encode(), None); };
    let mut args = vec![SERVICES_SWITCH.to_string(), crate::loader::npipe::services_dir(session).display().to_string()];
    if let Some(s) = service { args.extend([START_SWITCH.to_string(), s]); }
    match spawn(exe, &args, session, on_end) {
        Some(alive) => {
            limits.started(&key, now, alive);
            proto::LAUNCH_STARTED
        }
        None => proto::LAUNCH_FAILED,
    }
}

/// Start `warpine <host>` as the session's program `os2`; a flag that
/// turns false when it ends, and then `on_end` runs.
fn start(exe: &Path, host: &PathBuf, os2: &str, session: &Path, on_end: impl FnOnce() + Send + 'static) -> Option<Arc<AtomicBool>> {
    let mut cmd = session_command(exe, session);
    cmd.arg(crate::settings::start::END_OF_OPTIONS).arg(host).env(crate::loader::inherit::ARG0_ENV, crate::loader::inherit::escape(os2.as_bytes()));
    reaped(cmd, os2, on_end)
}

/// Start `warpine <args>` (the service manager); as [`start`].
fn spawn(exe: &Path, args: &[String], session: &Path, on_end: impl FnOnce() + Send + 'static) -> Option<Arc<AtomicBool>> {
    let mut cmd = session_command(exe, session);
    cmd.args(args);
    reaped(cmd, &args.join(" "), on_end)
}

/// `warpine` in the session's environment, without the variables a
/// parent passes its child, its standard handles the null device.
pub(crate) fn session_command(exe: &Path, session: &Path) -> std::process::Command {
    use std::process::Stdio;
    let mut cmd = std::process::Command::new(exe);
    for var in PROCESS_ENV { cmd.env_remove(var); }
    // A service has no screen.
    crate::text_screen::streams_for(&mut cmd);
    cmd.env(crate::loader::npipe::PIPE_DIR_ENV, session)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    cmd
}

/// Run `cmd`; a flag that turns false when it ends, and then `on_end` runs.
fn reaped(mut cmd: std::process::Command, what: &str, on_end: impl FnOnce() + Send + 'static) -> Option<Arc<AtomicBool>> {
    let mut child = cmd.spawn().map_err(|e| log::warn!("[bus] cannot start {what}: {e}")).ok()?;
    let alive = Arc::new(AtomicBool::new(true));
    let flag = alive.clone();
    std::thread::Builder::new().name("launch-reaper".into())
        .spawn(move || { let _ = child.wait(); flag.store(false, Ordering::SeqCst); on_end(); }).ok()?;
    Some(alive)
}

/// The end of the pair the starter passed (`LAUNCH_FD_ENV`): a socket,
/// from this process's parent, made close-on-exec so nothing this process
/// starts inherits it.
pub fn inherited_end() -> Option<Conn> {
    let text = std::env::var(LAUNCH_FD_ENV).ok()?;
    // SAFETY: getppid has no preconditions.
    let parent = unsafe { libc::getppid() } as u32;
    let fd = crate::loader::inherit::inherited_link_fd(&text, parent)?;
    // SAFETY: fstat writes one stat into `st`; fcntl sets a flag on it.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd, &mut st) } != 0 || st.st_mode & libc::S_IFMT != libc::S_IFSOCK { return None; }
    if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } != 0 { return None; }
    // SAFETY: the starter passed this descriptor to this process alone, a
    // socket checked above; nothing else here owns it.
    Some(Conn::from_fd(unsafe { std::os::fd::FromRawFd::from_raw_fd(fd) }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A provider that runs is not started again; the session's starts
    /// are limited in any window, and free again after it.
    #[test]
    fn the_launchers_limits_hold() {
        let mut l = Limits::default();
        let t = Instant::now();
        assert_eq!(l.admit("C:\\A.WAP", t), Admit::Start);
        let a = Arc::new(AtomicBool::new(true));
        l.started("C:\\A.WAP", t, a.clone());
        assert_eq!(l.admit("C:\\A.WAP", t), Admit::Running, "it still runs");
        a.store(false, Ordering::SeqCst);
        assert_eq!(l.admit("C:\\A.WAP", t), Admit::Start, "it ended");
        for p in ["B", "C", "D"] { l.started(p, t, Arc::new(AtomicBool::new(false))); }
        assert_eq!(l.admit("E", t + Duration::from_secs(1)), Admit::Refused, "four starts in the window");
        assert_eq!(l.admit("E", t + START_WINDOW), Admit::Start, "the window passed");
    }

    /// The Shell's services are the Shell's; a package provides what its
    /// manifest lists; nothing else is provided.
    #[test]
    fn providers_are_found_by_name() {
        let none = |_: &str, _: usize| None;
        assert_eq!(provider_in(&[], none, "org.warpine.Notifications").as_deref(), Some(crate::loader::pmwp_objects::SHELL_PROGRAM));
        let dir = tempfile::tempdir().unwrap();
        let mut drives = drive_c(dir.path().to_path_buf());
        assert!(package_files(&mut drives).is_empty(), "no APPS folder");
        std::fs::create_dir_all(dir.path().join("WARPINE/APPS")).unwrap();
        std::fs::write(dir.path().join("WARPINE/APPS/JUNK.WAP"), b"not a package").unwrap();
        std::fs::write(dir.path().join("WARPINE/APPS/README.TXT"), b"x").unwrap();
        let files = package_files(&mut drives);
        assert_eq!(files, ["JUNK.WAP"], "packages only, through the drive");
        assert_eq!(provider_in(&files, |p, max| drives.read_whole_file(p, max).ok(), "org.example.calc"), None);
        // Of two versions the newer one's: the older does not start (ADR-0232).
        for (file, version) in [("A.WAP", "1.9"), ("B.WAP", "1.10")] {
            let manifest = format!("[package]\nformat = \"2\"\nid = \"org.example.calc\"\nname = \"N\"\nversion = \"{version}\"\nprogram = \"P.EXE\"\n[bus]\nown = [\"org.example.calc\"]\nprovides = [\"org.example.calc\"]\n");
            crate::wap::manifest::parse(&manifest).unwrap();
            let files = vec![("WAP.TOML".to_string(), manifest.into_bytes()), ("P.EXE".to_string(), b"LX".to_vec())];
            std::fs::write(dir.path().join("WARPINE/APPS").join(file), crate::wap::zip::write(&files).unwrap()).unwrap();
        }
        let files = package_files(&mut drives);
        assert_eq!(provider_in(&files, |p, max| drives.read_whole_file(p, max).ok(), "org.example.calc").as_deref(), Some("C:\\WARPINE\\APPS\\B.WAP"));
        assert!(is_package_file("calc.wap") && !is_package_file(".wap") && !is_package_file("calc.exe"));
    }

    /// A start for a malformed name or one nothing provides starts nothing.
    #[test]
    fn nothing_is_started_for_a_name_nobody_provides() {
        let dir = tempfile::tempdir().unwrap();
        let mut drives = drive_c(dir.path().to_path_buf());
        assert!(drives.resolve_to_host_path("C:\\").is_some(), "drive C mounted");
        let mut l = Limits::default();
        let exe = PathBuf::from("/nonexistent");
        assert_eq!(launch("not a name", &mut drives, &exe, dir.path(), &mut l, None), proto::LAUNCH_NONE);
        assert_eq!(launch("org.example.calc", &mut drives, &exe, dir.path(), &mut l, None), proto::LAUNCH_NONE);
        // The Shell, not installed on this drive C.
        assert_eq!(launch("org.warpine.Shell", &mut drives, &exe, dir.path(), &mut l, None), proto::LAUNCH_NONE);
        assert!(l.recent.is_empty());
    }
}
