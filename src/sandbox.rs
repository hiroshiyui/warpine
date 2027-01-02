// SPDX-License-Identifier: GPL-3.0-or-later
//! The process confines its own file access with Landlock (ADR-0111): a
//! second wall behind Warpine's own checks (ADR-0066), should a guest ever
//! escape into Warpine's process.
//!
//! Every Warpine process (programs, CMD.EXE, the desktop server) calls
//! [`confine`] before guest code runs. From then on the kernel lets it
//! reach only:
//! - **read and write:** the drives' host directories (read only for a
//!   read-only drive), the session's own directories ([`Session`]), the
//!   devices its kind of process needs, the crash-dump directory,
//!   and the files a GUI script or `WARPINE_DESKTOP_LOG` names;
//! - **connect to:** the sockets of its session, and those of the desktop
//!   its kind of process needs (Landlock ABI 9; before it, any socket it
//!   can name);
//! - **read:** the system's files (`/usr`, `/etc`, `/sys`, `/proc`,
//!   `/run`), the program's own directory (its DLLs), and the few files
//!   in the home directory the display and sound need;
//! - **execute:** Warpine's own binary (it starts its children and the
//!   desktop server) and the shared libraries.
//!
//! Everything else in the home directory is out of reach. Landlock is
//! inherited: the processes a confined one starts are confined too.
//!
//! **A package's process** (ADR-0165 step 6) gets less (review finding
//! 9, 12): of `/dev` only the devices a program needs ([`PACKAGE_DEVICES`];
//! sound's with the `sound` grant, the GPU's for a display of its own),
//! of `/run` only the resolver's file, and the X authority file, cursor
//! themes and PulseAudio's cookie only with the grant that uses them.
//!
//! **Which servers start outside it:** a process inherits the rules of the
//! one that starts it. The package starter, which no sandbox holds, starts
//! the desktop server and the graphics processes, so a program needs neither
//! the display's sockets nor the GPU. Where the host switched the starter
//! off it starts them, and
//! the message bus whose launcher starts programs, itself
//! (`package_starter::starts_servers_itself`): it then has what they need, the runtime
//! directory among it, in which they make the directories of later sessions.
//!
//! `WARPINE_SANDBOX=off` leaves the process unconfined; a kernel without
//! Landlock leaves it unconfined with a warning.

use landlock::{
    ABI, Access, AccessFs, BitFlags, CompatLevel, Compatible, PathBeneath, PathFd, Ruleset, RulesetAttr,
    RulesetCreatedAttr, RulesetStatus,
};
use std::path::{Path, PathBuf};

/// The environment variable that turns the sandbox off (`off`).
pub const SANDBOX_ENV: &str = "WARPINE_SANDBOX";

/// `warpine --sandbox-check <path>`: confine as a program with no drives
/// would, then say whether `path` can still be read.
pub const CHECK_SWITCH: &str = "--sandbox-check";

/// The Landlock ABI the policy is written for; older kernels apply what
/// they know of it (best effort).
const POLICY_ABI: ABI = ABI::V5;
/// The ABI that holds a process to the Unix sockets it may connect to. It is
/// asked for only where the kernel has it ([`landlock_abi`]).
pub const CONNECT_ABI: i64 = 9;

/// System directories read, never written.
const SYSTEM_READ: &[&str] = &["/usr", "/etc", "/sys", "/proc", "/run", "/var/lib/dbus", "/bin", "/sbin"];
/// What a package's process reads of the system: [`SYSTEM_READ`] but
/// `/run`, which holds the host's other services (the system bus, agents,
/// other users' runtime directories); the resolver's file is added where
/// `/etc/resolv.conf` leads into it ([`resolver_file`]).
const PACKAGE_SYSTEM_READ: &[&str] = &["/usr", "/etc", "/sys", "/proc", "/var/lib/dbus", "/bin", "/sbin"];
/// The devices a package's process reads and writes, in place of all of
/// `/dev`: KVM (it and the programs it starts run on it), the data
/// devices and its controlling terminal.
pub const PACKAGE_DEVICES: &[&str] = &["/dev/kvm", "/dev/null", "/dev/zero", "/dev/full", "/dev/random", "/dev/urandom", "/dev/tty"];
/// With the `sound` grant: ALSA's devices and the shared memory sound
/// servers' clients use.
const SOUND_DEVICES: &[&str] = &["/dev/snd", "/dev/shm"];
/// For a display of its own (`WARPINE_DESKTOP=local`): the GPU and shared
/// memory; NVIDIA's own driver's device files are added by
/// [`nvidia_display_devices`].
const DISPLAY_DEVICES: &[&str] = &["/dev/dri", "/dev/shm"];

/// NVIDIA's own driver draws through device files of its own beside
/// `/dev/dri`: its control file, its mode-setting file and one per GPU
/// (`nvidia0` …), here those that are there: looked for by name, as a process
/// in another's sandbox cannot list `/dev`. Without them its GL fails inside a package's namespaces
/// and the window stays blank (found by `ci/check_desktop.sh`'s
/// `pkg-local`, 2026-12-11). Its compute files (`nvidia-uvm*`) are left
/// out: drawing does not use them.
fn nvidia_display_devices(exists: &dyn Fn(&Path) -> bool) -> Vec<PathBuf> {
    ["nvidiactl".to_string(), "nvidia-modeset".into()].into_iter().chain((0..MAX_NVIDIA_CARDS).map(|n| format!("nvidia{n}")))
        .map(|n| Path::new("/dev").join(n)).filter(|d| exists(d)).collect()
}

/// The most of NVIDIA's cards its driver has files for.
const MAX_NVIDIA_CARDS: u32 = 32;

/// Library directories, from which the dynamic loader maps and runs code
/// (the interpreter of Warpine's own binary when it starts its children).
const LIBRARIES: &[&str] = &["/lib", "/lib32", "/lib64", "/libx32", "/usr/lib", "/usr/lib32", "/usr/lib64",
                             "/usr/libexec"];
/// Files and directories under the home directory the display and sound
/// read: the X authority file, cursor themes, PulseAudio's cookie.
/// What the display reads of it.
const HOME_READ_DISPLAY: &[&str] = &[".Xauthority", ".icons", ".local/share/icons"];
/// What sound reads of it.
const HOME_READ_SOUND: &[&str] = &[".config/pulse"];

/// The file `/etc/resolv.conf` leads to when that is under `/run`
/// (systemd-resolved's, NetworkManager's), which a package's process,
/// without `/run`, still reads for its names.
fn resolver_file() -> Option<PathBuf> {
    std::fs::canonicalize("/etc/resolv.conf").ok().filter(|f| f.starts_with("/run"))
}

/// The devices beside a program's own that the desktop server opens: none
/// of KVM's, as it runs no guest.
const SERVER_DEVICES: &[&str] = &["/dev/null", "/dev/zero", "/dev/full", "/dev/random", "/dev/urandom"];

/// The sockets by which the C library finds a host's address, where the host
/// has such services. They answer questions, and do nothing else for a caller.
const RESOLVER_SOCKETS: &[&str] = &["/run/systemd/resolve", "/run/nscd", "/run/avahi-daemon"];

/// The directories of the session a process is in.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Session {
    /// Read and written, its sockets connected to. They exist before the
    /// process is confined: a rule is for the directory itself, not for one
    /// made later under its name.
    pub own: Vec<PathBuf>,
    /// Only connected to: a package's process makes nothing there.
    pub connect: Vec<PathBuf>,
}

/// What a process may reach.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Policy {
    /// A package's: its processes may not connect to abstract Unix sockets
    /// bound outside its Landlock domain (Landlock ABI 6; the bus's
    /// address, ADR-0167 amendment).
    pub scoped: bool,
    pub read_write: Vec<PathBuf>,
    pub read: Vec<PathBuf>,
    pub execute: Vec<PathBuf>,
    /// Unix sockets, or directories of them, it may connect to.
    pub connect: Vec<PathBuf>,
    /// Directories in which it may remove empty ones: the runtime
    /// directory, where the last process of a session removes the session's.
    pub tidy: Vec<PathBuf>,
}

/// What [`confine`] did.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Landlock enforces the policy (fully, or what the kernel knows of it).
    Confined { fully: bool },
    /// `WARPINE_SANDBOX=off`.
    Disabled,
    /// The kernel has no Landlock.
    Unsupported,
}

/// Whether the environment turns the sandbox off.
pub fn disabled_by(value: Option<&std::ffi::OsStr>) -> bool {
    value.is_some_and(|v| v.eq_ignore_ascii_case("off") || v == "0" || v.eq_ignore_ascii_case("no"))
}

/// The GPU drivers' switches that turn their shader disk caches off
/// (NVIDIA's, Mesa's). The caches live in the home directory, which the
/// sandbox keeps out of reach on purpose (ADR-0111 addendum): a cache other
/// GL programs load is no place an escaped guest should write. With the
/// caches off the drivers stop trying, and compile shaders at each start.
pub const SHADER_CACHES_OFF: &[(&str, &str)] = &[("__GL_SHADER_DISK_CACHE", "0"), ("MESA_SHADER_CACHE_DISABLE", "true")];

/// The [`SHADER_CACHES_OFF`] switches the environment (`get`) lacks, when
/// the sandbox is on (`sandbox`: `WARPINE_SANDBOX`'s value); a switch the
/// user set is left as it is.
pub fn missing_shader_switches(sandbox: Option<&std::ffi::OsStr>, get: &dyn Fn(&str) -> bool)
    -> Vec<(&'static str, &'static str)> {
    if disabled_by(sandbox) { return Vec::new(); }
    SHADER_CACHES_OFF.iter().copied().filter(|&(name, _)| !get(name)).collect()
}

/// A drive's host directory, and whether the drive is read-only.
pub type Drive = (PathBuf, bool);

/// The host file a process runs, which it may read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Program<'a> {
    /// An executable: it and its directory (the DLLs beside it).
    Exe(&'a Path),
    /// An executable started with a permissions file (ADR-0211 decision
    /// 6): as `Exe`, its drives being its grants alone, and Warpine's
    /// state (the packages' keys and grants) kept from it as from a
    /// package.
    Confined(&'a Path),
    /// A package (ADR-0165): only its file. The process reads it, and so
    /// do the programs it starts from the package, which keep its rules.
    Package(&'a Path),
    /// The session's desktop server: the display, the GPU, sound, and the
    /// user's message bus for notifications and input methods.
    DesktopServer,
    /// The session's message bus: its session and the system's files.
    BusServer,
}

/// The runtime directory, which holds the session's directories:
/// `$XDG_RUNTIME_DIR`, else the temporary directory.
pub fn runtime_dir(env: &dyn Fn(&str) -> Option<PathBuf>) -> PathBuf {
    env("XDG_RUNTIME_DIR").unwrap_or_else(std::env::temp_dir)
}

/// The policy for a process with `drives`, running `program` (None: the
/// desktop server, CMD.EXE).
/// The directory a test aid's file `path` is made in, to be writable:
/// an absolute one other than the root (a relative path or one in `/`
/// would open the working directory or every path).
fn aid_dir(path: &Path) -> Option<PathBuf> {
    path.parent().filter(|d| d.is_absolute() && d.parent().is_some()).map(Path::to_path_buf)
}

/// Whether host folder `outer` holds `inner`, by any of their names. The
/// crash reports' folder holds drive C with `XDG_STATE_HOME` and
/// `XDG_DATA_HOME` set to one directory: what may reach only its
/// grants would then reach the whole drive by it, so its reports go to its
/// error output alone.
fn holds(outer: &Path, inner: &Path) -> bool {
    use crate::loader::vfs::canonical_as_far_as_exists as real;
    inner.starts_with(outer) || real(inner).starts_with(real(outer))
}

pub fn policy(drives: &[Drive], session: &Session, program: Option<Program>, env: &dyn Fn(&str) -> Option<PathBuf>) -> Policy {
    policy_with(drives, session, program, crate::package_starter::starts_servers_itself(), env)
}

/// The policy of a program of `session` without drives (`--sandbox-check`,
/// `--gpu-check`), which `starts_servers` itself or has the session's starter
/// do it.
pub fn bare_policy(session: &Session, starts_servers: bool, env: &dyn Fn(&str) -> Option<PathBuf>) -> Policy {
    policy_with(&[], session, None, starts_servers, env)
}

/// [`policy`] for a process that `starts_servers` itself, or does not.
fn policy_with(drives: &[Drive], session: &Session, program: Option<Program>, starts_servers: bool,
               env: &dyn Fn(&str) -> Option<PathBuf>) -> Policy {
    let mut p = Policy::default();
    p.read_write.extend(session.own.iter().cloned());
    p.connect.extend(session.own.iter().chain(&session.connect).cloned());
    for (dir, read_only) in drives {
        if *read_only { p.read.push(dir.clone()) } else { p.read_write.push(dir.clone()) }
    }
    let package = matches!(program, Some(Program::Package(_)));
    let server = matches!(program, Some(Program::DesktopServer | Program::BusServer));
    p.scoped = package;
    // A session directory given to a package by its anchor is among the
    // drives `run_package` passes; the runtime directory itself is nobody's
    // (ADR-0111 addendum 2027-01-02).
    if !package { p.tidy.push(runtime_dir(env)); }
    let starts_servers = starts_servers && !package && !server;
    if starts_servers {
        p.read_write.push(runtime_dir(env));
        p.connect.push(runtime_dir(env));
    }
    // A package's grants, as its process set them before it is confined:
    // sound unless kept from it, a display of its own with
    // `WARPINE_DESKTOP=local`.
    let sound = program != Some(Program::BusServer)
        && !crate::loader::inherit::sound_kept() && env(crate::loader::inherit::NO_SOUND_ENV).is_none_or(|v| v.as_os_str() == "0");
    let local = env(crate::desktop::client::DESKTOP_ENV).is_some_and(|v| v == Path::new("local"));
    // What starts a server has what that needs: its rules are inherited.
    let display = match program {
        Some(Program::DesktopServer) => true,
        Some(Program::BusServer) => false,
        Some(Program::Package(_)) => local,
        _ => local || starts_servers,
    };
    let mut devices = if server { SERVER_DEVICES.to_vec() } else { PACKAGE_DEVICES.to_vec() };
    if sound { devices.extend(SOUND_DEVICES); }
    if display { devices.extend(DISPLAY_DEVICES); }
    devices.sort_unstable();
    devices.dedup();
    p.read_write.extend(devices.into_iter().map(PathBuf::from));
    if display {
        p.read_write.extend(nvidia_display_devices(&|d| d.exists()));
        // Its graphics processes' Vulkan opens these too.
        if !package { p.read_write.extend(NVIDIA_COMPUTE.iter().map(PathBuf::from)); }
    }
    let text = |name: &str| env(name).and_then(|v| v.into_os_string().into_string().ok());
    let runtime = runtime_dir(env);
    p.connect.extend(crate::namespace::desktop_sockets(Some(&runtime), sound, display, &text));
    if display && !package { p.connect.extend(crate::hostbus::socket_files(text(crate::hostbus::ADDRESS_ENV).as_deref())); }
    if !server { p.connect.extend(RESOLVER_SOCKETS.iter().map(PathBuf::from)); }
    let crash = crate::loader::crash_dump::crash_dir();
    // Nor for a program confined to its permissions file's grants.
    if !matches!(program, Some(Program::Package(_) | Program::Confined(_))) || !holds(&crash, &crate::loader::vfs::DriveManager::default_drive_c_path()) { p.read_write.push(crash); }
    // The keys packages were first signed with (ADR-0165 addendum): a
    // package's process, and so everything it starts, can check one but
    // not change one; another process records the key of a package it
    // starts for the first time.
    if let Some(keys) = crate::loader::vfs_package::package_keys_dir() {
        if matches!(program, Some(Program::Package(_) | Program::Confined(_))) { p.read.push(keys) } else { p.read_write.push(keys) }
    }
    // What users granted packages through the file portal (ADR-0211
    // decision 3): the Workplace Shell records it there and a package's
    // first process, outside its namespaces, reads it; a package's own
    // process never reaches it.
    if !matches!(program, Some(Program::Package(_) | Program::Confined(_)))
        && let Some(grants) = crate::permission_store::dir_beside(&crate::loader::crash_dump::crash_dir()) {
        p.read_write.push(grants);
    }
    // Test and automation aids: the desktop server's log, a GUI script's
    // dumps (their directories, where the files are made; never the root,
    // which would open every path: code review 2026-12-09).
    if let Some(log) = env(crate::desktop::client::DESKTOP_LOG_ENV) {
        p.read_write.extend(aid_dir(&log));
    }
    // The desktop's host-pixel dump (HiDPI, ADR-0159): a package's process
    // never writes it (it cannot start the desktop server, and runs no
    // desktop of its own in tests), so it is not widened for one.
    if !package && let Some(dump) = env(crate::gui::sdl_renderer::HOST_DUMP_ENV) {
        p.read_write.extend(aid_dir(&dump));
    }
    // The input method engine a desktop starts with (ADR-0215): the desktop
    // server's launcher runs it, and has no more than the program that
    // started that server. A package starts none.
    if !package && let Some(engine) = env(crate::input::client::ENGINE_ENV) {
        p.read.extend(aid_dir(&engine));
    }
    // Captured sound (round eight C10): the directory itself, as its files
    // are made there; never the root, nor for a package's process.
    if !package && let Some(dir) = env(crate::gui::audio_capture::CAPTURE_ENV)
        && dir.is_absolute() && dir.parent().is_some() {
        p.read_write.push(dir);
    }
    if let Some(script) = env(crate::gui::gui_script::SCRIPT_ENV) {
        p.read.push(script.clone());
        if let Ok(text) = std::fs::read_to_string(&script)
            && let Ok(steps) = crate::gui::gui_script::parse(&text) {
            for step in steps {
                if let crate::gui::gui_script::Action::Dump(path, _) = step.action {
                    p.read_write.extend(aid_dir(&path));
                }
            }
        }
    }
    if package {
        p.read.extend(PACKAGE_SYSTEM_READ.iter().map(PathBuf::from));
        p.read.extend(resolver_file());
    } else {
        // `/run` whole, where some desktops keep the key to the X server,
        // only for who draws.
        p.read.extend(SYSTEM_READ.iter().filter(|d| display || **d != "/run").map(PathBuf::from));
        if !display {
            p.read.extend(RESOLVER_SOCKETS.iter().map(PathBuf::from));
            p.read.extend(resolver_file());
        }
    }
    let mut home_read: Vec<&str> = Vec::new();
    if display { home_read.extend(HOME_READ_DISPLAY); }
    if sound { home_read.extend(HOME_READ_SOUND); }
    if let Some(home) = env("HOME") {
        p.read.extend(home_read.iter().map(|f| home.join(f)));
    }
    // The host's font directories (ADR-0205), read only. A package's
    // process gets the system's alone (under `/usr`, read already): the
    // user's own fonts stay out of its namespace.
    if !package {
        p.read.extend(crate::gui::host_fonts::directories(&|n| env(n).map(PathBuf::into_os_string)));
    }
    if display { p.read.extend(env("XAUTHORITY")); }
    match program {
        Some(Program::Exe(program) | Program::Confined(program)) => {
            p.read.extend(program.parent().map(|d| if d.as_os_str().is_empty() { PathBuf::from(".") } else { d.to_path_buf() }));
            p.read.push(program.to_path_buf());
        }
        Some(Program::Package(package)) => p.read.push(package.to_path_buf()),
        Some(Program::DesktopServer | Program::BusServer) | None => {}
    }
    p.execute.extend(LIBRARIES.iter().map(PathBuf::from));
    p.execute.extend(std::env::current_exe().ok());
    p
}

/// The Landlock ABI this kernel offers (0: none), from
/// `landlock_create_ruleset(NULL, 0, LANDLOCK_CREATE_RULESET_VERSION)`.
pub fn landlock_abi() -> i64 {
    // SAFETY: the version query reads no memory (a NULL attribute, size 0).
    let v = unsafe { libc::syscall(libc::SYS_landlock_create_ruleset, std::ptr::null::<libc::c_void>(), 0usize, 1u32) };
    v.max(0)
}

/// The Landlock ABI that scopes abstract Unix sockets.
pub const SCOPE_ABI: i64 = 6;

/// Confine this process to `policy`, unless `WARPINE_SANDBOX=off`. Paths
/// that do not exist are left out (the crash directory is made first).
pub fn confine(policy: &Policy) -> Result<Outcome, String> {
    if disabled_by(std::env::var_os(SANDBOX_ENV).as_deref()) {
        return Ok(Outcome::Disabled);
    }
    let _ = std::fs::create_dir_all(crate::loader::crash_dump::crash_dir());
    if let Some(keys) = crate::loader::vfs_package::package_keys_dir() { let _ = std::fs::create_dir_all(keys); }
    if let Some(grants) = crate::permission_store::dir_beside(&crate::loader::crash_dump::crash_dir()) {
        let _ = crate::permission_store::make_dir(&grants);
    }
    let all = AccessFs::from_all(POLICY_ABI);
    // Sockets only where the kernel knows the right, so that what an older
    // one enforces still counts as the whole policy.
    let connects = landlock_abi() >= CONNECT_ABI;
    let connect = BitFlags::from(AccessFs::ResolveUnix);
    let read = AccessFs::ReadFile | AccessFs::ReadDir;
    let execute = read | AccessFs::Execute;
    // A rule for a single file takes only the rights that apply to files.
    let rules = |paths: &[PathBuf], access: BitFlags<AccessFs>| {
        paths.iter().filter_map(|p| {
            let rights = if p.is_dir() { access } else { access & (AccessFs::from_file(POLICY_ABI) | AccessFs::ResolveUnix) };
            PathFd::new(p).ok().map(|fd| (fd, rights))
        })
        .map(|(fd, rights)| Ok::<_, landlock::RulesetError>(PathBeneath::new(fd, rights)))
        .collect::<Vec<_>>()
    };
    let handled = Ruleset::default()
        .set_compatibility(CompatLevel::BestEffort)
        .handle_access(if connects { all | connect } else { all }).map_err(|e| e.to_string())?;
    // A package's processes reach no abstract socket outside their domain
    // (ADR-0167 amendment) and signal no process outside it (ADR-0169,
    // decision 5): its own threads and the processes it starts stay in
    // reach, other programs of the session do not. On a kernel before ABI
    // 6 both are left out, and `run_package` keeps a package off the bus
    // there (`landlock_abi`).
    let handled = if policy.scoped {
        handled.scope(landlock::Scope::AbstractUnixSocket).and_then(|h| h.scope(landlock::Scope::Signal)).map_err(|e| e.to_string())?
    } else { handled };
    let status = handled
        .create().map_err(|e| e.to_string())?
        .add_rules(rules(&policy.read_write, all)).map_err(|e| e.to_string())?
        .add_rules(rules(&policy.read, read)).map_err(|e| e.to_string())?
        .add_rules(rules(&policy.execute, execute)).map_err(|e| e.to_string())?
        .add_rules(rules(&policy.tidy, AccessFs::RemoveDir.into())).map_err(|e| e.to_string())?
        .add_rules(rules(if connects { &policy.connect } else { &[] }, connect)).map_err(|e| e.to_string())?
        .restrict_self().map_err(|e| e.to_string())?;
    Ok(match status.ruleset {
        RulesetStatus::FullyEnforced => Outcome::Confined { fully: true },
        RulesetStatus::PartiallyEnforced => Outcome::Confined { fully: false },
        RulesetStatus::NotEnforced => Outcome::Unsupported,
    })
}

/// [`policy`] and [`confine`] for this process, then the system-call
/// filter for `role` (ADR-0124), reporting what happened: a failure or a
/// kernel without Landlock is a warning, not an error.
pub fn confine_process(drives: &[Drive], session: &Session, program: Option<Program>, role: crate::syscall_filter::Role) {
    let env = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    match confine(&policy(drives, session, program, &env)) {
        Ok(Outcome::Confined { fully }) => log::debug!("sandbox: Landlock confines this process{}",
                                                       if fully { "" } else { " (partly: an older kernel)" }),
        Ok(Outcome::Disabled) => {
            log::debug!("sandbox: off ({SANDBOX_ENV})");
            return;
        }
        Ok(Outcome::Unsupported) => log::warn!("sandbox: this kernel has no Landlock; the process runs unconfined"),
        Err(e) => log::warn!("sandbox: Landlock failed ({e}); the process runs unconfined"),
    }
    filter_syscalls(role);
}

/// The policy that grants nothing.
pub fn links_only() -> Policy { Policy { scoped: true, ..Policy::default() } }

/// Leave this process only the descriptors it holds, and filter its system
/// calls as `role`, reporting as [`confine_process`] does: no file, no
/// abstract socket and no other process is within its reach (the input
/// service, ADR-0215).
pub fn confine_to_links(role: crate::syscall_filter::Role) {
    match confine(&links_only()) {
        Ok(Outcome::Confined { .. }) => {}
        Ok(Outcome::Disabled) => return,
        Ok(Outcome::Unsupported) => log::warn!("sandbox: this kernel has no Landlock; the process runs unconfined"),
        Err(e) => log::warn!("sandbox: Landlock failed ({e}); the process runs unconfined"),
    }
    filter_syscalls(role);
}

/// The devices of the graphics process beside the GPU's: what a driver's
/// libraries read and share memory by.
const GPU_DEVICES: &[&str] = &["/dev/dri", "/dev/shm", "/dev/null", "/dev/zero", "/dev/random", "/dev/urandom"];

/// NVIDIA's compute files, which its Vulkan opens as well.
const NVIDIA_COMPUTE: &[&str] = &["/dev/nvidia-uvm", "/dev/nvidia-uvm-tools"];

/// The graphics process's policy (ADR-0217): the GPU's devices and the
/// system's files, its drivers among them. No drive, nothing of the home
/// directory, no other device, no socket and nothing of `/run`.
pub fn gpu_policy() -> Policy {
    let paths = |list: &[&str]| list.iter().map(PathBuf::from).collect::<Vec<_>>();
    let mut read_write = paths(GPU_DEVICES);
    read_write.extend(nvidia_display_devices(&|d| d.exists()));
    read_write.extend(paths(NVIDIA_COMPUTE));
    Policy { scoped: true, read_write, read: paths(PACKAGE_SYSTEM_READ), execute: paths(LIBRARIES), ..Policy::default() }
}

/// Confine the graphics process to [`gpu_policy`], its role's system calls
/// and no network, reporting as [`confine_process`] does.
pub fn confine_gpu() {
    match confine(&gpu_policy()) {
        Ok(Outcome::Confined { .. }) => {}
        Ok(Outcome::Disabled) => return,
        Ok(Outcome::Unsupported) => log::warn!("sandbox: this kernel has no Landlock; the process runs unconfined"),
        Err(e) => log::warn!("sandbox: Landlock failed ({e}); the process runs unconfined"),
    }
    filter_syscalls(crate::syscall_filter::Role::Gpu);
    filter_network(crate::syscall_filter::Network::None);
}

/// Narrow a package's network (ADR-0165, step 6) on top of the role's
/// filter, unless `WARPINE_SANDBOX=off`; a failure is a warning.
pub fn filter_network(network: crate::syscall_filter::Network) {
    if disabled_by(std::env::var_os(SANDBOX_ENV).as_deref()) {
        return;
    }
    match crate::syscall_filter::apply_network(network) {
        Ok(outcome) => log::debug!("sandbox: network {network:?}: {outcome:?}"),
        Err(e) => log::warn!("sandbox: the network filter failed ({e}); the network is not narrowed"),
    }
}

/// Install the system-call filter for `role` (ADR-0124), unless
/// `WARPINE_SANDBOX=off`; a failure is a warning.
pub fn filter_syscalls(role: crate::syscall_filter::Role) {
    if disabled_by(std::env::var_os(SANDBOX_ENV).as_deref()) {
        return;
    }
    match crate::syscall_filter::apply(role) {
        Ok(outcome) => log::debug!("sandbox: system-call filter for {role:?}: {outcome:?}"),
        Err(e) => log::warn!("sandbox: the system-call filter failed ({e}); system calls are not filtered"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [`super::policy`] of a program whose servers the starter starts, in no
    /// session.
    fn policy(drives: &[Drive], program: Option<Program>, env: &dyn Fn(&str) -> Option<PathBuf>) -> Policy {
        policy_with(drives, &Session::default(), program, false, env)
    }

    /// The shader-cache switches are added only when the sandbox is on, and
    /// one the user set stays as it is (ADR-0111 addendum).
    #[test]
    fn shader_cache_switches_are_added_only_when_confined() {
        use std::ffi::OsStr;
        let none = |_: &str| false;
        assert_eq!(missing_shader_switches(None, &none), SHADER_CACHES_OFF.to_vec());
        assert!(missing_shader_switches(Some(OsStr::new("off")), &none).is_empty(), "unconfined: the caches stay");
        let nvidia_set = |n: &str| n == "__GL_SHADER_DISK_CACHE";
        assert_eq!(missing_shader_switches(None, &nvidia_set), vec![("MESA_SHADER_CACHE_DISABLE", "true")]);
    }

    /// The graphics process reaches the GPU, and no KVM, drive, sound or home.
    #[test]
    fn the_gpu_policy_is_the_gpu_alone() {
        let p = gpu_policy();
        for there in ["/dev/dri", "/dev/nvidia-uvm"] { assert!(p.read_write.contains(&PathBuf::from(there)), "{there}"); }
        for kept in ["/dev", "/dev/kvm", "/dev/snd", "/run", "/run/user/1000", "/home"] {
            assert!(!p.read_write.iter().chain(&p.read).any(|g| g == Path::new(kept)), "{kept}");
        }
        assert!(p.scoped);
    }

    #[test]
    fn off_and_its_spellings_turn_it_off() {
        use std::ffi::OsStr;
        for v in ["off", "OFF", "0", "no"] {
            assert!(disabled_by(Some(OsStr::new(v))), "{v}");
        }
        for v in ["on", "1", ""] {
            assert!(!disabled_by(Some(OsStr::new(v))), "{v}");
        }
        assert!(!disabled_by(None), "on by default");
    }

    #[test]
    fn the_policy_grants_the_drives_and_the_session_and_reads_the_rest() {
        let env = |name: &str| match name {
            "XDG_RUNTIME_DIR" => Some(PathBuf::from("/run/user/1000")),
            "HOME" => Some(PathBuf::from("/home/u")),
            _ => None,
        };
        let p = policy(&[(PathBuf::from("/home/u/.local/share/warpine/drive_c"), false),
                         (PathBuf::from("/mnt/cd"), true)],
                       Some(Program::Exe(Path::new("/home/u/apps/prog.exe"))), &env);
        for rw in ["/home/u/.local/share/warpine/drive_c", "/dev/kvm", "/dev/snd"] {
            assert!(p.read_write.contains(&PathBuf::from(rw)), "{rw} read-write");
        }
        for not in ["/run/user/1000", "/dev", "/dev/dri", "/dev/uinput"] {
            assert!(!p.read_write.contains(&PathBuf::from(not)), "{not}");
        }
        assert!(p.read.contains(&PathBuf::from("/mnt/cd")) && !p.read_write.contains(&PathBuf::from("/mnt/cd")),
                "a read-only drive is read only");
        assert!(p.read.contains(&PathBuf::from("/home/u/apps")), "the program's directory, for its DLLs");
        for key in ["/home/u/.Xauthority", "/run"] { assert!(!p.read.contains(&PathBuf::from(key)), "{key}: the X server's key"); }
        for fonts in ["/home/u/.local/share/fonts", "/home/u/.fonts"] {
            assert!(p.read.contains(&PathBuf::from(fonts)) && !p.read_write.contains(&PathBuf::from(fonts)),
                    "{fonts}: the user's fonts read only (ADR-0205)");
        }
        let package = policy(&[], Some(Program::Package(Path::new("/home/u/x.wap"))), &env);
        assert!(!package.read.iter().any(|d| d.ends_with(".fonts") || d.ends_with("share/fonts") && d.starts_with("/home")),
                "a package gets the system's fonts alone");
        assert!(!p.read.iter().chain(&p.read_write).any(|d| d == Path::new("/home/u")),
                "never the whole home directory");
        assert!(p.execute.contains(&PathBuf::from("/usr/lib")));
        assert!(!p.execute.iter().any(|d| d == Path::new("/usr/bin")), "no other program to run");
    }

    /// The sockets each kind of process connects to, and who has the
    /// display's: the desktop server, and a program only when it starts that
    /// server itself or has a desktop of its own.
    #[test]
    fn each_kind_of_process_connects_to_its_own_sockets() {
        let run = tempfile::tempdir().unwrap();
        let at = |n: &str| run.path().join(n);
        std::fs::create_dir(at("pulse")).unwrap();
        for n in ["pulse/native", "wayland-0", "bus", "other"] { std::fs::write(at(n), "").unwrap(); }
        let base = |name: &str| match name {
            "XDG_RUNTIME_DIR" => Some(run.path().to_path_buf()),
            "DBUS_SESSION_BUS_ADDRESS" => Some(PathBuf::from(format!("unix:path={},guid=1", at("bus").display()))),
            _ => None,
        };
        let local = |name: &str| if name == crate::desktop::client::DESKTOP_ENV { Some(PathBuf::from("local")) } else { base(name) };
        let session = Session { own: vec![at("s"), at("s-services")], connect: Vec::new() };
        let inside = |p: &Policy| p.connect.iter().filter(|c| c.starts_with(run.path())).map(|c| c.file_name().unwrap().to_str().unwrap().to_string()).collect::<Vec<_>>();
        let exe = Some(Program::Exe(Path::new("/x/p.exe")));
        let program = policy_with(&[], &session, exe, false, &base);
        assert_eq!(inside(&program), ["s", "s-services", "native"]);
        assert!(program.read_write.contains(&at("s")) && program.tidy == [run.path()]);
        let alone = policy_with(&[], &session, exe, true, &base);
        assert!(alone.connect.contains(&run.path().into()) && alone.read_write.contains(&run.path().into()), "it starts the servers itself");
        for p in [policy_with(&[], &session, exe, false, &local), policy_with(&[], &session, Some(Program::DesktopServer), false, &base)] {
            assert_eq!(inside(&p), ["s", "s-services", "native", "wayland-0", "bus"]);
            assert!(p.read_write.contains(&PathBuf::from("/dev/dri")));
        }
        let server = policy_with(&[], &session, Some(Program::DesktopServer), false, &base);
        assert!(!server.read_write.contains(&PathBuf::from("/dev/kvm")), "it runs no guest");
        let bus = policy_with(&[], &session, Some(Program::BusServer), true, &base);
        assert_eq!(inside(&bus), ["s", "s-services"]);
        assert!(!bus.read_write.iter().any(|d| d == Path::new("/dev/snd") || d == Path::new("/dev/dri") || d == Path::new("/dev/kvm")));
        let connects = Session { own: Vec::new(), connect: vec![at("s")] };
        let package = policy_with(&[], &connects, Some(Program::Package(Path::new("/x.wap"))), true, &base);
        assert_eq!(inside(&package), ["s", "native"], "never the display's, nor the bus");
        assert!(!package.read_write.contains(&at("s")) && package.tidy.is_empty());
        assert!(links_only().connect.is_empty() && gpu_policy().connect.is_empty());
    }

    /// A package's process gets no runtime directory (ADR-0167 amendment):
    /// only the session directory `run_package` passes among its drives.
    #[test]
    fn a_package_gets_its_session_directory_not_the_runtime_directory() {
        let env = |name: &str| (name == "XDG_RUNTIME_DIR").then(|| PathBuf::from("/run/user/1000"));
        let session = PathBuf::from("/run/user/1000/warpine-pipes-1000");
        let p = policy(&[(session.clone(), false)], Some(Program::Package(Path::new("/home/u/x.wap"))), &env);
        assert!(p.read_write.contains(&session));
        assert!(!p.read_write.iter().chain(&p.read).any(|d| d == Path::new("/run/user/1000")), "{:?}", p.read_write);
    }

    #[test]
    fn a_folder_holds_what_is_in_it_by_any_name() {
        let t = tempfile::tempdir().unwrap();
        let (outer, inner) = (t.path().join("d/warpine"), t.path().join("d/warpine/drive_c"));
        assert!(holds(&outer, &inner) && !holds(&inner, &outer), "neither exists yet");
        assert!(!holds(&t.path().join("d/warp"), &inner));
        std::fs::create_dir_all(&inner).unwrap();
        std::os::unix::fs::symlink(t.path().join("d"), t.path().join("link")).unwrap();
        assert!(holds(&t.path().join("link/warpine"), &inner) && holds(&outer, &t.path().join("link/warpine/drive_c/x")));
        assert!(!holds(&t.path().join("state/warpine"), &inner));
    }

    /// A package's process gets only the devices it needs, no `/run`, and
    /// the display's and sound's files only with their grants (review
    /// findings 9 and 12).
    #[test]
    fn a_package_gets_few_devices_and_no_cookies_without_a_grant() {
        let package = Some(Program::Package(Path::new("/home/u/x.wap")));
        let base = |name: &str| match name {
            "XDG_RUNTIME_DIR" => Some(PathBuf::from("/run/user/1000")),
            "HOME" => Some(PathBuf::from("/home/u")),
            "XAUTHORITY" => Some(PathBuf::from("/home/u/.Xauthority-other")),
            _ => None,
        };
        let no_sound = |name: &str| if name == crate::loader::inherit::NO_SOUND_ENV { Some(PathBuf::from("1")) } else { base(name) };
        let p = policy(&[], package, &no_sound);
        assert!(!p.read_write.contains(&PathBuf::from("/dev")), "not all of /dev");
        for d in PACKAGE_DEVICES { assert!(p.read_write.contains(&PathBuf::from(d)), "{d}"); }
        for d in ["/dev/snd", "/dev/dri", "/dev/shm"] { assert!(!p.read_write.contains(&PathBuf::from(d)), "{d}"); }
        assert!(!p.read.contains(&PathBuf::from("/run")), "not /run");
        assert!(p.read.iter().all(|f| !f.starts_with("/home/u") || f == Path::new("/home/u/x.wap")), "no cookies: {:?}", p.read);
        // `0`, as the settings write sound on, is no refusal (ADR-0225).
        let on = |name: &str| if name == crate::loader::inherit::NO_SOUND_ENV { Some(PathBuf::from("0")) } else { base(name) };
        assert_eq!(policy(&[], None, &on), policy(&[], None, &base));
        // With sound (no `WARPINE_NO_SOUND`): its devices and cookie.
        let p = policy(&[], package, &base);
        assert!(p.read_write.contains(&PathBuf::from("/dev/snd")) && p.read_write.contains(&PathBuf::from("/dev/shm")));
        assert!(!p.read_write.contains(&PathBuf::from("/dev/dri")));
        assert!(p.read.contains(&PathBuf::from("/home/u/.config/pulse")) && !p.read.contains(&PathBuf::from("/home/u/.Xauthority")));
        assert!(!p.read.contains(&PathBuf::from("/home/u/.Xauthority-other")));
        // A display of its own: the GPU and the X authority files.
        let local = |name: &str| if name == crate::desktop::client::DESKTOP_ENV { Some(PathBuf::from("local")) } else { no_sound(name) };
        let p = policy(&[], package, &local);
        assert!(p.read_write.contains(&PathBuf::from("/dev/dri")) && !p.read_write.contains(&PathBuf::from("/dev/snd")));
        assert_eq!(p.read_write.iter().filter(|d| *d == Path::new("/dev/shm")).count(), 1);
        assert!(p.read.contains(&PathBuf::from("/home/u/.Xauthority")) && p.read.contains(&PathBuf::from("/home/u/.Xauthority-other")));
        assert!(!p.read.contains(&PathBuf::from("/home/u/.config/pulse")));
        // The resolver's file, when /etc/resolv.conf leads into /run.
        if let Some(f) = resolver_file() { assert!(p.read.contains(&f)); }
        // Other programs too, and all of /run with a display of their own.
        let other = policy(&[], Some(Program::Exe(Path::new("/x/p.exe"))), &|n: &str| if n == crate::desktop::client::DESKTOP_ENV { Some(PathBuf::from("local")) } else { base(n) });
        assert!(other.read.contains(&PathBuf::from("/run")));
        assert!(other.read.contains(&PathBuf::from("/home/u/.config/pulse")) && other.read.contains(&PathBuf::from("/home/u/.Xauthority-other")));
    }

    #[test]
    fn a_display_of_its_own_gets_nvidia_s_drawing_devices_only() {
        let there = ["nvidiactl", "nvidia-modeset", "nvidia0", "nvidia1", "nvidia-uvm", "nvidia-uvm-tools", "nvidia", "nvidiax", "null", "dri"];
        let got = nvidia_display_devices(&|d| d.strip_prefix("/dev").is_ok_and(|n| there.iter().any(|t| n == Path::new(t))));
        let want: Vec<PathBuf> = ["/dev/nvidiactl", "/dev/nvidia-modeset", "/dev/nvidia0", "/dev/nvidia1"]
            .iter().map(PathBuf::from).collect();
        assert_eq!(got, want);
    }

    /// The test aids' files open their directories, but never the root
    /// or a relative one, and the host-pixel dump's not to a package's
    /// process (code review 2026-12-09).
    #[test]
    fn test_aids_open_their_directories_but_never_the_root() {
        let env = |dump: &'static str| move |name: &str| match name {
            "WARPINE_HOST_DUMP" => Some(PathBuf::from(dump)),
            "WARPINE_DESKTOP_LOG" => Some(PathBuf::from("/x.log")),
            "WARPINE_INPUT_ENGINE" => Some(PathBuf::from("/engines/x.exe")),
            _ => None,
        };
        let exe = Some(Program::Exe(Path::new("/x/p.exe")));
        let p = policy(&[], exe, &env("/tmp/t/host.ppm"));
        assert!(p.read_write.contains(&PathBuf::from("/tmp/t")));
        assert!(p.read.contains(&PathBuf::from("/engines")), "an input method engine is read");
        assert!(!p.read_write.contains(&PathBuf::from("/")), "never the root: {:?}", p.read_write);
        for dump in ["/host.ppm", "host.ppm", "a/host.ppm"] {
            let p = policy(&[], exe, &env(dump));
            assert!(p.read_write.iter().all(|d| d.is_absolute() && d != Path::new("/")), "{dump}: {:?}", p.read_write);
        }
        let p = policy(&[], Some(Program::Package(Path::new("/home/u/x.wap"))), &env("/tmp/t/host.ppm"));
        assert!(!p.read_write.contains(&PathBuf::from("/tmp/t")), "not for a package");
        assert!(!p.read.contains(&PathBuf::from("/engines")), "nor the engine");
    }

    /// The capture directory (round eight C10) is granted itself, but
    /// never the root, a relative one, or to a package's process.
    #[test]
    fn the_audio_capture_directory_is_granted_to_programs_only() {
        let env = |dir: &'static str| move |name: &str| (name == "WARPINE_AUDIO_CAPTURE").then(|| PathBuf::from(dir));
        let exe = Some(Program::Exe(Path::new("/x/p.exe")));
        assert!(policy(&[], exe, &env("/tmp/cap")).read_write.contains(&PathBuf::from("/tmp/cap")));
        for dir in ["/", "cap", "a/b"] {
            let p = policy(&[], exe, &env(dir));
            assert!(!p.read_write.contains(&PathBuf::from(dir)), "{dir}: {:?}", p.read_write);
        }
        let p = policy(&[], Some(Program::Package(Path::new("/home/u/x.wap"))), &env("/tmp/cap"));
        assert!(!p.read_write.contains(&PathBuf::from("/tmp/cap")), "not for a package");
    }

    #[test]
    fn a_program_named_without_a_directory_reads_the_current_one() {
        let p = policy(&[], Some(Program::Exe(Path::new("prog.exe"))), &|_| None);
        assert!(p.read.contains(&PathBuf::from(".")));
    }

    /// A package's process reads its package file, not the folder it
    /// lies in (ADR-0165).
    #[test]
    fn a_package_reads_only_its_file() {
        let p = policy(&[], Some(Program::Package(Path::new("/home/u/Downloads/app.wap"))), &|_| None);
        assert!(p.read.contains(&PathBuf::from("/home/u/Downloads/app.wap")));
        assert!(!p.read.iter().any(|d| d == Path::new("/home/u/Downloads")), "not its folder");
        // The pinned signing keys: read only to a package, read and write
        // to another program, outside the crash directory (ADR-0165 addendum).
        let keys = crate::loader::vfs_package::package_keys_dir().expect("a state directory in the tests");
        assert!(p.read.contains(&keys) && !p.read_write.contains(&keys));
        assert!(!keys.starts_with(crate::loader::crash_dump::crash_dir()));
        let other = policy(&[], Some(Program::Exe(Path::new("/x/prog.exe"))), &|_| None);
        assert!(other.read_write.contains(&keys));
        // A program with a permissions file: its keys and grants as a
        // package's, its own directory as a program's.
        let confined = policy(&[], Some(Program::Confined(Path::new("/x/prog.exe"))), &|_| None);
        assert!(confined.read.contains(&keys) && !confined.read_write.contains(&keys));
        assert!(confined.read.contains(&PathBuf::from("/x")) && confined.read.contains(&PathBuf::from("/x/prog.exe")));
        // The portal's grants: never a package's process.
        let grants = crate::permission_store::dir_beside(&crate::loader::crash_dump::crash_dir()).expect("beside the state directory");
        assert!(other.read_write.contains(&grants) && !confined.read_write.contains(&grants));
        assert!(!p.read.iter().chain(&p.read_write).any(|d| grants.starts_with(d) || d.starts_with(&grants)));
    }
}
