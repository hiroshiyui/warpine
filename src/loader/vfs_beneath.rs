// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Host file operations beneath a drive's root directory (ADR-0009
//! addendum): every path is reached from a descriptor of the root with
//! `openat2(RESOLVE_BENEATH | RESOLVE_NO_MAGICLINKS)` and the `*at` calls,
//! so the kernel itself keeps the walk inside the drive.
//!
//! The host directory backend (`vfs_hostdir.rs`) checks a path before it
//! uses it (compared with the root). Between the check and the use the
//! host user (or another program on the host) could put a symbolic link in
//! place of a directory on the path, and the use would follow it out of
//! the drive. Here the use walks the path again from the root descriptor
//! and fails (`EXDEV`, reported as access denied) where it would leave the
//! drive; the last name of a delete, rename or new directory is never
//! followed.
//!
//! What changes a file's status by name on Linux (its permissions, times
//! and extended attributes) acts on a descriptor instead: the file is
//! opened beneath the root with `O_PATH` ([`RootDir::node`]), and the
//! change goes to `/proc/self/fd/<n>` ([`proc_path`]), which names exactly
//! that file (code review 2026-12-08: chmod, set-times and the extended
//! attributes went by name). Small files Warpine keeps beside a program's
//! files (the sidecars, the volume label) are read and written here too,
//! regular files only, never through a link, and capped
//! ([`RootDir::read_small`], [`RootDir::write_small`]).
//!
//! Without `openat2` (Linux before 5.6, `ENOSYS`) a component-by-component
//! walk with `O_NOFOLLOW` stands in for it: no link is followed at all.
//! The first `ENOSYS` turns `openat2` off for the root; tests turn it off
//! with [`RootDir::with_openat2`].

use std::ffi::{CStr, CString, OsStr, OsString};
use std::fs::{File, Metadata};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;
use super::session_threads::ran_out;

/// A drive's root, held open: the start of every walk.
#[derive(Debug)]
pub struct RootDir {
    fd: OwnedFd,
    root: PathBuf,
    /// Whether `openat2` is used: false once it gave `ENOSYS` (or a test
    /// turned it off), and the walk of [`RootDir::walk_nofollow`] stands
    /// in for it.
    openat2: AtomicBool,
}

/// `path` as a C string (no interior NUL: OS/2 names cannot hold one).
fn c_path(path: &Path) -> io::Result<CString> {
    CString::new(path.as_os_str().as_bytes()).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))
}

/// The result of a libc call returning -1 on failure.
fn check(r: libc::c_int) -> io::Result<libc::c_int> {
    if r < 0 { Err(io::Error::last_os_error()) } else { Ok(r) }
}

/// The result of a libc call returning a length, or -1 on failure.
fn check_len(r: libc::ssize_t) -> io::Result<usize> {
    usize::try_from(r).map_err(|_| io::Error::last_os_error())
}

/// An escape the kernel refused (`EXDEV` from `RESOLVE_BENEATH`, `ELOOP`
/// from a link not followed) as the access denial it is to OS/2.
fn escape_denied(e: io::Error, rel: &Path) -> io::Error {
    match e.raw_os_error() {
        Some(libc::EXDEV) | Some(libc::ELOOP) => {
            log::warn!("SECURITY: a walk out of the drive was refused: {}", rel.display());
            io::Error::from_raw_os_error(libc::EACCES)
        }
        _ => e,
    }
}

/// The path that names the file open as `fd` itself, whatever its names
/// are now: `/proc/self/fd/<n>`. A call by path through it (`chmod`,
/// `utimensat`, the `*xattr` calls) acts on that file, also for an `O_PATH`
/// descriptor, on which the `f*` calls fail.
pub fn proc_path(fd: BorrowedFd<'_>) -> CString {
    CString::new(format!("/proc/self/fd/{}", fd.as_raw_fd())).expect("no NUL in a number")
}

/// Set the permission bits of the file open as `fd` to `mode`.
pub fn chmod(fd: BorrowedFd<'_>, mode: u32) -> io::Result<()> {
    let p = proc_path(fd);
    // SAFETY: chmod with a NUL-terminated path; the result is checked.
    check(unsafe { libc::chmod(p.as_ptr(), mode as libc::mode_t) }).map(|_| ())
}

/// `t` as a `timespec`, or "not changed" for `None`.
fn timespec_of(t: Option<SystemTime>) -> libc::timespec {
    let Some(t) = t else { return libc::timespec { tv_sec: 0, tv_nsec: libc::UTIME_OMIT } };
    match t.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(d) => libc::timespec { tv_sec: d.as_secs() as libc::time_t, tv_nsec: d.subsec_nanos() as libc::c_long },
        Err(e) => {
            // Before 1970: whole seconds down, nanoseconds up.
            let d = e.duration();
            let (mut secs, mut nanos) = (-(d.as_secs() as i64), -i64::from(d.subsec_nanos()));
            if nanos < 0 { secs -= 1; nanos += 1_000_000_000; }
            libc::timespec { tv_sec: secs as libc::time_t, tv_nsec: nanos as libc::c_long }
        }
    }
}

/// Set the access and modification times of the file open as `fd`; a
/// `None` leaves that time as it is.
pub fn set_times(fd: BorrowedFd<'_>, accessed: Option<SystemTime>, modified: Option<SystemTime>) -> io::Result<()> {
    let p = proc_path(fd);
    let times = [timespec_of(accessed), timespec_of(modified)];
    // SAFETY: utimensat with a NUL-terminated absolute path and an array
    // of two timespecs that lives across the call; the result is checked.
    check(unsafe { libc::utimensat(libc::AT_FDCWD, p.as_ptr(), times.as_ptr(), 0) }).map(|_| ())
}

/// Extended attribute `name` of the file open as `fd` into `buf`; without
/// `buf`, its length. Gives the length.
pub fn get_xattr(fd: BorrowedFd<'_>, name: &CStr, buf: Option<&mut [u8]>) -> io::Result<usize> {
    let p = proc_path(fd);
    let (ptr, len) = buf.map_or((std::ptr::null_mut(), 0), |b| (b.as_mut_ptr().cast(), b.len()));
    // SAFETY: NUL-terminated strings; `ptr` is null with length 0, or a
    // buffer writable for `len` bytes that outlives the call.
    check_len(unsafe { libc::getxattr(p.as_ptr(), name.as_ptr(), ptr, len) })
}

/// Set extended attribute `name` of the file open as `fd` to `value`.
pub fn set_xattr(fd: BorrowedFd<'_>, name: &CStr, value: &[u8]) -> io::Result<()> {
    let p = proc_path(fd);
    // SAFETY: NUL-terminated strings; `value` is readable for its length,
    // which is passed.
    check(unsafe { libc::setxattr(p.as_ptr(), name.as_ptr(), value.as_ptr().cast(), value.len(), 0) }).map(|_| ())
}

/// Remove extended attribute `name` of the file open as `fd`.
pub fn remove_xattr(fd: BorrowedFd<'_>, name: &CStr) -> io::Result<()> {
    let p = proc_path(fd);
    // SAFETY: NUL-terminated strings.
    check(unsafe { libc::removexattr(p.as_ptr(), name.as_ptr()) }).map(|_| ())
}

/// The names of the extended attributes of the file open as `fd` (each
/// NUL-terminated) into `buf`; without `buf`, their length. Gives the
/// length.
pub fn list_xattr(fd: BorrowedFd<'_>, buf: Option<&mut [u8]>) -> io::Result<usize> {
    let p = proc_path(fd);
    let (ptr, len) = buf.map_or((std::ptr::null_mut(), 0), |b| (b.as_mut_ptr().cast(), b.len()));
    // SAFETY: a NUL-terminated path; `ptr` is null with length 0, or a
    // buffer writable for `len` bytes that outlives the call.
    check_len(unsafe { libc::listxattr(p.as_ptr(), ptr, len) })
}

impl RootDir {
    /// Hold `root` (a canonical directory) open.
    pub fn open(root: &Path) -> io::Result<RootDir> {
        let c = c_path(root)?;
        // SAFETY: `c` is a NUL-terminated path; the result is checked and,
        // when it is a descriptor, owned from here on.
        let fd = check(unsafe { libc::open(c.as_ptr(), libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC) })?;
        // SAFETY: `fd` was just opened and is owned by nobody else.
        Ok(RootDir { fd: unsafe { OwnedFd::from_raw_fd(fd) }, root: root.to_path_buf(), openat2: AtomicBool::new(true) })
    }

    /// The drive's root, as it was opened.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The same root with `openat2` used or not: the walk that stands in
    /// for it on kernels without it, tested on any kernel.
    #[cfg(test)]
    pub fn with_openat2(self, on: bool) -> RootDir {
        self.set_openat2(on);
        self
    }

    /// Use `openat2` or not from now on (see [`with_openat2`](Self::with_openat2)).
    #[cfg(test)]
    pub fn set_openat2(&self, on: bool) {
        self.openat2.store(on, Ordering::Relaxed);
    }

    /// `host` relative to the root ("." for the root): an error for a path
    /// that is not under it, or that climbs (`..`).
    fn rel<'a>(&self, host: &'a Path) -> io::Result<&'a Path> {
        let rel = host.strip_prefix(&self.root).map_err(|_| io::Error::from_raw_os_error(libc::EACCES))?;
        if rel.components().any(|c| !matches!(c, Component::Normal(_))) {
            return Err(io::Error::from_raw_os_error(libc::EACCES));
        }
        Ok(if rel.as_os_str().is_empty() { Path::new(".") } else { rel })
    }

    /// Open `rel` beneath directory `dir` with `flags` (`O_CLOEXEC` added)
    /// and, when it creates, `mode`.
    fn open_at(&self, dir: BorrowedFd<'_>, rel: &Path, flags: libc::c_int, mode: u32) -> io::Result<OwnedFd> {
        if !self.openat2.load(Ordering::Relaxed) {
            return self.walk_nofollow(dir, rel, flags, mode);
        }
        let c = c_path(rel)?;
        let mut how: libc::open_how = unsafe {
            // SAFETY: `open_how` is plain integers; all-zero is valid, and
            // the fields are set below (it is `non_exhaustive`).
            std::mem::zeroed()
        };
        how.flags = (flags | libc::O_CLOEXEC) as u64;
        how.mode = if flags & (libc::O_CREAT | libc::O_TMPFILE) != 0 { u64::from(mode) } else { 0 };
        how.resolve = libc::RESOLVE_BENEATH | libc::RESOLVE_NO_MAGICLINKS;
        // SAFETY: openat2 with a valid directory descriptor, a NUL-terminated
        // path and a `how` of the size passed; the result is checked.
        let r = unsafe {
            libc::syscall(libc::SYS_openat2, dir.as_raw_fd(), c.as_ptr(), &how as *const libc::open_how,
                          std::mem::size_of::<libc::open_how>())
        };
        if r >= 0 {
            // SAFETY: a new descriptor owned by nobody else.
            return Ok(unsafe { OwnedFd::from_raw_fd(r as libc::c_int) });
        }
        let e = io::Error::last_os_error();
        if e.raw_os_error() != Some(libc::ENOSYS) { return Err(escape_denied(e, rel)); }
        log::debug!("openat2 is missing: drives are walked one name at a time, following no link");
        self.openat2.store(false, Ordering::Relaxed);
        self.walk_nofollow(dir, rel, flags, mode)
    }

    /// Without `openat2`: walk `rel` one name at a time from `dir`, never
    /// following a link, then open the last name with `flags`.
    fn walk_nofollow(&self, dir: BorrowedFd<'_>, rel: &Path, flags: libc::c_int, mode: u32) -> io::Result<OwnedFd> {
        let names: Vec<&OsStr> = rel.components().filter_map(|c| match c {
            Component::Normal(n) => Some(n),
            _ => None,
        }).collect();
        let mut current: Option<OwnedFd> = None;
        for (i, name) in names.iter().enumerate() {
            let at = current.as_ref().map_or(dir.as_raw_fd(), |f| f.as_raw_fd());
            let c = CString::new(name.as_bytes()).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
            let last = i + 1 == names.len();
            let f = if last { flags } else { libc::O_PATH | libc::O_DIRECTORY };
            // SAFETY: openat on a valid descriptor with a NUL-terminated
            // name; the result is checked and owned.
            let fd = check(unsafe {
                libc::openat(at, c.as_ptr(), f | libc::O_NOFOLLOW | libc::O_CLOEXEC, mode as libc::c_uint)
            }).map_err(|e| {
                // A link not followed where a folder is wanted fails as
                // "not a directory": an escape refused like openat2's.
                let is_link = e.raw_os_error() == Some(libc::ENOTDIR) && {
                    // SAFETY: an all-zero stat is valid; fstatat fills it.
                    let mut st: libc::stat = unsafe { std::mem::zeroed() };
                    // SAFETY: fstatat on a valid descriptor, a
                    // NUL-terminated name and a writable stat.
                    let rc = unsafe { libc::fstatat(at, c.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) };
                    rc == 0 && st.st_mode & libc::S_IFMT == libc::S_IFLNK
                };
                escape_denied(if is_link { io::Error::from_raw_os_error(libc::ELOOP) } else { e }, rel)
            })?;
            // SAFETY: a new descriptor owned by nobody else.
            current = Some(unsafe { OwnedFd::from_raw_fd(fd) });
        }
        match current {
            Some(fd) => Ok(fd),
            // "." alone: the directory itself.
            None => {
                let c = CString::new(".").expect("no NUL");
                // SAFETY: as above.
                let fd = check(unsafe { libc::openat(dir.as_raw_fd(), c.as_ptr(), flags | libc::O_CLOEXEC) })?;
                // SAFETY: a new descriptor owned by nobody else.
                Ok(unsafe { OwnedFd::from_raw_fd(fd) })
            }
        }
    }

    /// Open file `host` (checked to lie in the drive) with `flags` and
    /// `mode`; its last name is not followed if it is a link.
    pub fn open_file(&self, host: &Path, flags: libc::c_int, mode: u32) -> io::Result<File> {
        let rel = self.rel(host)?;
        Ok(File::from(self.open_at(self.fd.as_fd(), rel, flags | libc::O_NOFOLLOW, mode)?))
    }

    /// `host` opened with `O_PATH` beneath the root, a link at its last
    /// name followed while it stays inside the drive: the file whose status
    /// is read or changed through [`proc_path`]. A link is refused, never
    /// changed (the walk without `openat2` does not follow it).
    pub fn node(&self, host: &Path) -> io::Result<OwnedFd> {
        let rel = self.rel(host)?;
        let fd = self.open_at(self.fd.as_fd(), rel, libc::O_PATH, 0)?;
        let meta = File::from(fd.try_clone()?).metadata()?;
        if meta.file_type().is_symlink() { return Err(escape_denied(io::Error::from_raw_os_error(libc::ELOOP), rel)); }
        Ok(fd)
    }

    /// The status of `host`, a link at its last name followed (inside the
    /// drive): what `fs::metadata` gives.
    pub fn metadata(&self, host: &Path) -> io::Result<Metadata> {
        File::from(self.node(host)?).metadata()
    }

    /// The status of `host` itself, a link's own if it is one: what
    /// `fs::symlink_metadata` gives.
    pub fn symlink_metadata(&self, host: &Path) -> io::Result<Metadata> {
        let rel = self.rel(host)?;
        File::from(self.open_at(self.fd.as_fd(), rel, libc::O_PATH | libc::O_NOFOLLOW, 0)?).metadata()
    }

    /// Whether `host` exists inside the drive (a link followed).
    pub fn exists(&self, host: &Path) -> bool {
        self.metadata(host).is_ok()
    }

    /// [`Self::exists`], or the error of a process without a descriptor or
    /// memory to look with, which is no answer.
    pub fn found(&self, host: &Path) -> io::Result<bool> {
        match self.metadata(host) {
            Ok(_) => Ok(true),
            Err(e) if ran_out(&e) => Err(e),
            Err(_) => Ok(false),
        }
    }

    /// The real host path of `host`: its links followed by the kernel's
    /// walk beneath the root, read back from `/proc/self/fd`. What
    /// `fs::canonicalize` gives, but a link out of the drive is refused
    /// (`EACCES`) rather than followed.
    pub fn canonical(&self, host: &Path) -> io::Result<PathBuf> {
        let fd = self.node(host)?;
        let real = std::fs::read_link(Path::new(OsStr::from_bytes(proc_path(fd.as_fd()).as_bytes())))?;
        if !real.starts_with(&self.root) {
            log::warn!("SECURITY: {} is outside the drive at {}", host.display(), real.display());
            return Err(io::Error::from_raw_os_error(libc::EACCES));
        }
        Ok(real)
    }

    /// The directory holding `host` (its links resolved now, inside the
    /// drive) opened beneath the root, and `host`'s last name, which is
    /// not followed.
    fn parent_of(&self, host: &Path) -> io::Result<(OwnedFd, CString)> {
        let name = host.file_name().ok_or_else(|| io::Error::from_raw_os_error(libc::EINVAL))?;
        let parent = host.parent().ok_or_else(|| io::Error::from_raw_os_error(libc::EINVAL))?;
        let rel = self.rel(parent)?;
        let dir = self.open_at(self.fd.as_fd(), rel, libc::O_PATH | libc::O_DIRECTORY, 0)?;
        let name = CString::new(name.as_bytes()).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
        Ok((dir, name))
    }

    /// Delete file (or, with `dir`, empty directory) `host`, not following
    /// it if it is a link.
    pub fn unlink(&self, host: &Path, dir: bool) -> io::Result<()> {
        let (parent, name) = self.parent_of(host)?;
        let flags = if dir { libc::AT_REMOVEDIR } else { 0 };
        // SAFETY: unlinkat on a valid directory descriptor and a
        // NUL-terminated name.
        check(unsafe { libc::unlinkat(parent.as_raw_fd(), name.as_ptr(), flags) }).map(|_| ())
    }

    /// Make directory `host`.
    pub fn mkdir(&self, host: &Path, mode: u32) -> io::Result<()> {
        let (parent, name) = self.parent_of(host)?;
        // SAFETY: mkdirat on a valid directory descriptor and a
        // NUL-terminated name.
        check(unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), mode as libc::mode_t) }).map(|_| ())
    }

    /// Make directory `host` unless it is one already (not a link to one).
    pub fn ensure_dir(&self, host: &Path, mode: u32) -> io::Result<()> {
        match self.mkdir(host, mode) {
            Err(e) if e.raw_os_error() == Some(libc::EEXIST) => {
                if self.symlink_metadata(host)?.is_dir() { Ok(()) } else { Err(e) }
            }
            other => other,
        }
    }

    /// Rename `old` to `new` (replacing it), neither last name followed.
    pub fn rename(&self, old: &Path, new: &Path) -> io::Result<()> {
        let (from_dir, from) = self.parent_of(old)?;
        let (to_dir, to) = self.parent_of(new)?;
        // SAFETY: renameat on valid directory descriptors and
        // NUL-terminated names.
        check(unsafe { libc::renameat(from_dir.as_raw_fd(), from.as_ptr(), to_dir.as_raw_fd(), to.as_ptr()) })
            .map(|_| ())
    }

    /// Copy file `src` to `dst` (made or replaced, with `src`'s
    /// permissions), both reached beneath the root, neither last name
    /// followed: the caller passes their real paths ([`canonical`](Self::canonical)).
    /// Holes stay holes, and between pieces `stop` is asked: a copy given up
    /// fails with `EINTR` and leaves what it has written.
    pub fn copy(&self, src: &Path, dst: &Path, stop: &dyn Fn() -> bool) -> io::Result<u64> {
        let from = self.open_file(src, libc::O_RDONLY | libc::O_NONBLOCK, 0)?;
        let meta = from.metadata()?;
        if !meta.is_file() { return Err(io::Error::from_raw_os_error(libc::EISDIR)); }
        let (dir, name) = self.parent_of(dst)?;
        let rel = Path::new(OsStr::from_bytes(name.as_bytes()));
        let to = File::from(self.open_at(dir.as_fd(), rel,
            libc::O_WRONLY | libc::O_CREAT | libc::O_NOFOLLOW | libc::O_NONBLOCK, 0o666)?);
        let to_meta = to.metadata()?;
        if !to_meta.is_file() { return Err(io::Error::from_raw_os_error(libc::EISDIR)); }
        // A file copied onto itself (through a link) would be emptied.
        if (to_meta.dev(), to_meta.ino()) == (meta.dev(), meta.ino()) {
            return Err(io::Error::from_raw_os_error(libc::EACCES));
        }
        to.set_len(0)?;
        let n = copy_data(&from, &to, meta.len(), stop)?;
        to.set_permissions(meta.permissions())?;
        Ok(n)
    }

    /// Every name in directory `host` (opened beneath the root) but `.` and
    /// `..`, as the host spells it: names that are not UTF-8 too (code
    /// review 2026-12-08: they were dropped, so a folder holding one looked
    /// empty but for its sidecars).
    pub fn names(&self, host: &Path) -> io::Result<Vec<OsString>> {
        Ok(self.list(host)?.0)
    }

    /// The names of directory `host` and the directory's descriptor.
    fn list(&self, host: &Path) -> io::Result<(Vec<OsString>, OwnedFd)> {
        let rel = self.rel(host)?;
        let dir = self.open_at(self.fd.as_fd(), rel, libc::O_RDONLY | libc::O_DIRECTORY, 0)?;
        // fdopendir takes the descriptor over: give it a copy.
        let dup = dir.try_clone()?;
        // SAFETY: `dup` is a valid directory descriptor, handed to
        // fdopendir, which owns it from here (closed by closedir).
        let stream = unsafe { libc::fdopendir(dup.as_raw_fd()) };
        if stream.is_null() { return Err(io::Error::last_os_error()); }
        std::mem::forget(dup);
        let mut out = Vec::new();
        loop {
            // SAFETY: `stream` is an open directory stream; readdir's
            // entry stays valid until the next readdir or closedir, and its
            // name is copied out before then.
            let entry = unsafe { libc::readdir(stream) };
            if entry.is_null() { break; }
            // SAFETY: d_name is a NUL-terminated array inside `entry`.
            let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes().to_vec();
            if name == b"." || name == b".." { continue; }
            out.push(OsString::from_vec(name));
        }
        // SAFETY: `stream` came from fdopendir and is closed once.
        unsafe { libc::closedir(stream) };
        Ok((out, dir))
    }

    /// The entries of directory `host` (opened beneath the root), each
    /// with its own metadata (a link's, not its target's): what
    /// `fs::read_dir` gives, without a path walk that could be redirected.
    /// An entry gone before its status was read is left out.
    pub fn read_dir(&self, host: &Path) -> io::Result<Vec<(OsString, Metadata)>> {
        let (names, dir) = self.list(host)?;
        Ok(names.into_iter().filter_map(|name| {
            let fd = self.open_at(dir.as_fd(), Path::new(&name), libc::O_PATH | libc::O_NOFOLLOW, 0).ok()?;
            let meta = File::from(fd).metadata().ok()?;
            Some((name, meta))
        }).collect())
    }

    /// The contents of `host`, a regular file of at most `cap` bytes (a
    /// file Warpine keeps beside a program's files): never through a link
    /// at its last name, never a device or pipe, `EFBIG` when larger.
    pub fn read_small(&self, host: &Path, cap: usize) -> io::Result<Vec<u8>> {
        let f = self.open_file(host, libc::O_RDONLY | libc::O_NONBLOCK, 0)?;
        let meta = f.metadata()?;
        if !meta.is_file() { return Err(io::Error::from_raw_os_error(libc::EINVAL)); }
        if meta.len() > cap as u64 { return Err(io::Error::from_raw_os_error(libc::EFBIG)); }
        let mut data = Vec::with_capacity(meta.len() as usize);
        f.take(cap as u64 + 1).read_to_end(&mut data)?;
        if data.len() > cap { return Err(io::Error::from_raw_os_error(libc::EFBIG)); }
        Ok(data)
    }

    /// Make or replace `host` as a regular file holding `data`, at most
    /// `cap` bytes (`EFBIG` otherwise): never through a link at its last
    /// name, never into a device or pipe.
    pub fn write_small(&self, host: &Path, data: &[u8], cap: usize) -> io::Result<()> {
        if data.len() > cap { return Err(io::Error::from_raw_os_error(libc::EFBIG)); }
        let f = self.open_file(host, libc::O_WRONLY | libc::O_CREAT | libc::O_NONBLOCK, 0o666)?;
        if !f.metadata()?.is_file() { return Err(io::Error::from_raw_os_error(libc::EINVAL)); }
        f.set_len(0)?;
        (&f).write_all(data)
    }

    /// The root's file system's sizes.
    pub fn statvfs(&self) -> io::Result<libc::statvfs> { statvfs(self.fd.as_fd()) }
}

/// The sizes of the file system that holds the file open as `fd`.
pub fn statvfs(fd: BorrowedFd<'_>) -> io::Result<libc::statvfs> {
    // SAFETY: statvfs is plain old data; all-zero bytes are a valid value.
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: a valid descriptor and a writable statvfs.
    check(unsafe { libc::fstatvfs(fd.as_raw_fd(), &mut stat) })?;
    Ok(stat)
}

/// Bytes copied between two looks at whether the copy should stop.
const COPY_PIECE: u64 = 16 << 20;

/// The next place at or after `at` that `whence` (`SEEK_DATA`, `SEEK_HOLE`)
/// names in `file`; `None` when there is none before its end.
fn next_place(file: &File, at: u64, whence: libc::c_int) -> io::Result<Option<u64>> {
    let at = libc::off_t::try_from(at).map_err(|_| io::Error::from_raw_os_error(libc::EOVERFLOW))?;
    // SAFETY: lseek on our own open descriptor takes no pointer.
    let place = unsafe { libc::lseek(file.as_raw_fd(), at, whence) };
    if place >= 0 { return Ok(Some(place as u64)); }
    match io::Error::last_os_error() {
        e if e.raw_os_error() == Some(libc::ENXIO) => Ok(None),
        e => Err(e),
    }
}

/// Copy the `len` bytes of `from` into the empty file `to`, its data only: a
/// file of 1 TB with nothing in it filled the host's disk with zeros, and
/// nothing stopped the copy (ADR-0244).
fn copy_data(from: &File, to: &File, len: u64, stop: &dyn Fn() -> bool) -> io::Result<u64> {
    let mut at = 0;
    while at < len {
        let Some(data) = next_place(from, at, libc::SEEK_DATA)? else { break };
        let end = next_place(from, data, libc::SEEK_HOLE)?.unwrap_or(len).min(len);
        at = data;
        (&*from).seek(SeekFrom::Start(at))?;
        (&*to).seek(SeekFrom::Start(at))?;
        while at < end {
            if stop() { return Err(io::Error::from_raw_os_error(libc::EINTR)); }
            let n = io::copy(&mut from.take(COPY_PIECE.min(end - at)), &mut &*to)?;
            // Made shorter meanwhile.
            if n == 0 { return Ok(at); }
            at += n;
        }
    }
    to.set_len(len)?;
    Ok(len)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};

    /// A drive with a folder, and outside it a secret file.
    fn drive() -> (tempfile::TempDir, PathBuf, RootDir) {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("drive");
        std::fs::create_dir_all(root.join("dir")).unwrap();
        std::fs::write(t.path().join("secret"), b"host").unwrap();
        std::fs::create_dir(t.path().join("outside")).unwrap();
        std::fs::write(t.path().join("outside/victim"), b"keep").unwrap();
        let root = root.canonicalize().unwrap();
        let r = RootDir::open(&root).unwrap();
        (t, root, r)
    }

    /// Both ways of walking: with `openat2`, and the walk that stands in
    /// for it without (code review 2026-12-08: never tested).
    fn both_walks() -> [(tempfile::TempDir, PathBuf, RootDir); 2] {
        let (t1, root1, r1) = drive();
        let (t2, root2, r2) = drive();
        [(t1, root1, r1.with_openat2(true)), (t2, root2, r2.with_openat2(false))]
    }

    /// ADR-0244: `DosCopy` of a 1 TB file without data wrote 1 TB of zeros,
    /// and went on after its process was told to end.
    #[test]
    fn a_copy_keeps_holes_and_stops_when_told() {
        use std::os::unix::fs::FileExt;
        const SIZE: u64 = 1 << 40;
        for (_t, root, r) in both_walks() {
            let (src, dst) = (root.join("big"), root.join("copy"));
            let f = File::create(&src).unwrap();
            // A disk that cannot hold such a file has none to copy.
            if f.set_len(SIZE).is_err() { continue; }
            f.write_all_at(b"middle", SIZE / 2).unwrap();
            assert_eq!(r.copy(&src, &dst, &|| false).unwrap(), SIZE);
            let meta = std::fs::metadata(&dst).unwrap();
            assert_eq!(meta.len(), SIZE);
            assert!(meta.blocks() * 512 < 16 << 20, "{} blocks", meta.blocks());
            let mut back = [0u8; 8];
            File::open(&dst).unwrap().read_exact_at(&mut back, SIZE / 2 - 1).unwrap();
            assert_eq!(&back, b"\0middle\0");
            let e = r.copy(&src, &dst, &|| true).unwrap_err();
            assert_eq!(e.raw_os_error(), Some(libc::EINTR));
            // One with nothing in it, and an empty one.
            f.set_len(0).unwrap();
            assert_eq!(r.copy(&src, &dst, &|| true).unwrap(), 0);
            f.set_len(5000).unwrap();
            assert_eq!(r.copy(&src, &dst, &|| false).unwrap(), 5000);
            assert_eq!(std::fs::read(&dst).unwrap(), vec![0; 5000]);
        }
    }

    #[test]
    fn files_and_folders_are_reached_beneath_the_root() {
        for (_t, root, r) in both_walks() {
            let f = root.join("dir/a.txt");
            {
                let mut w = r.open_file(&f, libc::O_WRONLY | libc::O_CREAT, 0o666).unwrap();
                w.write_all(b"data").unwrap();
            }
            assert_eq!(r.copy(&f, &root.join("b.txt"), &|| false).unwrap(), 4);
            assert_eq!(std::fs::read(root.join("b.txt")).unwrap(), b"data");
            assert!(r.copy(&f, &f, &|| false).is_err(), "not onto itself");
            assert_eq!(std::fs::read(&f).unwrap(), b"data", "and not emptied");
            r.mkdir(&root.join("new"), 0o777).unwrap();
            r.rename(&root.join("b.txt"), &root.join("new/c.txt")).unwrap();
            let names: Vec<OsString> = r.read_dir(&root.join("new")).unwrap().into_iter().map(|e| e.0).collect();
            assert_eq!(names, ["c.txt"]);
            assert!(r.metadata(&root.join("new/c.txt")).unwrap().is_file());
            assert_eq!(r.canonical(&root.join("new/c.txt")).unwrap(), root.join("new/c.txt"));
            assert_eq!(r.canonical(&root).unwrap(), root);
            r.unlink(&root.join("new/c.txt"), false).unwrap();
            r.unlink(&root.join("new"), true).unwrap();
            assert!(!root.join("new").exists());
            assert!(r.open_file(&root.join("../secret"), libc::O_RDONLY, 0).is_err(), "no climbing");
            assert!(r.statvfs().unwrap().f_bsize > 0);
        }
    }

    /// A folder of the drive swapped for a link out of it after the check:
    /// opening, listing, copying, renaming, deleting, making folders and
    /// changing a status through it are refused, and nothing outside
    /// changes. With `openat2` and without.
    #[test]
    fn a_link_swapped_in_never_leads_out_of_the_drive() {
        for (t, root, r) in both_walks() {
            let dir = root.join("dir");
            std::fs::remove_dir(&dir).unwrap();
            symlink(t.path().join("outside"), &dir).unwrap();
            let denied = |e: io::Error| e.raw_os_error() == Some(libc::EACCES);
            let victim = dir.join("victim");
            assert!(denied(r.open_file(&victim, libc::O_RDONLY, 0).unwrap_err()));
            assert!(denied(r.read_dir(&dir).unwrap_err()));
            assert!(denied(r.unlink(&victim, false).unwrap_err()));
            assert!(denied(r.rename(&victim, &root.join("got")).unwrap_err()));
            assert!(denied(r.copy(&victim, &root.join("got"), &|| false).unwrap_err()));
            std::fs::write(root.join("src"), b"s").unwrap();
            assert!(denied(r.copy(&root.join("src"), &dir.join("x"), &|| false).unwrap_err()));
            assert!(!t.path().join("outside/x").exists());
            assert!(denied(r.mkdir(&dir.join("made"), 0o777).unwrap_err()));
            assert!(denied(r.node(&victim).unwrap_err()));
            assert!(denied(r.metadata(&victim).unwrap_err()));
            assert!(denied(r.canonical(&victim).unwrap_err()));
            assert!(denied(r.read_small(&victim, 16).unwrap_err()));
            assert!(denied(r.write_small(&dir.join("new"), b"x", 16).unwrap_err()));
            assert!(!r.exists(&victim));
            assert_eq!(std::fs::read(t.path().join("outside/victim")).unwrap(), b"keep");
            assert!(!t.path().join("outside/made").exists() && !t.path().join("outside/new").exists());
            // An absolute link to a file outside, as the last name: not followed.
            symlink(t.path().join("secret"), root.join("s")).unwrap();
            assert!(denied(r.open_file(&root.join("s"), libc::O_RDONLY, 0).unwrap_err()));
            assert!(denied(r.node(&root.join("s")).unwrap_err()));
            assert!(denied(r.write_small(&root.join("s"), b"x", 16).unwrap_err()));
            assert!(r.symlink_metadata(&root.join("s")).unwrap().file_type().is_symlink());
            // Deleting the link deletes the link, not its target.
            r.unlink(&root.join("s"), false).unwrap();
            assert_eq!(std::fs::read(t.path().join("secret")).unwrap(), b"host");
        }
    }

    /// The walk itself refuses what a check made earlier would have let
    /// through: a relative path whose folder became a link out of the drive
    /// is refused by the kernel, not by a comparison of names. A link that
    /// stays inside the drive is followed with `openat2`, and refused by
    /// the walk without it, which follows none.
    #[test]
    fn the_kernel_refuses_the_escape_at_the_walk() {
        for (t, root, r) in both_walks() {
            let with_openat2 = r.openat2.load(Ordering::Relaxed);
            std::fs::remove_dir(root.join("dir")).unwrap();
            symlink(t.path().join("outside"), root.join("dir")).unwrap();
            let e = r.open_at(r.fd.as_fd(), Path::new("dir/victim"), libc::O_RDONLY, 0).unwrap_err();
            assert_eq!(e.raw_os_error(), Some(libc::EACCES));
            std::fs::create_dir(root.join("real")).unwrap();
            std::fs::write(root.join("real/f"), b"in").unwrap();
            symlink("real", root.join("alias")).unwrap();
            assert_eq!(r.open_at(r.fd.as_fd(), Path::new("alias/f"), libc::O_RDONLY, 0).is_ok(), with_openat2);
            assert_eq!(r.canonical(&root.join("alias/f")).ok(), with_openat2.then(|| root.join("real/f")));
        }
    }

    /// `ENOSYS` from `openat2` switches the root to the walk for good. A
    /// kernel with `openat2` cannot give it, so this checks the switch's
    /// state: off stays off, and the walk then answers alone.
    #[test]
    fn the_walk_stands_in_once_openat2_is_off() {
        let (_t, root, r) = drive();
        let r = r.with_openat2(false);
        std::fs::write(root.join("dir/f"), b"x").unwrap();
        assert_eq!(r.read_small(&root.join("dir/f"), 4).unwrap(), b"x");
        assert!(!r.openat2.load(Ordering::Relaxed), "not turned back on");
    }

    /// Status changes go to the file through its descriptor: permissions,
    /// times and extended attributes, on a file the program may not read.
    #[test]
    fn a_status_is_changed_through_the_descriptor() {
        for (_t, root, r) in both_walks() {
            let f = root.join("dir/f");
            std::fs::write(&f, b"x").unwrap();
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o200)).unwrap();
            let node = r.node(&f).unwrap();
            chmod(node.as_fd(), 0o444).unwrap();
            assert_eq!(std::fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o444);
            let when = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
            set_times(node.as_fd(), None, Some(when)).unwrap();
            assert_eq!(std::fs::metadata(&f).unwrap().modified().unwrap(), when);
            let name = CString::new("user.warpine.test").unwrap();
            chmod(node.as_fd(), 0o644).unwrap();
            if set_xattr(node.as_fd(), &name, b"abc").is_ok() {
                assert_eq!(get_xattr(node.as_fd(), &name, None).unwrap(), 3);
                let mut buf = [0u8; 8];
                assert_eq!(get_xattr(node.as_fd(), &name, Some(&mut buf)).unwrap(), 3);
                assert_eq!(&buf[..3], b"abc");
                let n = list_xattr(node.as_fd(), None).unwrap();
                let mut names = vec![0u8; n];
                list_xattr(node.as_fd(), Some(&mut names)).unwrap();
                assert!(names.split(|&b| b == 0).any(|n| n == name.as_bytes()));
                remove_xattr(node.as_fd(), &name).unwrap();
                assert!(get_xattr(node.as_fd(), &name, None).is_err());
            }
        }
    }

    /// Small files: regular files only, capped both ways, never through a
    /// link; a folder is made once, a link in its place refused.
    #[test]
    fn small_files_are_regular_capped_and_reached_beneath() {
        for (t, root, r) in both_walks() {
            let side = root.join("dir/.os2ea");
            r.ensure_dir(&side, 0o777).unwrap();
            r.ensure_dir(&side, 0o777).unwrap();
            let f = side.join("a.ea");
            r.write_small(&f, b"hello", 8).unwrap();
            r.write_small(&f, b"hi", 8).unwrap();
            assert_eq!(r.read_small(&f, 8).unwrap(), b"hi", "replaced, not overwritten in place");
            assert_eq!(r.write_small(&f, &[0; 9], 8).unwrap_err().raw_os_error(), Some(libc::EFBIG));
            std::fs::write(&f, [0u8; 9]).unwrap();
            assert_eq!(r.read_small(&f, 8).unwrap_err().raw_os_error(), Some(libc::EFBIG));
            assert!(r.read_small(&side, 8).is_err(), "a folder is no small file");
            // A link the host put in place of the sidecar folder.
            let other = root.join("other");
            std::fs::create_dir(&other).unwrap();
            symlink(t.path().join("outside"), other.join(".os2ea")).unwrap();
            assert!(r.ensure_dir(&other.join(".os2ea"), 0o777).is_err());
            assert!(r.write_small(&other.join(".os2ea/victim"), b"x", 8).is_err());
            assert_eq!(std::fs::read(t.path().join("outside/victim")).unwrap(), b"keep");
        }
    }

    /// Code review 2026-12-08: names that are not UTF-8 are listed.
    #[test]
    fn names_that_are_not_utf8_are_listed() {
        let (_t, root, r) = drive();
        let odd = OsStr::from_bytes(b"caf\xe9");
        std::fs::write(root.join("dir").join(odd), b"x").unwrap();
        assert_eq!(r.names(&root.join("dir")).unwrap(), [odd.to_os_string()]);
        assert_eq!(r.read_dir(&root.join("dir")).unwrap().len(), 1);
    }
}
