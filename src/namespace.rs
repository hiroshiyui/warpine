//! Namespaces for packages (ADR-0169, step 1): a package's process runs
//! again in user and mount namespaces of its own, where its root is a
//! fresh `tmpfs` holding bind mounts of exactly what its Landlock policy
//! names (read only or read-write as there), a private `/tmp`, and a
//! private runtime directory holding only its session directory
//! (read-write) and the services directory (read only). The process that
//! made it stays outside as the package's anchor and returns its exit
//! code. Where namespaces cannot be made (unprivileged user namespaces
//! off, a parent already confined by Landlock or seccomp) the package runs
//! as before, and says so once.
//!
//! The mounts keep every path where it is on the host, so the inner
//! process runs the same `run_package` with the same paths. Step 1 is
//! taken only with `WARPINE_NAMESPACES=on` until the desktop's sockets are
//! granted (step 4): without them a package in its namespace has no sound
//! and no local display.

use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// `on` runs packages in namespaces of their own (ADR-0169; off by default
/// until step 4).
pub const NAMESPACES_ENV: &str = "WARPINE_NAMESPACES";
/// Set by the anchor for the process it starts in the namespaces, which
/// then makes none of its own.
pub const INSIDE_ENV: &str = "WARPINE_IN_NAMESPACE";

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

/// Whether this process should run its package in namespaces.
pub fn wanted() -> bool {
    std::env::var_os(INSIDE_ENV).is_none()
        && std::env::var_os(NAMESPACES_ENV).is_some_and(|v| v.eq_ignore_ascii_case("on"))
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
    /// directories), parents first.
    pub runtime_binds: Vec<Bind>,
}

/// The namespace for a process confined by `policy`: its paths, and the
/// session (read-write) and services (read only) directories. Paths that
/// do not exist are left out (Landlock leaves them out too). Paths inside
/// the runtime directory are bound after its private `tmpfs`, into it.
pub fn plan(policy: &crate::sandbox::Policy, runtime: Option<&Path>, session: Option<&Path>, services: Option<&Path>) -> Plan {
    let mut all: Vec<Bind> = Vec::new();
    let paths = policy.read.iter().chain(&policy.execute).map(|p| (p.as_path(), false))
        .chain(policy.read_write.iter().map(|p| (p.as_path(), true)))
        .chain(session.map(|p| (p, true)))
        .chain(services.map(|p| (p, false)));
    for (path, write) in paths {
        if !path.is_absolute() || !path.exists() { continue; }
        match all.iter_mut().find(|b| b.path == path) {
            Some(b) => b.write |= write,
            None => all.push(Bind { path: path.to_path_buf(), write }),
        }
    }
    all.sort_by_key(|b| b.path.components().count());
    let (runtime_binds, binds) = all.into_iter().partition(|b| runtime.is_some_and(|r| b.path.starts_with(r) && b.path != r));
    Plan { binds, runtime: runtime.filter(|r| r.is_absolute() && r.exists()).map(Path::to_path_buf), runtime_binds }
}

/// Run this program again (its own arguments) in the namespaces `plan`
/// describes, and wait for it: its exit code (128 and the signal's number
/// for a signal). An error when the namespaces cannot be made.
pub fn run_inside(plan: &Plan) -> std::io::Result<i32> {
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    let prepared = prepare(plan);
    let mut args = std::env::args_os();
    let mut cmd = std::process::Command::new(std::env::current_exe()?);
    if let Some(arg0) = args.next() { cmd.arg0(arg0); }
    cmd.args(args).env(INSIDE_ENV, "1");
    // SAFETY: `enter` makes only system calls on what `prepare` made
    // before the fork.
    unsafe { cmd.pre_exec(move || enter(&prepared)); }
    let status = cmd.status()?;
    Ok(status.code().unwrap_or_else(|| 128 + status.signal().unwrap_or(0)))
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
    let bind = |b: &Bind, steps: &mut Vec<Step>| {
        parents(&b.path, steps);
        steps.push(if b.path.is_dir() { Step::Dir(c(&b.path)) } else { Step::File(c(&b.path)) });
        steps.push(Step::Bind {
            from: c(&Path::new(OLD_ROOT).join(b.path.strip_prefix("/").unwrap_or(&b.path))), to: c(&b.path),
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
    // SAFETY: plain queries of the process's ids.
    let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
    Prepared {
        steps,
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
pub fn enter(p: &Prepared) -> std::io::Result<()> {
    let errno = || std::io::Error::last_os_error().raw_os_error();
    let none = std::ptr::null::<libc::c_char>();
    // SAFETY: each call takes NUL-terminated strings prepared before the
    // fork or literals, NULL where the call allows it, and constant flags;
    // the process is the single-threaded child of a fork.
    unsafe {
        check(libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNS) as libc::c_long)?;
        write_file(b"/proc/self/setgroups\0", b"deny")?;
        write_file(b"/proc/self/uid_map\0", p.uid_map.as_bytes())?;
        write_file(b"/proc/self/gid_map\0", p.gid_map.as_bytes())?;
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

    /// A shell run in a namespace made by [`enter`] for a policy with one
    /// read-write grant: it sees the grant (and writes there), its session
    /// directory (read-write) and services directory (read only) in a
    /// private runtime directory, and nothing else of that directory nor a
    /// folder beside the grant. Skipped where namespaces cannot be made.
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
            read: ["/usr", "/bin", "/etc"].iter().map(PathBuf::from).collect(),
            execute: ["/lib", "/lib64", "/usr/lib"].iter().map(PathBuf::from).collect(),
            read_write: vec![grant.clone()],
            scoped: false,
        };
        let plan = plan(&policy, Some(&run), Some(&session), Some(&services));
        assert!(plan.runtime_binds.iter().any(|b| b.path == services && !b.write));
        let prepared = prepare(&plan);
        let script = format!(
            "test -e {g}/g && touch {g}/new && touch {s}/pipe && test -e {v}/bus.address && ! touch {v}/x 2>/dev/null \
             && ! test -e {r}/wayland-0 && ! test -e {b} && ! test -e /home/nobody-here && echo inside",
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
        let p = plan(&policy, Some(&run), None, None);
        assert_eq!(p.binds, vec![Bind { path: "/usr".into(), write: true }, Bind { path: "/usr/lib".into(), write: false }]);
        assert_eq!(p.runtime_binds, vec![Bind { path: run.join("s"), write: true }]);
        assert_eq!(p.runtime.as_deref(), Some(run.as_path()));
    }
}
