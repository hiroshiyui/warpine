// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Host file operations beneath a drive's root directory (ADR-0009
//! addendum): every path is reached from a descriptor of the root with
//! `openat2(RESOLVE_BENEATH | RESOLVE_NO_MAGICLINKS)` and the `*at` calls,
//! so the kernel itself keeps the walk inside the drive.
//!
//! The host directory backend (`vfs_hostdir.rs`) checks a path before it
//! uses it (canonicalized, compared with the root). Between the check and
//! the use the host user (or another program on the host) could put a
//! symbolic link in place of a directory on the path, and the use would
//! follow it out of the drive. Here the use walks the path again from the
//! root descriptor and fails (`EXDEV`, reported as access denied) where it
//! would leave the drive; the last name of a delete, rename or new
//! directory is never followed.
//!
//! Without `openat2` (Linux before 5.6, `ENOSYS`) a component-by-component
//! walk with `O_NOFOLLOW` stands in for it: no link is followed at all.

use std::ffi::{CString, OsStr};
use std::fs::{File, Metadata};
use std::io;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};

/// A drive's root, held open: the start of every walk.
#[derive(Debug)]
pub struct RootDir {
    fd: OwnedFd,
    root: PathBuf,
}

/// `path` as a C string (no interior NUL: OS/2 names cannot hold one).
fn c_path(path: &Path) -> io::Result<CString> {
    CString::new(path.as_os_str().as_bytes()).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))
}

/// The result of a libc call returning -1 on failure.
fn check(r: libc::c_int) -> io::Result<libc::c_int> {
    if r < 0 { Err(io::Error::last_os_error()) } else { Ok(r) }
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

impl RootDir {
    /// Hold `root` (a canonical directory) open.
    pub fn open(root: &Path) -> io::Result<RootDir> {
        let c = c_path(root)?;
        // SAFETY: `c` is a NUL-terminated path; the result is checked and,
        // when it is a descriptor, owned from here on.
        let fd = check(unsafe { libc::open(c.as_ptr(), libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC) })?;
        // SAFETY: `fd` was just opened and is owned by nobody else.
        Ok(RootDir { fd: unsafe { OwnedFd::from_raw_fd(fd) }, root: root.to_path_buf() })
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
            }).map_err(|e| escape_denied(e, rel))?;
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

    /// The directory holding `host` (its links resolved now, inside the
    /// drive) opened beneath the root, and `host`'s last name, which is
    /// not followed.
    fn parent_of(&self, host: &Path) -> io::Result<(OwnedFd, CString)> {
        let name = host.file_name().ok_or_else(|| io::Error::from_raw_os_error(libc::EINVAL))?;
        let parent = host.parent().ok_or_else(|| io::Error::from_raw_os_error(libc::EINVAL))?;
        let canon = parent.canonicalize()?;
        let rel = self.rel(&canon)?;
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
    /// permissions), both reached beneath the root.
    pub fn copy(&self, src: &Path, dst: &Path) -> io::Result<u64> {
        let mut from = self.open_file(src, libc::O_RDONLY, 0)?;
        let meta = from.metadata()?;
        if !meta.is_file() { return Err(io::Error::from_raw_os_error(libc::EISDIR)); }
        let (dir, name) = self.parent_of(dst)?;
        let rel = Path::new(OsStr::from_bytes(name.as_bytes()));
        let mut to = File::from(self.open_at(dir.as_fd(), rel,
            libc::O_WRONLY | libc::O_CREAT | libc::O_TRUNC | libc::O_NOFOLLOW, 0o666)?);
        let n = io::copy(&mut from, &mut to)?;
        to.set_permissions(meta.permissions())?;
        Ok(n)
    }

    /// The entries of directory `host` (opened beneath the root), each
    /// with its own metadata (a link's, not its target's): what
    /// `fs::read_dir` gives, without a path walk that could be redirected.
    pub fn read_dir(&self, host: &Path) -> io::Result<Vec<(String, Metadata)>> {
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
            let name = unsafe { std::ffi::CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes().to_vec();
            if name == b"." || name == b".." { continue; }
            let Ok(text) = String::from_utf8(name) else { continue };
            let one = Path::new(&text);
            if let Ok(fd) = self.open_at(dir.as_fd(), one, libc::O_PATH | libc::O_NOFOLLOW, 0)
                && let Ok(meta) = File::from(fd).metadata() {
                out.push((text, meta));
            }
        }
        // SAFETY: `stream` came from fdopendir and is closed once.
        unsafe { libc::closedir(stream) };
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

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

    #[test]
    fn files_and_folders_are_reached_beneath_the_root() {
        let (_t, root, r) = drive();
        let f = root.join("dir/a.txt");
        {
            use std::io::Write;
            let mut w = r.open_file(&f, libc::O_WRONLY | libc::O_CREAT, 0o666).unwrap();
            w.write_all(b"data").unwrap();
        }
        assert_eq!(r.copy(&f, &root.join("b.txt")).unwrap(), 4);
        assert_eq!(std::fs::read(root.join("b.txt")).unwrap(), b"data");
        r.mkdir(&root.join("new"), 0o777).unwrap();
        r.rename(&root.join("b.txt"), &root.join("new/c.txt")).unwrap();
        let names: Vec<String> = r.read_dir(&root.join("new")).unwrap().into_iter().map(|e| e.0).collect();
        assert_eq!(names, ["c.txt"]);
        r.unlink(&root.join("new/c.txt"), false).unwrap();
        r.unlink(&root.join("new"), true).unwrap();
        assert!(!root.join("new").exists());
        assert!(r.open_file(&root.join("../secret"), libc::O_RDONLY, 0).is_err(), "no climbing");
    }

    /// A folder of the drive swapped for a link out of it after the check:
    /// opening, listing, copying, renaming, deleting and making folders
    /// through it are refused, and nothing outside changes.
    #[test]
    fn a_link_swapped_in_never_leads_out_of_the_drive() {
        let (t, root, r) = drive();
        let dir = root.join("dir");
        std::fs::remove_dir(&dir).unwrap();
        symlink(t.path().join("outside"), &dir).unwrap();
        let denied = |e: io::Error| e.raw_os_error() == Some(libc::EACCES);
        assert!(denied(r.open_file(&dir.join("victim"), libc::O_RDONLY, 0).unwrap_err()));
        assert!(denied(r.read_dir(&dir).unwrap_err()));
        // The parent of these is resolved now: canonicalize leaves the
        // drive, which `rel` refuses.
        assert!(r.unlink(&dir.join("victim"), false).is_err());
        assert!(r.rename(&dir.join("victim"), &root.join("got")).is_err());
        assert!(r.copy(&dir.join("victim"), &root.join("got")).is_err());
        assert!(r.mkdir(&dir.join("made"), 0o777).is_err());
        assert_eq!(std::fs::read(t.path().join("outside/victim")).unwrap(), b"keep");
        assert!(!t.path().join("outside/made").exists());
        // An absolute link to a file outside, as the last name: not followed.
        symlink(t.path().join("secret"), root.join("s")).unwrap();
        assert!(r.open_file(&root.join("s"), libc::O_RDONLY, 0).is_err());
        // Deleting the link deletes the link, not its target.
        r.unlink(&root.join("s"), false).unwrap();
        assert!(t.path().join("secret").exists());
    }

    /// The walk itself refuses what a check made earlier would have let
    /// through: a relative path whose folder became a link out of the drive
    /// is refused by the kernel, not by a comparison of names.
    #[test]
    fn the_kernel_refuses_the_escape_at_the_walk() {
        let (t, root, r) = drive();
        std::fs::remove_dir(root.join("dir")).unwrap();
        symlink(t.path().join("outside"), root.join("dir")).unwrap();
        let e = r.open_at(r.fd.as_fd(), Path::new("dir/victim"), libc::O_RDONLY, 0).unwrap_err();
        assert_eq!(e.raw_os_error(), Some(libc::EACCES));
        // A link that stays inside the drive is followed.
        std::fs::create_dir(root.join("real")).unwrap();
        std::fs::write(root.join("real/f"), b"in").unwrap();
        symlink("real", root.join("alias")).unwrap();
        assert!(r.open_at(r.fd.as_fd(), Path::new("alias/f"), libc::O_RDONLY, 0).is_ok());
    }
}
