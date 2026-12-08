// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Hidden, system and archive, kept beside a host file (ADR-0091).
//!
//! Linux has no counterpart of OS/2's `FILE_HIDDEN`, `FILE_SYSTEM` and
//! `FILE_ARCHIVED`, so the host-directory VFS (`vfs_hostdir.rs`) keeps
//! them itself, as one byte:
//! - in the extended attribute `user.warpine.attr` where the filesystem
//!   has extended attributes (outside the `user.os2.ea.` names that hold
//!   OS/2 EAs, so `DosEnumAttribute` does not see it);
//! - else in the sidecar file `.os2ea/<name>.attr`, next to the EA sidecar
//!   `.os2ea/<name>.ea`.
//!
//! Nothing stored means the default: archived for a file, nothing for a
//! directory, as before. Storing the default removes the byte.
//! `FILE_READONLY` stays the host's write permission bits, and
//! `FILE_DIRECTORY` the file's kind.
//!
//! Neither store goes by the file's name (code review 2026-12-08): the
//! extended attribute is read and written through a descriptor of the
//! file, and the sidecar beneath the drive's root, as a regular file of
//! one byte, never through a link (`vfs_beneath.rs`).

use std::ffi::CString;
use std::os::fd::BorrowedFd;
use std::path::{Path, PathBuf};

use super::vfs::FileAttribute;
use super::vfs_beneath::{self, RootDir};

/// The attributes kept here.
pub const KEPT: u32 = FileAttribute::HIDDEN.0 | FileAttribute::SYSTEM.0 | FileAttribute::ARCHIVE.0;
/// The extended attribute that holds them.
pub const ATTR_XATTR: &str = "user.warpine.attr";
/// The folder of sidecar files (EAs and attributes) where there are no
/// extended attributes; never shown to OS/2 programs.
pub const SIDECAR_DIR: &str = ".os2ea";
/// The largest sidecar of attributes: its one byte.
const SIDECAR_LEN: usize = 1;

/// Where a file's byte is kept.
pub enum Store<'a> {
    /// In the extended attribute of the file open as this descriptor (an
    /// `O_PATH` one will do).
    Xattr(BorrowedFd<'a>),
    /// In the sidecar beside host file `.1`, reached beneath drive root
    /// `.0`. The drive's root has none (its sidecar folder would lie
    /// outside the drive): nothing is kept for it.
    Sidecar(&'a RootDir, &'a Path),
}

/// The kept attributes of something with no byte stored.
pub fn default_kept(is_dir: bool) -> u32 {
    if is_dir { 0 } else { FileAttribute::ARCHIVE.0 }
}

/// The sidecar of `host`'s attributes: `.os2ea/<name>.attr` beside it.
pub fn sidecar_path(host: &Path) -> Option<PathBuf> {
    let mut name = host.file_name()?.to_os_string();
    name.push(".attr");
    Some(host.parent()?.join(SIDECAR_DIR).join(name))
}

/// The sidecar of `host` inside drive `root`; `None` for the root itself.
fn sidecar_in(root: &RootDir, host: &Path) -> Option<PathBuf> {
    if host == root.root() { return None; }
    sidecar_path(host)
}

/// The byte stored in `store`, masked to [`KEPT`]; `None` when there is
/// none (or it is not one byte).
pub fn read(store: &Store<'_>) -> Option<u32> {
    let byte = match *store {
        Store::Xattr(fd) => {
            let name = CString::new(ATTR_XATTR).ok()?;
            let mut buf = [0u8; 2];
            if vfs_beneath::get_xattr(fd, &name, Some(&mut buf)).ok()? != 1 { return None; }
            buf[0]
        }
        Store::Sidecar(root, host) => {
            let data = root.read_small(&sidecar_in(root, host)?, SIDECAR_LEN).ok()?;
            if data.len() != 1 { return None; }
            data[0]
        }
    };
    Some(u32::from(byte) & KEPT)
}

/// Keep `attrs` (masked to [`KEPT`]) in `store`; the default removes the
/// byte. Errors when it cannot be stored.
pub fn write(store: &Store<'_>, is_dir: bool, attrs: u32) -> std::io::Result<()> {
    let attrs = attrs & KEPT;
    let keep = attrs != default_kept(is_dir);
    match *store {
        Store::Xattr(fd) => {
            let name = CString::new(ATTR_XATTR)?;
            let done = if keep {
                vfs_beneath::set_xattr(fd, &name, &[attrs as u8])
            } else {
                vfs_beneath::remove_xattr(fd, &name)
            };
            match done {
                Err(e) if keep || e.raw_os_error() != Some(libc::ENODATA) => Err(e),
                _ => Ok(()),
            }
        }
        Store::Sidecar(root, host) => {
            let Some(side) = sidecar_in(root, host) else {
                return if keep { Err(std::io::Error::from_raw_os_error(libc::EACCES)) } else { Ok(()) };
            };
            if keep {
                if let Some(dir) = side.parent() { root.ensure_dir(dir, 0o777)?; }
                root.write_small(&side, &[attrs as u8], SIDECAR_LEN)
            } else {
                match root.unlink(&side, false) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                    _ => Ok(()),
                }
            }
        }
    }
}

/// `host_attrs` (from the host's metadata) with the kept attributes put
/// in: the stored byte, or the default.
pub fn apply(host_attrs: u32, stored: Option<u32>, is_dir: bool) -> u32 {
    (host_attrs & !KEPT) | stored.unwrap_or_else(|| default_kept(is_dir))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::AsFd;

    const H: u32 = FileAttribute::HIDDEN.0;
    const S: u32 = FileAttribute::SYSTEM.0;
    const A: u32 = FileAttribute::ARCHIVE.0;
    const R: u32 = FileAttribute::READONLY.0;

    #[test]
    fn defaults_and_application() {
        assert_eq!(apply(R | A, None, false), R | A, "a file: archived");
        assert_eq!(apply(FileAttribute::DIRECTORY.0, None, true), FileAttribute::DIRECTORY.0);
        assert_eq!(apply(R | A, Some(H), false), R | H, "the stored byte replaces the default");
        assert_eq!(apply(0, Some(H | S | A), false), H | S | A);
    }

    /// A drive holding `f.txt` and folder `D`, inside a folder of its own
    /// (so its parent's sidecar folder can be looked for).
    fn drive() -> (tempfile::TempDir, PathBuf, RootDir) {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap().join("drive");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("f.txt"), b"x").unwrap();
        std::fs::create_dir(root.join("D")).unwrap();
        let r = RootDir::open(&root).unwrap();
        (d, root, r)
    }

    /// Both stores keep the byte, remove it for the default, and read
    /// nothing malformed.
    #[test]
    fn the_byte_is_kept_and_removed() {
        let (_d, root, r) = drive();
        let f = root.join("f.txt");
        // The sidecar.
        let side = Store::Sidecar(&r, &f);
        assert_eq!(read(&side), None);
        write(&side, false, H | S | R).unwrap();
        assert_eq!(read(&side), Some(H | S), "read-only is not kept here");
        assert!(sidecar_path(&f).unwrap().exists());
        write(&side, false, A).unwrap();
        assert_eq!(read(&side), None, "the default removes it");
        assert!(!sidecar_path(&f).unwrap().exists());
        std::fs::write(sidecar_path(&f).unwrap(), [H as u8, 0]).unwrap();
        assert_eq!(read(&side), None, "two bytes: malformed");
        std::fs::write(sidecar_path(&f).unwrap(), [0xFF]).unwrap();
        assert_eq!(read(&side), Some(KEPT), "masked");
        // The extended attribute, where the filesystem has them.
        let node = r.node(&f).unwrap();
        let xattr = Store::Xattr(node.as_fd());
        if write(&xattr, false, H).is_ok() {
            assert_eq!(read(&xattr), Some(H));
            write(&xattr, false, A).unwrap();
            assert_eq!(read(&xattr), None);
            write(&xattr, false, A).unwrap();
        }
        // A directory's default is nothing.
        let dir = root.join("D");
        write(&Store::Sidecar(&r, &dir), true, 0).unwrap();
        assert_eq!(read(&Store::Sidecar(&r, &dir)), None);
        // The root keeps nothing: its sidecar would lie outside the drive.
        assert_eq!(read(&Store::Sidecar(&r, &root)), None);
        write(&Store::Sidecar(&r, &root), true, 0).unwrap();
        assert!(write(&Store::Sidecar(&r, &root), true, H).is_err());
        assert!(!root.parent().unwrap().join(SIDECAR_DIR).exists());
    }

    /// Code review 2026-12-08: the sidecar was written by name, so a link
    /// the host put in its place (or in place of its folder) led the write
    /// out of the drive.
    #[test]
    fn a_sidecar_is_never_written_through_a_link() {
        let (_d, root, r) = drive();
        let outside = tempfile::tempdir().unwrap();
        let victim = outside.path().join("victim");
        std::fs::write(&victim, b"keep").unwrap();
        let f = root.join("f.txt");
        std::fs::create_dir(root.join(SIDECAR_DIR)).unwrap();
        std::os::unix::fs::symlink(&victim, sidecar_path(&f).unwrap()).unwrap();
        assert!(write(&Store::Sidecar(&r, &f), false, H).is_err());
        assert_eq!(read(&Store::Sidecar(&r, &f)), None, "nor read through it");
        let g = root.join("D/g.txt");
        std::fs::write(&g, b"x").unwrap();
        std::os::unix::fs::symlink(outside.path(), root.join("D").join(SIDECAR_DIR)).unwrap();
        assert!(write(&Store::Sidecar(&r, &g), false, H).is_err());
        assert_eq!(std::fs::read(&victim).unwrap(), b"keep");
        assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 1, "nothing made outside");
    }
}
