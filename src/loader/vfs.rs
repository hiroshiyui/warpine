// SPDX-License-Identifier: GPL-3.0-or-later
//
// OS/2 Virtual Filesystem trait, DriveManager, and associated types.
//
// The VfsBackend trait defines the correctness boundary for OS/2 filesystem
// operations with HPFS semantics. Every valid OS/2 filesystem operation must
// succeed with correct behavior; invalid operations return proper OS/2 error
// codes, never crashes. The only failure mode is the host side failing
// (disk full, permissions, etc.).
//
// See doc/developer_guide.md "Filesystem I/O Design" for architecture details.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};

use super::constants::{FIL_STANDARD, FH_STATE_NOT_INHERITED, OPEN_FLAGS_NOINHERIT, OPEN_FLAGS_PROTECTED_HANDLE};
use super::file_sharing::PathUse;

// ── OS/2 Error Type ──

/// OS/2 API error code.
///
/// Wraps a `u32` matching the OS/2 error code numbering (0 = NO_ERROR).
/// Use `.0` to extract the raw code for returning to guest RAX.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Os2Error(pub u32);

impl Os2Error {
    pub const NO_ERROR: Self = Self(0);
    pub const INVALID_FUNCTION: Self = Self(1);
    pub const FILE_NOT_FOUND: Self = Self(2);
    pub const PATH_NOT_FOUND: Self = Self(3);
    pub const TOO_MANY_OPEN_FILES: Self = Self(4);
    pub const ACCESS_DENIED: Self = Self(5);
    pub const INVALID_HANDLE: Self = Self(6);
    pub const INVALID_ACCESS: Self = Self(12);
    pub const NOT_ENOUGH_MEMORY: Self = Self(8);
    pub const INVALID_DRIVE: Self = Self(15);
    pub const CURRENT_DIRECTORY: Self = Self(16);
    pub const NOT_SAME_DEVICE: Self = Self(17);
    pub const NO_MORE_FILES: Self = Self(18);
    pub const WRITE_PROTECT: Self = Self(19);
    pub const WRITE_FAULT: Self = Self(29);
    pub const SHARING_VIOLATION: Self = Self(32);
    pub const LOCK_VIOLATION: Self = Self(33);
    pub const FILE_EXISTS: Self = Self(80);
    pub const CANNOT_MAKE: Self = Self(82);
    pub const INVALID_PARAMETER: Self = Self(87);
    pub const OPEN_FAILED: Self = Self(110);
    pub const BUFFER_OVERFLOW: Self = Self(111);
    pub const INTERRUPT: Self = Self(95);
    pub const DISK_FULL: Self = Self(112);
    pub const NO_MORE_SEARCH_HANDLES: Self = Self(113);
    pub const INVALID_TARGET_HANDLE: Self = Self(114);
    pub const INVALID_LEVEL: Self = Self(124);
    pub const NEGATIVE_SEEK: Self = Self(131);
    pub const SEEK_ON_DEVICE: Self = Self(132);
    pub const CANCEL_VIOLATION: Self = Self(173);
    pub const INVALID_NAME: Self = Self(super::constants::ERROR_INVALID_NAME);
    pub const FILENAME_EXCED_RANGE: Self = Self(206);
    pub const PIPE_NOT_CONNECTED: Self = Self(233);
    pub const CIRCULARITY_REQUESTED: Self = Self(250);
    pub const DIRECTORY: Self = Self(267);
    pub const DIRECTORY_IN_CDS: Self = Self(251);
    pub const EA_NOT_FOUND: Self = Self(254);
}

impl fmt::Debug for Os2Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self.0 {
            0 => "NO_ERROR",
            1 => "INVALID_FUNCTION",
            2 => "FILE_NOT_FOUND",
            3 => "PATH_NOT_FOUND",
            4 => "TOO_MANY_OPEN_FILES",
            5 => "ACCESS_DENIED",
            6 => "INVALID_HANDLE",
            12 => "INVALID_ACCESS",
            8 => "NOT_ENOUGH_MEMORY",
            15 => "INVALID_DRIVE",
            16 => "CURRENT_DIRECTORY",
            17 => "NOT_SAME_DEVICE",
            18 => "NO_MORE_FILES",
            19 => "WRITE_PROTECT",
            29 => "WRITE_FAULT",
            32 => "SHARING_VIOLATION",
            33 => "LOCK_VIOLATION",
            80 => "FILE_EXISTS",
            82 => "CANNOT_MAKE",
            87 => "INVALID_PARAMETER",
            110 => "OPEN_FAILED",
            111 => "BUFFER_OVERFLOW",
            112 => "DISK_FULL",
            113 => "NO_MORE_SEARCH_HANDLES",
            114 => "INVALID_TARGET_HANDLE",
            124 => "INVALID_LEVEL",
            131 => "NEGATIVE_SEEK",
            132 => "SEEK_ON_DEVICE",
            173 => "CANCEL_VIOLATION",
            206 => "FILENAME_EXCED_RANGE",
            233 => "PIPE_NOT_CONNECTED",
            250 => "CIRCULARITY_REQUESTED",
            251 => "DIRECTORY_IN_CDS",
            254 => "EA_NOT_FOUND",
            _ => return write!(f, "Os2Error({})", self.0),
        };
        write!(f, "Os2Error({}={})", self.0, name)
    }
}

impl std::error::Error for Os2Error {}

impl Os2Error {
    /// The OS/2 error `e` carries, or the one for the host's.
    pub fn of_host(e: &std::io::Error) -> Self {
        e.get_ref().and_then(|inner| inner.downcast_ref::<Os2Error>()).copied()
            .unwrap_or_else(|| super::vfs_hostdir::HostDirBackend::map_io_error(e))
    }
}

impl fmt::Display for Os2Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "OS/2 error {}", self.0)
    }
}

pub type VfsResult<T> = Result<T, Os2Error>;

// ── OS/2 Data Types ──

/// File access mode (DosOpen fsOpenMode bits 0-2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenMode {
    ReadOnly = 0,
    WriteOnly = 1,
    ReadWrite = 2,
}

impl OpenMode {
    pub fn from_raw(fs_open_mode: u32) -> VfsResult<Self> {
        match fs_open_mode & 0x07 {
            0 => Ok(OpenMode::ReadOnly),
            1 => Ok(OpenMode::WriteOnly),
            2 => Ok(OpenMode::ReadWrite),
            _ => Err(Os2Error::INVALID_ACCESS),
        }
    }
}

/// File sharing mode (DosOpen fsOpenMode bits 4-6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SharingMode {
    /// Deny read and write access to others.
    DenyReadWrite = 0x10,
    /// Deny write access to others.
    DenyWrite = 0x20,
    /// Deny read access to others.
    DenyRead = 0x30,
    /// Allow full access to others.
    DenyNone = 0x40,
}

impl SharingMode {
    /// Any other value, 0 included, is invalid (Control Program Reference).
    pub fn from_raw(fs_open_mode: u32) -> VfsResult<Self> {
        match fs_open_mode & 0x70 {
            0x10 => Ok(SharingMode::DenyReadWrite),
            0x20 => Ok(SharingMode::DenyWrite),
            0x30 => Ok(SharingMode::DenyRead),
            0x40 => Ok(SharingMode::DenyNone),
            _ => Err(Os2Error::INVALID_PARAMETER),
        }
    }
}

/// What to do if the file already exists (DosOpen fsOpenFlags bits 0-3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExistAction {
    /// Fail if file exists.
    Fail = 0,
    /// Open the existing file.
    Open = 1,
    /// Replace (truncate) the existing file.
    Replace = 2,
}

/// What to do if the file does not exist (DosOpen fsOpenFlags bits 4-7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewAction {
    /// Fail if file does not exist.
    Fail = 0,
    /// Create the file.
    Create = 1,
}

/// Combined open flags parsed from DosOpen fsOpenFlags parameter.
#[derive(Debug, Clone, Copy)]
pub struct OpenFlags {
    pub exist_action: ExistAction,
    pub new_action: NewAction,
}

impl OpenFlags {
    /// A program's `fsOpenFlags`: an action it does not define, or one of
    /// the reserved bits past them, is `ERROR_INVALID_PARAMETER`.
    pub fn checked(fs_open_flags: u32) -> VfsResult<Self> {
        if fs_open_flags & 0x0F > 2 || fs_open_flags >> 4 > 1 { return Err(Os2Error::INVALID_PARAMETER); }
        Ok(Self::from_raw(fs_open_flags))
    }

    /// Flags of Warpine's own, known to be good.
    pub fn from_raw(fs_open_flags: u32) -> Self {
        let exist_action = match fs_open_flags & 0x0F {
            0 => ExistAction::Fail,
            1 => ExistAction::Open,
            2 => ExistAction::Replace,
            _ => ExistAction::Fail,
        };
        let new_action = match (fs_open_flags >> 4) & 0x0F {
            0 => NewAction::Fail,
            1 => NewAction::Create,
            _ => NewAction::Fail,
        };
        OpenFlags { exist_action, new_action }
    }
}

/// What DosOpen actually did (returned via pulAction).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenAction {
    /// File existed and was opened.
    Existed = 1,
    /// File did not exist and was created.
    Created = 2,
    /// File existed and was replaced.
    Replaced = 3,
}

/// Seek origin for DosSetFilePtr.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeekMode {
    /// Seek from beginning of file.
    Begin = 0,
    /// Seek from current position.
    Current = 1,
    /// Seek from end of file.
    End = 2,
}

impl SeekMode {
    pub fn from_raw(mode: u32) -> VfsResult<Self> {
        match mode {
            0 => Ok(SeekMode::Begin),
            1 => Ok(SeekMode::Current),
            2 => Ok(SeekMode::End),
            _ => Err(Os2Error::INVALID_PARAMETER),
        }
    }
}

/// OS/2 file attributes (bitflags).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FileAttribute(pub u32);

impl FileAttribute {
    pub const NORMAL: Self = Self(0x00);
    pub const READONLY: Self = Self(0x01);
    pub const HIDDEN: Self = Self(0x02);
    pub const SYSTEM: Self = Self(0x04);
    pub const DIRECTORY: Self = Self(0x10);
    pub const ARCHIVE: Self = Self(0x20);

    pub fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }
}

/// File metadata (corresponds to OS/2 FILESTATUS3).
#[derive(Debug, Clone, Default)]
pub struct FileStatus {
    pub creation_date: u16,
    pub creation_time: u16,
    pub last_access_date: u16,
    pub last_access_time: u16,
    pub last_write_date: u16,
    pub last_write_time: u16,
    /// 64-bit, as the large-file calls report them; the 32-bit structures
    /// take them saturated ([`FileStatus::size32`]).
    pub file_size: u64,
    pub file_alloc: u64,
    pub attributes: FileAttribute,
}

impl FileStatus {
    /// `file_size` and `file_alloc` for a 32-bit structure: a file of 4 GB
    /// or more reports 0xFFFFFFFF (unverified: what OS/2 reports there).
    pub fn size32(&self) -> (u32, u32) {
        (u32::try_from(self.file_size).unwrap_or(u32::MAX), u32::try_from(self.file_alloc).unwrap_or(u32::MAX))
    }
}

/// Directory entry returned by find_first/find_next (corresponds to FILEFINDBUF3).
#[derive(Debug, Clone)]
pub struct DirEntry {
    pub name: String,
    pub status: FileStatus,
}

/// Extended attribute entry.
#[derive(Debug, Clone)]
pub struct EaEntry {
    pub name: String,
    pub value: Vec<u8>,
    /// fEA flags: 0x80 = critical EA.
    pub flags: u8,
}

/// Filesystem allocation info (DosQueryFSInfo level 1).
#[derive(Debug, Clone)]
pub struct FsAllocate {
    pub id_filesystem: u32,
    pub sectors_per_unit: u32,
    pub total_units: u32,
    pub available_units: u32,
    pub bytes_per_sector: u16,
}

/// Filesystem volume info (DosQueryFSInfo level 2).
#[derive(Debug, Clone)]
pub struct FsVolumeInfo {
    pub serial_number: u32,
    pub label: String,
}

/// Byte-range lock specification for DosSetFileLocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileLockRange {
    pub offset: u64,
    pub length: u64,
}

// ── Opaque Handle Types ──

/// Opaque file handle returned by VfsBackend::open().
/// Backends can store any u64 value (fd number, internal index, etc.).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VfsFileHandle(pub(crate) u64);

/// Opaque directory search handle returned by VfsBackend::find_first().
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VfsFindHandle(pub(crate) u64);

// ── VfsBackend Trait ──

/// OS/2 filesystem operations with HPFS semantics.
///
/// This trait is the correctness boundary: any implementation must ensure that
/// every valid OS/2 filesystem operation succeeds with correct behavior.
/// Invalid operations return `Os2Error`, never panic.
///
/// Path parameters are relative paths within the volume (no drive letter),
/// with backslashes already converted to forward slashes by the DriveManager.
///
/// Backend implementations must use interior mutability (e.g., `Mutex`) for
/// file state. The DriveManager shares each backend (`Arc`): a file's reads,
/// writes, seeks, flushes and size changes are called without the
/// DriveManager's lock, from any of the process's threads at once
/// (ADR-0168), so a backend keeps its own locks short too: no host I/O
/// under a lock that another file's call needs (`HostDirBackend` shares
/// each open file as an `Arc` and does the I/O after its map's lock), and
/// no `SharedState` lock taken inside a backend.
pub trait VfsBackend: Send + Sync {
    // ── File Operations ──

    /// Open or create a file. Returns the VFS handle and what action was taken.
    /// `attributes` are a new or replaced file's; replacing one forgets its
    /// extended attributes, as deleting it and making it again would.
    fn open(
        &self,
        path: &str,
        mode: OpenMode,
        sharing: SharingMode,
        flags: OpenFlags,
        attributes: FileAttribute,
    ) -> VfsResult<(VfsFileHandle, OpenAction)>;

    /// Close a file handle.
    fn close(&self, handle: VfsFileHandle) -> VfsResult<()>;

    /// Read from an open file. Returns the number of bytes read.
    fn read(&self, handle: VfsFileHandle, buf: &mut [u8]) -> VfsResult<usize>;

    /// Write to an open file: all of `buf`, or none of it (`DISK_FULL`, the
    /// file's size and position as before).
    fn write(&self, handle: VfsFileHandle, buf: &[u8]) -> VfsResult<usize>;

    /// Seek to a position in the file. Returns the new absolute position.
    fn seek(&self, handle: VfsFileHandle, offset: i64, mode: SeekMode) -> VfsResult<u64>;

    /// Set the file size (truncate or extend).
    fn set_file_size(&self, handle: VfsFileHandle, size: u64) -> VfsResult<()>;

    /// Wait until what was written is on the disk.
    fn flush(&self, handle: VfsFileHandle) -> VfsResult<()>;

    // ── Directory Enumeration ──

    /// Start a directory search. Returns the first matching entry.
    /// The pattern supports OS/2 wildcards (`*`, `?`) with HPFS semantics.
    fn find_first(
        &self,
        pattern: &str,
        attributes: FileAttribute,
    ) -> VfsResult<(VfsFindHandle, DirEntry)>;

    /// Get the next matching entry. Returns `NO_MORE_FILES` when exhausted.
    fn find_next(&self, handle: VfsFindHandle) -> VfsResult<DirEntry>;

    /// Give back the last `count` entries `find_next` returned (they did
    /// not fit the caller's buffer), so that the next call returns them.
    fn find_unread(&self, handle: VfsFindHandle, count: usize) -> VfsResult<()>;

    /// Close a directory search handle.
    fn find_close(&self, handle: VfsFindHandle) -> VfsResult<()>;

    // ── Directory Management ──

    /// Create a directory.
    fn create_dir(&self, path: &str) -> VfsResult<()>;

    /// Remove an empty directory.
    fn delete_dir(&self, path: &str) -> VfsResult<()>;

    // ── File Management ──

    /// Delete a file.
    fn delete(&self, path: &str) -> VfsResult<()>;

    /// Rename or move a file within the same volume.
    fn rename(&self, old_path: &str, new_path: &str) -> VfsResult<()>;

    /// [`Self::rename`], but `FILE_EXISTS` for a target that is there.
    fn rename_new(&self, old_path: &str, new_path: &str) -> VfsResult<()> { self.rename(old_path, new_path) }

    // ── Metadata ──

    /// Query file/directory status by path.
    fn query_path_info(&self, path: &str, level: u32) -> VfsResult<FileStatus>;

    /// Query file status by open handle.
    fn query_file_info(&self, handle: VfsFileHandle, level: u32) -> VfsResult<FileStatus>;

    /// Set file status by open handle.
    fn set_file_info(
        &self,
        handle: VfsFileHandle,
        level: u32,
        info: &FileStatus,
    ) -> VfsResult<()>;

    /// Set file/directory status by path.
    fn set_path_info(&self, path: &str, level: u32, info: &FileStatus) -> VfsResult<()>;

    // ── Extended Attributes ──

    /// Get a single extended attribute by name.
    fn get_ea(&self, path: &str, name: &str) -> VfsResult<EaEntry>;

    /// Set a single extended attribute.
    fn set_ea(&self, path: &str, ea: &EaEntry) -> VfsResult<()>;

    /// Enumerate all extended attributes on a file.
    fn enum_ea(&self, path: &str) -> VfsResult<Vec<EaEntry>>;

    // ── Filesystem Information ──

    /// Query filesystem allocation info (DosQueryFSInfo level 1).
    fn query_fs_info_alloc(&self) -> VfsResult<FsAllocate>;

    /// Query filesystem volume info (DosQueryFSInfo level 2).
    fn query_fs_info_volume(&self) -> VfsResult<FsVolumeInfo>;

    /// Set filesystem volume label (DosSetFSInfo level 2).
    fn set_fs_info_volume(&self, label: &str) -> VfsResult<()>;

    /// Filesystem driver name (e.g., "HPFS").
    fn fs_name(&self) -> &str;

    // ── File Locking ──

    /// Apply byte-range unlocks, then locks (`shared`: read locks other
    /// handles may share), once, without waiting: a range another handle
    /// holds is `LOCK_VIOLATION` (the caller retries until its timeout), and
    /// so is one to unlock that this handle does not hold.
    fn set_file_locks(
        &self,
        handle: VfsFileHandle,
        unlock: &[FileLockRange],
        lock: &[FileLockRange],
        shared: bool,
    ) -> VfsResult<()>;

    /// Make the lock this handle holds on `range` a shared or an exclusive
    /// one, never letting go of it in between.
    fn convert_file_lock(&self, _handle: VfsFileHandle, _range: FileLockRange, _shared: bool) -> VfsResult<()> {
        Err(Os2Error(super::constants::ERROR_ATOMIC_LOCK_NOT_SUPPORTED))
    }

    /// Read at `offset`, the handle's position left alone.
    fn read_at(&self, _handle: VfsFileHandle, _offset: u64, _buf: &mut [u8]) -> VfsResult<usize> {
        Err(Os2Error(super::constants::ERROR_NOT_SUPPORTED))
    }

    /// Write at `offset`, as [`Self::write`], the handle's position left alone.
    fn write_at(&self, _handle: VfsFileHandle, _offset: u64, _buf: &[u8]) -> VfsResult<usize> {
        Err(Os2Error(super::constants::ERROR_NOT_SUPPORTED))
    }

    /// Whether the programs that have `path` open let a call by name use it
    /// so (ADR-0247 decision 3).
    fn allows(&self, _path: &str, _wanted: PathUse) -> bool { true }

    /// Resolve a relative VFS path to an absolute host filesystem path.
    ///
    /// Used by `DosExecPgm` to locate the executable on the host for launching
    /// a child Warpine process.  Returns `None` if the path does not exist or
    /// the backend does not support host-path exposure.
    fn to_host_path(&self, _rel_path: &str) -> Option<std::path::PathBuf> { None }

    /// The host path at which a new file `rel_path` would be created, inside
    /// the volume (`None`: not possible, or not a host-backed backend).
    fn to_host_path_for_create(&self, _rel_path: &str) -> Option<std::path::PathBuf> { None }

    /// Where `rel_path` is on the host, or would be made: what the guards of
    /// Warpine's own folders ask. `None` only when no file can be there; a
    /// look-up that failed otherwise (no descriptor left) is its error, or a
    /// guard would take it for a place nobody guards.
    fn place_on_host(&self, _rel_path: &str) -> VfsResult<Option<std::path::PathBuf>> { Ok(None) }

    /// A host file descriptor duplicate of an open file (sharing its file
    /// pointer), so `DosExecPgm` can hand a redirected standard handle to a
    /// child process. `None` if the backend has no host file.
    fn clone_host_file(&self, _handle: VfsFileHandle) -> Option<std::fs::File> { None }

    /// Show the entries' names as a program in `codepage` can write them
    /// (`names::shown`).
    fn show_names_in(&self, _codepage: &std::sync::Arc<std::sync::atomic::AtomicU32>) {}

    /// The host file of open file `handle`, to copy its data with, dropped
    /// before the handle is closed. `None`: copied by `read` and `write`.
    fn data_file(&self, _handle: VfsFileHandle) -> Option<std::fs::File> { None }

    /// Take `file`, opened elsewhere for `path` of this volume, as an open
    /// file of it: a portal's file (ADR-0211 decision 3), which the
    /// package's anchor opened and passed in. `path` only names it, in the
    /// sharing table and for the handle's path; nothing is opened here.
    fn adopt_host_file(&self, _path: &str, _file: std::fs::File, _mode: OpenMode, _sharing: SharingMode)
        -> VfsResult<VfsFileHandle> { Err(Os2Error::ACCESS_DENIED) }

    /// Take `file`, which the parent process had open for `path` of this
    /// volume, as an open file of it: one open file of two processes, with
    /// one position, whose use is marked already.
    fn inherit_host_file(&self, _path: &str, _file: std::fs::File, _mode: OpenMode, _sharing: SharingMode)
        -> VfsResult<VfsFileHandle> { Err(Os2Error::ACCESS_DENIED) }

    /// The host file of an open handle that is a FIFO or a character
    /// device (a *stream*, ADR-0035 addendum): its I/O can wait for another
    /// program, so the caller waits in steps a signal can end. `None` for a
    /// regular file, or a backend without host files.
    fn stream_file(&self, _handle: VfsFileHandle) -> Option<std::fs::File> { None }

    /// A host file of the drive opened beneath its root for `how`, for a
    /// caller that reads or writes it with host I/O (CMD's `TYPE`,
    /// redirection and joins): a link swapped in after the path's check
    /// cannot lead it outside the drive (ADR-0009 addendum 2026-12-10).
    /// `ACCESS_DENIED` for a backend without host files.
    fn open_host_file(&self, _rel: &str, _how: HostOpen) -> VfsResult<std::fs::File> {
        Err(Os2Error::ACCESS_DENIED)
    }
}

/// Make folder `path` (relative, `/` between its parts) of `backend` and
/// those above it, where missing; a file in the way is an error.
fn make_folders(backend: &dyn VfsBackend, path: &str) -> VfsResult<()> {
    let mut made = String::new();
    for part in path.split('/') {
        if !made.is_empty() { made.push('/'); }
        made.push_str(part);
        if backend.query_path_info(&made, 1).is_ok_and(|st| st.attributes.contains(FileAttribute::DIRECTORY)) { continue; }
        backend.create_dir(&made)?;
    }
    Ok(())
}

// ── Package views (ADR-0170 addendum 2026-12-13) ──

/// The first package view's index among the drives: a view's files are
/// opened as if on drive `PACKAGE_VIEW_BASE + i` (past A–Z, never named
/// by a path, only by an open handle).
const PACKAGE_VIEW_BASE: u8 = 26;
/// Most package views kept (Warpine's own bound, unverified).
pub const MAX_PACKAGE_VIEWS: usize = 4;
/// The largest `.WAP` read for a view (Warpine's own bound, unverified).
pub const MAX_PACKAGE_VIEW_BYTES: u64 = 256 << 20;
/// Most packages read for looks and kept with no handle on them (code
/// review, round five; Warpine's own bounds, unverified): their number,
/// and their bytes together, the newest kept whatever its size.
const MAX_PACKAGE_LOOKS: usize = 4;
const MAX_PACKAGE_LOOK_BYTES: u64 = 64 << 20;
/// Most bytes of `.WAP` files read outside the drive manager's lock at
/// once (code review, round six: every thread missing the cache read its
/// own copy of up to 256 MB at the same time). Past it, or for a package
/// already being read, the call reads under the lock instead, one at a
/// time (Warpine's own bound, unverified).
pub const MAX_PACKAGE_BYTES_IN_FLIGHT: u64 = 2 * MAX_PACKAGE_VIEW_BYTES;

/// The `.WAP` files being read outside the lock ([`ready_package`]): each
/// by drive, folded path and identity, and their bytes together.
#[derive(Default)]
struct InFlight {
    loads: HashSet<(u8, String, FileIdentity)>,
    bytes: u64,
}

/// A read of a `.WAP` outside the lock, reserved in [`InFlight`] and given
/// back when dropped, whichever way the read ends.
struct InFlightGuard {
    in_flight: std::sync::Arc<std::sync::Mutex<InFlight>>,
    key: (u8, String, FileIdentity),
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        let mut f = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
        if f.loads.remove(&self.key) { f.bytes = f.bytes.saturating_sub(self.key.2.2); }
    }
}

/// What tells a `.WAP` file from one put at its path since: device,
/// inode, size and modification time.
type FileIdentity = (u64, u64, u64, i64, i64);

/// A `.WAP` file of a drive, read whole into a package's read-only backend.
#[derive(Clone)]
struct PackageView {
    drive: u8,
    /// The `.WAP`'s path on the drive, folded (`/` between parts).
    wap: String,
    identity: FileIdentity,
    backend: std::sync::Arc<dyn VfsBackend>,
}

impl PackageView {
    /// Whether it is `.WAP` `key` of `drive` as it is now.
    fn is(&self, drive: u8, key: &str, identity: FileIdentity) -> bool {
        self.drive == drive && self.wap == key && self.identity == identity
    }

    /// The `.WAP`'s size (its identity's).
    fn bytes(&self) -> u64 { self.identity.2 }
}

/// A `.WAP` a call is about to look into, opened beneath its drive's root
/// under the drive manager's lock ([`DriveManager::package_to_ready`]), to
/// be read and parsed after it ([`PackageLoad::load`]; ADR-0168: the lock
/// guards the tables only).
pub struct PackageLoad {
    drive: u8,
    wap: String,
    identity: FileIdentity,
    file: std::fs::File,
    /// Its reservation among the reads in flight.
    _guard: InFlightGuard,
}

/// A package read for a look, to be kept ([`DriveManager::insert_ready`]);
/// its reservation goes with it.
pub struct ReadyPackage(PackageView, #[allow(dead_code)] InFlightGuard);

impl PackageLoad {
    /// The package read and parsed from the descriptor opened (what was
    /// checked is what is read).
    pub fn load(self) -> VfsResult<ReadyPackage> {
        let backend = DriveManager::package_backend(self.file)?;
        Ok(ReadyPackage(PackageView { drive: self.drive, wap: self.wap, identity: self.identity, backend }, self._guard))
    }
}

/// Make the package that `os2_path` looks into ready for a call, reading
/// it with `dm`'s lock let go (code review, round five: up to 256 MB were
/// read under it, again at each look). The call then finds it kept; if
/// the file changed in between, the call reads it itself.
pub fn ready_package(dm: &super::mutex_ext::Ordered<DriveManager>, os2_path: &str) {
    use super::mutex_ext::MutexExt;
    let need = dm.lock_or_recover().package_to_ready(os2_path);
    if let Some(ready) = need.and_then(|n| n.load().ok()) {
        dm.lock_or_recover().insert_ready(ready);
    }
}

/// Open a file for the program: the drives', or one the user granted a
/// package, through its portal (ADR-0211 decision 3). The portal answers
/// after up to 5 seconds, so it is asked with `dm`'s lock let go, and
/// the process's other threads go on with their files (ADR-0168).
pub fn open_file(dm: &super::mutex_ext::Ordered<DriveManager>, os2_path: &str, mode: OpenMode, sharing: SharingMode,
                 flags: OpenFlags, attributes: FileAttribute) -> VfsResult<(u32, OpenAction)> {
    open_file_then(dm, os2_path, mode, sharing, flags, attributes, |_, handle| handle)
}

/// [`open_file`], with `then` run on the new handle before the lock that
/// made it is let go: a handle of Warpine's own is a number the program's
/// other threads could close and get again (review of round forty-eight).
pub fn open_file_then<T>(dm: &super::mutex_ext::Ordered<DriveManager>, os2_path: &str, mode: OpenMode, sharing: SharingMode,
                         flags: OpenFlags, attributes: FileAttribute, then: impl FnOnce(&mut DriveManager, u32) -> T)
                         -> VfsResult<(T, OpenAction)> {
    use super::mutex_ext::MutexExt;
    let OpenRefused { error, ask } = {
        let mut dm = dm.lock_or_recover();
        match dm.open_or_ask(os2_path, mode, sharing, flags, attributes) {
            Ok((handle, action)) => return Ok((then(&mut dm, handle), action)),
            Err(refused) => refused,
        }
    };
    let Some(ask) = ask else { return Err(error) };
    let (file, action) = (ask.portal)(&ask.full_name(), mode, flags).map_err(|_| error)?;
    let mut dm = dm.lock_or_recover();
    let handle = dm.adopt_portal_file(ask, file, mode, sharing)?;
    Ok((then(&mut dm, handle), action))
}

/// The host's file of an OS/2 file opened as [`open_file`] does, for I/O of
/// Warpine's own: it takes no handle of the program's. `None` for a file
/// that has none.
pub fn open_host_file(dm: &super::mutex_ext::Ordered<DriveManager>, os2_path: &str, mode: OpenMode, sharing: SharingMode,
                      flags: OpenFlags) -> VfsResult<Option<std::fs::File>> {
    open_file_then(dm, os2_path, mode, sharing, flags, FileAttribute::NORMAL, |dm, handle| {
        let host = dm.clone_host_file(handle);
        let _ = dm.close_file(handle);
        host
    }).map(|(host, _)| host)
}

/// An open the drives refused, and what the process's portal may be asked.
struct OpenRefused {
    error: Os2Error,
    ask: Option<PortalAsk>,
}

impl From<Os2Error> for OpenRefused {
    fn from(error: Os2Error) -> Self { OpenRefused { error, ask: None } }
}

/// The file to ask a portal for, resolved when the program opened it.
struct PortalAsk {
    portal: std::sync::Arc<PortalOpen>,
    backend: std::sync::Arc<dyn VfsBackend>,
    drive: u8,
    rel_path: String,
}

impl PortalAsk {
    /// The file's fully qualified OS/2 name.
    fn full_name(&self) -> String {
        format!("{}:\\{}", (b'A' + self.drive) as char, self.rel_path.trim_matches('/').replace('/', "\\"))
    }
}

fn identity_of(meta: &std::fs::Metadata) -> FileIdentity {
    use std::os::unix::fs::MetadataExt;
    (meta.dev(), meta.ino(), meta.len(), meta.mtime(), meta.mtime_nsec())
}

/// `rel` split at its first part (not its last) that ends in `.WAP`:
/// the `.WAP`'s path and the path inside it.
fn split_at_package(rel: &str) -> Option<(String, String)> {
    let normal = normalize_rel_path(rel)?;
    let parts: Vec<&str> = normal.split('/').filter(|p| !p.is_empty()).collect();
    let at = parts.iter().take(parts.len().saturating_sub(1))
        .position(|p| super::names::without_end(p).to_ascii_uppercase().ends_with(".WAP"))?;
    Some((parts[..=at].join("/"), parts[at + 1..].join("/")))
}

// ── DriveManager ──

/// Standard handles 0 (input), 1 (output) and 2 (error output).
pub const STD_HANDLES: u32 = 3;

/// An open file tracked by DriveManager. Duplicated handles
/// (`DosDupHandle`) share one entry's backend handle — and so its file
/// pointer — which is closed when the last of them is.
#[derive(Clone)]
struct FileEntry {
    drive: u8,
    vfs_handle: VfsFileHandle,
    /// The path it was opened by, relative to its drive's root: the calls
    /// by handle on extended attributes reach the file by it.
    rel_path: std::sync::Arc<str>,
    /// This handle number's I/O in flight: each [`IoTarget`] holds a clone
    /// (ADR-0168), so a number closed meanwhile stays reserved.
    busy: std::sync::Arc<()>,
}

/// A file handle passed to a child process (`inherit.rs`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChildFile {
    pub handle: u32,
    /// Its state (`DosQueryFHState`) as the child has it.
    pub state: u32,
    pub drive: u8,
    /// Its path on the drive.
    pub path: String,
    /// Which open file: duplicates have the same.
    pub file: u64,
}

/// How [`VfsBackend::open_host_file`] opens a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostOpen {
    /// An existing file, for reading.
    Read,
    /// For writing, made when missing: added to (`append`) or emptied.
    Write { append: bool },
}

/// An open file's I/O, made without the drive manager's lock (ADR-0168):
/// its backend and the backend's handle, taken under the lock by
/// [`DriveManager::io_target`]. While it lives, the OS/2 handle number
/// is not given to a new open, even if the handle is closed.
pub struct IoTarget {
    backend: std::sync::Arc<dyn VfsBackend>,
    handle: VfsFileHandle,
    /// `OPEN_FLAGS_WRITE_THROUGH`: a write waits for the disk.
    write_through: bool,
    _busy: std::sync::Arc<()>,
}

impl IoTarget {
    pub fn read(&self, buf: &mut [u8]) -> VfsResult<usize> { self.backend.read(self.handle, buf) }
    pub fn write(&self, buf: &[u8]) -> VfsResult<usize> {
        let n = self.backend.write(self.handle, buf)?;
        self.written()?;
        Ok(n)
    }
    pub fn read_at(&self, offset: u64, buf: &mut [u8]) -> VfsResult<usize> { self.backend.read_at(self.handle, offset, buf) }
    pub fn write_at(&self, offset: u64, buf: &[u8]) -> VfsResult<usize> {
        let n = self.backend.write_at(self.handle, offset, buf)?;
        self.written()?;
        Ok(n)
    }
    /// After a write: on the disk before the call returns, if the handle
    /// was opened so.
    fn written(&self) -> VfsResult<()> {
        if self.write_through { self.flush().map_err(|_| Os2Error::WRITE_FAULT) } else { Ok(()) }
    }
    /// The file's position and size, for [`Self::take_back`].
    pub fn mark(&self) -> Option<(u64, u64)> {
        let at = self.backend.seek(self.handle, 0, SeekMode::Current).ok()?;
        Some((at, self.backend.query_file_info(self.handle, 1).ok()?.file_size))
    }
    /// Undo the size and the position of a write in pieces, of which one
    /// did not fit the disk after `done` bytes; the size not when another
    /// program has changed it meanwhile.
    pub fn take_back(&self, (at, size): (u64, u64), done: u64) {
        let end = at.saturating_add(done);
        if end > size && self.backend.query_file_info(self.handle, 1).is_ok_and(|now| now.file_size == end) {
            let _ = self.backend.set_file_size(self.handle, size);
        }
        let _ = self.backend.seek(self.handle, at as i64, SeekMode::Begin);
    }
    pub fn seek(&self, offset: i64, mode: SeekMode) -> VfsResult<u64> { self.backend.seek(self.handle, offset, mode) }
    pub fn flush(&self) -> VfsResult<()> { self.backend.flush(self.handle) }
    /// Lock `range`; `atomic`: make the lock there is on it this one. For a
    /// wait in steps, which keeps to this file whatever gets its number.
    pub fn lock_range(&self, range: FileLockRange, shared: bool, atomic: bool) -> VfsResult<()> {
        if atomic { self.backend.convert_file_lock(self.handle, range, shared) }
        else { self.backend.set_file_locks(self.handle, &[], &[range], shared) }
    }
    pub fn set_size(&self, size: u64) -> VfsResult<()> { self.backend.set_file_size(self.handle, size) }
    /// The host file when it is a FIFO or a character device (ADR-0035
    /// addendum), for I/O that waits in steps.
    pub fn stream_file(&self) -> Option<std::fs::File> { self.backend.stream_file(self.handle) }
    /// Whether it was opened to read (`write`: to write), and is open yet.
    pub fn may(&self, write: bool) -> VfsResult<()> {
        if write { self.backend.write(self.handle, &[]) } else { self.backend.read(self.handle, &mut []) }.map(|_| ())
    }
}

/// Read the whole file at `os2_path` (at most `max` bytes) holding `dm`
/// only to look it up (ADR-0168, step 2).
pub fn read_whole_file_unlocked(dm: &super::mutex_ext::Ordered<DriveManager>, os2_path: &str, max: usize) -> VfsResult<Vec<u8>> {
    use super::mutex_ext::MutexExt;
    ready_package(dm, os2_path);
    let plan = dm.lock_or_recover().read_plan(os2_path, max);
    plan?.run()
}

/// Folder `os2_path`, when there is one, kept to read files of it with
/// `dm`'s lock let go.
pub fn folder_unlocked(dm: &super::mutex_ext::Ordered<DriveManager>, os2_path: &str) -> Option<Folder> {
    use super::mutex_ext::MutexExt;
    ready_package(dm, os2_path);
    let ReadPlan { backend, rel, .. } = dm.lock_or_recover().read_plan(os2_path, 0).ok()?;
    let status = backend.query_path_info(&rel, 1).ok()?;
    status.attributes.contains(FileAttribute::DIRECTORY).then_some(Folder { backend, rel })
}

/// A folder of a drive ([`folder_unlocked`]).
pub struct Folder {
    backend: std::sync::Arc<dyn VfsBackend>,
    rel: String,
}

impl Folder {
    /// The whole file `path` (`/` between parts) of it, at most `max` bytes.
    pub fn read(&self, path: &str, max: usize) -> VfsResult<Vec<u8>> {
        ReadPlan { backend: self.backend.clone(), rel: format!("{}/{path}", self.rel), max }.run()
    }
}

/// One entry's copy, checked under the drive manager's lock
/// ([`DriveManager::copy_plan`]) and made after it (`vfs_copy.rs`).
pub struct CopyPlan {
    pub(super) src: std::sync::Arc<dyn VfsBackend>,
    pub(super) dst: std::sync::Arc<dyn VfsBackend>,
    pub(super) rel_src: String,
    pub(super) rel_dst: String,
    /// The two name one entry.
    pub(super) onto_itself: bool,
    /// The target is the source or lies in it.
    pub(super) into_itself: bool,
}

/// A whole file's read, looked up under the drive manager's lock
/// ([`DriveManager::read_plan`]) and made by [`ReadPlan::run`] after it
/// (ADR-0168, step 2): at most `max` bytes.
pub struct ReadPlan {
    pub(super) backend: std::sync::Arc<dyn VfsBackend>,
    pub(super) rel: String,
    max: usize,
}

impl ReadPlan {
    pub fn run(self) -> VfsResult<Vec<u8>> {
        let ReadPlan { backend, rel, max } = self;
        // Too large by its stated size: refused before opening, which for a
        // package's compressed entry means inflating it whole (code review
        // 2026-12-06). The read below still holds the limit for a file
        // that grows.
        if backend.query_path_info(&rel, 1).is_ok_and(|st| st.file_size > max as u64) {
            return Err(Os2Error::NOT_ENOUGH_MEMORY);
        }
        let (handle, _) = backend.open(&rel, OpenMode::ReadOnly, SharingMode::DenyNone,
            OpenFlags { exist_action: ExistAction::Open, new_action: NewAction::Fail }, FileAttribute::NORMAL)?;
        let mut data = Vec::new();
        let mut buf = vec![0u8; 64 * 1024];
        let result = loop {
            match backend.read(handle, &mut buf) {
                Ok(0) => break Ok(()),
                Ok(n) if data.len() + n > max => break Err(Os2Error::NOT_ENOUGH_MEMORY),
                Ok(n) => data.extend_from_slice(&buf[..n]),
                Err(e) => break Err(e),
            }
        };
        let _ = backend.close(handle);
        result.map(|()| data)
    }
}

/// A file's extended-attribute writes, checked under the drive manager's
/// lock ([`DriveManager::ea_plan`]) and made after it, as a file's I/O
/// is (ADR-0168 addendum 2026-12-16, round eight R1): a slow host file
/// system then holds only the writer, not every other drive call.
pub struct EaPlan {
    backend: std::sync::Arc<dyn VfsBackend>,
    rel: String,
}

impl EaPlan {
    /// The file's status (that it exists, before its EAs change).
    pub fn query_path_info(&self, level: u32) -> VfsResult<FileStatus> {
        self.backend.query_path_info(&self.rel, level)
    }

    /// Set `eas` in order (an empty value removes one). A name that is
    /// there in another case is that attribute. When one fails (its place
    /// in `eas` and the error), those before it are as they were.
    pub fn set_all(&self, eas: &[EaEntry]) -> Result<(), (usize, Os2Error)> {
        let before = self.backend.enum_ea(&self.rel).map_err(|e| (0, e))?;
        for (i, ea) in eas.iter().enumerate() {
            let old = before.iter().find(|old| old.name.eq_ignore_ascii_case(&ea.name));
            let name = old.map_or_else(|| ea.name.clone(), |old| old.name.clone());
            if let Err(e) = self.set_ea(&EaEntry { name, value: ea.value.clone(), flags: ea.flags }) {
                for done in &eas[..i] {
                    let old = before.iter().find(|old| old.name.eq_ignore_ascii_case(&done.name)).cloned();
                    let _ = self.set_ea(&old.unwrap_or_else(|| EaEntry { name: done.name.clone(), value: Vec::new(), flags: 0 }));
                }
                return Err((i, e));
            }
        }
        Ok(())
    }

    /// Set one EA (an empty value removes it).
    pub fn set_ea(&self, ea: &EaEntry) -> VfsResult<()> {
        self.backend.set_ea(&self.rel, ea)
    }
}

/// A `DosSetFileLocks` call that waits: its handle, the range it asked for,
/// and whether `DosCancelLockRequest` ended the wait.
struct LockWait {
    handle: u32,
    range: FileLockRange,
    cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

/// An open directory search tracked by DriveManager.
struct FindEntry {
    drive: u8,
    vfs_handle: VfsFindHandle,
    /// Info level from DosFindFirst (1=FIL_STANDARD, 2=FIL_QUERYEASIZE).
    level: u32,
    /// The directory searched, relative to the drive's root (`/`
    /// separators): where the entries' EAs are.
    dir: String,
}

/// Configuration for a single drive mapping.
#[derive(Debug, Clone)]
pub struct DriveConfig {
    /// Host directory that serves as the volume root.
    pub host_path: PathBuf,
    /// Volume label reported by DosQueryFSInfo.
    pub label: String,
    /// Whether the drive is read-only.
    pub read_only: bool,
}

/// The longest volume label (`VOLUMELABEL.szVolLabel`'s 11 characters).
pub const MAX_VOLUME_LABEL: usize = 11;
/// Characters a volume label may not hold: those a FAT file name refuses
/// (TODO(unverified): Warpine's reading of the Command Reference's LABEL).
const LABEL_REFUSED: &str = "*?/\\|.,;:+=[]<>\"";

/// Maps OS/2 drive letters to VfsBackend implementations and owns
/// all file and directory search handle state.
///
/// Replaces `HandleManager` and `translate_path()`.
/// Standard handles (0=stdin, 1=stdout, 2=stderr) are NOT managed here;
/// they remain special-cased in doscalls.rs.
///
/// Pipes and other non-filesystem handles are also not managed here
/// (they continue to use HandleManager during the transition period,
/// and will get their own mechanism in a future step).
/// A portal's open (ADR-0211 decision 3): the file at a fully qualified
/// OS/2 path, opened as asked, and what the open did; an error when the
/// user granted no such file.
pub type PortalOpen = dyn Fn(&str, OpenMode, OpenFlags) -> VfsResult<(std::fs::File, OpenAction)> + Send + Sync;

pub struct DriveManager {
    /// Each drive's backend, shared with the I/O in flight on it (ADR-0168).
    drives: [Option<std::sync::Arc<dyn VfsBackend>>; 26],
    /// Read-only views of `.WAP` files on the drives, so their files are
    /// read by an OS/2 path through the package's file (ADR-0170 addendum
    /// 2026-12-13): slot `i` is opened on as drive `PACKAGE_VIEW_BASE + i`,
    /// which no path names.
    views: [Option<PackageView>; MAX_PACKAGE_VIEWS],
    /// Packages read for looks (path queries, whole-file reads) or let go
    /// by their last handle, newest last, within `MAX_PACKAGE_LOOKS` and
    /// `MAX_PACKAGE_LOOK_BYTES` (the newest always kept).
    looks: std::sync::Mutex<Vec<PackageView>>,
    /// The `.WAP` files being read outside the lock, within
    /// `MAX_PACKAGE_BYTES_IN_FLIGHT` (code review, round six).
    in_flight: std::sync::Arc<std::sync::Mutex<InFlight>>,
    /// Drive configurations (host path mappings). Stored separately from
    /// backends so configuration can be set before backends are created.
    drive_configs: [Option<DriveConfig>; 26],
    file_handles: HashMap<u32, FileEntry>,
    /// How many OS/2 handles share each open backend handle.
    file_refs: HashMap<(u8, VfsFileHandle), usize>,
    /// Handles that refer to a standard console stream (0, 1 or 2) without
    /// being one: duplicates of the console (`DosDupHandle(1, &new)`).
    console_handles: HashMap<u32, u32>,
    /// Standard handles 0–2 closed with `DosClose` while they were the console.
    closed_std: [bool; STD_HANDLES as usize],
    /// What `DosOpen` and `DosSetFHState` said of the files and console
    /// handles open: the access and sharing modes and the flags.
    fh_states: HashMap<u32, u32>,
    /// The `DosSetFileLocks` calls waiting for a range another program
    /// holds, each with what `DosCancelLockRequest` sets.
    lock_waits: Vec<LockWait>,
    find_handles: HashMap<u32, FindEntry>,
    /// Numbers the pipe table (`HandleManager`) holds: one handle space
    /// for files and pipes, as in OS/2.
    pipe_handles: HashSet<u32>,
    /// Handle numbers closed while their I/O was in flight: not given
    /// again until it ends (ADR-0168, decision 4).
    closing: Vec<(u32, std::sync::Weak<()>)>,
    next_file_handle: u32,
    /// The most file handles the process may have (`DosSetMaxFH`,
    /// `DosSetRelMaxFH`); opening more is `TOO_MANY_OPEN_FILES`.
    max_file_handles: u32,
    /// The portal of a package's process (ADR-0211 decision 3): asked for
    /// a file the drives refuse, it gives one the user granted, opened by
    /// the package's anchor. `None` outside packages.
    portal: Option<std::sync::Arc<PortalOpen>>,
    current_disk: u8,          // 0=A, 1=B, 2=C (internal), default 2
    /// The program's codepage (`SharedState::active_codepage`): how long a
    /// name is, and which names it can write (`names.rs`).
    codepage: std::sync::Arc<std::sync::atomic::AtomicU32>,
    current_dirs: [String; 26],
    /// Host folders the guest may read but not change, though the host
    /// process may (`protect_from_guest`; a package's `C:\OS2`, ADR-0165
    /// addendum): canonical, compared without ASCII case.
    guest_read_only: Vec<PathBuf>,
    /// Folders inside those that the guest may change after all (a
    /// package's own data folder inside `C:\WARPINE`).
    guest_writable: Vec<PathBuf>,
    /// Folders whose contents the guest may not reach at all, but for what
    /// `guest_writable` names (other packages' data folders, ADR-0165
    /// addendum).
    guest_hidden: Vec<PathBuf>,
}

/// File handles a process may have at first (Warpine's choice, unverified:
/// what it always reported) and at most (`DosSetMaxFH`'s limit).
pub const DEFAULT_MAX_FILE_HANDLES: u32 = 256;
pub const MAX_FILE_HANDLES: u32 = 32768;
/// The most directory searches open at once (`NO_MORE_SEARCH_HANDLES`
/// beyond; each holds its listing; code review 2026-12-03).
pub const MAX_SEARCHES: usize = 1024;
/// `DosFindFirst`'s `*phdir`: the process's one system search handle.
pub const HDIR_SYSTEM: u32 = 1;
/// `DosFindFirst`'s `*phdir`: a new search handle.
pub const HDIR_CREATE: u32 = 0xFFFF_FFFF;
/// The lowest number a new search handle gets.
const FIRST_FIND_HANDLE: u32 = 2;

impl Default for DriveManager {
    fn default() -> Self { Self::new() }
}

impl DriveManager {
    /// Its handle tables' invariants (ADR-0193 rule 8, round three): file
    /// and pipe handles apart (they share one number space), and each open
    /// backend handle's count equal to the file handles that share it.
    pub fn check_invariants(&self) -> Result<(), String> {
        if let Some(h) = self.file_handles.keys().find(|h| self.pipe_handles.contains(h)) {
            return Err(format!("handle {h} both a file and a pipe"));
        }
        let mut uses: HashMap<(u8, VfsFileHandle), usize> = HashMap::new();
        for e in self.file_handles.values() { *uses.entry((e.drive, e.vfs_handle)).or_default() += 1; }
        if let Some((k, n)) = uses.iter().find(|&(k, &n)| self.file_refs.get(k).copied().unwrap_or(0) != n) {
            return Err(format!("drive {} backend handle {:?}: {n} handles share it, its count says {:?}", k.0, k.1,
                               self.file_refs.get(k)));
        }
        if let Some(k) = self.file_refs.keys().find(|k| !uses.contains_key(k)) {
            return Err(format!("drive {} backend handle {:?} counted but used by no handle", k.0, k.1));
        }
        Ok(())
    }

    /// Entries of its handle tables (files, finds, pipes, consoles): what
    /// a call that fails must leave as it was (ADR-0193 rule 6's table test).
    pub fn table_size(&self) -> usize {
        self.file_handles.len() + self.find_handles.len() + self.pipe_handles.len() + self.console_handles.len()
    }

    /// Create a new DriveManager with no drives mounted or configured.
    /// File handles start at 3 (0/1/2 reserved for stdin/stdout/stderr).
    /// Find handles start at 10.
    pub fn new() -> Self {
        const EMPTY_STRING: String = String::new();
        DriveManager {
            drives: std::array::from_fn(|_| None),
            views: std::array::from_fn(|_| None),
            looks: std::sync::Mutex::new(Vec::new()),
            in_flight: std::sync::Arc::default(),
            drive_configs: std::array::from_fn(|_| None),
            file_handles: HashMap::new(),
            file_refs: HashMap::new(),
            console_handles: HashMap::new(),
            fh_states: HashMap::new(),
            lock_waits: Vec::new(),
            closed_std: [false; STD_HANDLES as usize],
            find_handles: HashMap::new(),
            pipe_handles: HashSet::new(),
            closing: Vec::new(),
            next_file_handle: 3,
            max_file_handles: DEFAULT_MAX_FILE_HANDLES,
            portal: None,
            current_disk: 2, // C:
            codepage: std::sync::Arc::new(super::codepage::CP_UTF8.into()),
            current_dirs: [EMPTY_STRING; 26],
            guest_read_only: Vec::new(),
            guest_writable: Vec::new(),
            guest_hidden: Vec::new(),
        }
    }

    /// Keep the guest from changing anything in folder `os2_path` (made
    /// when missing) or beneath it, through any drive: opening a file for
    /// writing or replacing it, creating, deleting, renaming and copying
    /// into it, its attributes, times and extended attributes all fail
    /// with `ERROR_ACCESS_DENIED` (unverified: Warpine's own choice).
    /// Warpine's own writes there (the profiles) reach the backend
    /// directly and are not held (ADR-0165 addendum: Landlock must leave
    /// `C:\OS2` writable for them, so a package's program is held here).
    pub fn protect_from_guest(&mut self, os2_path: &str) -> VfsResult<()> {
        let host = self.made_host_folder(os2_path)?;
        self.guest_read_only.push(host);
        Ok(())
    }

    /// Keep the guest from changing folder `os2_path` or anything beneath
    /// it, as `protect_from_guest` does, without making it: it need not
    /// exist (the Workplace Shell's `C:\WARPINE\SHELL`, ADR-0162
    /// addendum, which a guest must not make and fill either). Folded and
    /// canonicalized as far as it exists, as the check compares.
    pub fn keep_from_guest(&mut self, os2_path: &str) -> VfsResult<()> {
        let (drive, rel) = self.resolve_path_unchecked(os2_path)?;
        // From the drive's root: the folder and those above it need not
        // exist.
        if rel.split('/').any(|part| part == ".." ) { return Err(Os2Error::PATH_NOT_FOUND); }
        let host = match self.drive_config(drive) {
            Some(config) => config.host_path.join(&rel),
            // A drive without a configuration (a mounted folder): where
            // its backend puts the path, as the check itself asks.
            None => {
                let backend = self.backend(drive)?;
                backend.to_host_path(&rel).or_else(|| backend.to_host_path_for_create(&rel)).ok_or(Os2Error::INVALID_DRIVE)?
            }
        };
        self.guest_read_only.push(canonical_as_far_as_exists(&host));
        Ok(())
    }

    /// Let the guest change `os2_path` and what is below it although a
    /// folder `protect_from_guest` named holds it (a package's own data
    /// folder in `C:\WARPINE`, ADR-0165 addendum); made when missing.
    pub fn allow_guest(&mut self, os2_path: &str) -> VfsResult<()> {
        let host = self.made_host_folder(os2_path)?;
        self.guest_writable.push(host);
        Ok(())
    }

    /// Keep the contents of folder `os2_path` from the guest altogether,
    /// to read as to change, but for a folder `allow_guest` names inside
    /// it (other packages' data folders, ADR-0165 addendum): every path
    /// below it is refused with `ERROR_ACCESS_DENIED` when resolved.
    pub fn hide_from_guest(&mut self, os2_path: &str) -> VfsResult<()> {
        let host = self.made_host_folder(os2_path)?;
        self.guest_hidden.push(host);
        Ok(())
    }

    /// `ERROR_ACCESS_DENIED` for `rel` on `drive` below a folder
    /// `hide_from_guest` named, outside the folders left to the guest.
    fn check_guest_hidden(&self, drive: u8, rel: &str) -> VfsResult<()> {
        if self.guest_hidden.is_empty() { return Ok(()); }
        let Some(backend) = self.drives[drive as usize].as_ref() else { return Ok(()) };
        let Some(host) = backend.place_on_host(rel)? else { return Ok(()) };
        let target = canonical_as_far_as_exists(&host).to_string_lossy().to_ascii_uppercase();
        let below = |dir: &PathBuf, strictly: bool| {
            let dir = dir.to_string_lossy().to_ascii_uppercase();
            target.strip_prefix(&dir).is_some_and(|rest| if strictly { rest.starts_with('/') } else { rest.is_empty() || rest.starts_with('/') })
        };
        let hidden = self.guest_hidden.iter().any(|d| below(d, true));
        if hidden && !self.guest_writable.iter().any(|d| below(d, false)) { Err(Os2Error::ACCESS_DENIED) } else { Ok(()) }
    }

    /// Forget the folders `allow_guest` named (a package started by
    /// another names its own data folder in place of its starter's).
    pub fn forget_guest_writable(&mut self) {
        self.guest_writable.clear();
    }

    /// Folder `os2_path`, made when missing, as a canonical host path.
    fn made_host_folder(&mut self, os2_path: &str) -> VfsResult<PathBuf> {
        let (drive, rel) = self.resolve_path_unchecked(os2_path)?;
        self.make_folders(drive, &rel)?;
        let host = self.backend(drive)?.to_host_path(&rel).ok_or(Os2Error::PATH_NOT_FOUND)?;
        host.canonicalize().map_err(|_| Os2Error::PATH_NOT_FOUND)
    }

    /// Whether the guest may change `rel` on `drive` (`ERROR_ACCESS_DENIED`
    /// inside a folder `protect_from_guest` named). Its host path is
    /// canonicalized as far as it exists, so another drive, another case
    /// or `..` reaches the same answer.
    pub(crate) fn check_guest_change_at(&self, drive: u8, rel: &str) -> VfsResult<()> {
        // A drive the host settings map read-only (ADR-0204).
        if self.drive_config(drive).is_some_and(|c| c.read_only) { return Err(Os2Error::WRITE_PROTECT); }
        if self.guest_read_only.is_empty() { return Ok(()); }
        let Ok(backend) = self.backend(drive) else { return Ok(()) };
        let Some(host) = backend.place_on_host(rel)? else { return Ok(()) };
        let host = canonical_as_far_as_exists(&host);
        let fold = |p: &Path| p.to_string_lossy().to_ascii_uppercase();
        let target = fold(&host);
        let inside = |dirs: &[PathBuf]| dirs.iter().any(|dir| {
            let dir = fold(dir);
            target.strip_prefix(&dir).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        });
        if inside(&self.guest_read_only) && !inside(&self.guest_writable) { Err(Os2Error::ACCESS_DENIED) } else { Ok(()) }
    }

    /// Whether the guest may give folder `rel` on `drive` another name: not
    /// one that a folder kept or hidden from it lies in, which would move
    /// along and leave its place free for the guest's own.
    fn check_guest_moves(&self, drive: u8, rel: &str) -> VfsResult<()> {
        if self.guest_read_only.is_empty() && self.guest_hidden.is_empty() { return Ok(()); }
        let Some(host) = self.backend(drive)?.place_on_host(rel)? else { return Ok(()) };
        let fold = |p: &Path| p.to_string_lossy().to_ascii_uppercase();
        let moved = fold(&canonical_as_far_as_exists(&host));
        let holds = |dir: &PathBuf| fold(dir).strip_prefix(&moved).is_some_and(|rest| rest.starts_with('/'));
        if self.guest_read_only.iter().chain(&self.guest_hidden).any(holds) { Err(Os2Error::ACCESS_DENIED) } else { Ok(()) }
    }

    /// `check_guest_change_at` for an OS/2 path.
    pub fn check_guest_change(&self, os2_path: &str) -> VfsResult<()> {
        let (drive, rel) = self.resolve_path(os2_path)?;
        self.check_guest_change_at(drive, &rel)
    }

    /// Create a DriveManager with default configuration:
    /// C: → `~/.local/share/warpine/drive_c/`
    ///
    /// The directory is created if it does not exist.
    /// Falls back to `./drive_c/` if the home directory cannot be determined.
    pub fn with_default_config() -> Self {
        Self::with_drive_c(Self::default_drive_c_path())
    }

    /// The user's drive C: `$XDG_DATA_HOME/warpine/drive_c` (by default
    /// `~/.local/share/warpine/drive_c`). Nothing is created.
    pub fn default_drive_c_path() -> PathBuf {
        let base_dir = std::env::var("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| {
                std::env::var("HOME")
                    .map(|h| PathBuf::from(h).join(".local/share"))
                    .unwrap_or_else(|_| PathBuf::from("."))
            });
        base_dir.join("warpine/drive_c")
    }

    /// A drive manager with the session's drive C, for a process that runs
    /// no program: its `CONFIG.SYS`, `C:\WARPINE\SERVICES`, the programs.
    pub fn of_session() -> Self {
        let path = Self::default_drive_c_path();
        let mut drives = Self::with_drive_c(path.clone());
        match super::vfs_hostdir::HostDirBackend::new(path) {
            Ok(backend) => drives.mount(2, Box::new(backend)),
            Err(e) => log::warn!("[vfs] no drive C: {e}"),
        }
        drives
    }

    /// A drive manager whose C: is the host directory `drive_c_path`
    /// (created if missing), the current drive.
    pub fn with_drive_c(drive_c_path: PathBuf) -> Self {
        let mut dm = Self::new();

        if let Err(e) = std::fs::create_dir_all(&drive_c_path) {
            log::warn!("Failed to create default C: drive directory {}: {}",
                       drive_c_path.display(), e);
        }

        dm.set_drive_config(2, DriveConfig {
            host_path: drive_c_path,
            label: "OS2".to_string(),
            read_only: false,
        });

        dm
    }

    /// Mount the drives the host settings map (ADR-0204): each usable one
    /// (an existing directory overlapping no other drive) gets its
    /// configuration and a host directory backend; the rest are left out
    /// with a warning.
    pub fn mount_settings_drives(&mut self, settings: &crate::settings::Settings) {
        let Some(c) = self.drive_config(2).map(|c| c.host_path.clone()) else { return };
        for (drive, dir, d) in crate::settings::usable_drives(settings, &c) {
            if self.drive_config(drive).is_some() { continue; }
            let label = d.label.clone().unwrap_or_else(|| crate::settings::file::letter(drive).to_string());
            match super::vfs_hostdir::HostDirBackend::new(dir.clone()) {
                Ok(backend) => {
                    let backend = backend.with_label(&label);
                    self.set_drive_config(drive, DriveConfig { host_path: dir.clone(), label, read_only: d.read_only });
                    self.mount(drive, Box::new(backend));
                    log::info!("Mounted {}: → {}", crate::settings::file::letter(drive), dir.display());
                }
                Err(e) => log::warn!("[settings] drive {}: {}: {e:?}", crate::settings::file::letter(drive), dir.display()),
            }
        }
    }

    /// Mount a backend on a drive letter (0=A, 1=B, ..., 25=Z).
    pub fn mount(&mut self, drive: u8, backend: Box<dyn VfsBackend>) {
        assert!(drive < 26, "Drive index must be 0-25");
        backend.show_names_in(&self.codepage);
        self.drives[drive as usize] = Some(std::sync::Arc::from(backend));
    }

    /// Mount the read-only volume `backend` (a package, ADR-0165) as the
    /// folder `point` of mounted drive `drive` (relative, `\` or `/`
    /// between its parts). The folder and those above it are made on the
    /// drive first, so the folders above list it; the drive's other paths
    /// stay its own.
    pub fn mount_folder(&mut self, drive: u8, point: &str, backend: Box<dyn VfsBackend>) -> VfsResult<()> {
        let point = point.replace('\\', "/");
        let point = point.trim_matches('/');
        let base = self.drives.get_mut(drive as usize).and_then(Option::take).ok_or(Os2Error::INVALID_DRIVE)?;
        let result = make_folders(base.as_ref(), point);
        let mut mounted = super::vfs_package::MountedBackend::new(base);
        if result.is_ok() { mounted.mount(point, backend); }
        self.drives[drive as usize] = Some(std::sync::Arc::new(mounted));
        result
    }

    /// Make folder `path` of mounted drive `drive` (relative, `\` or `/`
    /// between its parts) and those above it, where missing.
    pub fn make_folders(&self, drive: u8, path: &str) -> VfsResult<()> {
        let path = path.replace('\\', "/");
        make_folders(self.backend(drive)?, path.trim_matches('/'))
    }

    /// The default environment's temporary folder
    /// (`config_sys_parse::DEFAULT_TMP_DIR`), made when missing (under any
    /// case it already has): Warpine's `TMP` names it for every program.
    /// Where it cannot be made (a read-only drive, a package's view) it
    /// is left out.
    pub fn make_temp_folder(&self) {
        if let Ok((drive, rel)) = self.resolve_path_unchecked(super::config_sys_parse::DEFAULT_TMP_DIR)
            && let Err(e) = self.make_folders(drive, &rel) {
            log::debug!("the temporary folder {} is not there: {e:?}", super::config_sys_parse::DEFAULT_TMP_DIR);
        }
    }

    /// Unmount a drive letter.
    pub fn unmount(&mut self, drive: u8) {
        assert!(drive < 26, "Drive index must be 0-25");
        self.drives[drive as usize] = None;
    }

    /// Set the configuration for a drive (host path, label, read-only flag).
    /// This stores the config for later use when creating a backend.
    pub fn set_drive_config(&mut self, drive: u8, config: DriveConfig) {
        assert!(drive < 26, "Drive index must be 0-25");
        self.drive_configs[drive as usize] = Some(config);
    }

    /// Set drive `drive`'s volume label (`DosSetFSInfo` level
    /// `FSIL_VOLSER`, CMD.EXE's `LABEL`): at most [`MAX_VOLUME_LABEL`]
    /// characters none of which a file name refuses, empty for none.
    /// `ERROR_LABEL_TOO_LONG`, `ERROR_INVALID_NAME`, `ERROR_WRITE_PROTECT`
    /// on a read-only drive, `ERROR_ACCESS_DENIED` in a process kept from
    /// its guest's folders (a package's: the label is the user's).
    pub fn set_label(&self, drive: u8, label: &str) -> VfsResult<()> {
        use super::constants::{ERROR_ACCESS_DENIED, ERROR_INVALID_NAME, ERROR_LABEL_TOO_LONG};
        if label.chars().count() > MAX_VOLUME_LABEL { return Err(Os2Error(ERROR_LABEL_TOO_LONG)); }
        if label.chars().any(|c| c.is_control() || LABEL_REFUSED.contains(c)) { return Err(Os2Error(ERROR_INVALID_NAME)); }
        if super::inherit::guest_read_only() { return Err(Os2Error(ERROR_ACCESS_DENIED)); }
        if self.drive_config(drive).is_some_and(|c| c.read_only) { return Err(Os2Error::WRITE_PROTECT); }
        self.backend(drive)?.set_fs_info_volume(label)
    }

    /// Get the configuration for a drive, if set.
    pub fn drive_config(&self, drive: u8) -> Option<&DriveConfig> {
        if drive >= 26 { return None; }
        self.drive_configs[drive as usize].as_ref()
    }

    /// Resolve an OS/2 path (e.g. `C:\hello.exe`) to the corresponding host
    /// filesystem path by routing through the mounted VFS backend.
    ///
    /// Returns `None` if the drive is not mounted, the path does not exist,
    /// or the backend does not expose host paths.
    /// The file `os2_path` names, opened beneath its drive's root for `how`
    /// ([`VfsBackend::open_host_file`]). A write is refused where the
    /// guest may not change the drive (`check_guest_change`).
    pub fn open_host_file(&self, os2_path: &str, how: HostOpen) -> VfsResult<std::fs::File> {
        if matches!(how, HostOpen::Write { .. }) { self.check_guest_change(os2_path)?; }
        let (drive, rel) = self.resolve_path(os2_path)?;
        self.backend(drive)?.open_host_file(&rel, how)
    }

    pub fn resolve_to_host_path(&self, os2_path: &str) -> Option<std::path::PathBuf> {
        let (drive, rel) = self.resolve_path(os2_path).ok()?;
        let backend = self.drives[drive as usize].as_ref()?;
        backend.to_host_path(&rel)
    }

    /// The host path a file named by `os2_path` may be created or replaced
    /// at, inside a drive: the file's own when it exists
    /// ([`Self::resolve_to_host_path`]), else where the backend would
    /// create it (`to_host_path_for_create`: its existing parent inside the
    /// drive, a plain name). `None` when the path leaves the drives:
    /// callers never fall back to the guest's string as a host path.
    pub fn resolve_new_host_path(&self, os2_path: &str) -> Option<std::path::PathBuf> {
        if let Some(p) = self.resolve_to_host_path(os2_path) { return Some(p); }
        let (drive, rel) = self.resolve_path(os2_path).ok()?;
        self.drives[drive as usize].as_ref()?.to_host_path_for_create(&rel)
    }

    /// The OS/2 path (`X:\DIR\FILE`) of host file `host`, when it lies
    /// inside a configured drive's host directory (both canonicalised, so
    /// symbolic links cannot place it elsewhere); `None` otherwise.
    pub fn host_to_os2_path(&self, host: &std::path::Path) -> Option<String> {
        let host = host.canonicalize().ok()?;
        self.drive_configs.iter().enumerate().find_map(|(i, cfg)| {
            let root = cfg.as_ref()?.host_path.canonicalize().ok()?;
            let rel = host.strip_prefix(&root).ok()?;
            let parts: Vec<String> = rel.components()
                .map(|c| super::names::shown(c.as_os_str(), self.names_codepage()).into_owned()).collect();
            Some(format!("{}:\\{}", (b'A' + i as u8) as char, parts.join("\\")))
        })
    }

    /// The backend of `drive`, shared: kept past the drive manager's lock,
    /// for a wait that must not hold it (`profile::lock_outside`, ADR-0193
    /// rule 5).
    pub fn backend_arc(&self, drive: u8) -> Option<std::sync::Arc<dyn VfsBackend>> {
        self.drives.get(drive as usize)?.clone()
    }

    /// Get the backend for a drive, or INVALID_DRIVE if not mounted.
    /// The backend of drive or package view `drive` (an open handle's).
    fn slot(&self, drive: u8) -> Option<&std::sync::Arc<dyn VfsBackend>> {
        match drive.checked_sub(PACKAGE_VIEW_BASE) {
            None => self.drives.get(drive as usize)?.as_ref(),
            Some(i) => self.views.get(i as usize)?.as_ref().map(|v| &v.backend),
        }
    }

    /// The `.WAP` file `rel` of `drive` lies in, and the path inside it,
    /// when a part of `rel` before its last is a `.WAP` file (not a
    /// folder) of the drive.
    fn package_part(&self, drive: u8, rel: &str) -> Option<(String, String)> {
        let (wap, inner) = split_at_package(rel)?;
        let st = self.backend(drive).ok()?.query_path_info(&wap, 1).ok()?;
        (!st.attributes.contains(FileAttribute::DIRECTORY)).then_some((wap, inner))
    }

    /// `.WAP` `wap` of `drive`, opened beneath the drive's root (a link
    /// swapped in leads nowhere outside it), and its identity.
    fn open_package(&self, drive: u8, wap: &str) -> VfsResult<(std::fs::File, FileIdentity)> {
        let file = self.backend(drive)?.open_host_file(wap, HostOpen::Read)?;
        let meta = file.metadata().map_err(|_| Os2Error::PATH_NOT_FOUND)?;
        if meta.len() > MAX_PACKAGE_VIEW_BYTES { return Err(Os2Error::NOT_ENOUGH_MEMORY); }
        Ok((file, identity_of(&meta)))
    }

    /// A package's read-only backend from the `.WAP` file `file` opened
    /// (the bytes read from that descriptor, so what was checked is read);
    /// one that is no package is no folder (`PATH_NOT_FOUND`).
    fn package_backend(file: std::fs::File) -> VfsResult<std::sync::Arc<dyn VfsBackend>> {
        use std::io::Read;
        let mut data = Vec::new();
        file.take(MAX_PACKAGE_VIEW_BYTES + 1).read_to_end(&mut data).map_err(|_| Os2Error::PATH_NOT_FOUND)?;
        if data.len() as u64 > MAX_PACKAGE_VIEW_BYTES { return Err(Os2Error::NOT_ENOUGH_MEMORY); }
        let backend = super::vfs_package::PackageBackend::new(data).map_err(|_| Os2Error::PATH_NOT_FOUND)?;
        Ok(std::sync::Arc::new(backend))
    }

    /// The view of `.WAP` `wap` of `drive` as a drive number for handles:
    /// a kept one while the file is the same, else made, in a free slot or
    /// one no handle uses; `TOO_MANY_OPEN_FILES` when every slot is in use.
    fn package_view(&mut self, drive: u8, wap: &str) -> VfsResult<u8> {
        let (file, identity) = self.open_package(drive, wap)?;
        let key = wap.to_ascii_uppercase();
        if let Some(i) = self.views.iter().position(|v| v.as_ref().is_some_and(|v| v.is(drive, &key, identity))) {
            return Ok(PACKAGE_VIEW_BASE + i as u8);
        }
        let in_use = |i: usize| self.view_in_use(PACKAGE_VIEW_BASE + i as u8);
        let slot = (0..MAX_PACKAGE_VIEWS).find(|&i| self.views[i].is_none())
            .or_else(|| (0..MAX_PACKAGE_VIEWS).find(|&i| !in_use(i)))
            .ok_or(Os2Error::TOO_MANY_OPEN_FILES)?;
        // One read for a look already: taken, not read again.
        let kept = self.take_look(drive, &key, identity);
        let view = match kept {
            Some(v) => v,
            None => PackageView { drive, wap: key, identity, backend: Self::package_backend(file)? },
        };
        if let Some(old) = self.views[slot].replace(view) { self.keep_look(old); }
        Ok(PACKAGE_VIEW_BASE + slot as u8)
    }

    /// The backend of `.WAP` `wap` of `drive` for one look: a view or a
    /// look kept while the file is the same, else read now and kept for
    /// the next look (normally [`ready_package`] read it before, outside
    /// the lock).
    fn package_look(&self, drive: u8, wap: &str) -> VfsResult<std::sync::Arc<dyn VfsBackend>> {
        let (file, identity) = self.open_package(drive, wap)?;
        let key = wap.to_ascii_uppercase();
        if let Some(v) = self.views.iter().flatten().find(|v| v.is(drive, &key, identity)) {
            return Ok(v.backend.clone());
        }
        if let Some(v) = self.looks.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|v| v.is(drive, &key, identity)) {
            return Ok(v.backend.clone());
        }
        let backend = Self::package_backend(file)?;
        self.keep_look(PackageView { drive, wap: key, identity, backend: backend.clone() });
        Ok(backend)
    }

    /// Keep package `v` for looks, newest last, dropping the oldest past
    /// the bounds (the newest always kept).
    fn keep_look(&self, v: PackageView) {
        let mut looks = self.looks.lock().unwrap_or_else(|e| e.into_inner());
        looks.retain(|l| !(l.drive == v.drive && l.wap == v.wap));
        looks.push(v);
        while looks.len() > 1 && (looks.len() > MAX_PACKAGE_LOOKS
            || looks.iter().map(PackageView::bytes).sum::<u64>() > MAX_PACKAGE_LOOK_BYTES) {
            looks.remove(0);
        }
    }

    /// The look kept of `.WAP` `key` of `drive` as it is now, taken out.
    fn take_look(&self, drive: u8, key: &str, identity: FileIdentity) -> Option<PackageView> {
        let mut looks = self.looks.lock().unwrap_or_else(|e| e.into_inner());
        let i = looks.iter().position(|v| v.is(drive, key, identity))?;
        Some(looks.remove(i))
    }

    /// The `.WAP` that `os2_path` looks into when no view or look holds it
    /// as it is now, opened for [`PackageLoad::load`] (outside the lock)
    /// and reserved among the reads in flight. `None` too when that
    /// package is being read already, or the bytes in flight would pass
    /// `MAX_PACKAGE_BYTES_IN_FLIGHT`: the call then reads it under the
    /// lock, one at a time (code review, round six).
    pub fn package_to_ready(&self, os2_path: &str) -> Option<PackageLoad> {
        let (drive, rel) = self.resolve_path(os2_path).ok()?;
        let (wap, _) = self.package_part(drive, &rel)?;
        let (file, identity) = self.open_package(drive, &wap).ok()?;
        let key = wap.to_ascii_uppercase();
        let held = self.views.iter().flatten().any(|v| v.is(drive, &key, identity))
            || self.looks.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|v| v.is(drive, &key, identity));
        if held { return None; }
        let reserved = (drive, key.clone(), identity);
        {
            let mut f = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
            let bytes = f.bytes.checked_add(identity.2)?;
            if f.loads.contains(&reserved) || bytes > MAX_PACKAGE_BYTES_IN_FLIGHT { return None; }
            f.loads.insert(reserved.clone());
            f.bytes = bytes;
        }
        let _guard = InFlightGuard { in_flight: self.in_flight.clone(), key: reserved };
        Some(PackageLoad { drive, wap: key, identity, file, _guard })
    }

    /// The bytes of `.WAP` files being read outside the lock (tests).
    #[cfg(test)]
    pub fn package_bytes_in_flight(&self) -> u64 {
        self.in_flight.lock().unwrap_or_else(|e| e.into_inner()).bytes
    }

    /// Keep a package [`ready_package`] read, unless one of it is held
    /// meanwhile; its reservation in flight is given back after.
    pub fn insert_ready(&self, ready: ReadyPackage) {
        let ReadyPackage(v, _guard) = ready;
        if self.views.iter().flatten().any(|h| h.is(v.drive, &v.wap, v.identity)) { return; }
        self.keep_look(v);
    }

    /// How many packages are kept for looks (tests).
    #[cfg(test)]
    pub fn package_looks(&self) -> usize {
        self.looks.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    /// Whether package view slot `i` holds a package (tests).
    #[cfg(test)]
    pub fn package_view_held(&self, i: usize) -> bool {
        self.views[i].is_some()
    }

    pub fn backend(&self, drive: u8) -> VfsResult<&dyn VfsBackend> {
        if drive >= 26 {
            return self.slot(drive).map(|b| b.as_ref()).ok_or(Os2Error::INVALID_DRIVE);
        }
        self.drives[drive as usize]
            .as_deref()
            .ok_or(Os2Error::INVALID_DRIVE)
    }

    /// Resolve an OS/2 path to (drive_index, relative_path_within_volume).
    ///
    /// Handles drive letter extraction, relative path resolution against
    /// per-drive current directories, and backslash conversion.
    /// Check if a path refers to an OS/2 reserved device name.
    /// Returns the device name (uppercase) if matched, None otherwise.
    /// Device names are matched case-insensitively, with or without extensions.
    pub fn check_device_name(path: &str) -> Option<&'static str> {
        // Extract the filename component
        let filename = path.rsplit(&['\\', '/'][..]).next().unwrap_or(path);
        // A drive with no folder after it: `C:NUL`.
        let filename = match filename.as_bytes() {
            [drive, b':', ..] if drive.is_ascii_alphabetic() => &filename[2..],
            _ => filename,
        };
        // Strip extension if present
        let base = filename.split('.').next().unwrap_or(filename);
        match base.to_ascii_uppercase().as_str() {
            "NUL" => Some("NUL"),
            "CON" => Some("CON"),
            "CLOCK$" => Some("CLOCK$"),
            "KBD$" => Some("KBD$"),
            "SCREEN$" => Some("SCREEN$"),
            _ => None,
        }
    }

    pub fn resolve_path(&self, os2_path: &str) -> VfsResult<(u8, String)> {
        let (drive, resolved) = self.resolve_path_unchecked(os2_path)?;
        self.check_guest_hidden(drive, &resolved)?;
        Ok((drive, resolved))
    }

    /// `resolve_path` without the folders hidden from the guest: for
    /// Warpine's own set-up of them, and its own files there (the
    /// profiles' lock files, `profile::lock`).
    pub(crate) fn resolve_path_unchecked(&self, os2_path: &str) -> VfsResult<(u8, String)> {
        // Reject UNC paths (\\server\share)
        if os2_path.starts_with("\\\\") || os2_path.starts_with("//") {
            return Err(Os2Error::PATH_NOT_FOUND);
        }

        let path = os2_path.replace('\\', "/");

        // Extract drive letter or use current drive
        let (drive, rest) = if path.len() >= 2 && path.as_bytes()[1] == b':' {
            let letter = path.as_bytes()[0].to_ascii_uppercase();
            if !letter.is_ascii_uppercase() {
                return Err(Os2Error::PATH_NOT_FOUND);
            }
            (letter - b'A', &path[2..])
        } else {
            (self.current_disk, path.as_str())
        };

        // `ERROR_INVALID_DRIVE` is the answer of the calls that take a
        // drive's number; the pages of those that take a path have
        // `ERROR_PATH_NOT_FOUND` (ADR-0247).
        if self.drives[drive as usize].is_none() {
            return Err(Os2Error::PATH_NOT_FOUND);
        }

        // Strip leading slash
        let rest = rest.trim_start_matches('/');

        // Whether the path names its root (`\…`, `C:\…`).
        let names_root = if path.len() >= 2 && path.as_bytes()[1] == b':' {
            path.as_bytes().get(2) == Some(&b'/')
        } else {
            path.starts_with('/')
        };

        // If relative, prepend per-drive current directory
        let resolved = if rest.is_empty() {
            // `C:` is the drive's current directory; `\` and `C:\` its root.
            if names_root { String::new() } else { self.current_dirs[drive as usize].clone() }
        } else if os2_path.contains('\\') || os2_path.contains('/') {
            // Check if originally absolute (had drive: + slash or just started with slash)
            let was_absolute = if path.len() >= 2 && path.as_bytes()[1] == b':' {
                path.len() > 2 && path.as_bytes()[2] == b'/'
            } else {
                os2_path.starts_with('\\') || os2_path.starts_with('/')
            };
            if was_absolute {
                rest.to_string()
            } else {
                let cur = &self.current_dirs[drive as usize];
                if cur.is_empty() {
                    rest.to_string()
                } else {
                    format!("{}/{}", cur, rest)
                }
            }
        } else {
            // Simple filename, prepend current directory
            let cur = &self.current_dirs[drive as usize];
            if cur.is_empty() {
                rest.to_string()
            } else {
                format!("{}/{}", cur, rest)
            }
        };
        let full = full_name(drive, normalize_rel_path(&resolved).as_deref().unwrap_or(&resolved));
        super::names::check_length(&full, self.names_codepage())?;

        Ok((drive, resolved))
    }

    /// The program's codepage, shared with the drives.
    pub(crate) fn codepage(&self) -> std::sync::Arc<std::sync::atomic::AtomicU32> { self.codepage.clone() }

    fn names_codepage(&self) -> u32 { self.codepage.load(std::sync::atomic::Ordering::Relaxed) }

    /// `os2_path`'s fully qualified name (`X:\dir\name`), as the drive's
    /// current directory makes it, with `.` and `..` resolved and the
    /// caller's case kept; `PATH_NOT_FOUND` above the root.
    pub fn qualified_name(&self, os2_path: &str) -> VfsResult<String> {
        let (drive, rel) = self.resolve_path(os2_path)?;
        let rel = normalize_rel_path(&rel).ok_or(Os2Error::PATH_NOT_FOUND)?;
        Ok(full_name(drive, &rel))
    }

    // ── File Handle Management ──

    /// Open a file and assign an OS/2 handle.
    /// Returns (os2_handle, open_action).
    ///
    /// A package's program opens through the function [`open_file`], which
    /// asks its portal too, with the drive manager's lock let go.
    pub fn open_file(
        &mut self,
        os2_path: &str,
        mode: OpenMode,
        sharing: SharingMode,
        flags: OpenFlags,
        attributes: FileAttribute,
    ) -> VfsResult<(u32, OpenAction)> {
        self.open_or_ask(os2_path, mode, sharing, flags, attributes).map_err(|refused| refused.error)
    }

    /// [`Self::open_file`]; an open the drives refuse that the process's
    /// portal may grant says what to ask it.
    fn open_or_ask(
        &mut self,
        os2_path: &str,
        mode: OpenMode,
        sharing: SharingMode,
        flags: OpenFlags,
        attributes: FileAttribute,
    ) -> Result<(u32, OpenAction), OpenRefused> {
        // Intercept OS/2 device names — they bypass the filesystem
        if let Some(device) = Self::check_device_name(os2_path) {
            log::debug!("Device name '{}' detected in path '{}'", device, os2_path);
            // NUL device: open /dev/null
            if device == "NUL" {
                // Use HandleManager for device handles (not VFS-backed)
                return Err(Os2Error::INVALID_PARAMETER.into()); // caller should handle NUL specially
            }
            // Other devices (CON, KBD$, SCREEN$) — not filesystem-backed
            return Err(Os2Error::INVALID_PARAMETER.into());
        }

        let (drive, rel_path) = self.resolve_path(os2_path)?;
        // A file inside a `.WAP` of the drive, read through the package's
        // file (ADR-0170 addendum 2026-12-13); nothing in it changes, and
        // whether it exists is the package's to say (code review, round
        // five: the drive was asked, so "create if new" refused a file the
        // package has).
        let inside = self.package_part(drive, &rel_path);
        let in_package_file = inside.is_some();
        let exists = |dm: &Self, d: u8, p: &str| dm.slot(d).is_some_and(|b| b.query_path_info(p, 1).is_ok());
        let (drive, rel_path, changes) = match inside {
            Some((wap, inner)) => {
                self.need_a_handle()?;
                let view = self.package_view(drive, &wap)?;
                let changes = mode != OpenMode::ReadOnly || flags.exist_action == ExistAction::Replace
                    || (flags.new_action == NewAction::Create && !exists(self, view, &inner));
                if changes {
                    // No handle uses the view: it is let go (code review,
                    // round six: it stayed pinned until its slot was reused).
                    self.let_go_unused_view(view);
                    return Err(Os2Error::WRITE_PROTECT.into());
                }
                (view, inner, false)
            }
            None => {
                // Writing, replacing or creating in a protected folder.
                let changes = mode != OpenMode::ReadOnly || flags.exist_action == ExistAction::Replace
                    || (flags.new_action == NewAction::Create && !exists(self, drive, &rel_path));
                (drive, rel_path, changes)
            }
        };
        if changes { self.check_guest_change_at(drive, &rel_path)?; }
        // The process's limit (code review 2026-12-03: it was reported but
        // not kept).
        if let Err(e) = self.need_a_handle() {
            self.let_go_unused_view(drive);
            return Err(e.into());
        }
        let backend = self.slot(drive).ok_or(Os2Error::INVALID_DRIVE)?;
        let (vfs_handle, action) = match backend.open(&rel_path, mode, sharing, flags, attributes) {
            Ok(o) => o,
            Err(error) => {
                // What the drive refuses or does not show a package's
                // process, its portal may hold: a file the user granted it
                // (ADR-0211 decision 3).
                let ask = self.portal.as_ref()
                    .filter(|_| !in_package_file
                        && [Os2Error::ACCESS_DENIED, Os2Error::PATH_NOT_FOUND, Os2Error::FILE_NOT_FOUND].contains(&error))
                    .map(|portal| PortalAsk { portal: portal.clone(), backend: backend.clone(), drive, rel_path: rel_path.clone() });
                // A failed open inside a package lets its view go when
                // nothing else uses it (code review, round six).
                self.let_go_unused_view(drive);
                return Err(OpenRefused { error, ask });
            }
        };
        Ok((self.add_file(drive, vfs_handle, rel_path), action))
    }

    /// A handle for the backend's open file `vfs_handle`.
    fn add_file(&mut self, drive: u8, vfs_handle: VfsFileHandle, rel_path: String) -> u32 {
        let os2_handle = self.alloc_handle();
        self.file_handles.insert(os2_handle, FileEntry { drive, vfs_handle, rel_path: rel_path.into(), busy: std::sync::Arc::default() });
        self.file_refs.insert((drive, vfs_handle), 1);
        os2_handle
    }

    /// Take `file`, which the portal gave for `ask`, as an open file of
    /// its drive. The lock was let go meanwhile: the drive must still be
    /// the one asked for, and the process may have used up its handles.
    fn adopt_portal_file(&mut self, ask: PortalAsk, file: std::fs::File, mode: OpenMode, sharing: SharingMode) -> VfsResult<u32> {
        self.need_a_handle()?;
        if !self.slot(ask.drive).is_some_and(|b| std::sync::Arc::ptr_eq(b, &ask.backend)) { return Err(Os2Error::INVALID_DRIVE); }
        let vfs_handle = ask.backend.adopt_host_file(&ask.rel_path, file, mode, sharing)?;
        Ok(self.add_file(ask.drive, vfs_handle, ask.rel_path))
    }

    /// The file handles a child process inherits: those the program opened
    /// (Warpine's own have no state), without `OPEN_FLAGS_NOINHERIT` and
    /// not protected, as a child is not told a handle's lock.
    pub fn files_for_child(&self) -> Vec<ChildFile> {
        let mut files: Vec<ChildFile> = self.file_handles.iter().filter_map(|(&handle, e)| {
            let state = *self.fh_states.get(&handle)?;
            let kept = state & (OPEN_FLAGS_NOINHERIT | OPEN_FLAGS_PROTECTED_HANDLE) != 0 || e.drive >= PACKAGE_VIEW_BASE;
            (!kept).then(|| ChildFile { handle, state: state & !FH_STATE_NOT_INHERITED, drive: e.drive, path: e.rel_path.to_string(),
                                        file: e.vfs_handle.0 })
        }).collect();
        files.sort_by_key(|f| f.handle);
        files
    }

    /// Take handle `from.handle`, inherited from the parent process, whose
    /// open file `file` is.
    pub fn inherit_file(&mut self, from: &ChildFile, file: std::fs::File) -> VfsResult<()> {
        let (mode, sharing) = (OpenMode::from_raw(from.state)?, SharingMode::from_raw(from.state)?);
        let backend = self.slot(from.drive).ok_or(Os2Error::INVALID_DRIVE)?.clone();
        // Number 0 to 2 is the console's until now; another in use is not
        // the parent's to give.
        if from.handle >= STD_HANDLES && self.handle_in_use(from.handle) { return Err(Os2Error::INVALID_TARGET_HANDLE); }
        let vfs_handle = backend.inherit_host_file(&from.path, file, mode, sharing)?;
        self.release_for_dup(from.handle);
        self.file_handles.insert(from.handle, FileEntry { drive: from.drive, vfs_handle, rel_path: from.path.as_str().into(), busy: std::sync::Arc::default() });
        self.file_refs.insert((from.drive, vfs_handle), 1);
        self.set_fh_state(from.handle, from.state);
        Ok(())
    }

    /// The file handles the process has open: the standard three and its
    /// files, pipes and devices.
    pub fn open_handle_count(&self) -> u32 {
        (STD_HANDLES as usize + self.file_handles.len() + self.pipe_handles.len() + self.console_handles.len())
            .min(u32::MAX as usize) as u32
    }

    /// The most file handles the process may have.
    pub fn max_file_handles(&self) -> u32 { self.max_file_handles }

    /// `DosSetMaxFH(count)`: the limit becomes `count`, which may not be
    /// below the handles open nor above `MAX_FILE_HANDLES`
    /// (`INVALID_PARAMETER`; unverified where OS/2 draws the lower line).
    pub fn set_max_file_handles(&mut self, count: u32) -> VfsResult<()> {
        if count < self.open_handle_count() || count > MAX_FILE_HANDLES {
            return Err(Os2Error::INVALID_PARAMETER);
        }
        self.max_file_handles = count;
        Ok(())
    }

    /// `DosSetRelMaxFH(delta)`: the limit moved by `delta`, never below the
    /// handles open nor above `MAX_FILE_HANDLES`; the new limit.
    pub fn add_max_file_handles(&mut self, delta: i32) -> u32 {
        let wanted = i64::from(self.max_file_handles) + i64::from(delta);
        let floor = i64::from(self.open_handle_count());
        self.max_file_handles = wanted.clamp(floor, i64::from(MAX_FILE_HANDLES)) as u32;
        self.max_file_handles
    }

    /// The lowest free handle number from 3 on (closed numbers are used
    /// again, so handles stay small — C runtimes index tables by them).
    fn alloc_handle(&mut self) -> u32 {
        self.closing.retain(|(_, busy)| busy.strong_count() > 0);
        let mut h = self.next_file_handle;
        while self.handle_in_use(h) {
            h += 1;
        }
        h
    }

    fn handle_in_use(&self, h: u32) -> bool {
        self.file_handles.contains_key(&h) || self.console_handles.contains_key(&h)
            || self.pipe_handles.contains(&h) || self.closing.iter().any(|(n, busy)| *n == h && busy.strong_count() > 0)
    }

    /// A new handle number for the pipe table; pipes and devices count as
    /// the files do.
    pub fn reserve_pipe_handle(&mut self) -> VfsResult<u32> {
        self.need_a_handle()?;
        let h = self.alloc_handle();
        self.pipe_handles.insert(h);
        Ok(h)
    }

    /// `TOO_MANY_OPEN_FILES` when the process has all the handles it may.
    fn need_a_handle(&self) -> VfsResult<()> {
        if self.open_handle_count() >= self.max_file_handles { Err(Os2Error::TOO_MANY_OPEN_FILES) } else { Ok(()) }
    }

    /// What `DosQueryFHState` tells of file or console handle `handle`:
    /// the open mode it got with `DosOpen`, or one that says nothing is
    /// denied; `None` for a handle that is not open here.
    pub fn fh_state(&self, handle: u32) -> Option<u32> {
        use super::constants::{OPEN_ACCESS_READWRITE, OPEN_SHARE_DENYNONE};
        if !self.is_file(handle) && self.console_stream(handle).is_none() { return None; }
        Some(self.fh_states.get(&handle).copied().unwrap_or(OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE))
    }

    /// Keep `state` for open file or console handle `handle`.
    pub fn set_fh_state(&mut self, handle: u32, state: u32) {
        self.fh_states.insert(handle, state);
    }

    /// Whether `new` may be a duplicate's number: a standard handle's, or
    /// that of a handle open now (Control Program Reference, `DosDupHandle`).
    pub fn may_dup_into(&self, new: u32) -> bool {
        new < STD_HANDLES || self.file_handles.contains_key(&new) || self.console_handles.contains_key(&new)
            || self.pipe_handles.contains(&new)
    }

    /// A lock request on `handle` begins to wait for `range`; what is given
    /// becomes true when it is cancelled.
    pub fn lock_wait_begins(&mut self, handle: u32, range: FileLockRange) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
        let cancelled = std::sync::Arc::<std::sync::atomic::AtomicBool>::default();
        self.lock_waits.push(LockWait { handle, range, cancelled: cancelled.clone() });
        cancelled
    }

    /// Whether a thread waits for a range of `handle` (tests).
    #[cfg(test)]
    pub fn waits_for_a_lock(&self, handle: u32) -> bool { self.lock_waits.iter().any(|w| w.handle == handle) }

    /// The wait that `cancelled` belongs to is over.
    pub fn lock_wait_ends(&mut self, cancelled: &std::sync::Arc<std::sync::atomic::AtomicBool>) {
        self.lock_waits.retain(|w| !std::sync::Arc::ptr_eq(&w.cancelled, cancelled));
    }

    /// End every wait for `range` on `handle`; `CANCEL_VIOLATION` when
    /// there is none.
    pub fn cancel_lock_waits(&mut self, handle: u32, range: FileLockRange) -> VfsResult<()> {
        if !self.file_handles.contains_key(&handle) { return Err(Os2Error::INVALID_HANDLE); }
        let mut found = false;
        for w in self.lock_waits.iter().filter(|w| w.handle == handle && w.range == range) {
            w.cancelled.store(true, std::sync::atomic::Ordering::Relaxed);
            found = true;
        }
        if found { Ok(()) } else { Err(Os2Error::CANCEL_VIOLATION) }
    }

    /// Mark `h` as a pipe-table number (a pipe duplicated into it, or
    /// inherited at it); free it first with `release_for_dup`.
    pub fn reserve_pipe_handle_at(&mut self, h: u32) {
        self.pipe_handles.insert(h);
    }

    /// The numbers reserved for the pipe table, sorted.
    pub fn pipe_handle_numbers(&self) -> Vec<u32> {
        let mut n: Vec<u32> = self.pipe_handles.iter().copied().collect();
        n.sort_unstable();
        n
    }

    /// The pipe table no longer holds `h`.
    pub fn release_pipe_handle(&mut self, h: u32) {
        self.pipe_handles.remove(&h);
    }

    /// Close a file handle: a file, or a duplicate of the console. The
    /// backend file is closed with the last handle that shares it.
    pub fn close_file(&mut self, handle: u32) -> VfsResult<()> {
        self.fh_states.remove(&handle);
        if self.console_handles.remove(&handle).is_some() {
            return Ok(());
        }
        let entry = self.file_handles.remove(&handle).ok_or(Os2Error::INVALID_HANDLE)?;
        // I/O in flight on this number finishes on its own target; the
        // number waits for it (ADR-0168, decision 4).
        if std::sync::Arc::strong_count(&entry.busy) > 1 {
            self.closing.push((handle, std::sync::Arc::downgrade(&entry.busy)));
        }
        let key = (entry.drive, entry.vfs_handle);
        let refs = self.file_refs.get(&key).copied().unwrap_or(1);
        if refs > 1 {
            self.file_refs.insert(key, refs - 1);
            return Ok(());
        }
        self.file_refs.remove(&key);
        let backend = self.slot(entry.drive).ok_or(Os2Error::INVALID_HANDLE)?;
        let closed = backend.close(entry.vfs_handle);
        self.let_go_unused_view(entry.drive);
        closed
    }

    /// A host duplicate of open file `handle` (see
    /// `VfsBackend::clone_host_file`).
    pub fn clone_host_file(&self, handle: u32) -> Option<std::fs::File> {
        let entry = self.file_handles.get(&handle)?;
        self.slot(entry.drive)?.clone_host_file(entry.vfs_handle)
    }

    /// Whether `handle` is an open file (also a standard handle redirected
    /// to one).
    pub fn is_file(&self, handle: u32) -> bool {
        self.file_handles.contains_key(&handle)
    }

    /// The standard console stream (0 = keyboard, 1 = screen, 2 = error
    /// output) that `handle` refers to: an unredirected, unclosed standard
    /// handle or a duplicate of one. `None` for files and unknown handles.
    pub fn console_stream(&self, handle: u32) -> Option<u32> {
        if let Some(&s) = self.console_handles.get(&handle) {
            return Some(s);
        }
        if handle < STD_HANDLES && !self.file_handles.contains_key(&handle)
            && !self.closed_std[handle as usize] {
            return Some(handle);
        }
        None
    }

    /// After `DosClose` of a standard handle: it stays closed (it is not
    /// the console again) until something is duplicated into it.
    pub fn mark_std_closed(&mut self, handle: u32) {
        if handle < STD_HANDLES {
            self.fh_states.remove(&handle);
            self.closed_std[handle as usize] = true;
        }
    }

    /// Make `new` free for a duplicate: close what it was (file or console
    /// duplicate) and clear a closed standard handle's mark.
    pub fn release_for_dup(&mut self, new: u32) {
        let _ = self.close_file(new);
        if new < STD_HANDLES {
            self.closed_std[new as usize] = false;
        }
    }

    /// Duplicate file handle `old` (`DosDupHandle`): into `new` (closing
    /// what `new` was) or, for `None`, a fresh handle. Both share the file
    /// and its pointer.
    pub fn dup_file(&mut self, old: u32, new: Option<u32>) -> VfsResult<u32> {
        let entry = self.file_handles.get(&old).ok_or(Os2Error::INVALID_HANDLE)?.clone();
        if new == Some(old) {
            return Ok(old);
        }
        let target = match new {
            Some(n) => { self.release_for_dup(n); n }
            None => { self.need_a_handle()?; self.alloc_handle() }
        };
        if let Some(&state) = self.fh_states.get(&old) { self.fh_states.insert(target, state); }
        *self.file_refs.entry((entry.drive, entry.vfs_handle)).or_insert(1) += 1;
        // The new number's own I/O is its own (ADR-0168).
        self.file_handles.insert(target, FileEntry { busy: std::sync::Arc::default(), ..entry });
        Ok(target)
    }

    /// Make a handle refer to console stream `stream` (`DosDupHandle` of a
    /// console handle): into `new` (closing what it was) or a fresh handle.
    pub fn dup_console(&mut self, stream: u32, new: Option<u32>) -> VfsResult<u32> {
        let target = match new {
            Some(n) => { self.release_for_dup(n); n }
            None => { self.need_a_handle()?; self.alloc_handle() }
        };
        if target != stream {
            self.console_handles.insert(target, stream);
        }
        Ok(target)
    }

    /// Give this process a portal (ADR-0211 decision 3): a package's
    /// process, once, before its program runs.
    pub fn set_portal(&mut self, portal: std::sync::Arc<PortalOpen>) {
        self.portal = Some(portal);
    }

    /// Whether this process has a portal: a package's, in its namespaces.
    pub fn has_portal(&self) -> bool {
        self.portal.is_some()
    }

    /// Open file `handle`'s I/O, to run after this lock is let go
    /// (ADR-0168).
    pub fn io_target(&self, handle: u32) -> VfsResult<IoTarget> {
        let entry = self.file_handles.get(&handle).ok_or(Os2Error::INVALID_HANDLE)?;
        let backend = self.slot(entry.drive).cloned().ok_or(Os2Error::INVALID_HANDLE)?;
        let write_through = self.fh_states.get(&handle).is_some_and(|s| s & super::constants::OPEN_FLAGS_WRITE_THROUGH != 0);
        Ok(IoTarget { backend, handle: entry.vfs_handle, write_through, _busy: entry.busy.clone() })
    }

    /// Read from an open file.
    pub fn read_file(&self, handle: u32, buf: &mut [u8]) -> VfsResult<usize> {
        let entry = self.file_handles.get(&handle).ok_or(Os2Error::INVALID_HANDLE)?;
        let backend = self.slot(entry.drive).ok_or(Os2Error::INVALID_HANDLE)?;
        backend.read(entry.vfs_handle, buf)
    }

    /// Write to an open file.
    pub fn write_file(&self, handle: u32, buf: &[u8]) -> VfsResult<usize> {
        let entry = self.file_handles.get(&handle).ok_or(Os2Error::INVALID_HANDLE)?;
        let backend = self.slot(entry.drive).ok_or(Os2Error::INVALID_HANDLE)?;
        backend.write(entry.vfs_handle, buf)
    }

    /// Seek within an open file.
    pub fn seek_file(&self, handle: u32, offset: i64, mode: SeekMode) -> VfsResult<u64> {
        let entry = self.file_handles.get(&handle).ok_or(Os2Error::INVALID_HANDLE)?;
        let backend = self.slot(entry.drive).ok_or(Os2Error::INVALID_HANDLE)?;
        backend.seek(entry.vfs_handle, offset, mode)
    }

    /// Flush buffered writes for a file handle.
    pub fn flush_file(&self, handle: u32) -> VfsResult<()> {
        let entry = self.file_handles.get(&handle).ok_or(Os2Error::INVALID_HANDLE)?;
        let backend = self.slot(entry.drive).ok_or(Os2Error::INVALID_HANDLE)?;
        backend.flush(entry.vfs_handle)
    }

    /// Set the size of an open file (truncate or extend).
    pub fn set_file_size(&self, handle: u32, size: u64) -> VfsResult<()> {
        let entry = self.file_handles.get(&handle).ok_or(Os2Error::INVALID_HANDLE)?;
        let backend = self.slot(entry.drive).ok_or(Os2Error::INVALID_HANDLE)?;
        backend.set_file_size(entry.vfs_handle, size)
    }

    /// Apply byte-range locks and unlocks on an open file handle.
    pub fn set_file_locks(&self, handle: u32, unlock: &[FileLockRange], lock: &[FileLockRange], shared: bool) -> VfsResult<()> {
        let entry = self.file_handles.get(&handle).ok_or(Os2Error::INVALID_HANDLE)?;
        let backend = self.slot(entry.drive).ok_or(Os2Error::INVALID_HANDLE)?;
        backend.set_file_locks(entry.vfs_handle, unlock, lock, shared)
    }

    /// [`VfsBackend::convert_file_lock`] for open file `handle`.
    pub fn convert_file_lock(&self, handle: u32, range: FileLockRange, shared: bool) -> VfsResult<()> {
        let entry = self.file_handles.get(&handle).ok_or(Os2Error::INVALID_HANDLE)?;
        self.slot(entry.drive).ok_or(Os2Error::INVALID_HANDLE)?.convert_file_lock(entry.vfs_handle, range, shared)
    }

    /// The I/O of every open file (`DosResetBuffer` for all of them).
    pub fn io_targets(&self) -> Vec<IoTarget> {
        self.file_handles.keys().filter_map(|&h| self.io_target(h).ok()).collect()
    }

    // ── Find Handle Management ──

    /// Start a directory search and assign an OS/2 handle.
    /// Returns (os2_hdir, first_entry).
    pub fn find_first(
        &mut self,
        os2_path: &str,
        attributes: FileAttribute,
        level: u32,
    ) -> VfsResult<(u32, DirEntry)> {
        self.find_first_at(os2_path, attributes, level, HDIR_CREATE)
    }

    /// [`Self::find_first`] with the caller's `*phdir` (code review
    /// 2026-12-04: it was ignored, so searches restarted on one handle
    /// leaked): `HDIR_SYSTEM` or a search still open is reused, its old
    /// search ended first; `HDIR_CREATE` is a new
    /// handle, the lowest free number past `HDIR_SYSTEM`.
    pub fn find_first_at(
        &mut self,
        os2_path: &str,
        attributes: FileAttribute,
        level: u32,
        hdir: u32,
    ) -> VfsResult<(u32, DirEntry)> {
        let reuse = hdir == HDIR_SYSTEM || self.find_handles.contains_key(&hdir);
        if !reuse && hdir != HDIR_CREATE { return Err(Os2Error::INVALID_HANDLE); }
        if reuse && self.find_handles.contains_key(&hdir) {
            let _ = self.find_close(hdir);
        }
        let (drive, rel_path) = self.resolve_path(os2_path)?;
        if !reuse && self.find_handles.len() >= MAX_SEARCHES {
            return Err(Os2Error::NO_MORE_SEARCH_HANDLES);
        }
        // A search inside a `.WAP` lists the package's entries through its
        // view, read-only (round six S1; the view stays while the search
        // is open).
        let (drive, rel_path) = match self.package_part(drive, &rel_path) {
            Some((wap, inner)) => (self.package_view(drive, &wap)?, inner),
            None => (drive, rel_path),
        };
        let backend = self.slot(drive).ok_or(Os2Error::INVALID_DRIVE)?;
        let found = backend.find_first(&rel_path, attributes);
        let (vfs_handle, entry) = match found {
            Ok(f) => f,
            Err(e) => {
                self.let_go_unused_view(drive);
                return Err(e);
            }
        };
        let os2_handle = if reuse {
            hdir
        } else {
            (FIRST_FIND_HANDLE..).find(|h| !self.find_handles.contains_key(h)).unwrap_or(FIRST_FIND_HANDLE)
        };
        self.find_handles.insert(
            os2_handle,
            FindEntry { drive, vfs_handle, level, dir: parent_dir(&rel_path) },
        );
        Ok((os2_handle, entry))
    }

    /// The drive and drive-relative path of entry `name` of search `handle`
    /// (`.` and `..` resolved; `None` above the root or for no search).
    pub fn find_entry_path(&self, handle: u32, name: &str) -> Option<(u8, String)> {
        let e = self.find_handles.get(&handle)?;
        let joined = if e.dir.is_empty() { name.to_string() } else { format!("{}/{name}", e.dir) };
        Some((e.drive, normalize_rel_path(&joined)?))
    }

    /// Get the info level for a find handle (1=FIL_STANDARD, 2=FIL_QUERYEASIZE).
    pub fn find_level(&self, handle: u32) -> u32 {
        self.find_handles.get(&handle).map_or(1, |e| e.level)
    }

    /// Get the next matching entry from a directory search.
    pub fn find_next(&self, handle: u32) -> VfsResult<DirEntry> {
        let entry = self.find_handles.get(&handle).ok_or(Os2Error::INVALID_HANDLE)?;
        let backend = self.slot(entry.drive).ok_or(Os2Error::INVALID_HANDLE)?;
        backend.find_next(entry.vfs_handle)
    }

    /// Give back the last `count` entries of search `handle` (they did not
    /// fit the caller's buffer).
    pub fn find_unread(&self, handle: u32, count: usize) -> VfsResult<()> {
        if count == 0 { return Ok(()); }
        let entry = self.find_handles.get(&handle).ok_or(Os2Error::INVALID_HANDLE)?;
        let backend = self.slot(entry.drive).ok_or(Os2Error::INVALID_HANDLE)?;
        backend.find_unread(entry.vfs_handle, count)
    }

    /// Close a directory search handle.
    pub fn find_close(&mut self, handle: u32) -> VfsResult<()> {
        let entry = self.find_handles.remove(&handle).ok_or(Os2Error::INVALID_HANDLE)?;
        let backend = self.slot(entry.drive).ok_or(Os2Error::INVALID_HANDLE)?;
        let closed = backend.find_close(entry.vfs_handle);
        self.let_go_unused_view(entry.drive);
        closed
    }

    /// Whether package view `drive` (a number past Z) is used by an open
    /// file or a search.
    fn view_in_use(&self, drive: u8) -> bool {
        self.file_refs.keys().any(|&(d, _)| d == drive) || self.find_handles.values().any(|f| f.drive == drive)
    }

    /// A package view nothing uses any more goes back among the looks,
    /// within their bounds (code review, round five: kept views pinned
    /// up to 4 × 256 MB). Nothing for a drive.
    fn let_go_unused_view(&mut self, drive: u8) {
        if let Some(i) = drive.checked_sub(PACKAGE_VIEW_BASE).map(usize::from)
            && !self.view_in_use(drive)
            && let Some(v) = self.views.get_mut(i).and_then(Option::take) {
            self.keep_look(v);
        }
    }

    // ── Directory Operations ──

    /// Create a directory.
    pub fn create_dir(&self, os2_path: &str) -> VfsResult<()> {
        let (drive, rel_path) = self.resolve_path(os2_path)?;
        self.check_guest_change_at(drive, &rel_path)?;
        self.backend(drive)?.create_dir(&rel_path)
    }

    /// Remove an empty directory.
    /// The drive's root is refused (`ERROR_ACCESS_DENIED`, unverified) and
    /// so is the current directory (`ERROR_CURRENT_DIRECTORY`); code review
    /// 2026-12-04: an empty drive's host directory itself was removed.
    pub fn delete_dir(&self, os2_path: &str) -> VfsResult<()> {
        let (drive, rel_path) = self.resolve_path(os2_path)?;
        let rel = normalize_rel_path(&rel_path).ok_or(Os2Error::PATH_NOT_FOUND)?;
        if rel.is_empty() {
            return Err(Os2Error::ACCESS_DENIED);
        }
        let current = &self.current_dirs[drive as usize];
        // By the host's folder too: `SUB.` and a stand-in name it as well.
        let backend = self.backend(drive)?;
        if current.eq_ignore_ascii_case(&rel) || backend.to_host_path(&rel).is_some_and(|host| Some(host) == backend.to_host_path(current)) {
            return Err(Os2Error::CURRENT_DIRECTORY);
        }
        self.check_guest_change_at(drive, &rel_path)?;
        backend.delete_dir(&rel_path)
    }

    /// Remove the file or `folder` that a call has just made at a path it
    /// resolved, as the call fails after all. Its own handle may be open.
    pub fn remove_made(&self, (drive, rel_path): &(u8, String), folder: bool) {
        if self.check_guest_change_at(*drive, rel_path).is_err() { return; }
        let Ok(backend) = self.backend(*drive) else { return };
        let _ = if folder { backend.delete_dir(rel_path) } else { backend.delete(rel_path) };
    }

    /// `ERROR_SHARING_VIOLATION` when the programs that have the file open
    /// do not let a call by name use it so.
    pub fn need(&self, drive: u8, rel_path: &str, wanted: PathUse) -> VfsResult<()> {
        // A file inside a package only reads.
        if self.package_part(drive, rel_path).is_some() { return Ok(()); }
        if self.backend(drive)?.allows(rel_path, wanted) { Ok(()) } else { Err(Os2Error::SHARING_VIOLATION) }
    }

    /// Delete a file. One that is open, in any program, is not.
    pub fn delete_file(&self, os2_path: &str) -> VfsResult<()> {
        let (drive, rel_path) = self.resolve_path(os2_path)?;
        self.check_guest_change_at(drive, &rel_path)?;
        self.need(drive, &rel_path, PathUse::Remove)?;
        self.backend(drive)?.delete(&rel_path)
    }

    /// Rename or move a file within the same drive (DosMove).
    /// A file that is open, in any program, is not moved, nor a directory
    /// holding one this process has open (those of other processes are not
    /// looked for). As the Control Program Reference
    /// says, a directory does not move into itself or one of its
    /// descendants (`ERROR_CIRCULARITY_REQUESTED`), nor while it, or one
    /// under it, is the drive's current directory (`ERROR_DIRECTORY_IN_CDS`;
    /// TODO(unverified): this process's only, other processes' current
    /// directories are not known here). An existing target is refused.
    pub fn rename_file(&self, old_path: &str, new_path: &str) -> VfsResult<()> {
        let (drive_old, rel_old) = self.resolve_path(old_path)?;
        let (drive_new, rel_new) = self.resolve_path(new_path)?;
        if drive_old != drive_new {
            return Err(Os2Error::NOT_SAME_DEVICE);
        }
        self.check_guest_change_at(drive_old, &rel_old)?;
        self.check_guest_change_at(drive_new, &rel_new)?;
        self.check_guest_moves(drive_old, &rel_old)?;
        if let (Some(old), Some(new)) = (normalize_rel_path(&rel_old), normalize_rel_path(&rel_new)) && !old.is_empty() {
            if renamed_rest(&new, &old).is_some_and(|rest| !rest.is_empty()) {
                return Err(Os2Error::CIRCULARITY_REQUESTED);
            }
            if renamed_rest(&self.current_dirs[drive_old as usize], &old).is_some() {
                return Err(Os2Error::DIRECTORY_IN_CDS);
            }
            // The same by the host's folders: `SUB.` and a stand-in name
            // them as well.
            let backend = self.backend(drive_old)?;
            if let Some(from) = backend.to_host_path(&old) {
                let to = backend.to_host_path(&new).or_else(|| backend.to_host_path_for_create(&new));
                if to.is_some_and(|to| to != from && to.starts_with(&from)) { return Err(Os2Error::CIRCULARITY_REQUESTED); }
                if backend.to_host_path(&self.current_dirs[drive_old as usize]).is_some_and(|here| here.starts_with(&from)) {
                    return Err(Os2Error::DIRECTORY_IN_CDS);
                }
            }
        }
        // An existing target is not replaced (TODO(unverified): the Control
        // Program Reference lists ERROR_ACCESS_DENIED without naming the
        // case); the same entry under another case is a rename.
        let backend = self.backend(drive_old)?;
        if backend.query_path_info(&rel_new, 1).is_ok() && backend.to_host_path(&rel_new) != backend.to_host_path(&rel_old) {
            return Err(Os2Error::ACCESS_DENIED);
        }
        self.need(drive_old, &rel_old, PathUse::Remove)?;
        // Made since the look above: it is there.
        self.backend(drive_old)?.rename_new(&rel_old, &rel_new).map_err(|e| if e == Os2Error::FILE_EXISTS { Os2Error::ACCESS_DENIED } else { e })
    }

    /// Copy a file, replacing the target (unit tests).
    #[cfg(test)]
    pub fn copy_file(&self, src_path: &str, dst_path: &str) -> VfsResult<()> {
        super::vfs_copy::copy_with(self, src_path, dst_path, super::constants::DCPY_EXISTING, &|| false)
    }

    /// Whether `os2_path` lies in a folder hidden from the program.
    pub(super) fn hidden_from_guest(&self, os2_path: &str) -> bool {
        self.resolve_path_unchecked(os2_path).is_ok_and(|(drive, rel)| self.check_guest_hidden(drive, &rel).is_err())
    }

    /// Whether the drive of the file `path` has room for it to be `size`
    /// bytes long, its present ones reused; true when that cannot be told.
    pub(super) fn may_hold(&self, path: &str, size: u64) -> bool {
        let Ok((drive, rel)) = self.resolve_path(path) else { return true };
        let Some(backend) = self.slot(drive) else { return true };
        let Ok(space) = backend.query_fs_info_alloc() else { return true };
        let free = u64::from(space.available_units) * u64::from(space.sectors_per_unit) * u64::from(space.bytes_per_sector);
        size <= free.saturating_add(backend.query_path_info(&rel, FIL_STANDARD).map_or(0, |status| status.file_size))
    }

    /// What copying `src_path` to `dst_path` needs of the drives; the copy
    /// is made after this lock (ADR-0168, step 2).
    pub(super) fn copy_plan(&self, src_path: &str, dst_path: &str) -> VfsResult<CopyPlan> {
        let (drive_src, rel_src) = self.resolve_path(src_path)?;
        let (drive_dst, rel_dst) = self.resolve_path(dst_path)?;
        // Nothing is written inside a package (ADR-0170 addendum).
        if self.package_part(drive_dst, &rel_dst).is_some() { return Err(Os2Error::WRITE_PROTECT); }
        self.check_guest_change_at(drive_dst, &rel_dst)?;
        let dst = self.drives[drive_dst as usize].clone().ok_or(Os2Error::INVALID_DRIVE)?;
        // A source inside a `.WAP` of its drive is read through the
        // package's view (round six: CMD.EXE's COPY out of a package).
        if let Some((wap, inner)) = self.package_part(drive_src, &rel_src) {
            let src = self.package_look(drive_src, &wap)?;
            return Ok(CopyPlan { src, dst, rel_src: inner, rel_dst, onto_itself: false, into_itself: false });
        }
        let src = self.drives[drive_src as usize].clone().ok_or(Os2Error::INVALID_DRIVE)?;
        // By their real host paths: two drives can share a host folder, and
        // a link names another place.
        let from = src.to_host_path(&rel_src).map(|p| canonical_as_far_as_exists(&p));
        let to = dst.to_host_path(&rel_dst).or_else(|| dst.to_host_path_for_create(&rel_dst)).map(|p| canonical_as_far_as_exists(&p));
        let (onto_itself, into_itself) = match (&from, &to) {
            (Some(from), Some(to)) => (from == to, to.starts_with(from)),
            _ => (false, false),
        };
        Ok(CopyPlan { src, dst, rel_src, rel_dst, onto_itself, into_itself })
    }

    // ── Metadata ──

    /// Query file/directory status by path.
    pub fn query_path_info(&self, os2_path: &str, level: u32) -> VfsResult<FileStatus> {
        let (drive, rel_path) = self.resolve_path(os2_path)?;
        // Inside a `.WAP` of the drive (ADR-0170 addendum 2026-12-13).
        if let Some((wap, inner)) = self.package_part(drive, &rel_path) {
            return self.package_look(drive, &wap)?.query_path_info(&inner, level);
        }
        self.backend(drive)?.query_path_info(&rel_path, level)
    }

    /// Whether `os2_path` names a file (not a folder) on a mounted drive.
    pub fn is_file_path(&self, os2_path: &str) -> bool {
        self.query_path_info(os2_path, 1).is_ok_and(|st| !st.attributes.contains(FileAttribute::DIRECTORY))
    }

    /// `ERROR_SHARING_VIOLATION` when the programs that have the file at
    /// `os2_path` open do not let it be read. (A file that is not there is
    /// for the reader to find.)
    pub fn need_read(&self, os2_path: &str) -> VfsResult<()> {
        let Ok((drive, rel)) = self.resolve_path(os2_path) else { return Ok(()) };
        self.need(drive, &rel, PathUse::Read)
    }

    /// The whole of file `os2_path`, read through its drive's backend for
    /// Warpine's own use (a module in a package, ADR-0165): no OS/2 handle
    /// is taken, so the process's handle limit does not apply. A file over
    /// `max` bytes is refused with `ERROR_NOT_ENOUGH_MEMORY`.
    pub fn read_whole_file(&self, os2_path: &str, max: usize) -> VfsResult<Vec<u8>> {
        self.read_plan(os2_path, max)?.run()
    }

    /// [`Self::read_whole_file`]'s lookup, made under this lock; the read
    /// is [`ReadPlan::run`], made after it (ADR-0168, step 2).
    pub fn read_plan(&self, os2_path: &str, max: usize) -> VfsResult<ReadPlan> {
        let (drive, rel) = self.resolve_path(os2_path)?;
        // Inside a `.WAP` of the drive (ADR-0170 addendum 2026-12-13).
        if let Some((wap, inner)) = self.package_part(drive, &rel) {
            return Ok(ReadPlan { backend: self.package_look(drive, &wap)?, rel: inner, max });
        }
        let backend = self.drives[drive as usize].clone().ok_or(Os2Error::INVALID_DRIVE)?;
        Ok(ReadPlan { backend, rel, max })
    }

    /// The EA writes of file `rel` on `drive`, checked here: a guest may
    /// change it (`check_guest_change_at`), and nothing inside a `.WAP`
    /// is written. The writes are [`EaPlan::set_ea`], made after this lock.
    pub fn ea_plan(&self, drive: u8, rel: &str) -> VfsResult<EaPlan> {
        if self.package_part(drive, rel).is_some() { return Err(Os2Error::WRITE_PROTECT); }
        self.check_guest_change_at(drive, rel)?;
        let backend = self.slot(drive).cloned().ok_or(Os2Error::INVALID_DRIVE)?;
        Ok(EaPlan { backend, rel: rel.to_string() })
    }

    /// Query file status by open handle.
    pub fn query_file_info(&self, handle: u32, level: u32) -> VfsResult<FileStatus> {
        let entry = self.file_handles.get(&handle).ok_or(Os2Error::INVALID_HANDLE)?;
        self.backend(entry.drive)?.query_file_info(entry.vfs_handle, level)
    }

    /// The drive and drive-relative path open file `handle` was opened by.
    pub fn file_path(&self, handle: u32) -> VfsResult<(u8, String)> {
        let entry = self.file_handles.get(&handle).ok_or(Os2Error::INVALID_HANDLE)?;
        Ok((entry.drive, entry.rel_path.to_string()))
    }

    /// Set file status by path (`DosSetPathInfo`).
    pub fn set_path_info(&self, os2_path: &str, level: u32, info: &FileStatus) -> VfsResult<()> {
        let (drive, rel_path) = self.resolve_path(os2_path)?;
        self.check_guest_change_at(drive, &rel_path)?;
        self.need(drive, &rel_path, PathUse::Change)?;
        self.backend(drive)?.set_path_info(&rel_path, level, info)
    }

    /// Set file status by open handle (`DosSetFileInfo`).
    pub fn set_file_info(&self, handle: u32, level: u32, info: &FileStatus) -> VfsResult<()> {
        let entry = self.file_handles.get(&handle).ok_or(Os2Error::INVALID_HANDLE)?;
        self.check_guest_change_at(entry.drive, &entry.rel_path)?;
        self.backend(entry.drive)?.set_file_info(entry.vfs_handle, level, info)
    }

    // ── Drive/Directory State ──

    /// Get the current drive (0=A, 1=B, 2=C, ...).
    pub fn current_disk(&self) -> u8 {
        self.current_disk
    }

    /// Get the current drive as OS/2 convention (1=A, 2=B, 3=C, ...).
    pub fn current_disk_os2(&self) -> u8 {
        self.current_disk + 1
    }

    /// Set the current drive (OS/2 convention: 1=A, 2=B, 3=C, ...).
    pub fn set_current_disk(&mut self, disk_os2: u8) -> VfsResult<()> {
        if disk_os2 == 0 || disk_os2 > 26 {
            return Err(Os2Error::INVALID_DRIVE);
        }
        let idx = disk_os2 - 1;
        if self.drives[idx as usize].is_none() {
            return Err(Os2Error::INVALID_DRIVE);
        }
        self.current_disk = idx;
        Ok(())
    }

    /// Get the current directory for a drive (0-based index).
    /// Returns the path without drive letter or leading backslash.
    pub fn current_dir(&self, drive: u8) -> &str {
        if drive >= 26 { return ""; }
        &self.current_dirs[drive as usize]
    }

    /// Set the current directory for a drive. `.` and `..` are collapsed;
    /// the directory must exist (`ERROR_PATH_NOT_FOUND` otherwise, also
    /// for a file or for `..` above the root, which is unverified).
    pub fn set_current_dir(&mut self, os2_path: &str) -> VfsResult<()> {
        let (drive, rel_path) = self.resolve_path(os2_path)?;
        let rel_path = normalize_rel_path(&rel_path).ok_or(Os2Error::PATH_NOT_FOUND)?;
        if !rel_path.is_empty() {
            let backend = self.drives[drive as usize].as_ref().ok_or(Os2Error::INVALID_DRIVE)?;
            let status = backend.query_path_info(&rel_path, 1).map_err(|e| match e {
                Os2Error::FILE_NOT_FOUND => Os2Error::PATH_NOT_FOUND,
                other => other,
            })?;
            if !status.attributes.contains(FileAttribute::DIRECTORY) {
                return Err(Os2Error::PATH_NOT_FOUND);
            }
        }
        self.current_dirs[drive as usize] = rel_path;
        Ok(())
    }

    /// A drive's current directory as OS/2 shows it: `\` separators, no
    /// drive letter and no leading `\` (what `DosQueryCurrentDir` returns).
    pub fn current_dir_os2(&self, drive: u8) -> String {
        self.current_dir(drive).replace('/', "\\")
    }

    /// Get a bitmask of mounted drives (bit 0 = A:, bit 1 = B:, ...).
    pub fn logical_drive_map(&self) -> u32 {
        let mut map = 0u32;
        for (i, d) in self.drives.iter().enumerate() {
            if d.is_some() {
                map |= 1 << i;
            }
        }
        map
    }
}

/// What follows `old` in `path` when `path` is `old` or lies inside it
/// (names compared without regard to case, as the drives look them up).
fn renamed_rest<'a>(path: &'a str, old: &str) -> Option<&'a str> {
    let head = path.get(..old.len())?;
    let rest = &path[old.len()..];
    (head.eq_ignore_ascii_case(old) && (rest.is_empty() || rest.starts_with('/'))).then_some(rest)
}

/// The directory part of drive-relative `rel_path` (`/` separators), empty
/// for the root.
fn parent_dir(rel_path: &str) -> String {
    rel_path.rsplit_once('/').map_or(String::new(), |(dir, _)| dir.to_string())
}

/// `rel_path` (`/` separators) with `.` and `..` collapsed and empty parts
/// dropped; `None` when `..` would leave the drive's root.
/// `path` canonicalized through its longest existing ancestor, the rest
/// appended as given (a file about to be made, in a folder that exists).
pub(crate) fn canonical_as_far_as_exists(path: &Path) -> PathBuf {
    let mut rest = Vec::new();
    let mut at = path;
    loop {
        if let Ok(c) = at.canonicalize() {
            return rest.iter().rev().fold(c, |acc: PathBuf, part| acc.join(part));
        }
        match (at.parent(), at.file_name()) {
            (Some(parent), Some(name)) => { rest.push(name.to_os_string()); at = parent; }
            _ => return path.to_path_buf(),
        }
    }
}

/// `X:\DIR\FILE` for `rel` (`/` between parts) of `drive`.
fn full_name(drive: u8, rel: &str) -> String { format!("{}:\\{}", (b'A' + drive) as char, rel.replace('/', "\\")) }

pub fn normalize_rel_path(rel_path: &str) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for part in rel_path.split('/') {
        match part {
            "" | "." => {}
            ".." => { parts.pop()?; }
            _ => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

// ── Tests ──

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    #[test]
    fn test_os2_error_constants() {
        assert_eq!(Os2Error::NO_ERROR.0, 0);
        assert_eq!(Os2Error::FILE_NOT_FOUND.0, 2);
        assert_eq!(Os2Error::PATH_NOT_FOUND.0, 3);
        assert_eq!(Os2Error::ACCESS_DENIED.0, 5);
        assert_eq!(Os2Error::INVALID_HANDLE.0, 6);
        assert_eq!(Os2Error::INVALID_DRIVE.0, 15);
        assert_eq!(Os2Error::NO_MORE_FILES.0, 18);
        assert_eq!(Os2Error::SHARING_VIOLATION.0, 32);
        assert_eq!(Os2Error::LOCK_VIOLATION.0, 33);
        assert_eq!(Os2Error::FILE_EXISTS.0, 80);
        assert_eq!(Os2Error::INVALID_PARAMETER.0, 87);
        assert_eq!(Os2Error::BUFFER_OVERFLOW.0, 111);
        assert_eq!(Os2Error::DISK_FULL.0, 112);
        assert_eq!(Os2Error::INVALID_LEVEL.0, 124);
        assert_eq!(Os2Error::FILENAME_EXCED_RANGE.0, 206);
    }

    #[test]
    fn test_os2_error_debug() {
        assert_eq!(format!("{:?}", Os2Error::FILE_NOT_FOUND), "Os2Error(2=FILE_NOT_FOUND)");
        assert_eq!(format!("{:?}", Os2Error(999)), "Os2Error(999)");
    }

    #[test]
    fn test_open_mode_from_raw() {
        assert_eq!(OpenMode::from_raw(0x0000).unwrap(), OpenMode::ReadOnly);
        assert_eq!(OpenMode::from_raw(0x0001).unwrap(), OpenMode::WriteOnly);
        assert_eq!(OpenMode::from_raw(0x0002).unwrap(), OpenMode::ReadWrite);
        assert_eq!(OpenMode::from_raw(0x0042).unwrap(), OpenMode::ReadWrite); // extra bits ignored
        assert_eq!(OpenMode::from_raw(0x0003), Err(Os2Error::INVALID_ACCESS));
    }

    #[test]
    fn test_sharing_mode_from_raw() {
        assert_eq!(SharingMode::from_raw(0x10), Ok(SharingMode::DenyReadWrite));
        assert_eq!(SharingMode::from_raw(0x20), Ok(SharingMode::DenyWrite));
        assert_eq!(SharingMode::from_raw(0x30), Ok(SharingMode::DenyRead));
        assert_eq!(SharingMode::from_raw(0x40), Ok(SharingMode::DenyNone));
        assert_eq!(SharingMode::from_raw(0x12), Ok(SharingMode::DenyReadWrite), "with access bits");
        for none in [0x00, 0x50, 0x70, 0x02] { assert_eq!(SharingMode::from_raw(none), Err(Os2Error::INVALID_PARAMETER)); }
    }

    #[test]
    fn a_programs_open_flags_are_checked() {
        for good in [0x01, 0x02, 0x10, 0x11, 0x12] { assert!(OpenFlags::checked(good).is_ok(), "{good:#x}"); }
        for bad in [0x03, 0x0F, 0x21, 0xF1, 0x0100, 0x8000_0001] {
            assert!(matches!(OpenFlags::checked(bad), Err(Os2Error::INVALID_PARAMETER)), "{bad:#x}");
        }
    }

    #[test]
    fn test_open_flags_from_raw() {
        // 0x0012 = CREATE_IF_NEW | REPLACE_IF_EXISTS
        let flags = OpenFlags::from_raw(0x0012);
        assert_eq!(flags.exist_action, ExistAction::Replace);
        assert_eq!(flags.new_action, NewAction::Create);

        // 0x0001 = OPEN_IF_EXISTS
        let flags = OpenFlags::from_raw(0x0001);
        assert_eq!(flags.exist_action, ExistAction::Open);
        assert_eq!(flags.new_action, NewAction::Fail);

        // 0x0011 = OPEN_IF_EXISTS | CREATE_IF_NEW
        let flags = OpenFlags::from_raw(0x0011);
        assert_eq!(flags.exist_action, ExistAction::Open);
        assert_eq!(flags.new_action, NewAction::Create);
    }

    #[test]
    fn test_seek_mode_from_raw() {
        assert_eq!(SeekMode::from_raw(0).unwrap(), SeekMode::Begin);
        assert_eq!(SeekMode::from_raw(1).unwrap(), SeekMode::Current);
        assert_eq!(SeekMode::from_raw(2).unwrap(), SeekMode::End);
        assert!(SeekMode::from_raw(3).is_err());
    }

    #[test]
    fn test_file_attribute_contains() {
        let attr = FileAttribute(0x21); // READONLY | ARCHIVE
        assert!(attr.contains(FileAttribute::READONLY));
        assert!(attr.contains(FileAttribute::ARCHIVE));
        assert!(!attr.contains(FileAttribute::HIDDEN));
        assert!(!attr.contains(FileAttribute::DIRECTORY));
    }

    // ── Mock backend for DriveManager tests ──

    /// Minimal mock backend: every file is there, and takes no byte written
    /// to it, as on a full disk.
    pub(in crate::loader) struct MockBackend;

    impl VfsBackend for MockBackend {
        fn open(&self, _path: &str, _mode: OpenMode, _sharing: SharingMode,
                _flags: OpenFlags, _attrs: FileAttribute) -> VfsResult<(VfsFileHandle, OpenAction)> {
            Ok((VfsFileHandle(42), OpenAction::Created))
        }
        fn close(&self, _handle: VfsFileHandle) -> VfsResult<()> { Ok(()) }
        fn read(&self, _handle: VfsFileHandle, _buf: &mut [u8]) -> VfsResult<usize> { Ok(0) }
        fn write(&self, _handle: VfsFileHandle, _buf: &[u8]) -> VfsResult<usize> { Ok(0) }
        fn seek(&self, _handle: VfsFileHandle, _offset: i64, _mode: SeekMode) -> VfsResult<u64> { Ok(0) }
        fn set_file_size(&self, _handle: VfsFileHandle, _size: u64) -> VfsResult<()> { Ok(()) }
        fn flush(&self, _handle: VfsFileHandle) -> VfsResult<()> { Ok(()) }
        fn find_first(&self, _pattern: &str, _attrs: FileAttribute) -> VfsResult<(VfsFindHandle, DirEntry)> {
            Err(Os2Error::NO_MORE_FILES)
        }
        fn find_next(&self, _handle: VfsFindHandle) -> VfsResult<DirEntry> { Err(Os2Error::NO_MORE_FILES) }
        fn find_unread(&self, _handle: VfsFindHandle, _count: usize) -> VfsResult<()> { Ok(()) }
        fn find_close(&self, _handle: VfsFindHandle) -> VfsResult<()> { Ok(()) }
        fn create_dir(&self, _path: &str) -> VfsResult<()> { Ok(()) }
        fn delete_dir(&self, _path: &str) -> VfsResult<()> { Ok(()) }
        fn delete(&self, _path: &str) -> VfsResult<()> { Ok(()) }
        fn rename(&self, _old: &str, _new: &str) -> VfsResult<()> { Ok(()) }
        /// Every path is a directory (so `set_current_dir` takes any).
        fn query_path_info(&self, _path: &str, _level: u32) -> VfsResult<FileStatus> {
            Ok(FileStatus {
                creation_date: 0, creation_time: 0, last_access_date: 0, last_access_time: 0,
                last_write_date: 0, last_write_time: 0, file_size: 0, file_alloc: 0,
                attributes: FileAttribute::DIRECTORY,
            })
        }
        fn query_file_info(&self, _handle: VfsFileHandle, _level: u32) -> VfsResult<FileStatus> {
            Err(Os2Error::INVALID_HANDLE)
        }
        fn set_file_info(&self, _handle: VfsFileHandle, _level: u32, _info: &FileStatus) -> VfsResult<()> {
            Ok(())
        }
        fn set_path_info(&self, _path: &str, _level: u32, _info: &FileStatus) -> VfsResult<()> {
            Ok(())
        }
        fn get_ea(&self, _path: &str, _name: &str) -> VfsResult<EaEntry> { Err(Os2Error::EA_NOT_FOUND) }
        fn set_ea(&self, _path: &str, _ea: &EaEntry) -> VfsResult<()> { Ok(()) }
        fn enum_ea(&self, _path: &str) -> VfsResult<Vec<EaEntry>> { Ok(Vec::new()) }
        fn query_fs_info_alloc(&self) -> VfsResult<FsAllocate> {
            Ok(FsAllocate { id_filesystem: 0, sectors_per_unit: 1, total_units: 1000, available_units: 500, bytes_per_sector: 512 })
        }
        fn query_fs_info_volume(&self) -> VfsResult<FsVolumeInfo> {
            Ok(FsVolumeInfo { serial_number: 0x12345678, label: "MOCK".to_string() })
        }
        fn set_fs_info_volume(&self, _label: &str) -> VfsResult<()> { Ok(()) }
        fn fs_name(&self) -> &str { "HPFS" }
        fn set_file_locks(&self, _handle: VfsFileHandle, _unlock: &[FileLockRange],
                          _lock: &[FileLockRange], _shared: bool) -> VfsResult<()> { Ok(()) }
    }

    /// A backend whose reads wait for the test (ADR-0168's tests).
    struct GateBackend {
        entered: std::sync::mpsc::Sender<()>,
        gate: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
        next: std::sync::atomic::AtomicU64,
    }

    impl VfsBackend for GateBackend {
        fn open(&self, _path: &str, _mode: OpenMode, _sharing: SharingMode,
                _flags: OpenFlags, _attrs: FileAttribute) -> VfsResult<(VfsFileHandle, OpenAction)> {
            Ok((VfsFileHandle(self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)), OpenAction::Created))
        }
        fn close(&self, _handle: VfsFileHandle) -> VfsResult<()> { Ok(()) }
        /// Says it entered, then waits for the test to let it go.
        fn read(&self, _handle: VfsFileHandle, buf: &mut [u8]) -> VfsResult<usize> {
            let _ = self.entered.send(());
            let _ = self.gate.lock().unwrap().recv();
            buf[0] = b'x';
            Ok(1)
        }
        fn write(&self, _handle: VfsFileHandle, _buf: &[u8]) -> VfsResult<usize> { Ok(0) }
        fn seek(&self, _handle: VfsFileHandle, _offset: i64, _mode: SeekMode) -> VfsResult<u64> { Ok(0) }
        fn set_file_size(&self, _handle: VfsFileHandle, _size: u64) -> VfsResult<()> { Ok(()) }
        fn flush(&self, _handle: VfsFileHandle) -> VfsResult<()> { Ok(()) }
        fn find_first(&self, _pattern: &str, _attrs: FileAttribute) -> VfsResult<(VfsFindHandle, DirEntry)> {
            Err(Os2Error::NO_MORE_FILES)
        }
        fn find_next(&self, _handle: VfsFindHandle) -> VfsResult<DirEntry> { Err(Os2Error::NO_MORE_FILES) }
        fn find_unread(&self, _handle: VfsFindHandle, _count: usize) -> VfsResult<()> { Ok(()) }
        fn find_close(&self, _handle: VfsFindHandle) -> VfsResult<()> { Ok(()) }
        fn create_dir(&self, _path: &str) -> VfsResult<()> { Ok(()) }
        fn delete_dir(&self, _path: &str) -> VfsResult<()> { Ok(()) }
        fn delete(&self, _path: &str) -> VfsResult<()> { Ok(()) }
        fn rename(&self, _old: &str, _new: &str) -> VfsResult<()> { Ok(()) }
        /// Every path is a directory (so `set_current_dir` takes any) but
        /// `*.DAT`.
        fn query_path_info(&self, path: &str, _level: u32) -> VfsResult<FileStatus> {
            Ok(FileStatus {
                creation_date: 0, creation_time: 0, last_access_date: 0, last_access_time: 0,
                last_write_date: 0, last_write_time: 0, file_size: 0, file_alloc: 0,
                attributes: if path.ends_with(".DAT") { FileAttribute::NORMAL } else { FileAttribute::DIRECTORY },
            })
        }
        fn query_file_info(&self, _handle: VfsFileHandle, _level: u32) -> VfsResult<FileStatus> {
            Err(Os2Error::INVALID_HANDLE)
        }
        fn set_file_info(&self, _handle: VfsFileHandle, _level: u32, _info: &FileStatus) -> VfsResult<()> {
            Ok(())
        }
        fn set_path_info(&self, _path: &str, _level: u32, _info: &FileStatus) -> VfsResult<()> {
            Ok(())
        }
        fn get_ea(&self, _path: &str, _name: &str) -> VfsResult<EaEntry> { Err(Os2Error::EA_NOT_FOUND) }
        /// Waits for the test as `read` does (round eight R1).
        fn set_ea(&self, _path: &str, _ea: &EaEntry) -> VfsResult<()> {
            let _ = self.entered.send(());
            let _ = self.gate.lock().unwrap().recv();
            Ok(())
        }
        fn enum_ea(&self, _path: &str) -> VfsResult<Vec<EaEntry>> { Ok(Vec::new()) }
        fn query_fs_info_alloc(&self) -> VfsResult<FsAllocate> {
            Ok(FsAllocate { id_filesystem: 0, sectors_per_unit: 1, total_units: 1000, available_units: 500, bytes_per_sector: 512 })
        }
        fn query_fs_info_volume(&self) -> VfsResult<FsVolumeInfo> {
            Ok(FsVolumeInfo { serial_number: 0x12345678, label: "MOCK".to_string() })
        }
        fn set_fs_info_volume(&self, _label: &str) -> VfsResult<()> { Ok(()) }
        fn fs_name(&self) -> &str { "HPFS" }
        fn set_file_locks(&self, _handle: VfsFileHandle, _unlock: &[FileLockRange],
                          _lock: &[FileLockRange], _shared: bool) -> VfsResult<()> { Ok(()) }
    }

    /// Round eight R1 (ADR-0168 addendum 2026-12-16): an EA is written
    /// after the drive manager's lock, so a slow write holds no other
    /// drive call.
    #[test]
    fn ea_writes_run_outside_the_drive_managers_lock() {
        use std::sync::{Arc, Mutex, mpsc};
        let (entered_tx, entered) = mpsc::channel();
        let (release, gate) = mpsc::channel::<()>();
        let mut dm = DriveManager::new();
        dm.mount(2, Box::new(GateBackend { entered: entered_tx, gate: Mutex::new(gate), next: 1.into() }));
        let dm = Arc::new(crate::loader::mutex_ext::Ordered::new(dm, crate::loader::LOCK_LEVEL_DRIVE_MGR, "drive_mgr"));
        let writer = {
            let dm = dm.clone();
            std::thread::spawn(move || {
                let plan = dm.lock().unwrap().ea_plan(2, "A.DAT")?;
                plan.set_ea(&EaEntry { name: ".ICON".into(), value: vec![1], flags: 0 })
            })
        };
        entered.recv_timeout(std::time::Duration::from_secs(5)).expect("the write started");
        let free = dm.try_lock().is_some_and(|g| g.query_path_info("C:\\B.DAT", 1).is_ok());
        assert!(free, "another drive call runs while the EA is written");
        release.send(()).unwrap();
        assert_eq!(writer.join().unwrap(), Ok(()));
    }

    /// ADR-0168, step 2: a whole file's read and a copy run without the
    /// drive manager's lock (`DosCopy`, a dropped file, `< file`, scripts).
    #[test]
    fn whole_reads_and_copies_run_outside_the_drive_managers_lock() {
        use std::sync::{Arc, Mutex, mpsc};
        let (entered_tx, entered) = mpsc::channel();
        let (release, gate) = mpsc::channel::<()>();
        let mut dm = DriveManager::new();
        dm.mount(2, Box::new(GateBackend { entered: entered_tx, gate: Mutex::new(gate), next: 1.into() }));
        let dm = Arc::new(crate::loader::mutex_ext::Ordered::new(dm, crate::loader::LOCK_LEVEL_DRIVE_MGR, "drive_mgr"));
        let copier = {
            let dm = dm.clone();
            std::thread::spawn(move || super::super::vfs_copy::copy_unlocked(&dm, "C:\\A.DAT", "C:\\B.DAT", super::super::constants::DCPY_EXISTING, &|| false))
        };
        entered.recv_timeout(std::time::Duration::from_secs(5)).expect("the copy started");
        assert!(dm.try_lock().is_some(), "the drive manager is free during the copy");
        release.send(()).unwrap();
        assert_eq!(copier.join().unwrap(), Err(Os2Error::DISK_FULL), "the drive takes no byte");
        let reader = {
            let dm = dm.clone();
            std::thread::spawn(move || read_whole_file_unlocked(&dm, "C:\\A.DAT", 1))
        };
        entered.recv_timeout(std::time::Duration::from_secs(5)).expect("the read started");
        assert!(dm.try_lock().is_some(), "the drive manager is free during the read");
        drop(release);   // every read now returns at once: one byte too many
        assert_eq!(reader.join().unwrap(), Err(Os2Error::NOT_ENOUGH_MEMORY), "the bound still holds");
    }

    /// ADR-0168: a read runs without the drive manager's lock, so while
    /// one thread's read waits, another opens, reads the table and closes
    /// files; the number of a handle closed during its read is not given
    /// again until the read ends.
    #[test]
    fn file_io_runs_outside_the_drive_managers_lock() {
        use std::sync::{Arc, Mutex, mpsc};
        let (entered_tx, entered) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let mut dm = DriveManager::new();
        dm.mount(2, Box::new(GateBackend { entered: entered_tx, gate: Mutex::new(gate), next: 1.into() }));
        let dm = Arc::new(Mutex::new(dm));
        let open = |dm: &Mutex<DriveManager>, name: &str| dm.lock().unwrap()
            .open_file(name, OpenMode::ReadOnly, SharingMode::DenyNone,
                       OpenFlags { exist_action: ExistAction::Open, new_action: NewAction::Create }, FileAttribute::NORMAL)
            .unwrap().0;
        let slow = open(&dm, "C:\\SLOW.DAT");
        let reader = {
            let dm = dm.clone();
            std::thread::spawn(move || {
                let target = dm.lock().unwrap().io_target(slow).unwrap();
                let mut buf = [0u8; 4];
                target.read(&mut buf).map(|n| buf[..n].to_vec())
            })
        };
        entered.recv_timeout(std::time::Duration::from_secs(5)).expect("the read started");
        // The read waits; the table is free meanwhile.
        let other = dm.try_lock().map(|_| ()).is_ok();
        assert!(other, "the drive manager is not held during the read");
        let quick = open(&dm, "C:\\QUICK.DAT");
        assert_ne!(quick, slow);
        assert!(dm.lock().unwrap().io_target(quick).is_ok());
        // Closed during its read: the number waits for the read.
        dm.lock().unwrap().close_file(slow).unwrap();
        assert!(dm.lock().unwrap().io_target(slow).is_err(), "closed for new calls");
        let next = open(&dm, "C:\\NEXT.DAT");
        assert_ne!(next, slow, "not given again while its read runs");
        release.send(()).unwrap();
        assert_eq!(reader.join().unwrap(), Ok(b"x".to_vec()), "the read finished on its own target");
        dm.lock().unwrap().close_file(next).unwrap();
        dm.lock().unwrap().close_file(quick).unwrap();
        assert_eq!(open(&dm, "C:\\AGAIN.DAT"), slow, "the number is free once the read ended");
    }

    #[test]
    fn test_drive_manager_new() {
        let dm = DriveManager::new();
        assert_eq!(dm.current_disk(), 2); // C:
        assert_eq!(dm.current_disk_os2(), 3);
        assert_eq!(dm.logical_drive_map(), 0);
        assert!(dm.drive_config(2).is_none()); // no config set
    }

    /// ADR-0247: a file moves within its drive only, and stays when it
    /// cannot; a path on a drive that is not there is one not found.
    #[test]
    fn a_file_does_not_move_to_another_drive() {
        let (c, d) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::write(c.path().join("A.TXT"), b"a").unwrap();
        let mut dm = DriveManager::new();
        for (n, dir) in [(2, &c), (3, &d)] {
            dm.mount(n, Box::new(super::super::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).unwrap()));
        }
        assert_eq!(dm.rename_file(r"C:\A.TXT", r"D:\A.TXT"), Err(Os2Error::NOT_SAME_DEVICE));
        assert_eq!(dm.rename_file(r"C:\A.TXT", r"E:\A.TXT"), Err(Os2Error::PATH_NOT_FOUND));
        assert!(c.path().join("A.TXT").exists() && !d.path().join("A.TXT").exists());
        // Room for a size, a replaced file's own counted.
        assert!(dm.may_hold(r"C:\A.TXT", 1) && dm.may_hold(r"C:\NEW.TXT", 4096));
        assert!(!dm.may_hold(r"C:\A.TXT", 1 << 60) && !dm.may_hold(r"C:\NEW.TXT", 1 << 60));
    }

    /// The host settings' drives (ADR-0204): mounted with their labels,
    /// a read-only one refusing changes with ERROR_WRITE_PROTECT, one
    /// inside drive C's directory left out.
    #[test]
    fn the_settings_drives_are_mounted_and_a_read_only_one_refuses_changes() {
        let root = tempfile::tempdir().unwrap();
        let (c, d, e) = (root.path().join("c"), root.path().join("d"), root.path().join("e"));
        for p in [&c, &d, &e, &c.join("inner")] { std::fs::create_dir_all(p).unwrap(); }
        let mut dm = DriveManager::with_drive_c(c.clone());
        let text = format!("[drive-D]\npath = \"{}\"\nlabel = \"DATA\"\nread-only = true\n[drive-E]\npath = \"{}\"\n\
                            [drive-F]\npath = \"{}\"\n", d.display(), e.display(), c.join("inner").display());
        dm.mount_settings_drives(&crate::settings::file::parse(&text).unwrap());
        assert_eq!(dm.drive_config(3).map(|c| (c.label.clone(), c.read_only)), Some(("DATA".into(), true)));
        assert_eq!(dm.drive_config(4).map(|c| c.label.clone()).as_deref(), Some("E"));
        assert!(dm.drive_config(5).is_none(), "inside drive C");
        assert_eq!(dm.backend(3).unwrap().query_fs_info_volume().unwrap().label, "DATA", "DosQueryFSInfo's label");
        assert_eq!(dm.create_dir("D:\\NEW"), Err(Os2Error::WRITE_PROTECT));
        assert!(!d.join("NEW").exists());
        assert_eq!(dm.create_dir("E:\\NEW"), Ok(()));
        assert!(e.join("NEW").is_dir());
    }

    #[test]
    fn test_drive_manager_with_default_config() {
        // The default path, computed without creating the user's directory.
        assert!(DriveManager::default_drive_c_path().ends_with("warpine/drive_c"));

        let dir = tempfile::tempdir().unwrap();
        let drive_c = dir.path().join("warpine/drive_c");
        let dm = DriveManager::with_drive_c(drive_c.clone());
        assert_eq!(dm.current_disk(), 2); // C:
        assert!(drive_c.is_dir(), "C: directory created");

        // C: should have a config
        let config = dm.drive_config(2).expect("C: config should exist");
        assert_eq!(config.host_path, drive_c);
        assert_eq!(config.label, "OS2");
        assert!(!config.read_only);

        // D: should not have a config
        assert!(dm.drive_config(3).is_none());
    }

    /// resolve_new_host_path: a new file in an existing directory of the
    /// drive, the existing file itself, nothing outside the drive.
    /// A file is copied within a drive or to another one, never onto
    /// itself, and never out of a drive.
    #[test]
    fn files_copy_across_drives_but_not_onto_themselves() {
        let (c, d, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::write(c.path().join("a.txt"), b"data").unwrap();
        std::os::unix::fs::symlink(outside.path().join("x.txt"), d.path().join("link.txt")).unwrap();
        let mut dm = DriveManager::new();
        dm.mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(c.path().to_path_buf()).unwrap()));
        dm.mount(3, Box::new(super::super::vfs_hostdir::HostDirBackend::new(d.path().to_path_buf()).unwrap()));
        assert_eq!(dm.copy_file(r"C:\A.TXT", r"C:\a.txt"), Err(Os2Error::ACCESS_DENIED), "onto itself");
        assert_eq!(std::fs::read(c.path().join("a.txt")).unwrap(), b"data", "not emptied");
        assert_eq!(dm.copy_file(r"C:\A.TXT", r"C:\B.TXT"), Ok(()));
        assert_eq!(dm.copy_file(r"C:\A.TXT", r"D:\COPY.TXT"), Ok(()));
        assert_eq!(std::fs::read(d.path().join("COPY.TXT")).unwrap(), b"data");
        assert!(dm.copy_file(r"C:\A.TXT", r"D:\LINK.TXT").is_err(), "not through a dangling link");
        assert!(dm.copy_file(r"C:\NONE.TXT", r"D:\N.TXT").is_err());
        assert!(!outside.path().join("x.txt").exists());
    }

    /// open_host_file (ADR-0009 addendum 2026-12-10): a drive's file read
    /// and written through a descriptor opened beneath its root; a link
    /// leading outside the drive is refused, for reading and for writing.
    #[test]
    fn host_files_open_beneath_the_drive_only() {
        use std::io::{Read, Write};
        let (c, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::write(c.path().join("in.txt"), b"inside").unwrap();
        std::fs::write(outside.path().join("secret.txt"), b"secret").unwrap();
        std::os::unix::fs::symlink(outside.path().join("secret.txt"), c.path().join("out.txt")).unwrap();
        let mut dm = DriveManager::new();
        dm.mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(c.path().to_path_buf()).unwrap()));
        let mut text = String::new();
        dm.open_host_file(r"C:\IN.TXT", HostOpen::Read).unwrap().read_to_string(&mut text).unwrap();
        assert_eq!(text, "inside");
        assert!(dm.open_host_file(r"C:\OUT.TXT", HostOpen::Read).is_err(), "not read through a link out");
        assert!(dm.open_host_file(r"C:\OUT.TXT", HostOpen::Write { append: false }).is_err(), "nor written");
        assert_eq!(std::fs::read(outside.path().join("secret.txt")).unwrap(), b"secret");
        dm.open_host_file(r"C:\NEW.TXT", HostOpen::Write { append: false }).unwrap().write_all(b"one").unwrap();
        dm.open_host_file(r"C:\new.txt", HostOpen::Write { append: true }).unwrap().write_all(b"+two").unwrap();
        assert_eq!(std::fs::read(c.path().join("NEW.TXT")).unwrap(), b"one+two", "made, then added to");
        dm.open_host_file(r"C:\NEW.TXT", HostOpen::Write { append: false }).unwrap().write_all(b"3").unwrap();
        assert_eq!(std::fs::read(c.path().join("NEW.TXT")).unwrap(), b"3", "emptied first");
        assert!(dm.open_host_file(r"C:\NONE.TXT", HostOpen::Read).is_err());
    }

    /// A file that is open is not deleted, moved or changed by name by
    /// others, and moves once it is closed (ADR-0247 decision 3). Each
    /// `DriveManager` stands for a process.
    #[test]
    fn an_open_file_stays_where_it_is() {
        let c = tempfile::tempdir().unwrap();
        std::fs::create_dir(c.path().join("dir")).unwrap();
        std::fs::write(c.path().join("dir/a.txt"), b"x").unwrap();
        let process = || {
            let mut dm = DriveManager::new();
            dm.mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(c.path().to_path_buf()).unwrap()));
            dm
        };
        let (mut one, other) = (process(), process());
        let violation = Err(Os2Error::SHARING_VIOLATION);
        let (hf, _) = one.open_file(r"C:\DIR\A.TXT", OpenMode::ReadOnly, SharingMode::DenyNone,
                                    OpenFlags::from_raw(0x01), FileAttribute::NORMAL).unwrap();
        for dm in [&one, &other] {
            assert_eq!(dm.rename_file(r"C:\DIR\A.TXT", r"C:\DIR\B.TXT"), violation);
            assert_eq!(dm.delete_file(r"C:\dir\a.txt"), violation);
            assert_eq!(dm.need(2, "DIR/A.TXT", PathUse::Query), Ok(()), "only read");
        }
        assert_eq!(one.rename_file(r"C:\dir", r"C:\NEW"), violation, "its directory");
        let status = FileStatus::default();
        assert_eq!(one.set_path_info(r"C:\DIR\A.TXT", 1, &status), Ok(()), "its own");
        assert_eq!(other.set_path_info(r"C:\DIR\A.TXT", 1, &status), violation);
        // Not when another has it open besides.
        let mut third = process();
        let (theirs, _) = third.open_file(r"C:\DIR\A.TXT", OpenMode::ReadWrite, SharingMode::DenyNone,
                                          OpenFlags::from_raw(0x01), FileAttribute::NORMAL).unwrap();
        assert_eq!(one.set_path_info(r"C:\DIR\A.TXT", 1, &status), violation);
        assert_eq!(one.need(2, "DIR/A.TXT", PathUse::Query), violation, "another writes it");
        third.close_file(theirs).unwrap();
        one.close_file(hf).unwrap();
        assert_eq!(other.rename_file(r"C:\DIR\A.TXT", r"C:\DIR\B.TXT"), Ok(()));
        assert_eq!(one.rename_file(r"C:\dir", r"C:\NEW"), Ok(()));
        assert_eq!(other.delete_file(r"C:\NEW\B.TXT"), Ok(()));
        assert_eq!(renamed_rest("DIRX/a", "DIR"), None, "a longer name is not inside");
    }

    /// A folder's name with a dot at its end, or a stand-in, is the folder:
    /// the current one is not deleted, moved, or moved into itself by it.
    #[test]
    fn the_current_directory_is_known_by_every_name() {
        let c = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(c.path().join("Sub/In")).unwrap();
        std::fs::create_dir(c.path().join("報告")).unwrap();
        let mut dm = DriveManager::new();
        dm.mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(c.path().to_path_buf()).unwrap()));
        dm.set_current_dir(r"C:\SUB\IN").unwrap();
        assert_eq!(dm.delete_dir(r"C:\SUB\IN."), Err(Os2Error::CURRENT_DIRECTORY));
        assert_eq!(dm.rename_file(r"C:\SUB.", r"C:\NEW"), Err(Os2Error::DIRECTORY_IN_CDS));
        let stand_in = super::super::names::shown(std::ffi::OsStr::new("報告"), 437).into_owned();
        dm.set_current_dir(&format!("C:\\{stand_in}")).unwrap();
        for name in ["報告", &stand_in] {
            assert_eq!(dm.delete_dir(&format!("C:\\{name}")), Err(Os2Error::CURRENT_DIRECTORY), "{name}");
            assert_eq!(dm.rename_file(&format!("C:\\{name}"), r"C:\NEW"), Err(Os2Error::DIRECTORY_IN_CDS), "{name}");
        }
        assert_eq!(dm.rename_file(r"C:\SUB", r"C:\SUB.\X"), Err(Os2Error::CIRCULARITY_REQUESTED));
        assert_eq!(dm.rename_file(r"C:\SUB.", r"C:\sub"), Ok(()), "another case");
        assert_eq!(dm.delete_dir(r"C:\SUB\IN."), Ok(()));
    }

    /// A write in pieces that fails takes back its own bytes only.
    #[test]
    fn a_write_taken_back_leaves_what_others_added() {
        let c = tempfile::tempdir().unwrap();
        let path = c.path().join("LOG");
        let mut dm = DriveManager::new();
        dm.mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(c.path().to_path_buf()).unwrap()));
        std::fs::write(&path, b"old").unwrap();
        let (h, _) = dm.open_file(r"C:\LOG", OpenMode::ReadWrite, SharingMode::DenyNone, OpenFlags::from_raw(1), FileAttribute::NORMAL).unwrap();
        let file = dm.io_target(h).unwrap();
        for (others, left) in [(&b""[..], &b"old"[..]), (b"theirs", b"oldminetheirs")] {
            file.seek(0, SeekMode::End).unwrap();
            let before = file.mark().unwrap();
            assert_eq!(file.write(b"mine"), Ok(4));
            std::io::Write::write_all(&mut std::fs::File::options().append(true).open(&path).unwrap(), others).unwrap();
            file.take_back(before, 4);
            assert_eq!(std::fs::read(&path).unwrap(), left);
            assert_eq!(file.seek(0, SeekMode::Current), Ok(3));
        }
    }

    /// DosMove refuses an existing target (a case change of the same name
    /// is a rename), a directory into itself or below it, and the current
    /// directory or a directory above it.
    #[test]
    fn a_move_refuses_targets_circles_and_the_current_directory() {
        let c = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(c.path().join("dir/sub")).unwrap();
        std::fs::write(c.path().join("a.txt"), b"a").unwrap();
        std::fs::write(c.path().join("b.txt"), b"b").unwrap();
        let mut dm = DriveManager::new();
        dm.mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(c.path().to_path_buf()).unwrap()));
        assert_eq!(dm.rename_file(r"C:\A.TXT", r"C:\B.TXT"), Err(Os2Error::ACCESS_DENIED));
        assert_eq!(std::fs::read(c.path().join("b.txt")).unwrap(), b"b", "the target kept");
        assert_eq!(std::fs::read(c.path().join("a.txt")).unwrap(), b"a", "the source too");
        assert_eq!(dm.rename_file(r"C:\a.txt", r"C:\A.Txt"), Ok(()), "a case change");
        assert!(c.path().join("A.Txt").exists());
        std::fs::write(c.path().join("dir/x.txt"), b"x").unwrap();
        assert_eq!(dm.rename_file(r"C:\DIR\x.txt", r"C:\dir\X.Txt"), Ok(()), "a case change in a directory");
        let names: Vec<String> = std::fs::read_dir(c.path().join("dir")).unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        assert!(names.contains(&"X.Txt".to_string()), "{names:?}");
        assert_eq!(dm.rename_file(r"C:\DIR", r"C:\dir\sub\x"), Err(Os2Error::CIRCULARITY_REQUESTED));
        assert_eq!(dm.rename_file(r"C:\DIR", r"C:\DIR\x"), Err(Os2Error::CIRCULARITY_REQUESTED));
        assert_eq!(dm.rename_file(r"C:\DIR", r"C:\DIR2"), Ok(()), "a sibling name is not inside");
        dm.set_current_dir(r"C:\DIR2\SUB").unwrap();
        assert_eq!(dm.rename_file(r"C:\DIR2", r"C:\DIR3"), Err(Os2Error::DIRECTORY_IN_CDS), "above the current directory");
        assert_eq!(dm.rename_file(r"C:\DIR2\SUB", r"C:\SUB2"), Err(Os2Error::DIRECTORY_IN_CDS), "the current directory");
        dm.set_current_dir(r"C:\").unwrap();
        assert_eq!(dm.rename_file(r"C:\DIR2", r"C:\DIR3"), Ok(()));
    }

    /// A folder kept from the guest (a package's C:\OS2, ADR-0165
    /// addendum): read, listed and opened for reading, but every change
    /// in or under it refused, by any spelling and from another drive on
    /// the same host folder; beside it, and Warpine's own writes through
    /// the backend, go on.
    #[test]
    fn a_folder_kept_from_the_guest_reads_but_does_not_change() {
        let c = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(c.path().join("OS2/DLL")).unwrap();
        std::fs::write(c.path().join("OS2/OS2.INI"), b"ini").unwrap();
        std::fs::write(c.path().join("OS2X.TXT"), b"beside").unwrap();
        std::fs::create_dir(c.path().join("DLL")).unwrap();
        let mut dm = DriveManager::new();
        let hostdir = |p: &std::path::Path| Box::new(super::super::vfs_hostdir::HostDirBackend::new(p.to_path_buf()).unwrap());
        dm.mount(2, hostdir(c.path()));
        dm.mount(3, hostdir(&c.path().join("OS2")));
        dm.protect_from_guest(r"C:\OS2").unwrap();
        let open = |dm: &mut DriveManager, path: &str, mode: OpenMode, raw_flags: u32| {
            dm.open_file(path, mode, SharingMode::DenyNone, OpenFlags::from_raw(raw_flags), FileAttribute::NORMAL)
        };
        // A single file kept (CONFIG.SYS, `inherit::protect_from_guest`):
        // it alone, not what lies beside it.
        std::fs::write(c.path().join("KEPT.SYS"), b"kept").unwrap();
        dm.keep_from_guest(r"C:\KEPT.SYS").unwrap();
        assert_eq!(dm.check_guest_change(r"c:\kept.sys"), Err(Os2Error::ACCESS_DENIED));
        assert!(open(&mut dm, r"C:\KEPT.SYS", OpenMode::ReadWrite, 0x01).is_err(), "a kept file is not opened to write");
        assert!(open(&mut dm, r"C:\KEPT.SYS", OpenMode::ReadOnly, 0x01).is_ok(), "but read");
        assert_eq!(dm.check_guest_change(r"C:\KEPT.SYS.NEW"), Ok(()));
        // Reading.
        let (h, _) = open(&mut dm, r"C:\os2\os2.ini", OpenMode::ReadOnly, 0x01).unwrap();
        let mut buf = [0u8; 8];
        assert_eq!(dm.read_file(h, &mut buf), Ok(3));
        assert!(dm.query_path_info(r"C:\OS2\DLL", 1).is_ok());
        assert!(open(&mut dm, r"C:\OS2\OS2.INI", OpenMode::ReadOnly, 0x11).is_ok(), "create-if-new on a file that is there");
        // Changing, every way.
        let denied = Err(Os2Error::ACCESS_DENIED);
        for (path, mode, flags) in [(r"C:\OS2\OS2.INI", OpenMode::ReadWrite, 0x01), (r"C:\OS2\OS2.INI", OpenMode::ReadOnly, 0x02),
                                    (r"C:\OS2\NEW.INI", OpenMode::ReadOnly, 0x10), (r"C:\Os2\Dll\NEW.DLL", OpenMode::WriteOnly, 0x12),
                                    (r"D:\OS2.INI", OpenMode::WriteOnly, 0x01), (r"C:\DLL\..\OS2\OS2.INI", OpenMode::ReadWrite, 0x01)] {
            assert_eq!(open(&mut dm, path, mode, flags).map(|_| ()), denied, "{path} {mode:?} {flags:#x}");
        }
        assert_eq!(dm.create_dir(r"C:\OS2\NEW"), denied);
        assert_eq!(dm.delete_dir(r"C:\OS2\DLL"), denied);
        assert_eq!(dm.delete_file(r"C:\OS2\OS2.INI"), denied);
        assert_eq!(dm.delete_file(r"D:\OS2.INI"), denied, "through another drive");
        assert_eq!(dm.rename_file(r"C:\OS2\OS2.INI", r"C:\OS2\OLD.INI"), denied);
        assert_eq!(dm.rename_file(r"C:\OS2X.TXT", r"C:\OS2\OS2X.TXT"), denied, "into it");
        assert_eq!(dm.rename_file(r"C:\OS2", r"C:\SYS"), denied, "the folder itself");
        assert_eq!(dm.copy_file(r"C:\OS2X.TXT", r"C:\OS2\OS2.INI"), denied);
        assert_eq!(dm.set_path_info(r"C:\OS2\OS2.INI", 1, &FileStatus::default()), denied);
        assert_eq!(dm.set_file_info(h, 1, &FileStatus::default()), denied);
        assert_eq!(dm.check_guest_change(r"c:\os2"), denied);
        assert_eq!(std::fs::read(c.path().join("OS2/OS2.INI")).unwrap(), b"ini", "unchanged");
        // Beside it, and out of it.
        assert_eq!(dm.copy_file(r"C:\OS2\OS2.INI", r"C:\COPY.INI"), Ok(()));
        assert_eq!(dm.rename_file(r"C:\OS2X.TXT", r"C:\OS2Y.TXT"), Ok(()), "a longer name is not inside");
        assert!(open(&mut dm, r"C:\OS2Y.TXT", OpenMode::ReadWrite, 0x01).is_ok());
        // Warpine's own write, through the backend.
        let ea = EaEntry { name: ".TYPE".into(), value: b"x".to_vec(), flags: 0 };
        assert_eq!(dm.backend(2).unwrap().set_ea("OS2/OS2.INI", &ea), Ok(()));
        assert_eq!(dm.backend(2).unwrap().create_dir("OS2/OWN"), Ok(()));
    }

    /// A folder left to the guest inside one kept from it (a package's
    /// data folder in `C:\WARPINE`, ADR-0165 addendum): changes there and
    /// below, none beside it; made when missing.
    #[test]
    fn a_folder_left_to_the_guest_inside_a_kept_one_changes() {
        let c = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(c.path().join("WARPINE/DATA/other.app")).unwrap();
        let mut dm = DriveManager::new();
        dm.mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(c.path().to_path_buf()).unwrap()));
        dm.protect_from_guest(r"C:\WARPINE").unwrap();
        dm.allow_guest(r"C:\WARPINE\DATA\my.app").unwrap();
        assert!(c.path().join("WARPINE/DATA/my.app").is_dir(), "made");
        let denied = Err(Os2Error::ACCESS_DENIED);
        assert_eq!(dm.create_dir(r"C:\WARPINE\DATA\my.app\NOTES"), Ok(()));
        assert_eq!(dm.check_guest_change(r"c:\warpine\data\MY.APP\notes\a.txt"), Ok(()));
        assert_eq!(dm.create_dir(r"C:\WARPINE\DATA\other.app\X"), denied, "another package's");
        assert_eq!(dm.create_dir(r"C:\WARPINE\SHELL"), denied);
        assert_eq!(dm.check_guest_change(r"C:\WARPINE\DATA\my.app2"), denied, "a longer name is not inside");
        assert_eq!(dm.check_guest_change(r"C:\WARPINE\DATA\my.app\..\other.app"), denied);
        assert_eq!(dm.delete_dir(r"C:\WARPINE\DATA\my.app\NOTES"), Ok(()));
    }

    /// The folders above one kept or hidden from the guest keep their
    /// names: renamed, they left its place to the guest (full review
    /// 2027-01-02).
    #[test]
    fn a_folder_above_a_kept_one_is_not_renamed() {
        let c = tempfile::tempdir().unwrap();
        for d in ["WARPINE/SHELL", "WARPINES", "Secrets/Deep"] { std::fs::create_dir_all(c.path().join(d)).unwrap(); }
        let mut dm = DriveManager::new();
        dm.set_drive_config(2, DriveConfig { host_path: c.path().to_path_buf(), label: "T".into(), read_only: false });
        dm.mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(c.path().to_path_buf()).unwrap()));
        dm.keep_from_guest(r"C:\WARPINE\SHELL").unwrap();
        dm.hide_from_guest(r"C:\SECRETS\DEEP").unwrap();
        assert_eq!(dm.rename_file(r"c:\warpine", r"C:\OLD"), Err(Os2Error::ACCESS_DENIED));
        assert_eq!(dm.rename_file(r"C:\SECRETS", r"C:\OLD"), Err(Os2Error::ACCESS_DENIED));
        assert_eq!(dm.rename_file(r"C:\WARPINES", r"C:\OLD"), Ok(()), "a longer name is not above it");
    }

    /// Other packages' data folders hidden from a package's guest (ADR-0165
    /// addendum): nothing below the hidden folder resolves, to read as to
    /// change, but for the folder left to it; another case, `..` and the
    /// folder's listing do not get around it.
    #[test]
    fn a_hidden_folder_reads_only_what_is_left_to_the_guest() {
        let c = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(c.path().join("WARPINE/DATA/other.app")).unwrap();
        std::fs::write(c.path().join("WARPINE/DATA/other.app/SECRET.TXT"), b"s").unwrap();
        let mut dm = DriveManager::new();
        dm.mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(c.path().to_path_buf()).unwrap()));
        dm.hide_from_guest(r"C:\WARPINE\DATA").unwrap();
        dm.allow_guest(r"C:\WARPINE\DATA\my.app").unwrap();
        let denied = Err(Os2Error::ACCESS_DENIED);
        for path in [r"C:\WARPINE\DATA\other.app\SECRET.TXT", r"c:\warpine\data\OTHER.APP\secret.txt",
                     r"C:\WARPINE\DATA\my.app\..\other.app\SECRET.TXT", r"C:\WARPINE\DATA\*", r"C:\WARPINE\DATA\other.app"] {
            assert_eq!(dm.resolve_path(path).map(|_| ()), denied, "{path}");
        }
        assert_eq!(dm.query_path_info(r"C:\WARPINE\DATA\other.app\SECRET.TXT", 1).map(|_| ()), denied);
        assert!(dm.resolve_path(r"C:\WARPINE\DATA\my.app\NOTES.TXT").is_ok(), "its own");
        assert!(dm.resolve_path(r"C:\WARPINE\DATA").is_ok() && dm.resolve_path(r"C:\WARPINE").is_ok(), "the folder itself");
        dm.set_current_dir(r"C:\WARPINE\DATA\my.app").unwrap();
        assert_eq!(dm.resolve_path(r"..\other.app\SECRET.TXT").map(|_| ()), denied, "relative");
    }

    /// The default `TMP` folder is made on a fresh drive C, and one that
    /// exists under another case is used as it is.
    #[test]
    fn the_default_temporary_folder_is_made_once() {
        let c = tempfile::tempdir().unwrap();
        let mut dm = DriveManager::new();
        dm.mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(c.path().to_path_buf()).unwrap()));
        dm.make_temp_folder();
        assert!(c.path().join("TMP").is_dir());
        let other = tempfile::tempdir().unwrap();
        std::fs::create_dir(other.path().join("tmp")).unwrap();
        let mut dm = DriveManager::new();
        dm.mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(other.path().to_path_buf()).unwrap()));
        dm.make_temp_folder();
        let names: Vec<_> = std::fs::read_dir(other.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, ["tmp"], "no second folder beside the lower-case one");
    }

    /// A missing folder is made when kept from the guest, so the guest
    /// cannot make it under another case first.
    #[test]
    fn a_missing_folder_kept_from_the_guest_is_made() {
        let c = tempfile::tempdir().unwrap();
        let mut dm = DriveManager::new();
        dm.mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(c.path().to_path_buf()).unwrap()));
        dm.protect_from_guest(r"C:\OS2").unwrap();
        assert!(c.path().join("OS2").is_dir());
        assert_eq!(dm.create_dir(r"C:\os2\x"), Err(Os2Error::ACCESS_DENIED));
        assert_eq!(dm.create_dir(r"C:\OTHER"), Ok(()));
    }

    #[test]
    fn a_copy_carries_eas_and_attributes() {
        let (c, d) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::write(c.path().join("a.txt"), b"data").unwrap();
        let mut dm = DriveManager::new();
        dm.mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(c.path().to_path_buf()).unwrap()));
        dm.mount(3, Box::new(super::super::vfs_hostdir::HostDirBackend::new(d.path().to_path_buf()).unwrap()));
        let ea = EaEntry { name: ".TYPE".into(), value: b"Plain Text".to_vec(), flags: 0 };
        dm.backend(2).unwrap().set_ea("a.txt", &ea).unwrap();
        let attrs = FileAttribute::HIDDEN.0 | FileAttribute::READONLY.0;
        dm.set_path_info(r"C:\A.TXT", 1, &FileStatus { attributes: FileAttribute(attrs), ..FileStatus::default() }).unwrap();
        for to in [r"C:\B.TXT", r"D:\C.TXT"] {
            assert_eq!(dm.copy_file(r"C:\A.TXT", to), Ok(()), "{to}");
            let st = dm.query_path_info(to, 1).unwrap();
            assert_eq!(st.attributes.0, attrs, "{to}: hidden and read-only");
            let (drive, rel) = dm.resolve_path(to).unwrap();
            assert_eq!(dm.backend(drive).unwrap().get_ea(&rel, ".TYPE").unwrap().value, b"Plain Text", "{to}");
        }
    }

    /// `set_current_dir` takes only an existing directory of the drive,
    /// collapses `.` and `..`, and never goes above the root.
    #[test]
    fn current_directories_exist_and_stay_on_their_drive() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("sub/deep")).unwrap();
        std::fs::write(root.path().join("file.txt"), b"x").unwrap();
        let mut dm = DriveManager::new();
        dm.mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(root.path().to_path_buf()).unwrap()));
        dm.set_current_disk(3).unwrap();
        assert_eq!(dm.set_current_dir(r"C:\SUB\DEEP"), Ok(()));
        assert_eq!(dm.current_dir(2), "SUB/DEEP");
        assert_eq!(dm.current_dir_os2(2), "SUB\\DEEP", "OS/2 shows backslashes");
        assert_eq!(dm.set_current_dir(".."), Ok(()));
        assert_eq!(dm.current_dir(2), "SUB", "`..` goes up one level");
        assert_eq!(dm.set_current_dir(r".\DEEP\..\."), Ok(()));
        assert_eq!(dm.current_dir(2), "SUB");
        assert_eq!(dm.set_current_dir("NOSUCH"), Err(Os2Error::PATH_NOT_FOUND), "a missing directory");
        assert_eq!(dm.set_current_dir(r"C:\FILE.TXT"), Err(Os2Error::PATH_NOT_FOUND), "a file");
        assert_eq!(dm.set_current_dir(r"C:\.."), Err(Os2Error::PATH_NOT_FOUND), "above the root");
        assert_eq!(dm.current_dir(2), "SUB", "a failed change keeps the directory");
        assert_eq!(dm.set_current_dir("\\"), Ok(()));
        assert_eq!(dm.current_dir(2), "", "the root");
        assert_eq!(normalize_rel_path("a/./b/../c//d"), Some("a/c/d".into()));
        assert_eq!(normalize_rel_path("a/../.."), None);
    }

    #[test]
    fn new_host_paths_stay_inside_the_drive() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("sub")).unwrap();
        std::fs::write(root.path().join("old.txt"), b"x").unwrap();
        let mut dm = DriveManager::new();
        dm.mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(root.path().to_path_buf()).unwrap()));
        let canon = root.path().canonicalize().unwrap();
        let new = |p: &str| dm.resolve_new_host_path(p).map(|h| h.canonicalize().unwrap_or(h));
        assert_eq!(new("C:\\SUB\\NEW.TXT").map(|p| p.starts_with(&canon)), Some(true));
        assert_eq!(new("C:\\OLD.TXT"), Some(canon.join("old.txt")), "the existing file");
        assert!(new("NEW2.TXT").is_some_and(|p| p.starts_with(&canon)), "relative to the current drive");
        assert_eq!(new("C:\\NOSUCHDIR\\X.TXT"), None, "no parent");
        assert!(new("C:\\..\\X.TXT").is_none_or(|p| p.starts_with(&canon)), "not above the root");
        assert_eq!(new(&outside.path().join("x.txt").to_string_lossy()), None, "a host path");
        assert_eq!(new("Q:\\X.TXT"), None, "an unmounted drive");
        // A link out of the drive is refused, not followed.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(outside.path().join("target.txt"), root.path().join("link.txt")).unwrap();
            assert_eq!(new("C:\\link.txt"), None, "a dangling link");
            std::fs::write(outside.path().join("there.txt"), b"x").unwrap();
            std::os::unix::fs::symlink(outside.path().join("there.txt"), root.path().join("there.txt")).unwrap();
            assert_eq!(new("C:\\there.txt"), None, "a link to a file outside");
        }
    }

    #[test]
    fn test_drive_config_set_and_get() {
        let mut dm = DriveManager::new();
        dm.set_drive_config(3, DriveConfig {
            host_path: PathBuf::from("/tmp/os2_d"),
            label: "DATA".to_string(),
            read_only: true,
        });
        let config = dm.drive_config(3).unwrap();
        assert_eq!(config.host_path, PathBuf::from("/tmp/os2_d"));
        assert_eq!(config.label, "DATA");
        assert!(config.read_only);
    }

    #[test]
    fn test_drive_manager_mount() {
        let mut dm = DriveManager::new();
        dm.mount(2, Box::new(MockBackend)); // C:
        assert!(dm.backend(2).is_ok());
        assert!(dm.backend(3).is_err()); // D: not mounted
        assert_eq!(dm.logical_drive_map(), 0b100); // bit 2 = C:
    }

    #[test]
    fn test_drive_manager_resolve_absolute() {
        let mut dm = DriveManager::new();
        dm.mount(2, Box::new(MockBackend)); // C:

        let (drive, path) = dm.resolve_path("C:\\DIR\\FILE.TXT").unwrap();
        assert_eq!(drive, 2);
        assert_eq!(path, "DIR/FILE.TXT");
    }

    #[test]
    fn test_drive_manager_resolve_relative() {
        let mut dm = DriveManager::new();
        dm.mount(2, Box::new(MockBackend)); // C:
        dm.current_dirs[2] = "WORK".to_string();

        let (drive, path) = dm.resolve_path("test.txt").unwrap();
        assert_eq!(drive, 2);
        assert_eq!(path, "WORK/test.txt");
    }

    #[test]
    fn test_drive_manager_resolve_relative_empty_cwd() {
        let mut dm = DriveManager::new();
        dm.mount(2, Box::new(MockBackend)); // C:

        let (drive, path) = dm.resolve_path("test.txt").unwrap();
        assert_eq!(drive, 2);
        assert_eq!(path, "test.txt");
    }

    #[test]
    fn test_drive_manager_resolve_unmounted_drive() {
        let dm = DriveManager::new();
        let result = dm.resolve_path("D:\\FILE.TXT");
        assert_eq!(result.unwrap_err(), Os2Error::PATH_NOT_FOUND);
    }

    /// Code review 2026-12-03: the file handle limit is kept, moved by
    /// DosSetMaxFH / DosSetRelMaxFH within its bounds.
    #[test]
    fn the_file_handle_limit_is_kept() {
        let mut dm = DriveManager::new();
        dm.mount(2, Box::new(MockBackend));
        assert_eq!(dm.max_file_handles(), DEFAULT_MAX_FILE_HANDLES);
        assert_eq!(dm.set_max_file_handles(2), Err(Os2Error::INVALID_PARAMETER), "below the three standard handles");
        dm.set_max_file_handles(4).unwrap();
        assert_eq!(dm.add_max_file_handles(-10), 3, "not below the handles open");
        assert_eq!(dm.add_max_file_handles(i32::MAX), MAX_FILE_HANDLES);
        assert_eq!(dm.set_max_file_handles(MAX_FILE_HANDLES + 1), Err(Os2Error::INVALID_PARAMETER));
    }

    #[test]
    fn test_drive_manager_reject_unc_paths() {
        let mut dm = DriveManager::new();
        dm.mount(2, Box::new(MockBackend)); // C:

        // UNC paths with backslashes
        assert_eq!(dm.resolve_path("\\\\server\\share\\file").unwrap_err(), Os2Error::PATH_NOT_FOUND);
        // UNC paths with forward slashes
        assert_eq!(dm.resolve_path("//server/share/file").unwrap_err(), Os2Error::PATH_NOT_FOUND);
    }

    #[test]
    fn test_device_name_detection() {
        assert_eq!(DriveManager::check_device_name("NUL"), Some("NUL"));
        assert_eq!(DriveManager::check_device_name("c:nul.txt"), Some("NUL"));
        assert_eq!(DriveManager::check_device_name("é:NUL"), None);
        assert_eq!(DriveManager::check_device_name("nul"), Some("NUL"));
        assert_eq!(DriveManager::check_device_name("NUL.TXT"), Some("NUL"));
        assert_eq!(DriveManager::check_device_name("C:\\NUL"), Some("NUL"));
        assert_eq!(DriveManager::check_device_name("CON"), Some("CON"));
        assert_eq!(DriveManager::check_device_name("con"), Some("CON"));
        assert_eq!(DriveManager::check_device_name("CLOCK$"), Some("CLOCK$"));
        assert_eq!(DriveManager::check_device_name("KBD$"), Some("KBD$"));
        assert_eq!(DriveManager::check_device_name("SCREEN$"), Some("SCREEN$"));
        assert_eq!(DriveManager::check_device_name("README.TXT"), None);
        assert_eq!(DriveManager::check_device_name("NULLIFY"), None);
    }

    #[test]
    fn test_drive_manager_file_handles() {
        let mut dm = DriveManager::new();
        dm.mount(2, Box::new(MockBackend)); // C:

        let (h1, action) = dm.open_file(
            "test.txt", OpenMode::ReadWrite, SharingMode::DenyNone,
            OpenFlags::from_raw(0x0012), FileAttribute::NORMAL,
        ).unwrap();
        assert_eq!(h1, 3); // first handle after stdin/stdout/stderr
        assert_eq!(action, OpenAction::Created);

        let (h2, _) = dm.open_file(
            "test2.txt", OpenMode::ReadOnly, SharingMode::DenyNone,
            OpenFlags::from_raw(0x0001), FileAttribute::NORMAL,
        ).unwrap();
        assert_eq!(h2, 4); // next handle

        assert!(dm.close_file(h1).is_ok());
        assert!(dm.close_file(h2).is_ok());
        assert_eq!(dm.close_file(h1).unwrap_err(), Os2Error::INVALID_HANDLE); // already closed
    }

    #[test]
    fn test_drive_manager_find_handles() {
        let mut dm = DriveManager::new();
        dm.mount(2, Box::new(MockBackend)); // C:

        // MockBackend::find_first returns NO_MORE_FILES
        let result = dm.find_first("C:\\*.*", FileAttribute::NORMAL, 1);
        assert_eq!(result.unwrap_err(), Os2Error::NO_MORE_FILES);
    }

    #[test]
    fn test_drive_manager_set_current_disk() {
        let mut dm = DriveManager::new();
        dm.mount(2, Box::new(MockBackend)); // C:
        dm.mount(3, Box::new(MockBackend)); // D:

        assert!(dm.set_current_disk(4).is_ok()); // D: (OS/2 convention: 4)
        assert_eq!(dm.current_disk(), 3);
        assert_eq!(dm.current_disk_os2(), 4);

        assert_eq!(dm.set_current_disk(5).unwrap_err(), Os2Error::INVALID_DRIVE); // E: not mounted
        assert_eq!(dm.set_current_disk(0).unwrap_err(), Os2Error::INVALID_DRIVE); // invalid
    }

    #[test]
    fn test_drive_manager_per_drive_current_dir() {
        let mut dm = DriveManager::new();
        dm.mount(2, Box::new(MockBackend)); // C:
        dm.mount(3, Box::new(MockBackend)); // D:

        dm.set_current_dir("C:\\WORK").unwrap();
        dm.set_current_dir("D:\\GAMES").unwrap();

        assert_eq!(dm.current_dir(2), "WORK");
        assert_eq!(dm.current_dir(3), "GAMES");

        // Resolve relative path uses per-drive current dir
        let (_, path) = dm.resolve_path("C:file.txt").unwrap();
        assert_eq!(path, "WORK/file.txt");
        assert_eq!(dm.resolve_path("C:").unwrap().1, "WORK", "`C:` is the current directory");
        assert_eq!(dm.resolve_path(r"C:\").unwrap().1, "", "`C:\\` is the root");
        assert_eq!(dm.resolve_path(r"\").unwrap().1, "", "so is `\\`");

        dm.set_current_disk(4).unwrap(); // switch to D:
        let (_, path) = dm.resolve_path("readme.txt").unwrap();
        assert_eq!(path, "GAMES/readme.txt");
    }

    #[test]
    fn test_console_handles_and_redirection() {
        let mut dm = DriveManager::new();
        dm.mount(2, Box::new(MockBackend)); // C:
        assert_eq!((dm.console_stream(0), dm.console_stream(1), dm.console_stream(2)), (Some(0), Some(1), Some(2)));
        assert_eq!(dm.console_stream(3), None);
        // A duplicate of the console takes the next free number.
        let saved = dm.dup_console(1, None).unwrap();
        assert_eq!(saved, 3);
        assert_eq!(dm.console_stream(saved), Some(1));
        // A file opened afterwards skips it.
        let (hf, _) = dm.open_file("a.txt", OpenMode::WriteOnly, SharingMode::DenyNone,
                                   OpenFlags::from_raw(0x0012), FileAttribute::NORMAL).unwrap();
        assert_eq!(hf, 4);
        // Redirect 1 to the file: no longer the console.
        assert_eq!(dm.dup_file(hf, Some(1)).unwrap(), 1);
        assert!(dm.is_file(1));
        assert_eq!(dm.console_stream(1), None);
        // Back to the console through the saved duplicate.
        assert_eq!(dm.dup_console(1, Some(1)), Ok(1));
        assert!(!dm.is_file(1));
        assert_eq!(dm.console_stream(1), Some(1));
        assert!(dm.close_file(saved).is_ok());
        assert_eq!(dm.console_stream(saved), None);
        // A closed standard handle stays closed until duplicated into.
        dm.mark_std_closed(2);
        assert_eq!(dm.console_stream(2), None);
        dm.dup_console(1, Some(2)).unwrap();
        assert_eq!(dm.console_stream(2), Some(1), "handle 2 now writes to the screen");
        dm.mark_std_closed(7); // not a standard handle: no effect
        assert!(dm.close_file(hf).is_ok());
    }

    #[test]
    fn test_dup_file_shares_and_closes_with_the_last_handle() {
        let dir = tempfile::tempdir().unwrap();
        let mut dm = DriveManager::new();
        dm.mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).unwrap()));
        let (h, _) = dm.open_file("C:\\f.txt", OpenMode::ReadWrite, SharingMode::DenyNone,
                                  OpenFlags::from_raw(0x0012), FileAttribute::NORMAL).unwrap();
        let d = dm.dup_file(h, None).unwrap();
        assert_ne!(d, h);
        dm.write_file(h, b"12").unwrap();
        dm.write_file(d, b"34").unwrap();
        assert_eq!(dm.seek_file(d, 0, SeekMode::Current).unwrap(), 4, "one file pointer");
        dm.close_file(h).unwrap();
        dm.write_file(d, b"5").unwrap();
        assert!(dm.clone_host_file(d).is_some());
        dm.close_file(d).unwrap();
        assert_eq!(dm.write_file(d, b"x").unwrap_err(), Os2Error::INVALID_HANDLE);
        assert_eq!(std::fs::read(dir.path().join("f.txt")).unwrap(), b"12345");
        assert_eq!(dm.dup_file(99, None).unwrap_err(), Os2Error::INVALID_HANDLE);
    }

    /// A drive manager with an empty drive C, whose portal answers after
    /// `meanwhile` ran with a file of its own.
    fn with_portal(root: &std::path::Path, granted: std::path::PathBuf,
                   meanwhile: impl Fn(&crate::loader::mutex_ext::Ordered<DriveManager>) + Send + Sync + 'static)
        -> std::sync::Arc<crate::loader::mutex_ext::Ordered<DriveManager>> {
        use crate::loader::mutex_ext::{MutexExt, Ordered};
        let mut dm = DriveManager::new();
        dm.mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(root.to_path_buf()).unwrap()));
        let dm = std::sync::Arc::new(Ordered::new(dm, crate::loader::LOCK_LEVEL_DRIVE_MGR, "drive_mgr"));
        let weak = std::sync::Arc::downgrade(&dm);
        dm.lock_or_recover().set_portal(std::sync::Arc::new(move |path: &str, _, _| {
            if path != "C:\\DOCS\\GRANTED.TXT" { return Err(Os2Error::ACCESS_DENIED); }
            meanwhile(&weak.upgrade().expect("the drive manager is in use"));
            Ok((std::fs::File::open(&granted).unwrap(), OpenAction::Existed))
        }));
        dm
    }

    fn open_through(dm: &crate::loader::mutex_ext::Ordered<DriveManager>, name: &str) -> VfsResult<(u32, OpenAction)> {
        open_file(dm, name, OpenMode::ReadOnly, SharingMode::DenyNone, OpenFlags::from_raw(0x01), FileAttribute::NORMAL)
    }

    /// Round forty-eight: the portal is asked with the drive manager's lock
    /// let go: another thread uses the drives until the portal answers.
    #[test]
    fn a_portal_is_asked_without_the_drive_managers_lock() {
        use crate::loader::mutex_ext::MutexExt;
        let dir = tempfile::tempdir().unwrap();
        let (root, granted) = (dir.path().join("c"), dir.path().join("granted.txt"));
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("own.txt"), b"own").unwrap();
        std::fs::write(&granted, b"granted").unwrap();
        let used = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let seen = used.clone();
        let dm = with_portal(&root, granted, move |dm| std::thread::scope(|s| {
            // A thread of its own, not waited for longer than it needs: with
            // the lock held it would never get it.
            let (tx, rx) = std::sync::mpsc::channel();
            s.spawn(move || {
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
                let opened = loop {
                    if let Some(mut dm) = dm.try_lock() {
                        break dm.open_file("C:\\own.txt", OpenMode::ReadOnly, SharingMode::DenyNone, OpenFlags::from_raw(0x01),
                                           FileAttribute::NORMAL).is_ok();
                    }
                    if std::time::Instant::now() > deadline { break false; }
                    std::thread::sleep(std::time::Duration::from_millis(1));
                };
                let _ = tx.send(opened);
            });
            seen.store(rx.recv().unwrap_or(false), std::sync::atomic::Ordering::SeqCst);
        }));
        // What follows on the handle is done before the lock is let go.
        for name in ["C:\\DOCS\\GRANTED.TXT", "C:\\own.txt"] {
            let (alone, _) = open_file_then(&dm, name, OpenMode::ReadOnly, SharingMode::DenyNone, OpenFlags::from_raw(0x01),
                                            FileAttribute::NORMAL,
                                            |held, h| held.close_file(h).is_ok() && std::thread::scope(|s|
                                                s.spawn(|| dm.try_lock().is_none()).join().unwrap())).unwrap();
            assert!(alone, "{name}");
        }
        let (h, action) = open_through(&dm, "C:\\DOCS\\GRANTED.TXT").expect("the granted file");
        assert!(used.load(std::sync::atomic::Ordering::SeqCst), "another thread opened a file meanwhile");
        assert_eq!(action, OpenAction::Existed);
        let mut buf = [0u8; 16];
        let mut dm = dm.lock_or_recover();
        let n = dm.read_file(h, &mut buf).unwrap();
        assert_eq!(&buf[..n], b"granted");
        assert!(dm.close_file(h).is_ok());
    }

    /// Round forty-eight: what changed while the portal answered fails the
    /// open, and a file the portal refuses fails as the drive said.
    #[test]
    fn a_portals_file_joins_only_the_drive_it_was_asked_for() {
        use crate::loader::mutex_ext::MutexExt;
        let dir = tempfile::tempdir().unwrap();
        let (root, granted) = (dir.path().join("c"), dir.path().join("granted.txt"));
        std::fs::create_dir(&root).unwrap();
        std::fs::write(&granted, b"granted").unwrap();
        let other = root.clone();
        let dm = with_portal(&root, granted.clone(), move |dm| dm.lock_or_recover()
            .mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(other.clone()).unwrap())));
        let open = dm.lock_or_recover().open_handle_count();
        assert_eq!(open_through(&dm, "C:\\DOCS\\GRANTED.TXT"), Err(Os2Error::INVALID_DRIVE), "another drive is there now");
        assert_eq!(open_through(&dm, "C:\\NONE.TXT"), Err(Os2Error::FILE_NOT_FOUND), "the drive's own answer");
        assert_eq!(dm.lock_or_recover().open_handle_count(), open);
        let dm = with_portal(&root, granted, |dm| {
            let mut dm = dm.lock_or_recover();
            let open = dm.open_handle_count();
            dm.set_max_file_handles(open).unwrap();
        });
        assert_eq!(open_through(&dm, "C:\\DOCS\\GRANTED.TXT"), Err(Os2Error::TOO_MANY_OPEN_FILES));
    }
}
