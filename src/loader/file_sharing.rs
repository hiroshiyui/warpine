// SPDX-License-Identifier: GPL-3.0-or-later
//! Locks of the host's kernel on open files (ADR-0247 decision 3): the
//! ranges a program locks (`DosSetFileLocks`), and the sharing modes of
//! `DosOpen`, which hold for every program of the computer.
//!
//! Both are open-file-description locks: they belong to the open file, go to
//! a child with its descriptor, and vanish when the last descriptor closes,
//! so also when a process is killed. The kernel stops nobody by them (they
//! are advisory): Warpine's processes ask before they open, read, write,
//! delete or move.
//!
//! An open file says how it is used by read locks on five bytes past any
//! file's end ([`FIRST_BYTE`]): that it is open, that it reads, that it
//! writes, that it denies others reading, that it denies them writing. Read
//! locks never exclude one another, so each open sets its own; what the
//! others set is asked with a lock that is not taken (`F_OFD_GETLK`).

use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;

use super::vfs::{OpenMode, SharingMode};

/// The first of the bytes that say how a file is used. The ranges programs
/// lock end before it ([`clip`]).
pub const FIRST_BYTE: u64 = i64::MAX as u64 - 16;

/// What an open file says of itself, each a byte from [`FIRST_BYTE`] on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mark {
    Open = 0,
    Reads = 1,
    Writes = 2,
    DeniesRead = 3,
    DeniesWrite = 4,
}

const MARKS: u64 = 5;

/// Times an open that met another at the same moment tries again, and the
/// longest wait before each.
const RACE_TRIES: u32 = 8;
const RACE_WAIT_MAX_US: u32 = 4000;

/// Why the marks were not set.
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    /// Another open file's use and this one's exclude each other.
    Violation,
    /// The host's file system has no such locks, or the file is open for
    /// writing only: the caller's own table is all there is.
    Unsupported,
}

/// What a call by name wants to do with a file that may be open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathUse {
    /// Read it, whatever others do with it.
    Read,
    /// Read its information: as an open to read that denies writing.
    Query,
    /// Change its information: nobody else may have it open.
    Change,
    /// Delete, move or replace it: nobody at all may have it open.
    Remove,
}

fn off_t_of(v: u64) -> libc::off_t {
    libc::off_t::try_from(v).unwrap_or(libc::off_t::MAX)
}

/// `offset` and `len` cut to the bytes a program may lock; `None` when
/// nothing is left (a length of 0 would mean "to the end" to the host).
fn clip(offset: u64, len: u64) -> Option<(u64, u64)> {
    let len = len.min(FIRST_BYTE.saturating_sub(offset));
    (len > 0).then_some((offset, len))
}

/// One call of the host about an open-file-description lock; the lock it
/// left in the structure.
fn ofd(file: &File, command: libc::c_int, kind: libc::c_int, offset: u64, len: u64) -> io::Result<libc::flock> {
    let mut lock = libc::flock {
        l_type: kind as libc::c_short,
        l_whence: libc::SEEK_SET as libc::c_short,
        l_start: off_t_of(offset),
        l_len: off_t_of(len),
        l_pid: 0,
    };
    // SAFETY: a live flock for the call, on a descriptor `file` owns; the
    // open-file-description commands need l_pid 0.
    if unsafe { libc::fcntl(file.as_raw_fd(), command, &mut lock) } < 0 { return Err(io::Error::last_os_error()); }
    Ok(lock)
}

/// Whether another open file holds a lock on the range that excludes a
/// write lock (`write`) or a read lock. A host that cannot say: no.
fn held_by_others(file: &File, offset: u64, len: u64, write: bool) -> bool {
    let kind = if write { libc::F_WRLCK } else { libc::F_RDLCK };
    ofd(file, libc::F_OFD_GETLK, kind, offset, len).is_ok_and(|l| l.l_type != libc::F_UNLCK as libc::c_short)
}

/// Lock the range for `file` without waiting: a read lock (`shared`) or a
/// write lock. `false`: another open file holds it.
pub fn lock_range(file: &File, offset: u64, len: u64, shared: bool) -> io::Result<bool> {
    let Some((offset, len)) = clip(offset, len) else { return Ok(true) };
    let kind = if shared { libc::F_RDLCK } else { libc::F_WRLCK };
    match ofd(file, libc::F_OFD_SETLK, kind, offset, len) {
        Ok(_) => Ok(true),
        Err(e) if matches!(e.raw_os_error(), Some(libc::EACCES | libc::EAGAIN)) => Ok(false),
        Err(e) => Err(e),
    }
}

/// Let go what `file` holds of the range.
pub fn unlock_range(file: &File, offset: u64, len: u64) -> io::Result<()> {
    let Some((offset, len)) = clip(offset, len) else { return Ok(()) };
    ofd(file, libc::F_OFD_SETLK, libc::F_UNLCK, offset, len).map(|_| ())
}

/// Whether `len` bytes from `offset` may be read (`write`: written) through
/// `file`: no other open file holds a lock there that forbids it, as
/// `DosRead` and `DosWrite` refuse with `ERROR_LOCK_VIOLATION`. A shared
/// lock forbids writing, an exclusive one both; the file's own locks never
/// stand in its way.
pub fn range_is_free(file: &File, offset: u64, len: u64, write: bool) -> bool {
    clip(offset, len).is_none_or(|(offset, len)| !held_by_others(file, offset, len, write))
}

/// Whether another open file has set `mark`.
fn set_by_others(file: &File, mark: Mark) -> bool {
    held_by_others(file, FIRST_BYTE + mark as u64, 1, true)
}

fn reads(mode: OpenMode) -> bool { mode != OpenMode::WriteOnly }
fn writes(mode: OpenMode) -> bool { mode != OpenMode::ReadOnly }
fn denies_read(sharing: SharingMode) -> bool { matches!(sharing, SharingMode::DenyReadWrite | SharingMode::DenyRead) }
fn denies_write(sharing: SharingMode) -> bool { matches!(sharing, SharingMode::DenyReadWrite | SharingMode::DenyWrite) }

/// Whether two opens of one file can stand beside each other.
pub fn compatible(a: (OpenMode, SharingMode), b: (OpenMode, SharingMode)) -> bool {
    let allows = |by: SharingMode, mode: OpenMode| {
        !(denies_read(by) && reads(mode)) && !(denies_write(by) && writes(mode))
    };
    allows(a.1, b.0) && allows(b.1, a.0)
}

/// Whether the other open files' marks exclude an open with `mode` and
/// `sharing`.
fn excluded(file: &File, mode: OpenMode, sharing: SharingMode) -> bool {
    [(reads(mode), Mark::DeniesRead), (writes(mode), Mark::DeniesWrite),
     (denies_read(sharing), Mark::Reads), (denies_write(sharing), Mark::Writes)]
        .into_iter().any(|(asked, mark)| asked && set_by_others(file, mark))
}

/// Give back all `file` holds: its marks and the ranges locked. Closing its
/// descriptor does so too, but not at once when another thread is starting a
/// process: that has a copy of every descriptor until it runs its program.
pub fn release(file: &File) {
    const TO_THE_END: u64 = 0;
    let _ = ofd(file, libc::F_OFD_SETLK, libc::F_UNLCK, 0, TO_THE_END);
}

/// Take the marks off `file`.
fn clear(file: &File) {
    let _ = ofd(file, libc::F_OFD_SETLK, libc::F_UNLCK, FIRST_BYTE, MARKS);
}

/// Set `file`'s marks for an open with `mode` and `sharing`, in place of any
/// it has, unless another open file excludes it.
///
/// The marks are set and then the others' asked, so that of two opens at one
/// moment at least one sees the other. Both may: each then takes its marks
/// off and tries again after a time of its own.
pub fn claim(file: &File, mode: OpenMode, sharing: SharingMode) -> Result<(), Refused> {
    for attempt in 0..RACE_TRIES {
        if excluded(file, mode, sharing) { return Err(Refused::Violation); }
        clear(file);
        for (set, mark) in [(true, Mark::Open), (reads(mode), Mark::Reads), (writes(mode), Mark::Writes),
                            (denies_read(sharing), Mark::DeniesRead), (denies_write(sharing), Mark::DeniesWrite)] {
            if set && ofd(file, libc::F_OFD_SETLK, libc::F_RDLCK, FIRST_BYTE + mark as u64, 1).is_err() {
                clear(file);
                return Err(Refused::Unsupported);
            }
        }
        if !excluded(file, mode, sharing) { return Ok(()); }
        clear(file);
        // A different wait in every process and at every try.
        let salt = std::process::id().wrapping_mul(2_654_435_761).rotate_left(attempt * 5) ^ file.as_raw_fd() as u32;
        std::thread::sleep(std::time::Duration::from_micros(u64::from(salt % RACE_WAIT_MAX_US)));
    }
    Err(Refused::Violation)
}

/// Whether the open files of the computer let a call by name use the file
/// that `probe`, an open file of the caller's without marks, was opened from.
pub fn allows(probe: &File, wanted: PathUse) -> bool {
    match wanted {
        PathUse::Read => !excluded(probe, OpenMode::ReadOnly, SharingMode::DenyNone),
        PathUse::Query => !excluded(probe, OpenMode::ReadOnly, SharingMode::DenyWrite),
        PathUse::Change | PathUse::Remove => !set_by_others(probe, Mark::Open),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODES: [OpenMode; 3] = [OpenMode::ReadOnly, OpenMode::WriteOnly, OpenMode::ReadWrite];
    const SHARINGS: [SharingMode; 4] = [SharingMode::DenyReadWrite, SharingMode::DenyWrite, SharingMode::DenyRead, SharingMode::DenyNone];

    fn two() -> (tempfile::NamedTempFile, File, File) {
        let t = tempfile::NamedTempFile::new().unwrap();
        let open = || File::options().read(true).write(true).open(t.path()).unwrap();
        let (a, b) = (open(), open());
        (t, a, b)
    }

    /// The table of `DosOpen`'s sharing modes, by the host's locks as by the
    /// comparison within a process.
    #[test]
    fn every_pair_of_opens_is_decided_alike_both_ways() {
        let (_t, a, b) = two();
        for m1 in MODES { for s1 in SHARINGS {
            claim(&a, m1, s1).unwrap();
            for m2 in MODES { for s2 in SHARINGS {
                let fits = compatible((m1, s1), (m2, s2));
                assert_eq!(claim(&b, m2, s2).is_ok(), fits, "{m1:?} {s1:?} then {m2:?} {s2:?}");
                clear(&b);
            } }
        } }
        assert!(!compatible((OpenMode::ReadOnly, SharingMode::DenyReadWrite), (OpenMode::ReadOnly, SharingMode::DenyNone)));
        assert!(compatible((OpenMode::ReadOnly, SharingMode::DenyWrite), (OpenMode::ReadOnly, SharingMode::DenyNone)));
        assert!(!compatible((OpenMode::ReadOnly, SharingMode::DenyWrite), (OpenMode::WriteOnly, SharingMode::DenyNone)));
        assert!(compatible((OpenMode::ReadOnly, SharingMode::DenyRead), (OpenMode::WriteOnly, SharingMode::DenyNone)));
    }

    #[test]
    fn the_marks_go_with_the_last_descriptor() {
        let (_t, a, b) = two();
        claim(&a, OpenMode::ReadWrite, SharingMode::DenyReadWrite).unwrap();
        // As a child has it: the same open file, by another descriptor.
        let inherited = a.try_clone().unwrap();
        drop(a);
        assert_eq!(claim(&b, OpenMode::ReadOnly, SharingMode::DenyNone), Err(Refused::Violation));
        assert!(!allows(&b, PathUse::Remove) && !allows(&b, PathUse::Query));
        claim(&inherited, OpenMode::ReadOnly, SharingMode::DenyNone).unwrap();
        assert!(allows(&b, PathUse::Query), "a reader stands in nobody's way");
        assert!(!allows(&b, PathUse::Change));
        drop(inherited);
        assert!(allows(&b, PathUse::Remove));
        claim(&b, OpenMode::ReadOnly, SharingMode::DenyReadWrite).unwrap();
    }

    /// A copy of the descriptor, as a process being started has for a
    /// moment, holds nothing of a file given back.
    #[test]
    fn a_file_given_back_is_free_whoever_has_a_copy() {
        let (_t, a, b) = two();
        let copy = a.try_clone().unwrap();
        claim(&a, OpenMode::ReadWrite, SharingMode::DenyReadWrite).unwrap();
        assert!(lock_range(&a, 0, 10, false).unwrap());
        release(&a);
        drop(a);
        assert!(allows(&b, PathUse::Remove) && range_is_free(&b, 0, 10, true));
        claim(&b, OpenMode::ReadWrite, SharingMode::DenyReadWrite).unwrap();
        drop(copy);
    }

    #[test]
    fn ranges_a_program_locks_stay_off_the_marks() {
        let (_t, a, b) = two();
        claim(&a, OpenMode::ReadWrite, SharingMode::DenyNone).unwrap();
        // The whole file and beyond, exclusively, by both in turn.
        assert!(lock_range(&a, 0, u64::MAX, false).unwrap());
        claim(&b, OpenMode::ReadWrite, SharingMode::DenyNone).unwrap();
        assert!(!lock_range(&b, 5, 1, true).unwrap());
        assert!(!range_is_free(&b, 5, 1, false));
        assert!(range_is_free(&a, 5, 1, true), "its own lock");
        unlock_range(&a, 0, u64::MAX).unwrap();
        assert!(!allows(&b, PathUse::Remove), "still open");
        assert!(lock_range(&b, u64::MAX - 1, 1, false).unwrap(), "nothing to lock");
        assert!(lock_range(&b, 7, 0, false).unwrap(), "an empty range is none, not all");
        assert!(range_is_free(&a, 7, 100, true));
    }

    #[test]
    fn of_many_opens_at_one_moment_one_gets_the_file() {
        for _ in 0..20 {
            let t = tempfile::NamedTempFile::new().unwrap();
            let start = std::sync::Barrier::new(4);
            let got: Vec<Option<File>> = std::thread::scope(|s| {
                let all: Vec<_> = (0..4).map(|_| s.spawn(|| {
                    let f = File::open(t.path()).unwrap();
                    start.wait();
                    claim(&f, OpenMode::ReadOnly, SharingMode::DenyReadWrite).is_ok().then_some(f)
                })).collect();
                all.into_iter().map(|h| h.join().unwrap()).collect()
            });
            assert_eq!(got.iter().flatten().count(), 1);
        }
    }

    #[test]
    fn a_descriptor_that_only_writes_cannot_be_marked() {
        let (t, _a, _b) = two();
        let w = File::options().write(true).open(t.path()).unwrap();
        assert_eq!(claim(&w, OpenMode::WriteOnly, SharingMode::DenyNone), Err(Refused::Unsupported));
    }
}
