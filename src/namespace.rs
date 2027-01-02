//! Namespaces for packages (ADR-0169, step 1): a package's process runs
//! again in user and mount namespaces of its own, where its root is a
//! fresh `tmpfs` holding bind mounts of exactly what its Landlock policy
//! names (read only or read-write as there), a private `/tmp`, and a
//! private runtime directory holding only its session directory
//! (read-write) and the services directory (read only). The process that
//! made it stays outside as the package's anchor and returns its exit
//! code. Where namespaces cannot be made the package is refused (ADR-0169
//! addendum 2026-12-15), naming the setting at fault and the opt-out,
//! unless a confined Warpine process started it (CMD.EXE, `DosExecPgm`,
//! `WinStartApp`): seccomp and Landlock, which it inherits, refuse the
//! namespaces and the mounts, so it runs without them as before, and says
//! so.
//!
//! The mounts keep every path where it is on the host, so the inner
//! process runs the same `run_package` with the same paths. On by default
//! since `ci/check_desktop.sh`'s `pkg-*` checks passed on a real desktop
//! (ADR-0169 addendum); `WARPINE_NAMESPACES=off` runs packages without
//! them.

use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// `off` runs packages without namespaces of their own (ADR-0169; on by
/// default).
pub const NAMESPACES_ENV: &str = "WARPINE_NAMESPACES";
/// Set by the anchor for the process it starts in the namespaces, which
/// then makes none of its own.
pub const INSIDE_ENV: &str = "WARPINE_IN_NAMESPACE";

/// Set (to anything) by tests only: namespaces are not made, as where the
/// kernel refuses them. It can only make a start fail, never loosen one.
pub const FAIL_ENV: &str = "WARPINE_NAMESPACES_FAIL";

/// Set where the namespace tests must run (CI): a skip fails instead.
#[cfg(test)]
const REQUIRE_ENV: &str = "WARPINE_REQUIRE_NAMESPACES";

/// Where the new root is built: every Linux system has `/tmp`; once the
/// new root is in place, `/tmp` of the old root shows again under it.
const NEW_ROOT: &[u8] = b"/tmp\0";
/// Where the old root is kept while the new one is filled, in the new root.
const PUT_OLD: &[u8] = b"/tmp/.oldroot\0";
/// The old root, seen from the new one.
const OLD_ROOT: &str = "/.oldroot";

/// Whether this process runs inside a package's namespaces, started there
/// by its anchor.
pub fn inside() -> bool {
    std::env::var_os(INSIDE_ENV).is_some()
}

/// Whether this process should run its package in namespaces.
pub fn wanted() -> bool {
    wanted_by(inside(), std::env::var_os(NAMESPACES_ENV).as_deref())
}

/// [`wanted`] for a process inside a package's namespaces already
/// (`inside`) and `WARPINE_NAMESPACES`'s value: on unless `off`.
fn wanted_by(inside: bool, setting: Option<&std::ffi::OsStr>) -> bool {
    !inside && !setting.is_some_and(|v| v.eq_ignore_ascii_case("off"))
}

/// One host path seen inside, at the same place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bind {
    pub path: PathBuf,
    pub write: bool,
}

/// What the namespace holds.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// Bound first, parents first.
    pub binds: Vec<Bind>,
    /// The private runtime directory (a `tmpfs`), if any.
    pub runtime: Option<PathBuf>,
    /// Bound into it after: the paths inside it (the session and services
    /// directories, the desktop's sockets), parents first.
    pub runtime_binds: Vec<Bind>,
    /// A network namespace of its own, empty (`network = "none"`, step 4).
    pub network: bool,
    /// With `network`: the namespace's loopback interface brought up
    /// (`network = "loopback"`, ADR-0211), the only one it has.
    pub loopback: bool,
    /// The host folder in whose place it has one of its own, mounted last
    /// ([`Plan::keep_to_itself`]).
    pub own: Option<PathBuf>,
    /// The host folder shown there, but for its folder of temporary files,
    /// which is in memory, so each run has its own; without one all of it is
    /// an empty folder in memory, gone with the namespace.
    pub own_from: Option<PathBuf>,
}

impl Plan {
    /// Put a folder of its own in the place of host folder `path`, whose
    /// contents and any folder in it are not shown: `from`, which the caller
    /// has made sure no other program can read, or an empty one in memory.
    pub fn keep_to_itself(&mut self, path: &Path, from: Option<PathBuf>) {
        self.binds.retain(|b| !b.path.starts_with(path));
        self.runtime_binds.retain(|b| !b.path.starts_with(path));
        self.own = Some(path.to_path_buf());
        self.own_from = from;
    }
}

/// The desktop's sockets a package may use (ADR-0169 step 4), where they
/// exist: with `sound`, PipeWire's and PulseAudio's in the runtime
/// directory, or where `PIPEWIRE_REMOTE` and `PULSE_SERVER` say; for a display of its own (`WARPINE_DESKTOP=local`),
/// Wayland's (`WAYLAND_DISPLAY`, `wayland-0` by default) and X11's
/// (`/tmp/.X11-unix/X<n>` for `DISPLAY` `:n`). Bound read only: a
/// read-only mount refuses writes, not connections.
pub fn desktop_sockets(runtime: Option<&Path>, sound: bool, display: bool, env: &dyn Fn(&str) -> Option<String>) -> Vec<PathBuf> {
    let mut sockets = Vec::new();
    if let Some(run) = runtime {
        if sound { sockets.extend([run.join(env("PIPEWIRE_REMOTE").unwrap_or_else(|| "pipewire-0".into())), run.join("pulse/native")]); }
        if display {
            let wayland = env("WAYLAND_DISPLAY").unwrap_or_else(|| "wayland-0".into());
            sockets.push(if Path::new(&wayland).is_absolute() { PathBuf::from(wayland) } else { run.join(wayland) });
        }
    }
    // `{machine}unix:/path` or `/path`, several with spaces between; what is
    // on another machine is no socket here.
    if sound && let Some(servers) = env("PULSE_SERVER") {
        sockets.extend(servers.split_whitespace().map(|s| s.rsplit_once('}').map_or(s, |(_, s)| s))
            .map(|s| Path::new(s.strip_prefix("unix:").unwrap_or(s))).filter(|s| s.is_absolute()).map(Path::to_path_buf));
    }
    if display && let Some(n) = env("DISPLAY").and_then(|d| d.strip_prefix(':').map(|n| n.split('.').next().unwrap_or("").to_string()))
        && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) {
        sockets.push(PathBuf::from(format!("/tmp/.X11-unix/X{n}")));
    }
    sockets.retain(|s| s.exists() && !s.as_os_str().as_bytes().contains(&b'\0'));
    sockets
}

/// The namespace for a process confined by `policy`: its paths, and the
/// session (read-write) and services (read only) directories. Paths that
/// do not exist are left out (Landlock leaves them out too). Paths inside
/// the runtime directory are bound after its private `tmpfs`, into it.
pub fn plan(policy: &crate::sandbox::Policy, runtime: Option<&Path>, session: Option<&Path>, services: Option<&Path>,
            sockets: &[PathBuf], network: bool, loopback: bool) -> Plan {
    let mut all: Vec<Bind> = Vec::new();
    let paths = policy.read.iter().chain(&policy.execute).map(|p| (p.as_path(), false))
        .chain(policy.read_write.iter().map(|p| (p.as_path(), true)))
        .chain(session.map(|p| (p, true)))
        .chain(services.map(|p| (p, false)))
        .chain(sockets.iter().map(|p| (p.as_path(), false)));
    for (path, write) in paths {
        if !path.is_absolute() || !path.exists() { continue; }
        match all.iter_mut().find(|b| b.path == path) {
            Some(b) => b.write |= write,
            None => all.push(Bind { path: path.to_path_buf(), write }),
        }
    }
    all.sort_by_key(|b| b.path.components().count());
    let (runtime_binds, binds) = all.into_iter().partition(|b| runtime.is_some_and(|r| b.path.starts_with(r) && b.path != r));
    Plan { binds, runtime: runtime.filter(|r| r.is_absolute() && r.exists()).map(Path::to_path_buf), runtime_binds, network, loopback: network && loopback, own: None, own_from: None }
}

/// The descriptors a package's process gets from its anchor, each named to
/// it by a variable, as `<fd>:<the anchor's pid>`.
#[derive(Default)]
pub struct Links {
    /// A link to the bus the broker made for the package (`WARPINE_BUS_FD`):
    /// inside a network namespace of its own the broker's abstract address
    /// is out of reach.
    pub bus: Option<std::os::fd::OwnedFd>,
    /// One end of its file portal's socket pair (`WARPINE_PORTAL_FD`,
    /// ADR-0211 decision 3).
    pub portal: Option<std::os::fd::OwnedFd>,
    /// Its link for starting other packages (`WARPINE_START_FD`, ADR-0200).
    pub starts: Option<std::os::fd::OwnedFd>,
    /// By which it asks for links to the graphics process
    /// (`WARPINE_GPU_FD`, ADR-0217).
    pub gpu: Option<std::os::fd::OwnedFd>,
}

impl Links {
    fn named(&self) -> [(&'static str, Option<i32>); 4] {
        use std::os::fd::AsRawFd;
        let raw = |fd: &Option<std::os::fd::OwnedFd>| fd.as_ref().map(AsRawFd::as_raw_fd);
        [(crate::bus::client::LINK_FD_ENV, raw(&self.bus)), (crate::loader::portal::PORTAL_FD_ENV, raw(&self.portal)),
         (crate::package_starter::LINK_FD_ENV, raw(&self.starts)), (crate::gpu::client::ASK_FD_ENV, raw(&self.gpu))]
    }
}

/// Run this program again (its own arguments) in the namespaces `plan`
/// describes, and wait for it: its status. An error when the namespaces
/// cannot be made. `links` are passed to it.
/// `package` is the package's file as given on the command line and as an
/// absolute path: inside, the working directory is not this one's, so the
/// first argument naming it is passed absolute. `setup` adds what the
/// process inside takes over from this one (its session's state) to the
/// command, or fails, and nothing runs; `started` is told the child's process ID once it runs (`None`
/// when it did not start), before this waits for its status (the anchor
/// settles what `setup` passed and registers its namespace then, step 2).
pub fn run_inside(plan: &Plan, package: (&std::ffi::OsStr, &Path), links: Links,
                  setup: impl FnOnce(&mut std::process::Command) -> std::io::Result<()>,
                  started: impl FnOnce(Option<u32>)) -> std::io::Result<std::process::ExitStatus> {
    use std::os::unix::process::CommandExt;
    if std::env::var_os(FAIL_ENV).is_some() {
        started(None);
        return Err(std::io::Error::other(format!("{FAIL_ENV} is set")));
    }
    let prepared = prepare(plan);
    let mut args = std::env::args_os();
    let mut cmd = std::process::Command::new(std::env::current_exe()?);
    if let Some(arg0) = args.next() { cmd.arg0(arg0); }
    setup(&mut cmd)?;
    cmd.args(absolute_package(args, package)).env(INSIDE_ENV, "1");
    // The host settings' file is outside the namespaces (ADR-0204).
    crate::settings::pass_to(&mut cmd, &plan.binds.iter().map(|b| b.path.as_path()).collect::<Vec<_>>());
    let anchor = std::process::id();
    let named = links.named();
    for (name, fd) in named {
        match fd {
            Some(fd) => cmd.env(name, format!("{fd}:{anchor}")),
            None => cmd.env_remove(name),
        };
    }
    // The window's keys beside a data stdin (round eight C3): the variable
    // goes on in the environment, the descriptor with it.
    let relay = crate::loader::key_relay::beside_fd();
    // SAFETY: the hook makes only system calls (fcntl on descriptors this
    // process keeps open until the child ends, then `enter`'s, then prctl
    // and getppid) on what was prepared before the fork.
    unsafe {
        cmd.pre_exec(move || {
            for fd in named.iter().filter_map(|(_, fd)| *fd).chain(relay) {
                if libc::fcntl(fd, libc::F_SETFD, 0) != 0 { return Err(std::io::Error::last_os_error()); }
            }
            enter(&prepared)?;
            // The program ends with its anchor: what ends the anchor
            // (WinTerminateApp, a SAF_STARTCHILDAPP starter's end) ends
            // it too. Set after `enter`, whose new user namespace clears
            // it; an anchor already gone is noticed here (code review
            // 2026-12-16).
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL as libc::c_ulong, 0, 0, 0) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::getppid() as u32 != anchor { return Err(std::io::Error::from_raw_os_error(libc::ESRCH)); }
            Ok(())
        });
    }
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(e) => { started(None); return Err(e); }
    };
    drop(links);
    started(Some(child.id()));
    child.wait()
}

/// Set by a Warpine process that starts another for a guest program
/// (`DosExecPgm`, `WinStartApp`, CMD.EXE) or one of its helpers that start
/// packages (the bus's broker and launcher, the services manager), in the
/// child's host environment, which guests never read; their children
/// inherit it.
pub const STARTED_CONFINED_ENV: &str = "WARPINE_STARTED_CONFINED";

/// Whether this process started confined: a Warpine process started it
/// ([`STARTED_CONFINED_ENV`]) and a seccomp filter already holds it before
/// it confines itself, inherited from that process (`Seccomp:` 2 in its
/// status). Such a process can make no namespaces (ADR-0124 denies them;
/// Landlock denies mounts). The filter alone is no sign: a container's
/// runtime (Podman's, CI's) installs one too (code review of push 1).
pub fn started_confined() -> bool {
    std::env::var_os(STARTED_CONFINED_ENV).is_some()
        && std::fs::read_to_string("/proc/self/status").is_ok_and(|s| seccomp_filtered(&s))
}

/// Whether this process can make the user and mount namespaces a package
/// runs in: tried in a child of its own, which ends at once. The host's
/// settings alone do not tell (a container's runtime may allow them where
/// the host's AppArmor setting would not; CI, round eight K).
pub fn can_make() -> bool {
    // SAFETY: fork(2); the child makes only system calls (unshare, _exit),
    // as is safe after a fork in a process with other threads.
    let pid = unsafe { libc::fork() };
    match pid {
        0 => {
            // SAFETY: as above.
            let made = unsafe { libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNS) } == 0;
            // SAFETY: as above.
            unsafe { libc::_exit(if made { 0 } else { 1 }) }
        }
        p if p > 0 => {
            let mut status = 0;
            // SAFETY: waitpid on the child just made.
            let waited = unsafe { libc::waitpid(p, &mut status, 0) } == p;
            waited && libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0
        }
        _ => false,
    }
}

/// [`started_confined`] for a `/proc/<pid>/status` text.
fn seccomp_filtered(status: &str) -> bool {
    status.lines().any(|l| l.strip_prefix("Seccomp:").is_some_and(|v| v.trim() == "2"))
}

/// The host setting that keeps unprivileged processes from making user
/// namespaces, if one does: named in the refusal, so the user knows what to
/// change. `read` reads a `/proc/sys` file.
pub fn blocking_setting(read: &dyn Fn(&str) -> Option<String>) -> Option<&'static str> {
    const SETTINGS: &[(&str, &str, &str)] = &[
        // Ubuntu's AppArmor (23.10 and later).
        ("/proc/sys/kernel/apparmor_restrict_unprivileged_userns", "1", "kernel.apparmor_restrict_unprivileged_userns=1"),
        // Debian's older kernels.
        ("/proc/sys/kernel/unprivileged_userns_clone", "0", "kernel.unprivileged_userns_clone=0"),
        ("/proc/sys/user/max_user_namespaces", "0", "user.max_user_namespaces=0"),
    ];
    SETTINGS.iter().find(|(file, bad, _)| read(file).is_some_and(|v| v.trim() == *bad)).map(|&(_, _, name)| name)
}

/// The refusal of a package whose namespaces could not be made (`why`).
pub fn refusal(id: &str, why: &std::io::Error, setting: Option<&str>) -> String {
    let cause = setting.map_or(String::new(), |s| format!("; the host's {s} keeps them from being made"));
    format!("{id}: no namespaces here ({why}){cause}. A package does not run without them; \
             {NAMESPACES_ENV}=off runs it without them anyway")
}

/// `args` with the first one equal to `package.0` replaced by `package.1`.
fn absolute_package(args: impl Iterator<Item = std::ffi::OsString>, package: (&std::ffi::OsStr, &Path))
    -> Vec<std::ffi::OsString>
{
    let mut done = false;
    args.map(|a| if !done && a == package.0 { done = true; package.1.as_os_str().to_owned() } else { a }).collect()
}

/// One step of [`enter`], prepared before the fork (no allocation after it).
enum Step {
    /// Make a directory unless something is there.
    Dir(CString),
    /// Make an empty file unless something is there.
    File(CString),
    /// Bind `from` (in the old root) on `to`, recursively; then make it
    /// read only, `nosuid` (and `nodev` but for `/dev`) where asked.
    Bind { from: CString, to: CString, read_only: bool, nodev: bool },
    /// A fresh `tmpfs`.
    Tmpfs(CString),
}

/// The steps for `plan`, and the uid and gid maps.
pub struct Prepared {
    steps: Vec<Step>,
    network: bool,
    loopback: bool,
    uid_map: CString,
    gid_map: CString,
}

fn c(p: &Path) -> CString {
    CString::new(p.as_os_str().as_bytes()).unwrap_or_default()
}

/// The directories to make for `path` inside the new root, parents first.
fn parents(path: &Path, steps: &mut Vec<Step>) {
    let mut at = PathBuf::from("/");
    for part in path.parent().into_iter().flat_map(Path::components).skip(1) {
        at.push(part);
        steps.push(Step::Dir(c(&at)));
    }
}

/// Prepare `plan` for [`enter`]. Every path is bound where it is on the
/// host, taken from the old root.
pub fn prepare(plan: &Plan) -> Prepared {
    let mut steps = Vec::new();
    let old = |path: &Path| c(&Path::new(OLD_ROOT).join(path.strip_prefix("/").unwrap_or(path)));
    let bind = |b: &Bind, steps: &mut Vec<Step>| {
        parents(&b.path, steps);
        steps.push(if b.path.is_dir() { Step::Dir(c(&b.path)) } else { Step::File(c(&b.path)) });
        steps.push(Step::Bind {
            from: old(&b.path), to: c(&b.path),
            read_only: !b.write, nodev: !b.path.starts_with("/dev"),
        });
    };
    // A private /tmp, first: binds below it go into it.
    steps.push(Step::Dir(c(Path::new("/tmp"))));
    steps.push(Step::Tmpfs(c(Path::new("/tmp"))));
    for b in &plan.binds { bind(b, &mut steps); }
    if let Some(runtime) = &plan.runtime {
        parents(runtime, &mut steps);
        steps.push(Step::Dir(c(runtime)));
        steps.push(Step::Tmpfs(c(runtime)));
        for b in &plan.runtime_binds { bind(b, &mut steps); }
    }
    if let Some(own) = &plan.own {
        parents(own, &mut steps);
        steps.push(Step::Dir(c(own)));
        match &plan.own_from {
            Some(from) => {
                let temp = c(&own.join(crate::loader::vfs_package::PACKAGE_TEMP_FOLDER));
                steps.push(Step::Bind { from: old(from), to: c(own), read_only: false, nodev: true });
                steps.push(Step::Dir(temp.clone()));
                steps.push(Step::Tmpfs(temp));
            }
            None => steps.push(Step::Tmpfs(c(own))),
        }
    }
    // SAFETY: plain queries of the process's ids.
    let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
    Prepared {
        steps,
        network: plan.network,
        loopback: plan.loopback,
        uid_map: CString::new(format!("{uid} {uid} 1\n")).unwrap_or_default(),
        gid_map: CString::new(format!("{gid} {gid} 1\n")).unwrap_or_default(),
    }
}

/// `mount_setattr(2)`'s attributes.
#[repr(C)]
struct MountAttr {
    attr_set: u64,
    attr_clr: u64,
    propagation: u64,
    userns_fd: u64,
}
const MOUNT_ATTR_RDONLY: u64 = 0x1;
const MOUNT_ATTR_NOSUID: u64 = 0x2;
const MOUNT_ATTR_NODEV: u64 = 0x4;
const AT_RECURSIVE: libc::c_uint = 0x8000;

fn check(rc: libc::c_long) -> std::io::Result<()> {
    if rc < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
}

/// Write `text` to the file `path` (a `/proc/self` map).
fn write_file(path: &[u8], text: &[u8]) -> std::io::Result<()> {
    // SAFETY: `path` is NUL-terminated (a literal); the descriptor is
    // closed before returning.
    unsafe {
        let fd = libc::open(path.as_ptr().cast(), libc::O_WRONLY | libc::O_CLOEXEC);
        check(fd as libc::c_long)?;
        let n = libc::write(fd, text.as_ptr().cast(), text.len());
        let e = std::io::Error::last_os_error();
        libc::close(fd);
        if n != text.len() as isize { return Err(e); }
    }
    Ok(())
}

/// Set mount attributes on `path` and the mounts below it.
fn set_attributes(path: &CString, set: u64) -> std::io::Result<()> {
    let attr = MountAttr { attr_set: set, attr_clr: 0, propagation: 0, userns_fd: 0 };
    // SAFETY: a C string, and a `mount_attr` of its documented size.
    check(unsafe { libc::syscall(libc::SYS_mount_setattr, libc::AT_FDCWD, path.as_ptr(), AT_RECURSIVE,
                                 &attr as *const MountAttr, std::mem::size_of::<MountAttr>()) })
}

/// Enter new user and mount namespaces and make the prepared root this
/// process's. Runs in the forked child before `exec` (`pre_exec`): only
/// system calls on strings prepared before the fork.
/// Bring the loopback interface of this process's new network namespace
/// up (`network = "loopback"`): the namespace's creator holds its
/// capabilities until it runs the program. Only system calls, as
/// [`enter`] needs.
///
/// # Safety
/// Called from [`enter`], in the single-threaded child of a fork.
unsafe fn loopback_up() -> std::io::Result<()> {
    // SAFETY: `request` is a whole, zeroed `ifreq` with a NUL-terminated
    // name shorter than its field; the socket is closed before returning.
    unsafe {
        let socket = libc::socket(libc::AF_INET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0);
        check(socket as libc::c_long)?;
        let mut request: libc::ifreq = std::mem::zeroed();
        for (to, from) in request.ifr_name.iter_mut().zip(b"lo") { *to = *from as libc::c_char; }
        request.ifr_ifru.ifru_flags = (libc::IFF_UP | libc::IFF_RUNNING) as libc::c_short;
        let done = check(libc::ioctl(socket, libc::SIOCSIFFLAGS, &request) as libc::c_long);
        libc::close(socket);
        done
    }
}

pub fn enter(p: &Prepared) -> std::io::Result<()> {
    let errno = || std::io::Error::last_os_error().raw_os_error();
    let none = std::ptr::null::<libc::c_char>();
    // SAFETY: each call takes NUL-terminated strings prepared before the
    // fork or literals, NULL where the call allows it, and constant flags;
    // the process is the single-threaded child of a fork.
    unsafe {
        let net = if p.network { libc::CLONE_NEWNET } else { 0 };
        check(libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNS | net) as libc::c_long)?;
        write_file(b"/proc/self/setgroups\0", b"deny")?;
        write_file(b"/proc/self/uid_map\0", p.uid_map.as_bytes())?;
        write_file(b"/proc/self/gid_map\0", p.gid_map.as_bytes())?;
        if p.loopback { loopback_up()?; }
        check(libc::mount(none, c"/".as_ptr(), none, libc::MS_REC | libc::MS_PRIVATE, std::ptr::null()) as libc::c_long)?;
        check(libc::mount(c"tmpfs".as_ptr(), NEW_ROOT.as_ptr().cast(), c"tmpfs".as_ptr(), libc::MS_NOSUID | libc::MS_NODEV,
                          c"mode=0755".as_ptr().cast()) as libc::c_long)?;
        check(libc::mkdir(PUT_OLD.as_ptr().cast(), 0o700) as libc::c_long)?;
        check(libc::syscall(libc::SYS_pivot_root, NEW_ROOT.as_ptr(), PUT_OLD.as_ptr()))?;
        check(libc::chdir(c"/".as_ptr()) as libc::c_long)?;
        for step in &p.steps {
            match step {
                Step::Dir(d) => {
                    if libc::mkdir(d.as_ptr(), 0o755) != 0 && errno() != Some(libc::EEXIST) {
                        return Err(std::io::Error::last_os_error());
                    }
                }
                Step::File(f) => {
                    let fd = libc::open(f.as_ptr(), libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_CLOEXEC, 0o600);
                    if fd >= 0 { libc::close(fd); } else if errno() != Some(libc::EEXIST) { return Err(std::io::Error::last_os_error()); }
                }
                Step::Tmpfs(d) => check(libc::mount(c"tmpfs".as_ptr(), d.as_ptr(), c"tmpfs".as_ptr(),
                                                    libc::MS_NOSUID | libc::MS_NODEV, c"mode=0700".as_ptr().cast()) as libc::c_long)?,
                Step::Bind { from, to, read_only, nodev } => {
                    check(libc::mount(from.as_ptr(), to.as_ptr(), none, libc::MS_BIND | libc::MS_REC, std::ptr::null()) as libc::c_long)?;
                    let set = MOUNT_ATTR_NOSUID | if *read_only { MOUNT_ATTR_RDONLY } else { 0 } | if *nodev { MOUNT_ATTR_NODEV } else { 0 };
                    set_attributes(to, set)?;
                }
            }
        }
        check(libc::umount2(c"/.oldroot".as_ptr(), libc::MNT_DETACH) as libc::c_long)?;
        check(libc::rmdir(c"/.oldroot".as_ptr()) as libc::c_long)?;
        // The root's own tmpfs: nothing more is made in it.
        check(libc::mount(none, c"/".as_ptr(), none, libc::MS_REMOUNT | libc::MS_BIND | libc::MS_RDONLY | libc::MS_NOSUID | libc::MS_NODEV,
                          std::ptr::null()) as libc::c_long)?;
        check(libc::chdir(c"/".as_ptr()) as libc::c_long)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder kept to itself hides the host's, and whatever would be bound
    /// in it: an empty one, or the one given for it.
    #[test]
    fn a_folder_kept_to_itself_hides_the_host_s() {
        let bind = |p: &str| Bind { path: p.into(), write: true };
        let mut plan = Plan { binds: vec![bind("/d"), bind("/d/DATA/a"), bind("/d/DATA/a/TMP"), bind("/d/DATA/ab")], ..Plan::default() };
        plan.keep_to_itself(Path::new("/d/DATA/a"), None);
        assert_eq!(plan.binds, [bind("/d"), bind("/d/DATA/ab")]);
        let steps = prepare(&plan).steps;
        assert!(matches!(steps.last(), Some(Step::Tmpfs(p)) if p.to_bytes() == b"/d/DATA/a"), "mounted over all else");
        plan.keep_to_itself(Path::new("/d/DATA/a"), Some("/s/own".into()));
        assert!(!plan.binds.iter().any(|b| b.path.starts_with("/s")), "the folder itself is not shown by its own name");
        let steps = prepare(&plan).steps;
        let [.., Step::Bind { from, to, read_only: false, nodev: true }, Step::Dir(_), Step::Tmpfs(temp)] = &steps[..] else { panic!("bound over all else") };
        assert_eq!(temp.to_bytes(), b"/d/DATA/a/TMP");
        assert_eq!((from.to_bytes(), to.to_bytes()), (Path::new(OLD_ROOT).join("s/own").as_os_str().as_bytes(), b"/d/DATA/a".as_slice()));
    }

    /// A process holds a seccomp filter from its start only when a confined
    /// Warpine process started it (ADR-0169 addendum 2026-12-15).
    #[test]
    fn a_confined_start_is_told_by_its_seccomp_mode() {
        assert!(seccomp_filtered("Name:\twarpine\nSeccomp:\t2\nSeccomp_filters:\t1\n"));
        assert!(!seccomp_filtered("Name:\twarpine\nSeccomp:\t0\n"));
        assert!(!seccomp_filtered("Name:\twarpine\n"), "no field: not confined");
    }

    /// The refusal names the host setting at fault, when one is, and the
    /// opt-out.
    #[test]
    fn the_refusal_names_the_setting_and_the_opt_out() {
        let apparmor = |f: &str| (f == "/proc/sys/kernel/apparmor_restrict_unprivileged_userns").then(|| "1\n".to_string());
        assert_eq!(blocking_setting(&apparmor), Some("kernel.apparmor_restrict_unprivileged_userns=1"));
        let debian = |f: &str| match f {
            "/proc/sys/kernel/apparmor_restrict_unprivileged_userns" => Some("0".into()),
            "/proc/sys/kernel/unprivileged_userns_clone" => Some("0".into()),
            _ => None,
        };
        assert_eq!(blocking_setting(&debian), Some("kernel.unprivileged_userns_clone=0"));
        assert_eq!(blocking_setting(&|_| Some("1".into())), Some("kernel.apparmor_restrict_unprivileged_userns=1"));
        assert_eq!(blocking_setting(&|f| (f == "/proc/sys/user/max_user_namespaces").then(|| "15000".into())), None);
        let why = std::io::Error::from_raw_os_error(libc::EPERM);
        let text = refusal("org.example.app", &why, Some("kernel.apparmor_restrict_unprivileged_userns=1"));
        assert!(text.starts_with("org.example.app: no namespaces here (") && text.contains("apparmor_restrict_unprivileged_userns=1")
                && text.contains("WARPINE_NAMESPACES=off"), "{text}");
        assert!(!refusal("x", &why, None).contains("keeps them"), "no setting named without one");
    }

    /// A shell run in a namespace made by [`enter`] for a policy with one
    /// read-write grant: it sees the grant (and writes there), its session
    /// directory (read-write) and services directory (read only) in a
    /// private runtime directory, and nothing else of that directory nor a
    /// folder beside the grant. Skipped where namespaces cannot be made.
    /// The package's file, as given relative to the working directory,
    /// is passed absolute (the namespace has a working directory of its
    /// own); only its first appearance, not a program argument equal to it.
    /// On by default (ADR-0169 addendum): `off` turns them off, and a
    /// process inside makes none of its own.
    #[test]
    fn namespaces_are_on_unless_turned_off() {
        use std::ffi::OsStr;
        assert!(wanted_by(false, None));
        assert!(wanted_by(false, Some(OsStr::new("on"))));
        assert!(!wanted_by(false, Some(OsStr::new("OFF"))));
        assert!(!wanted_by(true, None), "inside, none again");
    }

    #[test]
    fn the_package_is_passed_by_its_absolute_path() {
        let args = ["--gdb", "1234", "APP.WAP", "APP.WAP"].map(std::ffi::OsString::from);
        let got = absolute_package(args.into_iter(), (std::ffi::OsStr::new("APP.WAP"), Path::new("/home/u/APP.WAP")));
        assert_eq!(got, ["--gdb", "1234", "/home/u/APP.WAP", "APP.WAP"].map(std::ffi::OsString::from));
    }

    #[test]
    fn a_namespace_holds_only_what_its_policy_names() {
        let t = tempfile::tempdir().unwrap();
        let (grant, beside, run) = (t.path().join("grant"), t.path().join("beside"), t.path().join("run"));
        let (session, services) = (run.join("pipes"), run.join("pipes-services"));
        for d in [&grant, &beside, &session, &services] { std::fs::create_dir_all(d).unwrap(); }
        for f in [grant.join("g"), beside.join("b"), run.join("wayland-0"), services.join("bus.address")] {
            std::fs::write(f, "x").unwrap();
        }
        let policy = crate::sandbox::Policy {
            read: ["/usr", "/bin", "/etc", "/proc"].iter().map(PathBuf::from).collect(),
            execute: ["/lib", "/lib64", "/usr/lib"].iter().map(PathBuf::from).collect(),
            read_write: vec![grant.clone(), PathBuf::from("/dev")],
            scoped: false,
            ..Default::default()
        };
        let plan = plan(&policy, Some(&run), Some(&session), Some(&services), &[], true, false);
        assert!(plan.runtime_binds.iter().any(|b| b.path == services && !b.write));
        let prepared = prepare(&plan);
        let script = format!(
            "test -e {g}/g && touch {g}/new && touch {s}/pipe && test -e {v}/bus.address && ! touch {v}/x 2>/dev/null \
             && ! test -e {r}/wayland-0 && ! test -e {b} && ! test -e /home/nobody-here \
             && test \"$(grep -c : /proc/self/net/dev)\" = 1 && echo inside",
            g = grant.display(), s = session.display(), v = services.display(), r = run.display(), b = beside.display());
        let mut cmd = std::process::Command::new("/bin/sh");
        cmd.args(["-c", &script]);
        // SAFETY: `enter` makes only system calls on what `prepare` made.
        unsafe { std::os::unix::process::CommandExt::pre_exec(&mut cmd, move || enter(&prepared)); }
        let out = match cmd.output() {
            Ok(o) => o,
            Err(e) if std::env::var_os(REQUIRE_ENV).is_none() => { eprintln!("skipped: no namespaces here ({e})"); return; }
            Err(e) => panic!("{REQUIRE_ENV} is set, but no namespaces can be made here: {e}"),
        };
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "inside", "{}", String::from_utf8_lossy(&out.stderr));
        assert!(grant.join("new").exists() && session.join("pipe").exists(), "writes reach the host");
        assert!(!services.join("x").exists());
    }

    /// Paths are bound parents first; those in the runtime directory after
    /// its tmpfs; missing ones left out.
    #[test]
    fn a_plan_orders_its_binds() {
        let t = tempfile::tempdir().unwrap();
        let run = t.path().join("run");
        std::fs::create_dir_all(run.join("s")).unwrap();
        let policy = crate::sandbox::Policy {
            read: vec![PathBuf::from("/usr/lib"), PathBuf::from("/usr"), t.path().join("missing")],
            read_write: vec![PathBuf::from("/usr"), run.join("s")],
            ..Default::default()
        };
        let p = plan(&policy, Some(&run), None, None, &[], false, false);
        // Loopback is a matter of the package's own network namespace.
        assert!(!plan(&policy, Some(&run), None, None, &[], false, true).loopback);
        assert!(plan(&policy, Some(&run), None, None, &[], true, true).loopback);
        assert_eq!(p.binds, vec![Bind { path: "/usr".into(), write: true }, Bind { path: "/usr/lib".into(), write: false }]);
        assert_eq!(p.runtime_binds, vec![Bind { path: run.join("s"), write: true }]);
        assert_eq!(p.runtime.as_deref(), Some(run.as_path()));
    }

    /// ADR-0169 step 4: the desktop's sockets by grant, where they exist.
    #[test]
    fn the_desktops_sockets_come_by_grant() {
        let t = tempfile::tempdir().unwrap();
        let run = t.path();
        std::fs::create_dir_all(run.join("pulse")).unwrap();
        for f in ["pipewire-0", "pulse/native", "wayland-1"] { std::fs::write(run.join(f), "").unwrap(); }
        let env = |name: &str| match name { "WAYLAND_DISPLAY" => Some("wayland-1".to_string()), "DISPLAY" => Some(":9".into()), _ => None };
        assert!(desktop_sockets(Some(run), false, false, &env).is_empty());
        assert_eq!(desktop_sockets(Some(run), true, false, &env), vec![run.join("pipewire-0"), run.join("pulse/native")]);
        // X9's socket does not exist here, so only Wayland's.
        assert_eq!(desktop_sockets(Some(run), false, true, &env), vec![run.join("wayland-1")]);
        // Sound where the variables say, if that is on this machine.
        for f in ["pw-other", "pa-1", "pa-2"] { std::fs::write(run.join(f), "").unwrap(); }
        let elsewhere = |name: &str| match name {
            "PIPEWIRE_REMOTE" => Some("pw-other".to_string()),
            "PULSE_SERVER" => Some(format!("{{abc}}unix:{0}/pa-1 tcp:host:4713 host unix:pa-2 {0}/pa-2", run.display())),
            _ => None,
        };
        assert_eq!(desktop_sockets(Some(run), true, false, &elsewhere), ["pw-other", "pulse/native", "pa-1", "pa-2"].map(|f| run.join(f)));
        let none = |_: &str| None;
        assert!(desktop_sockets(Some(run), false, true, &none).is_empty(), "wayland-0 is not there");
    }
}
