// SPDX-License-Identifier: GPL-3.0-or-later
//
// HostDirBackend: implements VfsBackend using a host directory with HPFS semantics.
//
// This is the first (and primary) backend for warpine's virtual filesystem.
// It maps an OS/2 drive to an isolated host directory, providing:
// - Case-insensitive, case-preserving filename lookup
// - Sandbox enforcement (paths cannot escape the volume root)
// - Long filename support (up to 254 characters, HPFS limit)
// - File sharing mode enforcement
// - Proper OS/2 error codes for all failure modes

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Write, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{Instant, SystemTime};

use std::ffi::{CString, OsString};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};

use log::{debug, warn};

use super::constants::{FIND_MAY_HAVE, MUST_HAVE_SHIFT};
use super::vfs::*;
use super::file_sharing::{self, PathUse};
use super::names::{self, wildcard_match};
use super::vfs_beneath::RootDir;
use super::file_attrs::Store;
use super::session_threads::ran_out;

// ── Helper: DOS date/time conversion ──

/// A host file time as an OS/2 `FDATE` / `FTIME` pair in local time,
/// clamped to 1980–2107 (`clock.rs`).
fn systemtime_to_dos(st: SystemTime) -> (u16, u16) {
    super::clock::system_time_to_fdate(st)
}

/// The access and write times `info` asks to set; `None` when both are
/// "not changed" (0 / 0). Linux cannot set a creation time, so the
/// creation date and time are ignored.
/// The host permission bits for OS/2 attributes `attrs` on a file whose
/// mode is `mode`: `FILE_READONLY` clears every write bit, its absence gives
/// the owner write access back (group and others stay as they are).
/// Hidden, system and archive have no host counterpart and change nothing.
fn mode_for_attributes(mode: u32, attrs: FileAttribute) -> u32 {
    const WRITE_BITS: u32 = 0o222;
    const OWNER_WRITE: u32 = 0o200;
    if attrs.0 & FileAttribute::READONLY.0 != 0 { mode & !WRITE_BITS } else { mode | OWNER_WRITE }
}

/// The permissions to give a file for `attrs`; `None` for a directory
/// (a read-only directory would refuse new files on the host, which OS/2
/// does not do) or when nothing changes.
fn requested_permissions(meta: &fs::Metadata, attrs: FileAttribute) -> Option<fs::Permissions> {
    use std::os::unix::fs::PermissionsExt;
    if meta.is_dir() {
        return None;
    }
    let mode = meta.permissions().mode();
    let new = mode_for_attributes(mode, attrs);
    (new != mode).then(|| fs::Permissions::from_mode(new))
}

/// The access and write times `info` asks for, each `None` when "not
/// changed"; `None` when both are.
fn requested_file_times(info: &FileStatus) -> Option<(Option<SystemTime>, Option<SystemTime>)> {
    use super::clock::{fdate_request, FileTimeRequest};
    let set = |date, time| match fdate_request(date, time) {
        FileTimeRequest::Set(t) => Some(t),
        _ => None,
    };
    let accessed = set(info.last_access_date, info.last_access_time);
    let modified = set(info.last_write_date, info.last_write_time);
    (accessed.is_some() || modified.is_some()).then_some((accessed, modified))
}

/// Build a FileStatus from std::fs::Metadata.
fn metadata_to_file_status(meta: &fs::Metadata) -> FileStatus {
    let (cdate, ctime) = meta.created()
        .map(systemtime_to_dos)
        .unwrap_or((0, 0));
    let (adate, atime) = meta.accessed()
        .map(systemtime_to_dos)
        .unwrap_or((0, 0));
    let (wdate, wtime) = meta.modified()
        .map(systemtime_to_dos)
        .unwrap_or((0, 0));

    let size = meta.len();
    let mut attrs = 0u32;
    if meta.is_dir() { attrs |= FileAttribute::DIRECTORY.0; }
    if meta.permissions().readonly() { attrs |= FileAttribute::READONLY.0; }
    // Default to ARCHIVE for regular files
    if meta.is_file() { attrs |= FileAttribute::ARCHIVE.0; }

    FileStatus {
        creation_date: cdate,
        creation_time: ctime,
        last_access_date: adate,
        last_access_time: atime,
        last_write_date: wdate,
        last_write_time: wtime,
        file_size: size,
        file_alloc: size.saturating_add(511) & !511, // round up to 512-byte sectors
        attributes: FileAttribute(attrs),
    }
}

// ── Directory listing cache ──

/// Cache entry for a directory listing, used to avoid repeated `readdir()` calls
/// during case-insensitive path resolution.
struct DirCacheEntry {
    /// Lowercased name → original name mapping.
    names: HashMap<String, OsString>,
    /// Those a program may see under a stand-in (`names.rs`).
    others: Vec<OsString>,
    /// When this cache entry was created.
    created: Instant,
}

/// Time-to-live for cached directory listings (2 seconds).
const DIR_CACHE_TTL_MS: u128 = 2000;
/// Most listings kept: a program that walks a large drive needs the last
/// few, and never all of them.
const DIR_CACHE_MAX: usize = 256;

/// Thread-safe directory listing cache.
struct DirCache {
    entries: Mutex<HashMap<PathBuf, DirCacheEntry>>,
}

impl DirCache {
    fn new() -> Self {
        DirCache { entries: Mutex::new(HashMap::new()) }
    }

    /// Look up a component case-insensitively using the cache.
    /// Returns the original-cased name if found, or the name it is the
    /// stand-in for.
    fn lookup(&self, root: &RootDir, dir: &Path, component: &str) -> std::io::Result<Option<OsString>> {
        let lower = component.to_ascii_lowercase();
        // A stand-in of two files names neither: a call would reach the
        // wrong one.
        let find = |entry: &DirCacheEntry| -> std::io::Result<Option<OsString>> {
            if let Some(name) = entry.names.get(&lower) { return Ok(Some(name.clone())); }
            let mut meant = entry.others.iter().filter(|raw| names::stands_for(component, raw));
            match (meant.next(), meant.next()) {
                (Some(_), Some(_)) => Err(std::io::ErrorKind::PermissionDenied.into()),
                (one, _) => Ok(one.cloned()),
            }
        };
        let mut cache = self.entries.lock().unwrap();

        // A fresh entry that knows the name answers. A name it does not
        // know is read again: the file may have been made since, outside
        // this backend (a shell redirection, another process).
        if let Some(entry) = cache.get(dir)
            && entry.created.elapsed().as_millis() < DIR_CACHE_TTL_MS
            && let Some(name) = find(entry)?
            // Nor does one that is gone: another process's lock file was
            // there for two seconds more.
            && root.found(&dir.join(&name))? {
                return Ok(Some(name));
        }

        // Populate cache from readdir(), beneath the drive's root.
        let listed = match root.names(dir) {
            Ok(names) => names,
            Err(e) if ran_out(&e) => return Err(e),
            Err(_) => return Ok(None),
        };
        let others = listed.iter().filter(|n| names::may_need_stand_in(n)).cloned().collect();
        let names = listed.into_iter().filter_map(|n| Some((n.to_str()?.to_ascii_lowercase(), n))).collect();
        let entry = DirCacheEntry { names, others, created: Instant::now() };
        let result = find(&entry);
        if cache.len() >= DIR_CACHE_MAX {
            cache.retain(|_, e| e.created.elapsed().as_millis() < DIR_CACHE_TTL_MS);
            if cache.len() >= DIR_CACHE_MAX { cache.clear(); }
        }
        cache.insert(dir.to_path_buf(), entry);
        result
    }

    /// Invalidate cache for a directory (call after creating/deleting/renaming files).
    fn invalidate(&self, dir: &Path) {
        self.entries.lock().unwrap().remove(dir);
    }
}

// ── Kernel casefold detection ──

/// Check if a directory supports kernel-level case-insensitive lookup
/// (ext4 with EXT4_CASEFOLD_FL or tmpfs with casefold mount option).
fn detect_kernel_casefold(root: &RootDir) -> bool {
    use std::os::unix::io::AsRawFd;
    /// `FS_IOC_GETFLAGS`: a file's inode flags.
    const FS_IOC_GETFLAGS: libc::c_ulong = 0x8004_6601;
    /// `EXT4_CASEFOLD_FL`: a folder whose names compare without case.
    const EXT4_CASEFOLD_FL: u32 = 0x4000_0000;

    let Ok(dir) = root.open_file(root.root(), libc::O_RDONLY | libc::O_DIRECTORY, 0) else { return false };
    let mut flags: u32 = 0;
    // SAFETY: FS_IOC_GETFLAGS on an open directory writes one u32, which
    // `flags` is.
    let rc = unsafe { libc::ioctl(dir.as_raw_fd(), FS_IOC_GETFLAGS, &mut flags) };
    rc >= 0 && flags & EXT4_CASEFOLD_FL != 0
}

// ── xattr support detection ──

/// Check if a directory supports extended attributes by attempting a test write.
fn detect_xattr_support(root: &RootDir) -> bool {
    use std::os::fd::AsFd;
    let Ok(node) = root.node(root.root()) else { return false };
    let test_name = CString::new("user.os2.ea._test").expect("no NUL");
    if super::vfs_beneath::set_xattr(node.as_fd(), &test_name, b"1").is_err() { return false; }
    let _ = super::vfs_beneath::remove_xattr(node.as_fd(), &test_name);
    true
}

// ── Sidecar EA storage (.os2ea/) ──

/// The largest EA sidecar: OS/2 keeps at most 64 KB of EAs for a file
/// (the Control Program Reference's limit for a file's FEA2 list), and the
/// sidecar's entries are smaller than an FEA2's (code review 2026-12-08:
/// the sidecar had no limit).
const SIDECAR_EA_MAX: usize = 64 * 1024;
/// The largest volume label file (`.vol_label`) read or written; a label
/// is 11 characters (unverified: the room left for more).
const VOL_LABEL_MAX: usize = 255;
/// The file at a drive's root that holds its volume label.
const VOL_LABEL_FILE: &str = ".vol_label";

/// Get the sidecar EA file path for a given host file path.
/// EAs for `/path/to/file.txt` are stored in `/path/to/.os2ea/file.txt.ea`
fn sidecar_ea_path(host_path: &Path) -> Option<PathBuf> {
    let parent = host_path.parent()?;
    let name = host_path.file_name()?;
    let ea_dir = parent.join(".os2ea");
    let mut ea_file = name.to_os_string();
    ea_file.push(".ea");
    Some(ea_dir.join(ea_file))
}

/// Sidecar EA file format: sequence of entries, each:
///   flags(1) + name_len(1) + value_len(2) + name(name_len) + value(value_len)
///
/// Read beneath the drive's root, a regular file of at most
/// [`SIDECAR_EA_MAX`] bytes never reached through a link; none is no EAs.
/// One that cannot be read is an error, so that a change never writes the
/// others away. The drive's root has none (its sidecar would lie outside).
fn sidecar_read_eas(root: &RootDir, host_path: &Path) -> VfsResult<Vec<EaEntry>> {
    let Some(ea_path) = sidecar_ea_path(host_path).filter(|_| host_path != root.root()) else { return Ok(Vec::new()) };
    let data = match root.read_small(&ea_path, SIDECAR_EA_MAX) {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err(Os2Error::ACCESS_DENIED),
    };

    let mut eas = Vec::new();
    let mut pos = 0;
    while pos + 4 <= data.len() {
        let flags = data[pos];
        let name_len = data[pos + 1] as usize;
        let value_len = u16::from_le_bytes([data[pos + 2], data[pos + 3]]) as usize;
        pos += 4;
        if pos + name_len + value_len > data.len() { break; }
        let name = String::from_utf8_lossy(&data[pos..pos + name_len]).into_owned();
        pos += name_len;
        let value = data[pos..pos + value_len].to_vec();
        pos += value_len;
        eas.push(EaEntry { name, value, flags });
    }
    Ok(eas)
}

/// Write `eas` to `host_path`'s sidecar (none: remove it), beneath the
/// drive's root, never through a link, at most [`SIDECAR_EA_MAX`] bytes
/// (`ERROR_DISK_FULL` beyond, as for an extended attribute too large for
/// the host; unverified).
fn sidecar_write_eas(root: &RootDir, host_path: &Path, eas: &[EaEntry]) -> VfsResult<()> {
    let ea_path = sidecar_ea_path(host_path).filter(|_| host_path != root.root()).ok_or(Os2Error::ACCESS_DENIED)?;

    if eas.is_empty() {
        // Remove sidecar file if no EAs remain
        let _ = root.unlink(&ea_path, false);
        return Ok(());
    }

    // A name's length is one byte in the file, a value's two: a longer one
    // (code-page characters grow in UTF-8) would garble every entry after
    // it (code review 2026-12-03).
    if eas.iter().any(|ea| ea.name.len() > usize::from(u8::MAX) || ea.value.len() > usize::from(u16::MAX)) {
        return Err(Os2Error(super::constants::ERROR_EA_LIST_INCONSISTENT));
    }
    let mut data = Vec::new();
    for ea in eas {
        data.push(ea.flags);
        data.push(ea.name.len() as u8);
        data.extend_from_slice(&(ea.value.len() as u16).to_le_bytes());
        data.extend_from_slice(ea.name.as_bytes());
        data.extend_from_slice(&ea.value);
    }
    if data.len() > SIDECAR_EA_MAX { return Err(Os2Error::DISK_FULL); }
    if let Some(ea_dir) = ea_path.parent() {
        root.ensure_dir(ea_dir, 0o777).map_err(|_| Os2Error::ACCESS_DENIED)?;
    }
    // Written whole beside it, then renamed over it (code review of round
    // eight): a reader never sees it cut short, so never writes back a
    // shortened list.
    let mut new_name = ea_path.file_name().ok_or(Os2Error::ACCESS_DENIED)?.to_os_string();
    new_name.push(SIDECAR_NEW_SUFFIX);
    let new_path = ea_path.with_file_name(new_name);
    root.write_small(&new_path, &data, SIDECAR_EA_MAX).map_err(|_| Os2Error::ACCESS_DENIED)?;
    root.rename(&new_path, &ea_path).map_err(|_| {
        let _ = root.unlink(&new_path, false);
        Os2Error::ACCESS_DENIED
    })
}

/// The suffix of an EA sidecar being written, renamed over the sidecar.
const SIDECAR_NEW_SUFFIX: &str = ".new";

// ── Case-insensitive path resolution ──

/// Resolve a single path component case-insensitively within a directory.
///
/// Strategy (from WINE's `lookup_unix_name()`):
/// 1. Try exact match with stat() — fast path
/// 2. Fall back to cached readdir() + case-insensitive comparison
///
/// Both look beneath the drive's root (`vfs_beneath.rs`), never through a
/// link out of it.
fn resolve_component_case_insensitive(root: &RootDir, dir: &Path, component: &str, cache: &DirCache)
    -> std::io::Result<Option<OsString>> {
    // Fast path: exact match
    let exact = dir.join(component);
    if root.found(&exact)? {
        return Ok(Some(component.into()));
    }

    // Fallback: use cached directory listing for case-insensitive match
    if let Some(found) = cache.lookup(root, dir, component)? { return Ok(Some(found)); }

    // OS/2 names end in no dot or space: "FOO." is FOO.
    match names::without_end(component) {
        "" => Ok(None),
        same if same == component => Ok(None),
        cut => resolve_component_case_insensitive(root, dir, cut, cache),
    }
}

/// Resolve a full relative path case-insensitively, walking from root.
/// Returns the canonical host path if found, or None. An error when this
/// process has no descriptor or memory left to look with: a file there was
/// taken for one that is not, and the user's profile, read as empty then,
/// could be written over (ADR-0244).
fn resolve_path_case_insensitive_cached(beneath: &RootDir, rel_path: &str, cache: &DirCache) -> std::io::Result<Option<PathBuf>> {
    let root = beneath.root();
    if rel_path.is_empty() {
        return Ok(Some(root.to_path_buf()));
    }

    let mut current = root.to_path_buf();
    for component in rel_path.split('/') {
        if component.is_empty() || component == "." {
            continue;
        }
        if component == ".." {
            // Go up, but never above root
            if current != root {
                let Some(parent) = current.parent() else { return Ok(None) };
                current = parent.to_path_buf();
            }
            continue;
        }
        let Some(resolved) = resolve_component_case_insensitive(beneath, &current, component, cache)? else { return Ok(None) };
        current = current.join(resolved);
    }
    Ok(Some(current))
}

// ── Attribute filtering ──

/// Check if a directory entry's attributes pass the OS/2 DosFindFirst filter.
///
/// - Hidden, system and directory entries are only included if the filter
///   has their bit ("may have"). Read-only and archived ones always are: the
///   page says both this (of `FILE_NORMAL`) and the opposite (unverified).
/// - A bit eight higher ("must have") leaves only entries with that
///   attribute, and none when the "may have" bit is not set with it.
pub(crate) fn attributes_match(entry: FileAttribute, filter: FileAttribute) -> bool {
    const GATED: u32 = FileAttribute::HIDDEN.0 | FileAttribute::SYSTEM.0 | FileAttribute::DIRECTORY.0;
    let must = filter.0 >> MUST_HAVE_SHIFT & FIND_MAY_HAVE;
    entry.0 & GATED & !filter.0 == 0 && must & !(entry.0 & filter.0) == 0
}

// ── Sharing mode tracking ──

/// This process's open files and their sharing modes. Other processes' are
/// seen by the host's locks (`file_sharing.rs`); this table decides alone
/// on a host file system without them, and tells whether an open file is
/// the process's own.
struct SharingTable {
    /// Maps canonical host path → list of (VfsFileHandle, OpenMode, SharingMode)
    entries: HashMap<PathBuf, Vec<(u64, OpenMode, SharingMode)>>,
}

impl SharingTable {
    fn new() -> Self {
        SharingTable { entries: HashMap::new() }
    }

    /// Check if a new open request is compatible with existing opens.
    /// Returns Ok(()) if allowed, Err(SHARING_VIOLATION) if not.
    fn check_and_add(
        &mut self,
        path: &Path,
        handle_id: u64,
        mode: OpenMode,
        sharing: SharingMode,
    ) -> VfsResult<()> {
        let existing = self.entries.entry(path.to_path_buf()).or_default();

        if !existing.iter().all(|&(_, m, s)| file_sharing::compatible((m, s), (mode, sharing))) {
            return Err(Os2Error::SHARING_VIOLATION);
        }

        existing.push((handle_id, mode, sharing));
        Ok(())
    }

    /// Whether this process's own handles on `path` let it be read by name.
    fn lets_read(&self, path: &Path) -> bool {
        self.entries.get(path).is_none_or(|e| e.iter().all(|&(_, m, s)| file_sharing::compatible((m, s), (OpenMode::ReadOnly, SharingMode::DenyNone))))
    }

    /// Whether this process has `path`, or a file below it, open.
    fn holds(&self, path: &Path) -> bool {
        self.entries.contains_key(path) || self.entries.keys().any(|p| p.starts_with(path))
    }

    /// Remove a handle from the sharing table.
    fn remove(&mut self, path: &Path, handle_id: u64) {
        if let Some(entries) = self.entries.get_mut(path) {
            entries.retain(|&(id, _, _)| id != handle_id);
            if entries.is_empty() {
                self.entries.remove(path);
            }
        }
    }
}

// ── Find state ──

/// Internal state for an active directory search.
struct FindState {
    entries: Vec<DirEntry>,
    position: usize,
}

// ── Open file state ──

/// Tracks an open file with its host path (for sharing table cleanup).
struct OpenFileState {
    file: File,
    host_path: PathBuf,
    /// What the program may do through it: the descriptor may do more (it
    /// reads too, to carry the marks of `file_sharing.rs`).
    mode: OpenMode,
    /// A FIFO or a character device (ADR-0035 addendum).
    stream: bool,
    /// The ranges locked through it (`DosSetFileLocks`): the host's locks
    /// tell only what others hold.
    locks: Mutex<Vec<HeldLock>>,
    /// The same file opened once more, where another process has `file` too:
    /// the host takes the locks of one open file for one owner's, so a child
    /// let go of its parent's ranges, and used them.
    own_ranges: Option<File>,
    /// Whether the host's file went to another (a child, a portal's client):
    /// it stays open there, with its marks, when this handle closes.
    given: AtomicBool,
}

/// A range of a file locked through one of its open handles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct HeldLock {
    range: FileLockRange,
    shared: bool,
}

impl HeldLock {
    fn overlaps(&self, other: FileLockRange) -> bool {
        self.range.offset < other.offset.saturating_add(other.length)
            && other.offset < self.range.offset.saturating_add(self.range.length)
    }
}

impl OpenFileState {
    /// `ERROR_ACCESS_DENIED` unless it was opened to read (`write`: to
    /// write).
    fn may(&self, write: bool) -> VfsResult<()> {
        let not = if write { OpenMode::ReadOnly } else { OpenMode::WriteOnly };
        if self.mode == not { Err(Os2Error::ACCESS_DENIED) } else { Ok(()) }
    }

    /// The handle's position in the file.
    fn position(&self) -> VfsResult<u64> {
        (&self.file).stream_position().map_err(|e| HostDirBackend::map_io_error(&e))
    }

    /// `ERROR_LOCK_VIOLATION` when a lock forbids reading (`write`: writing)
    /// `len` bytes at `at`: another handle's, or for writing a shared one of
    /// its own.
    fn need_free(&self, at: u64, len: u64, write: bool) -> VfsResult<()> {
        let wanted = FileLockRange { offset: at, length: len };
        let own = write && self.held().iter().any(|h| h.shared && h.overlaps(wanted));
        if !own && file_sharing::range_is_free(self.ranges(), at, len, write) { Ok(()) } else { Err(Os2Error::LOCK_VIOLATION) }
    }

    /// The open file this process locks ranges through.
    fn ranges(&self) -> &File { self.own_ranges.as_ref().unwrap_or(&self.file) }

    fn held(&self) -> std::sync::MutexGuard<'_, Vec<HeldLock>> {
        self.locks.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Lock `range`; one it holds already in the same way is held twice.
    fn lock(&self, range: FileLockRange, shared: bool) -> VfsResult<()> {
        let mut held = self.held();
        let new = HeldLock { range, shared };
        if held.iter().any(|h| *h != new && h.overlaps(range) && !(h.shared && shared)) { return Err(Os2Error::LOCK_VIOLATION); }
        self.take(new)?;
        held.push(new);
        Ok(())
    }

    /// The host's lock for `lock`. A handle open for reading takes only
    /// shared ones there.
    fn take(&self, lock: HeldLock) -> VfsResult<()> {
        let shared = lock.shared || self.mode == OpenMode::ReadOnly;
        match file_sharing::lock_range(self.ranges(), lock.range.offset, lock.range.length, shared) {
            Ok(true) => Ok(()),
            Ok(false) => Err(Os2Error::LOCK_VIOLATION),
            Err(e) => Err(HostDirBackend::map_io_error(&e)),
        }
    }

    /// Unlock `range`, which this handle must have locked as it is.
    fn unlock(&self, range: FileLockRange) -> VfsResult<()> {
        let mut held = self.held();
        let i = held.iter().position(|h| h.range == range).ok_or(Os2Error::LOCK_VIOLATION)?;
        let gone = held.remove(i);
        if held.contains(&gone) { return Ok(()); }
        file_sharing::unlock_range(self.ranges(), range.offset, range.length).map_err(|e| HostDirBackend::map_io_error(&e))?;
        // The host's locks do not count: what else is held of it again.
        for &rest in held.iter().filter(|h| h.overlaps(range)) { let _ = self.take(rest); }
        Ok(())
    }

    /// Write all of `buf` at `at` with `write`, or nothing: when the disk is
    /// full the file gets its old size again. Bytes inside the old size that
    /// were written over stay so.
    fn write_whole(&self, at: u64, buf: &[u8], write: impl Fn(&[u8], u64) -> std::io::Result<usize>) -> VfsResult<usize> {
        let size = self.file.metadata().map_or(u64::MAX, |m| m.len());
        let mut done = 0;
        while done < buf.len() {
            let error = match write(&buf[done..], at.saturating_add(done as u64)) {
                Ok(n) if n > 0 => { done += n; continue; }
                Ok(_) => Os2Error::DISK_FULL,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) if e.raw_os_error() == Some(libc::EIO) => Os2Error::WRITE_FAULT,
                Err(e) => HostDirBackend::map_io_error(&e),
            };
            // Not when another program has made the file longer meanwhile.
            let end = at.saturating_add(done as u64);
            if end > size && self.file.metadata().is_ok_and(|m| m.len() == end) { let _ = self.file.set_len(size); }
            return Err(error);
        }
        Ok(done)
    }
}

// ── HostDirBackend ──

/// VfsBackend implementation using a host directory as the volume root.
///
/// Provides HPFS-compatible semantics on top of the Linux filesystem:
/// - Case-insensitive, case-preserving filename lookup
/// - File sharing mode enforcement
/// - Long filenames (up to 254 characters)
/// - Sandbox enforcement (paths cannot escape the volume root)
/// - Proper OS/2 error codes
///
/// Uses interior mutability (`Mutex`) for thread safety, as required by
/// the VfsBackend trait contract.
pub struct HostDirBackend {
    root: PathBuf,
    /// The root held open: every use of a host name walks from it beneath
    /// the root (`vfs_beneath.rs`), so a link swapped in after a path was
    /// checked cannot lead out. That is opens, listings, copies, renames,
    /// deletes and new folders, and also the checks themselves (the case
    /// lookup, `sandboxed_path`). A status is read or changed through a
    /// descriptor of the file: metadata, permissions, times and extended
    /// attributes. The sidecars and `.vol_label` are read and written
    /// there too (code review 2026-12-08).
    beneath: RootDir,
    /// Open files, each shared with the calls using it: a call takes its
    /// `Arc` under the lock and does its I/O after (ADR-0168).
    files: Mutex<HashMap<u64, Arc<OpenFileState>>>,
    finds: Mutex<HashMap<u64, FindState>>,
    sharing: Mutex<SharingTable>,
    dir_cache: DirCache,
    /// True if the root filesystem supports kernel-level case-insensitive lookup
    /// (ext4 with EXT4_CASEFOLD_FL). When true, we skip the userspace readdir() fallback.
    kernel_casefold: AtomicBool,
    /// True if the root filesystem supports xattrs. When false, use sidecar `.os2ea/` files.
    xattr_supported: AtomicBool,
    next_id: AtomicU64,
    /// Held across a sidecar's read, change and write (code review of
    /// round eight: since EA writes run after the drive manager's lock,
    /// ADR-0168 addendum, two threads changing one file's sidecar would
    /// each write back what they read, losing the other's EA). Never held
    /// while another lock is taken.
    sidecar_lock: Mutex<()>,
    /// The label without a `.vol_label` file: "OS2", or the host
    /// settings' (ADR-0204, `with_label`).
    default_label: String,
    /// The program's codepage, which its names are shown in.
    codepage: OnceLock<Arc<AtomicU32>>,
}

impl HostDirBackend {
    /// Open file `handle`, shared: taken under the map's lock, used after
    /// it (ADR-0168).
    fn open_file(&self, handle: VfsFileHandle) -> VfsResult<Arc<OpenFileState>> {
        self.files.lock().unwrap().get(&handle.0).cloned().ok_or(Os2Error::INVALID_HANDLE)
    }

    /// Create a new HostDirBackend rooted at the given directory.
    /// The directory must exist. Detects kernel casefold and xattr support on init.
    pub fn new(root: PathBuf) -> VfsResult<Self> {
        let root = root.canonicalize().map_err(|_| Os2Error::PATH_NOT_FOUND)?;
        if !root.is_dir() {
            return Err(Os2Error::PATH_NOT_FOUND);
        }
        let beneath = RootDir::open(&root).map_err(|_| Os2Error::PATH_NOT_FOUND)?;
        let has_casefold = detect_kernel_casefold(&beneath);
        if has_casefold {
            debug!("Kernel casefold detected on {}", root.display());
        }
        let has_xattr = detect_xattr_support(&beneath);
        if !has_xattr {
            debug!("xattr not supported on {}, using sidecar .os2ea/ for EAs", root.display());
        }
        Ok(HostDirBackend {
            root,
            beneath,
            files: Mutex::new(HashMap::new()),
            finds: Mutex::new(HashMap::new()),
            sharing: Mutex::new(SharingTable::new()),
            dir_cache: DirCache::new(),
            kernel_casefold: AtomicBool::new(has_casefold),
            xattr_supported: AtomicBool::new(has_xattr),
            next_id: AtomicU64::new(1),
            sidecar_lock: Mutex::new(()),
            default_label: "OS2".to_string(),
            codepage: OnceLock::new(),
        })
    }

    /// The backend with `label` as its label while no `.vol_label` file
    /// names another (a drive of the host settings, ADR-0204).
    pub fn with_label(mut self, label: &str) -> Self {
        self.default_label = label.to_string();
        self
    }

    /// Allocate a new unique handle ID.
    fn alloc_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    /// Resolve a relative path to a host path, with case-insensitive lookup
    /// and sandbox enforcement.
    ///
    /// For existing files: resolves case-insensitively and canonicalizes.
    /// For new files: resolves the parent case-insensitively, preserves the
    /// filename as given (case-preserving on creation).
    /// Resolve a relative path using the directory cache.
    fn resolve_ci(&self, rel_path: &str) -> VfsResult<Option<PathBuf>> {
        self.look_up(rel_path).map_err(|e| Self::map_io_error(&e))
    }

    fn look_up(&self, rel_path: &str) -> std::io::Result<Option<PathBuf>> {
        if self.kernel_casefold.load(Ordering::Relaxed) {
            // Kernel handles case-insensitivity — just join and check
            // existence; `.` and `..` resolved first, so the host is never
            // asked about a path above the drive's root (code review
            // 2026-12-03: whether it existed answered for host files).
            // The entries' own spelling where it can be found, so that one
            // file has one path (code review 2026-12-04: "A.TXT" and
            // "a.txt" were two keys, so DosCopy of one onto the other
            // emptied it and sharing modes could be passed by case).
            let Some(rel) = super::vfs::normalize_rel_path(rel_path) else { return Ok(None) };
            if let Some(found) = resolve_path_case_insensitive_cached(&self.beneath, &rel, &self.dir_cache)? {
                return Ok(Some(found));
            }
            let candidate = self.root.join(rel);
            Ok(self.beneath.found(&candidate)?.then_some(candidate))
        } else {
            resolve_path_case_insensitive_cached(&self.beneath, rel_path, &self.dir_cache)
        }
    }

    /// `ERROR_PATH_NOT_FOUND` unless `host` is a folder of the drive.
    fn need_dir(&self, host: &Path) -> VfsResult<()> {
        match self.beneath.metadata(host) {
            Ok(m) if m.is_dir() => Ok(()),
            Err(e) if ran_out(&e) => Err(Self::map_io_error(&e)),
            Ok(_) | Err(_) => Err(Os2Error::PATH_NOT_FOUND),
        }
    }

    fn resolve_existing(&self, rel_path: &str) -> VfsResult<PathBuf> {
        let Some(resolved) = self.resolve_ci(rel_path)? else { return Err(self.why_missing(rel_path)?) };
        self.enforce_sandbox(&resolved)?;
        Ok(resolved)
    }

    /// Why nothing is at `rel_path`: a folder on the way is missing, a name
    /// cannot be one, or the last is not there.
    fn why_missing(&self, rel_path: &str) -> VfsResult<Os2Error> {
        let rel = super::vfs::normalize_rel_path(rel_path).ok_or(Os2Error::PATH_NOT_FOUND)?;
        if names::has_forbidden(&rel) { return Ok(Os2Error::INVALID_NAME); }
        let folder = rel.rfind('/').map_or("", |at| &rel[..at]);
        let there = match self.resolve_ci(folder)? { Some(host) => self.need_dir(&host), None => Err(Os2Error::PATH_NOT_FOUND) };
        Ok(there.err().unwrap_or(Os2Error::FILE_NOT_FOUND))
    }

    /// Resolve a path for creating a new file: parent must exist (case-insensitive),
    /// filename is preserved as-is, and must be one a name can be.
    fn resolve_for_create(&self, rel_path: &str) -> VfsResult<PathBuf> {
        self.place_of(rel_path, names::new_name)
    }

    /// Where the entry `rel_path` is or would be made, `name_new` giving
    /// the name of one that is not there.
    fn place_of(&self, rel_path: &str, name_new: impl Fn(&str) -> VfsResult<&str>) -> VfsResult<PathBuf> {
        if rel_path.is_empty() {
            return Err(Os2Error::PATH_NOT_FOUND);
        }

        // Split into parent dir and filename
        let (parent_rel, filename) = match rel_path.rfind('/') {
            Some(pos) => (&rel_path[..pos], &rel_path[pos + 1..]),
            None => ("", rel_path),
        };

        let parent = if parent_rel.is_empty() {
            self.root.clone()
        } else {
            self.resolve_ci(parent_rel)?
                .ok_or(Os2Error::PATH_NOT_FOUND)?
        };

        self.need_dir(&parent)?;

        // An entry that exists in another case is the same file (OS/2's
        // names are case-insensitive): never a second one beside it.
        let filename = match resolve_component_case_insensitive(&self.beneath, &parent, filename, &self.dir_cache)
            .map_err(|e| Self::map_io_error(&e))? {
            Some(existing) => existing,
            None => name_new(filename)?.into(),
        };
        let full = parent.join(filename);
        self.enforce_sandbox(&full)?;
        Ok(full)
    }

    /// Verify that a path does not escape the volume root.
    ///
    /// Canonicalizes the path (resolving symlinks) and verifies the result
    /// is under the volume root. This prevents:
    /// - `..` traversal past the volume root
    /// - Symlinks pointing outside the volume
    /// - Any other path manipulation that escapes isolation
    fn enforce_sandbox(&self, path: &Path) -> VfsResult<()> {
        self.sandboxed_path(path).map(|_| ())
    }

    /// The canonical host path `path` stands for (symbolic links followed),
    /// checked to lie inside the drive and outside its sidecar folder. The
    /// links are followed by the kernel's walk beneath the drive's root
    /// (`RootDir::canonical`), which refuses one out of the drive, and
    /// the real path is read back from the open file, not by name.
    fn sandboxed_path(&self, path: &Path) -> VfsResult<PathBuf> {
        let denied = |what: &str, p: &Path| {
            warn!("SECURITY: {what} blocked: {} (root={})", p.display(), self.root.display());
            Err(Os2Error::ACCESS_DENIED)
        };
        let is = |e: &std::io::Error, code: i32| e.raw_os_error() == Some(code);
        let check_path = match self.beneath.canonical(path) {
            Ok(real) => real,
            Err(e) if is(&e, libc::EACCES) => return denied("Path traversal", path),
            Err(e) if is(&e, libc::ENOENT) => {
                // A dangling symbolic link is no new file: creating "through"
                // it would make the file at its target, wherever that lies.
                // (Anything else has been made since.)
                if self.beneath.symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
                    return denied("Dangling link", path);
                }
                // For new files, the parent (which must exist).
                let parent = path.parent().ok_or(Os2Error::PATH_NOT_FOUND)?;
                let canon_parent = match self.beneath.canonical(parent) {
                    Ok(real) => real,
                    Err(e) if is(&e, libc::EACCES) => return denied("Parent path traversal", parent),
                    Err(e) if ran_out(&e) => return Err(Self::map_io_error(&e)),
                    Err(_) => return Err(Os2Error::PATH_NOT_FOUND),
                };
                let filename = path.file_name().ok_or(Os2Error::PATH_NOT_FOUND)?;
                canon_parent.join(filename)
            }
            Err(e) if ran_out(&e) => return Err(Self::map_io_error(&e)),
            Err(_) => return Err(Os2Error::PATH_NOT_FOUND),
        };

        if !check_path.starts_with(&self.root) {
            warn!("SECURITY: Path traversal blocked: {} (root={})",
                  check_path.display(), self.root.display());
            return Err(Os2Error::ACCESS_DENIED);
        }
        // The sidecar folder (EAs, attributes) is Warpine's, not a program's.
        let inside = check_path.strip_prefix(&self.root).unwrap_or(&check_path);
        if inside.components().any(|c| c.as_os_str().eq_ignore_ascii_case(super::file_attrs::SIDECAR_DIR)) {
            return Err(Os2Error::ACCESS_DENIED);
        }
        Ok(check_path)
    }

    /// Where the hidden / system / archive attributes of `host` are kept:
    /// its extended attribute, read through `fd` (a descriptor of `host`),
    /// or its sidecar beneath the root. `None` when `host` cannot be
    /// opened (it is gone, or it is a link out of the drive).
    fn with_store<T>(&self, host: &Path, fd: Option<BorrowedFd<'_>>, f: impl FnOnce(&Store<'_>) -> T) -> Option<T> {
        if !self.xattr_supported.load(Ordering::Relaxed) {
            return Some(f(&Store::Sidecar(&self.beneath, host)));
        }
        match fd {
            Some(fd) => Some(f(&Store::Xattr(fd))),
            None => {
                let node = self.beneath.node(host).ok()?;
                Some(f(&Store::Xattr(node.as_fd())))
            }
        }
    }

    /// The status of `host` (with metadata `meta`, and a descriptor `fd`
    /// of it when one is open): the host's, with the hidden / system /
    /// archive attributes kept beside it (`file_attrs.rs`).
    fn status_at(&self, host: &Path, fd: Option<BorrowedFd<'_>>, meta: &fs::Metadata) -> FileStatus {
        let mut s = metadata_to_file_status(meta);
        let stored = self.with_store(host, fd, super::file_attrs::read).flatten();
        s.attributes = FileAttribute(super::file_attrs::apply(s.attributes.0, stored, meta.is_dir()));
        s
    }

    /// Set all of `attrs` on `host` (open as `fd`, with metadata `meta`):
    /// read-only as the host's write bits, the rest kept beside it. An
    /// extended attribute needs write permission, so a read-only file is
    /// made writable for the moment, and its final permissions come last.
    /// The permissions are changed through `fd`, never by name (code
    /// review 2026-12-08).
    fn apply_attributes(&self, host: &Path, fd: BorrowedFd<'_>, meta: &fs::Metadata, attrs: FileAttribute) -> VfsResult<()> {
        use std::os::unix::fs::PermissionsExt;
        let was = meta.permissions();
        let unlocked = !meta.is_dir() && was.readonly() && self.xattr_supported.load(Ordering::Relaxed);
        if unlocked {
            super::vfs_beneath::chmod(fd, was.mode() | 0o200).map_err(|e| Self::map_io_error(&e))?;
        }
        let kept = self.with_store(host, Some(fd), |store| super::file_attrs::write(store, meta.is_dir(), attrs.0))
            .ok_or(Os2Error::ACCESS_DENIED)
            .and_then(|r| r.map_err(|_| Os2Error::ACCESS_DENIED));
        let last = requested_permissions(meta, attrs).or(unlocked.then_some(was));
        if let Some(perm) = last {
            super::vfs_beneath::chmod(fd, perm.mode()).map_err(|e| Self::map_io_error(&e))?;
        }
        kept
    }

    /// Give `file`, just made as `host` or emptied to be made anew, the
    /// `attributes` its open asked for: read-only, hidden and system, and
    /// archived as every new file.
    fn new_file(&self, host: &Path, file: &File, attributes: FileAttribute) {
        let asked = attributes.0 & (FileAttribute::READONLY.0 | FileAttribute::HIDDEN.0 | FileAttribute::SYSTEM.0);
        let Ok(meta) = file.metadata() else { return };
        if let Err(e) = self.apply_attributes(host, file.as_fd(), &meta, FileAttribute(asked | FileAttribute::ARCHIVE.0)) {
            debug!("{}: attributes {asked:#x} not kept: {e}", host.display());
        }
    }

    /// Remove the extended attributes of `host` (open as `fd`).
    fn forget_eas(&self, host: &Path, fd: BorrowedFd<'_>) {
        if self.xattr_supported.load(Ordering::Relaxed) {
            for ea in Self::xattr_list_eas(fd).unwrap_or_default() { let _ = Self::xattr_remove_ea(fd, &ea.name); }
        }
        let _held = self.sidecar_lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(side) = sidecar_ea_path(host) && self.beneath.symlink_metadata(&side).is_ok() {
            let _ = self.beneath.unlink(&side, false);
        }
    }

    /// A file opened for writing (as `fd`) is archived again (when its
    /// archive attribute was cleared).
    fn mark_archived(&self, host: &Path, fd: BorrowedFd<'_>) {
        self.with_store(host, Some(fd), |store| {
            if let Some(a) = super::file_attrs::read(store)
                && a & FileAttribute::ARCHIVE.0 == 0 {
                let _ = super::file_attrs::write(store, false, a | FileAttribute::ARCHIVE.0);
            }
        });
    }

    /// The sidecar files of `host` (its EAs and its attributes).
    fn sidecars(host: &Path) -> [Option<PathBuf>; 2] {
        [sidecar_ea_path(host), super::file_attrs::sidecar_path(host)]
    }

    /// The sidecars `host` may have: both without extended attributes;
    /// with them only the EA sidecar, which holds EAs past the host's
    /// limit for one xattr (round eight R2).
    fn live_sidecars(&self, host: &Path) -> [Option<PathBuf>; 2] {
        let [ea, attrs] = Self::sidecars(host);
        if self.xattr_supported.load(Ordering::Relaxed) { [ea, None] } else { [ea, attrs] }
    }

    /// Move `old`'s sidecars to `new` (a rename), when they are files; a
    /// sidecar `new` had of a file the rename replaced goes (code review of
    /// round eight: the new file would show the old one's EAs).
    fn move_sidecars(&self, old: &Path, new: &Path) {
        let _held = self.sidecar_lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        for (from, to) in self.live_sidecars(old).into_iter().zip(self.live_sidecars(new)) {
            let (Some(from), Some(to)) = (from, to) else { continue };
            if self.beneath.symlink_metadata(&from).is_ok_and(|m| m.is_file()) {
                if let Some(dir) = to.parent() && self.beneath.ensure_dir(dir, 0o777).is_err() { continue; }
                let _ = self.beneath.rename(&from, &to);
            } else if self.beneath.symlink_metadata(&to).is_ok_and(|m| m.is_file()) {
                let _ = self.beneath.unlink(&to, false);
            }
        }
    }

    /// Remove `host`'s sidecars (a delete).
    fn remove_sidecars(&self, host: &Path) {
        let _held = self.sidecar_lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        for side in self.live_sidecars(host).into_iter().flatten() {
            if self.beneath.symlink_metadata(&side).is_ok() { let _ = self.beneath.unlink(&side, false); }
        }
    }

    /// Replace EA `name` in `host`'s sidecar with `ea` (`None`: remove it).
    fn sidecar_put(&self, host: &Path, ea: Option<&EaEntry>, name: &str) -> VfsResult<()> {
        let _held = self.sidecar_lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut eas = sidecar_read_eas(&self.beneath, host)?;
        eas.retain(|e| e.name != name);
        eas.extend(ea.cloned());
        sidecar_write_eas(&self.beneath, host, &eas)
    }

    /// Convert a std::io::Error to an Os2Error.
    pub(super) fn map_io_error(e: &std::io::Error) -> Os2Error {
        use std::io::ErrorKind;
        match e.kind() {
            ErrorKind::NotFound => Os2Error::FILE_NOT_FOUND,
            ErrorKind::PermissionDenied => Os2Error::ACCESS_DENIED,
            ErrorKind::AlreadyExists => Os2Error::FILE_EXISTS,
            // "It must be empty": DosDeleteDir has no error of its own for it.
            ErrorKind::DirectoryNotEmpty => Os2Error::ACCESS_DENIED,
            _ => {
                // Check for disk full via raw OS error
                if let Some(os_err) = e.raw_os_error() {
                    if matches!(os_err, libc::ENOSPC | libc::EDQUOT | libc::EFBIG) { return Os2Error::DISK_FULL; }
                    if matches!(os_err, libc::EMFILE | libc::ENFILE) { return Os2Error::TOO_MANY_OPEN_FILES; }
                    if os_err == libc::ENOMEM { return Os2Error::NOT_ENOUGH_MEMORY; }
                    if os_err == libc::EINTR { return Os2Error::INTERRUPT; }
                    if os_err == libc::ENAMETOOLONG { return Os2Error::FILENAME_EXCED_RANGE; }
                }
                Os2Error::ACCESS_DENIED
            }
        }
    }

    // ── Extended Attribute helpers (xattr-based) ──

    /// The xattr namespace prefix for OS/2 extended attributes.
    /// Each EA is stored as `user.os2.ea.{NAME}` with value = `[flags_u8][data...]`.
    const EA_XATTR_PREFIX: &'static str = "user.os2.ea.";

    /// The extended attribute name that holds OS/2 EA `ea_name`.
    fn ea_xattr_name(ea_name: &str) -> VfsResult<CString> {
        CString::new(format!("{}{}", Self::EA_XATTR_PREFIX, ea_name)).map_err(|_| Os2Error::INVALID_PARAMETER)
    }

    /// Get a single extended attribute of the file open as `fd` via xattr
    /// (through its descriptor, never by name: code review 2026-12-08).
    fn xattr_get_ea(fd: BorrowedFd<'_>, ea_name: &str) -> VfsResult<EaEntry> {
        let c_xattr = Self::ea_xattr_name(ea_name)?;

        // First call: get size
        let size = match super::vfs_beneath::get_xattr(fd, &c_xattr, None) {
            Ok(n) => n,
            Err(e) => {
                let errno = e.raw_os_error().unwrap_or(0);
                return if errno == libc::ENODATA || errno == libc::ENOTSUP {
                    Err(Os2Error::EA_NOT_FOUND)
                } else {
                    Err(Os2Error::ACCESS_DENIED)
                };
            }
        };
        if size == 0 {
            return Ok(EaEntry { name: ea_name.to_string(), value: Vec::new(), flags: 0 });
        }

        // Second call: get data
        let mut buf = vec![0u8; size];
        let got = super::vfs_beneath::get_xattr(fd, &c_xattr, Some(&mut buf)).map_err(|_| Os2Error::ACCESS_DENIED)?;
        buf.truncate(got);

        // First byte is flags, rest is value
        let flags = if !buf.is_empty() { buf[0] } else { 0 };
        let value = if buf.len() > 1 { buf[1..].to_vec() } else { Vec::new() };

        Ok(EaEntry { name: ea_name.to_string(), value, flags })
    }

    /// Set a single extended attribute of the file open as `fd` via xattr.
    fn xattr_set_ea(fd: BorrowedFd<'_>, ea: &EaEntry) -> VfsResult<()> {
        let c_xattr = Self::ea_xattr_name(&ea.name)?;

        // Encode: [flags_u8][value_bytes...]
        let mut data = Vec::with_capacity(1 + ea.value.len());
        data.push(ea.flags);
        data.extend_from_slice(&ea.value);

        if let Err(e) = super::vfs_beneath::set_xattr(fd, &c_xattr, &data) {
            let errno = e.raw_os_error().unwrap_or(0);
            return if errno == libc::ENOTSUP {
                debug!("xattr not supported, EA '{}' not stored", ea.name);
                Err(Os2Error::ACCESS_DENIED)
            } else if errno == libc::ENOSPC || errno == libc::E2BIG {
                Err(Os2Error::DISK_FULL)
            } else {
                Err(Os2Error::ACCESS_DENIED)
            };
        }
        Ok(())
    }

    /// Remove a single extended attribute of the file open as `fd`.
    fn xattr_remove_ea(fd: BorrowedFd<'_>, ea_name: &str) -> VfsResult<()> {
        let c_xattr = Self::ea_xattr_name(ea_name)?;
        match super::vfs_beneath::remove_xattr(fd, &c_xattr) {
            Err(e) if e.raw_os_error() != Some(libc::ENODATA) => Err(Os2Error::ACCESS_DENIED),
            _ => Ok(()),
        }
    }

    /// List all OS/2 extended attributes of the file open as `fd`.
    fn xattr_list_eas(fd: BorrowedFd<'_>) -> VfsResult<Vec<EaEntry>> {
        // First call: get buffer size
        let size = match super::vfs_beneath::list_xattr(fd, None) {
            Ok(n) => n,
            Err(e) if e.raw_os_error() == Some(libc::ENOTSUP) => return Ok(Vec::new()),
            Err(_) => return Err(Os2Error::ACCESS_DENIED),
        };
        if size == 0 {
            return Ok(Vec::new());
        }

        // Second call: get names (null-separated list)
        let mut buf = vec![0u8; size];
        let got = super::vfs_beneath::list_xattr(fd, Some(&mut buf)).map_err(|_| Os2Error::ACCESS_DENIED)?;
        buf.truncate(got);

        // Parse null-separated xattr names, filter for our prefix
        let prefix = Self::EA_XATTR_PREFIX;
        let mut eas = Vec::new();
        for name_bytes in buf.split(|&b| b == 0) {
            if name_bytes.is_empty() { continue; }
            let name = match std::str::from_utf8(name_bytes) {
                Ok(s) => s,
                Err(_) => continue,
            };
            if let Some(ea_name) = name.strip_prefix(prefix)
                && !ea_name.is_empty()
                && let Ok(ea) = Self::xattr_get_ea(fd, ea_name) {
                    eas.push(ea);
            }
        }

        Ok(eas)
    }

    /// `host` opened beneath the root with `O_PATH`, for a status read or
    /// changed through it.
    /// The checked path `path` opened for `DosOpen`, and whether it is a
    /// stream (a FIFO or a character device). A regular file gets the
    /// marks of its use before anything in it changes: only then is one
    /// that is replaced emptied.
    fn open_at_host(&self, path: &Path, mode: OpenMode, sharing: SharingMode, action: OpenAction) -> VfsResult<(File, bool)> {
        use std::os::unix::fs::FileTypeExt;
        let found = (action != OpenAction::Created).then(|| self.node(path).ok())
            .flatten().and_then(|fd| File::from(fd).metadata().ok()).map(|m| m.file_type());
        if found.is_some_and(|t| t.is_dir()) { return Err(Os2Error::ACCESS_DENIED); }
        let stream = found.is_some_and(|t| t.is_fifo() || t.is_char_device());
        // Creating or emptying needs write access on Linux; the marks need a
        // descriptor that reads.
        let access = match mode {
            OpenMode::ReadOnly if action == OpenAction::Existed => libc::O_RDONLY,
            OpenMode::WriteOnly if stream => libc::O_WRONLY,
            _ => libc::O_RDWR,
        };
        // A FIFO opens without waiting for the other end (ADR-0035
        // addendum): `DosOpen` waits for a reader in steps, and reads and
        // writes wait in steps too; a blocking open could not be ended.
        // Replacing one opens it too (code review 2026-12-11: it opened
        // blocking, waiting for a reader under the drive manager's lock).
        let fifo = found.is_some_and(|t| t.is_fifo());
        let mut flags = if fifo { libc::O_NONBLOCK } else { 0 };
        match action {
            OpenAction::Existed => {}
            OpenAction::Replaced => flags |= libc::O_CREAT,
            // Really made here: another program may have made it since the
            // look, and it is its file then.
            OpenAction::Created => flags |= libc::O_CREAT | libc::O_EXCL,
        }
        let file = match self.beneath.open_file(path, access | flags, 0o666) {
            // A file its owner may only write.
            Err(e) if mode == OpenMode::WriteOnly && e.kind() == std::io::ErrorKind::PermissionDenied =>
                self.beneath.open_file(path, libc::O_WRONLY | flags, 0o666),
            other => other,
        }.map_err(|e| {
            // A write-only FIFO without a reader yet: DosOpen tries again.
            if fifo && e.raw_os_error() == Some(libc::ENXIO) { return Os2Error::PIPE_NOT_CONNECTED; }
            Self::map_io_error(&e)
        })?;
        if stream { return Ok((file, true)); }
        if file_sharing::claim(&file, mode, sharing) == Err(file_sharing::Refused::Violation) {
            return Err(Os2Error::SHARING_VIOLATION);
        }
        if action == OpenAction::Replaced { Self::empty(&file)?; }
        Ok((file, false))
    }

    /// Take the content of `file` away, unless another program has locked
    /// some of it.
    fn empty(file: &File) -> VfsResult<()> {
        if !file_sharing::range_is_free(file, 0, u64::MAX, true) { return Err(Os2Error::LOCK_VIOLATION); }
        file.set_len(0).map_err(|e| Self::map_io_error(&e))
    }

    /// `path` opened for writing by Warpine's own code (CMD's redirections
    /// and joining `COPY`), with a writer's marks for as long as the file is
    /// open, and emptied unless `append`.
    fn open_to_write(&self, path: &Path, append: bool) -> VfsResult<File> {
        let flags = libc::O_CREAT | libc::O_NONBLOCK;
        // The marks need a descriptor that reads.
        let file = match self.beneath.open_file(path, libc::O_RDWR | flags, 0o666) {
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => self.beneath.open_file(path, libc::O_WRONLY | flags, 0o666),
            other => other,
        }.map_err(|e| Self::map_io_error(&e))?;
        if !file.metadata().is_ok_and(|m| m.is_file()) { return Err(Os2Error::ACCESS_DENIED); }
        if file_sharing::claim(&file, OpenMode::WriteOnly, SharingMode::DenyNone) == Err(file_sharing::Refused::Violation) {
            return Err(Os2Error::SHARING_VIOLATION);
        }
        if !append { Self::empty(&file)?; }
        Ok(file)
    }

    /// A second look at `host`'s file, for the marks others set on it;
    /// `None` when it cannot be opened, or is no regular file.
    fn probe(&self, host: &Path) -> Option<File> {
        let path = self.sandboxed_path(host).ok()?;
        if !self.beneath.metadata(&path).ok()?.is_file() { return None; }
        [libc::O_RDONLY, libc::O_WRONLY].into_iter()
            .find_map(|access| self.beneath.open_file(&path, access | libc::O_NONBLOCK, 0).ok())
    }

    fn node(&self, host: &Path) -> VfsResult<OwnedFd> {
        self.beneath.node(host).map_err(|e| Self::map_io_error(&e))
    }
}

impl HostDirBackend {
    /// [`VfsBackend::open`] by one look at what is there. `FILE_EXISTS`:
    /// the file to make has been made by another program since.
    fn open_as_found(
        &self,
        path: &str,
        mode: OpenMode,
        sharing: SharingMode,
        flags: OpenFlags,
        attributes: FileAttribute,
    ) -> VfsResult<(VfsFileHandle, OpenAction)> {
        // Try case-insensitive resolution of existing file
        let existing = self.resolve_ci(path)?;
        let (host_path, action) = match (&existing, flags.exist_action, flags.new_action) {
            // File exists
            (Some(p), ExistAction::Open, _) => {
                self.enforce_sandbox(p)?;
                (p.clone(), OpenAction::Existed)
            }
            (Some(p), ExistAction::Replace, _) => {
                self.enforce_sandbox(p)?;
                (p.clone(), OpenAction::Replaced)
            }
            // Checked first: "exists" must not answer for a path outside
            // the drive (code review 2026-12-03: an existence oracle).
            (Some(p), ExistAction::Fail, _) => {
                self.enforce_sandbox(p)?;
                return Err(Os2Error::OPEN_FAILED);
            }
            // File does not exist
            (None, _, NewAction::Create) => {
                let p = self.resolve_for_create(path)?;
                (p, OpenAction::Created)
            }
            (None, _, NewAction::Fail) => {
                // Its folder may be what is missing.
                return Err(self.resolve_for_create(path).err().unwrap_or(Os2Error::FILE_NOT_FOUND));
            }
        };

        // The checked canonical path, opened below beneath the drive's root
        // with its last part not followed if it is a link: a link swapped
        // in after the check cannot lead outside the drive (code review
        // 2026-12-03; vfs_beneath.rs). A link the check already followed
        // is opened at its target. A path the check refuses is refused
        // (code review 2026-12-08: the refusal was dropped, and the
        // unchecked path opened).
        let open_path = self.sandboxed_path(&host_path)?;

        // Its uses within this process, then below the computer's.
        let handle_id = self.alloc_id();
        self.sharing.lock().unwrap().check_and_add(&host_path, handle_id, mode, sharing)?;
        let opened = self.open_at_host(&open_path, mode, sharing, action);
        let (file, stream) = opened.inspect_err(|_| self.sharing.lock().unwrap().remove(&host_path, handle_id))?;

        // Invalidate cache if we created or replaced a file
        if (action == OpenAction::Created || action == OpenAction::Replaced)
            && let Some(parent) = host_path.parent() {
                self.dir_cache.invalidate(parent);
        }
        match action {
            _ if stream => {}
            // Writing archives the file again (its attribute was kept cleared).
            OpenAction::Existed => if mode != OpenMode::ReadOnly { self.mark_archived(&host_path, file.as_fd()) },
            OpenAction::Created => self.new_file(&host_path, &file, attributes),
            OpenAction::Replaced => {
                self.forget_eas(&host_path, file.as_fd());
                self.new_file(&host_path, &file, attributes);
            }
        }
        self.files.lock().unwrap().insert(handle_id, Arc::new(OpenFileState { file, host_path, mode, stream, locks: Mutex::default(), own_ranges: None, given: AtomicBool::new(false) }));
        Ok((VfsFileHandle(handle_id), action))
    }

    /// [`VfsBackend::rename`]; unless `replace`, a target that is there is
    /// `FILE_EXISTS`.
    fn rename_as(&self, old_path: &str, new_path: &str, replace: bool) -> VfsResult<()> {
        let old_host = self.resolve_existing(old_path)?;
        // An existing target is replaced (the profiles' atomic save;
        // DosMove refuses it first, `DriveManager::rename_file`); the same
        // entry under another case is a rename that takes the caller's
        // spelling of the name (the Reference: DosMove "can be used to
        // change the case of a file").
        let same = match self.resolve_existing(new_path) {
            Ok(existing) => existing == old_host,
            Err(Os2Error::TOO_MANY_OPEN_FILES) => return Err(Os2Error::TOO_MANY_OPEN_FILES),
            Err(_) => false,
        };
        let new_host = match new_path.rsplit('/').next().filter(|n| same && !n.is_empty() && *n != "." && *n != "..") {
            // Its stand-in is no other name.
            Some(name) if old_host.file_name().is_some_and(|raw| names::stands_for(name, raw)) => return Ok(()),
            Some(name) => old_host.with_file_name(names::new_name(name)?),
            None => self.resolve_for_create(new_path)?,
        };
        self.enforce_sandbox(&new_host)?;
        let renamed = if replace || same { self.beneath.rename(&old_host, &new_host) } else { self.beneath.rename_new(&old_host, &new_host) };
        renamed.map_err(|e| Self::map_io_error(&e))?;
        // EAs and attributes go with it (extended attributes do anyway).
        self.move_sidecars(&old_host, &new_host);
        if let Some(p) = old_host.parent() { self.dir_cache.invalidate(p); }
        if let Some(p) = new_host.parent() { self.dir_cache.invalidate(p); }
        Ok(())
    }
}

/// Looks at a file to make that others make and delete meanwhile.
const OPEN_TRIES: u32 = 8;

impl VfsBackend for HostDirBackend {
    fn open(&self, path: &str, mode: OpenMode, sharing: SharingMode, flags: OpenFlags, attributes: FileAttribute)
        -> VfsResult<(VfsFileHandle, OpenAction)> {
        for _ in 0..OPEN_TRIES {
            match self.open_as_found(path, mode, sharing, flags, attributes) {
                Err(e) if e == Os2Error::FILE_EXISTS => {}
                done => return done,
            }
        }
        Err(Os2Error::ACCESS_DENIED)
    }

    fn close(&self, handle: VfsFileHandle) -> VfsResult<()> {
        let entry = self.files.lock().unwrap().remove(&handle.0)
            .ok_or(Os2Error::INVALID_HANDLE)?;
        self.sharing.lock().unwrap().remove(&entry.host_path, handle.0);
        if entry.stream { return Ok(()); }
        if entry.given.load(Ordering::Relaxed) {
            // The file stays open elsewhere, with its marks; the ranges were
            // this handle's.
            for held in entry.held().drain(..) { let _ = file_sharing::unlock_range(entry.ranges(), held.range.offset, held.range.length); }
        } else {
            file_sharing::release(&entry.file);
            if let Some(ranges) = &entry.own_ranges { file_sharing::release(ranges); }
        }
        Ok(())
    }

    // The I/O below runs on the open file's `Arc`, after the map's lock
    // (ADR-0168): `&File` reads, writes and seeks; the host file's one
    // position is the handle's, shared by the process's threads as OS/2's.
    fn read(&self, handle: VfsFileHandle, buf: &mut [u8]) -> VfsResult<usize> {
        let entry = self.open_file(handle)?;
        entry.may(false)?;
        if buf.is_empty() { return Ok(0); }
        if !entry.stream { entry.need_free(entry.position()?, buf.len() as u64, false)?; }
        (&entry.file).read(buf).map_err(|e| Self::map_io_error(&e))
    }

    fn read_at(&self, handle: VfsFileHandle, offset: u64, buf: &mut [u8]) -> VfsResult<usize> {
        let entry = self.open_file(handle)?;
        entry.may(false)?;
        entry.need_free(offset, buf.len() as u64, false)?;
        std::os::unix::fs::FileExt::read_at(&entry.file, buf, offset).map_err(|e| Self::map_io_error(&e))
    }

    fn write(&self, handle: VfsFileHandle, buf: &[u8]) -> VfsResult<usize> {
        let entry = self.open_file(handle)?;
        entry.may(true)?;
        if buf.is_empty() { return Ok(0); }
        if entry.stream { return (&entry.file).write(buf).map_err(|e| Self::map_io_error(&e)); }
        let at = entry.position()?;
        entry.need_free(at, buf.len() as u64, true)?;
        entry.write_whole(at, buf, |rest, _| (&entry.file).write(rest))
            .inspect_err(|_| { let _ = (&entry.file).seek(SeekFrom::Start(at)); })
    }

    fn write_at(&self, handle: VfsFileHandle, offset: u64, buf: &[u8]) -> VfsResult<usize> {
        let entry = self.open_file(handle)?;
        entry.may(true)?;
        entry.need_free(offset, buf.len() as u64, true)?;
        entry.write_whole(offset, buf, |rest, at| std::os::unix::fs::FileExt::write_at(&entry.file, rest, at))
    }

    fn seek(&self, handle: VfsFileHandle, offset: i64, mode: SeekMode) -> VfsResult<u64> {
        let entry = self.open_file(handle)?;
        if entry.stream { return Err(Os2Error::SEEK_ON_DEVICE); }
        let seek_from = match mode {
            SeekMode::Begin => SeekFrom::Start(offset as u64),
            SeekMode::Current => SeekFrom::Current(offset),
            SeekMode::End => SeekFrom::End(offset),
        };
        // Before the file's start, or past the largest position there is.
        (&entry.file).seek(seek_from).map_err(|e| match e.raw_os_error() {
            Some(libc::EINVAL | libc::EOVERFLOW) => Os2Error::NEGATIVE_SEEK,
            _ => Self::map_io_error(&e),
        })
    }

    fn set_file_size(&self, handle: VfsFileHandle, size: u64) -> VfsResult<()> {
        let entry = self.open_file(handle)?;
        entry.may(true)?;
        let old = entry.file.metadata().map_err(|e| Self::map_io_error(&e))?.len();
        // The bytes cut off, or added, must not be locked.
        entry.need_free(old.min(size), old.abs_diff(size), true)?;
        // The host makes a hole that a later write may not fill: more than
        // is free now is refused here.
        if size > old && let Ok(disk) = super::vfs_beneath::statvfs(entry.file.as_fd())
            && size - old > disk.f_bavail.saturating_mul(disk.f_frsize) {
            return Err(Os2Error::DISK_FULL);
        }
        entry.file.set_len(size).map_err(|e| Self::map_io_error(&e))
    }

    fn flush(&self, handle: VfsFileHandle) -> VfsResult<()> {
        let entry = self.open_file(handle)?;
        if entry.stream { return Ok(()); }
        match entry.file.sync_all() {
            // The host's file system keeps nothing back.
            Err(e) if e.raw_os_error() == Some(libc::EINVAL) => Ok(()),
            done => done.map_err(|e| Self::map_io_error(&e)),
        }
    }

    fn clone_host_file(&self, handle: VfsFileHandle) -> Option<File> {
        let entry = self.open_file(handle).ok()?;
        entry.given.store(true, Ordering::Relaxed);
        entry.file.try_clone().ok()
    }

    fn adopt_host_file(&self, path: &str, file: File, mode: OpenMode, sharing: SharingMode) -> VfsResult<VfsFileHandle> {
        // Only a regular file: a portal passes nothing else.
        if !file.metadata().is_ok_and(|m| m.is_file()) { return Err(Os2Error::ACCESS_DENIED); }
        // Its name on the drive, for the sharing table and the handle; the
        // file itself came open.
        let host_path = self.root.join(path.trim_matches('/'));
        let handle_id = self.alloc_id();
        self.sharing.lock().unwrap().check_and_add(&host_path, handle_id, mode, sharing)?;
        if file_sharing::claim(&file, mode, sharing) == Err(file_sharing::Refused::Violation) {
            self.sharing.lock().unwrap().remove(&host_path, handle_id);
            return Err(Os2Error::SHARING_VIOLATION);
        }
        let own_ranges = opened_again(&file, mode);
        self.files.lock().unwrap().insert(handle_id, Arc::new(OpenFileState { file, host_path, mode, stream: false, locks: Mutex::default(), own_ranges, given: AtomicBool::new(false) }));
        Ok(VfsFileHandle(handle_id))
    }

    fn inherit_host_file(&self, path: &str, file: File, mode: OpenMode, sharing: SharingMode) -> VfsResult<VfsFileHandle> {
        use std::os::unix::fs::FileTypeExt;
        let kind = file.metadata().map_err(|e| Self::map_io_error(&e))?.file_type();
        let stream = kind.is_fifo() || kind.is_char_device();
        if !stream && !kind.is_file() { return Err(Os2Error::ACCESS_DENIED); }
        // Its name may be gone, or out of this process's reach: it only
        // stands for the file in the tables.
        let host_path = self.resolve_existing(path).unwrap_or_else(|_| self.root.join(path.trim_matches('/')));
        let handle_id = self.alloc_id();
        self.sharing.lock().unwrap().check_and_add(&host_path, handle_id, mode, sharing)?;
        let own_ranges = if stream { None } else { opened_again(&file, mode) };
        self.files.lock().unwrap().insert(handle_id, Arc::new(OpenFileState { file, host_path, mode, stream, locks: Mutex::default(), own_ranges, given: AtomicBool::new(true) }));
        Ok(VfsFileHandle(handle_id))
    }

    fn open_host_file(&self, rel: &str, how: super::vfs::HostOpen) -> VfsResult<File> {
        let (host, append) = match how {
            super::vfs::HostOpen::Read => (self.resolve_existing(rel)?, None),
            super::vfs::HostOpen::Write { append } => (self.resolve_ci(rel)?.map_or_else(|| self.resolve_for_create(rel), Ok)?, Some(append)),
        };
        self.enforce_sandbox(&host)?;
        let open_path = self.sandboxed_path(&host)?;
        // Without waiting, and only a regular file (code review
        // 2026-12-11): a FIFO or a device there opened blocking held the
        // caller, under the drive manager's lock, for good; its callers
        // (programs, CMD's TYPE, COPY and redirections) want files.
        let file = match append {
            None => self.beneath.open_file(&open_path, libc::O_RDONLY | libc::O_NONBLOCK, 0).map_err(|e| Self::map_io_error(&e))?,
            Some(append) => self.open_to_write(&open_path, append)?,
        };
        if !file.metadata().is_ok_and(|m| m.file_type().is_file()) {
            return Err(Os2Error::ACCESS_DENIED);
        }
        use std::os::fd::AsRawFd;
        // SAFETY: F_SETFL on the descriptor just opened, owned here.
        unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETFL, if append == Some(true) { libc::O_APPEND } else { 0 }) };
        if append.is_some() && let Some(parent) = host.parent() {
            self.dir_cache.invalidate(parent);
        }
        Ok(file)
    }

    fn show_names_in(&self, codepage: &Arc<AtomicU32>) { let _ = self.codepage.set(Arc::clone(codepage)); }

    fn data_file(&self, handle: VfsFileHandle) -> Option<File> {
        self.open_file(handle).ok()?.file.try_clone().ok()
    }

    fn stream_file(&self, handle: VfsFileHandle) -> Option<File> {
        let entry = self.open_file(handle).ok()?;
        if entry.stream { entry.file.try_clone().ok() } else { None }
    }

    fn find_first(
        &self,
        pattern: &str,
        attr_filter: FileAttribute,
    ) -> VfsResult<(VfsFindHandle, DirEntry)> {
        // Split pattern into directory and filename pattern
        let (dir_part, file_pattern) = match pattern.rfind('/') {
            Some(pos) => (&pattern[..pos], &pattern[pos + 1..]),
            None => ("", pattern),
        };

        let dir_path = if dir_part.is_empty() {
            self.root.clone()
        } else {
            self.resolve_ci(dir_part)?
                .ok_or(Os2Error::PATH_NOT_FOUND)?
        };
        let canon_dir = self.sandboxed_path(&dir_path)?;
        self.need_dir(&canon_dir)?;

        // Collect all matching entries (wildcard + attribute filter), the
        // folder read beneath the drive's root (vfs_beneath.rs).
        let listed = self.beneath.read_dir(&canon_dir).map_err(|e| Self::map_io_error(&e))?;
        let mut entries = Vec::new();
        let codepage = self.codepage.get().map_or(super::codepage::CP_UTF8, |cp| cp.load(Ordering::Relaxed));

        for (name, meta) in listed {
            // The sidecar folder is never listed.
            if name.eq_ignore_ascii_case(super::file_attrs::SIDECAR_DIR) { continue; }
            let shown = names::shown(&name, codepage);
            if wildcard_match(file_pattern, &shown) {
                let status = self.status_at(&dir_path.join(&name), None, &meta);
                if attributes_match(status.attributes, attr_filter) {
                    entries.push(DirEntry { name: shown.into_owned(), status });
                }
            }
        }

        // Also check for "." and ".." if pattern matches
        // "." and ".." are directories, so they require DIRECTORY in the attr filter
        // A drive's root has no "." or ".." entries, as on OS/2 (code
        // review 2026-12-03: ".." there read the host directory above).
        let at_root = dir_path == self.root;
        if !at_root && wildcard_match(file_pattern, ".") && attr_filter.contains(FileAttribute::DIRECTORY)
            && let Ok(meta) = self.beneath.metadata(&dir_path) {
                entries.insert(0, DirEntry {
                    name: ".".to_string(),
                    status: self.status_at(&dir_path, None, &meta),
                });
        }
        if !at_root && wildcard_match(file_pattern, "..") && attr_filter.contains(FileAttribute::DIRECTORY) {
            let parent = dir_path.parent().unwrap_or(&dir_path);
            if let Ok(meta) = self.beneath.metadata(parent) {
                let insert_pos = if entries.first().is_some_and(|e| e.name == ".") { 1 } else { 0 };
                entries.insert(insert_pos, DirEntry {
                    name: "..".to_string(),
                    status: self.status_at(parent, None, &meta),
                });
            }
        }

        if entries.is_empty() {
            return Err(Os2Error::NO_MORE_FILES);
        }

        let first = entries[0].clone();
        let handle_id = self.alloc_id();
        self.finds.lock().unwrap().insert(handle_id, FindState {
            entries,
            position: 1, // first entry already returned
        });

        Ok((VfsFindHandle(handle_id), first))
    }

    fn find_next(&self, handle: VfsFindHandle) -> VfsResult<DirEntry> {
        let mut finds = self.finds.lock().unwrap();
        let state = finds.get_mut(&handle.0).ok_or(Os2Error::INVALID_HANDLE)?;

        if state.position >= state.entries.len() {
            return Err(Os2Error::NO_MORE_FILES);
        }

        let entry = state.entries[state.position].clone();
        state.position += 1;
        Ok(entry)
    }

    fn find_unread(&self, handle: VfsFindHandle, count: usize) -> VfsResult<()> {
        let mut finds = self.finds.lock().unwrap();
        let state = finds.get_mut(&handle.0).ok_or(Os2Error::INVALID_HANDLE)?;
        state.position = state.position.saturating_sub(count);
        Ok(())
    }

    fn find_close(&self, handle: VfsFindHandle) -> VfsResult<()> {
        self.finds.lock().unwrap().remove(&handle.0)
            .ok_or(Os2Error::INVALID_HANDLE)?;
        Ok(())
    }

    fn create_dir(&self, path: &str) -> VfsResult<()> {
        let host_path = self.resolve_for_create(path)?;
        // "Access denied" for a name that is there already.
        let result = self.beneath.mkdir(&host_path, 0o777).map_err(|e| match Self::map_io_error(&e) {
            Os2Error::FILE_EXISTS => Os2Error::ACCESS_DENIED,
            other => other,
        });
        if result.is_ok()
            && let Some(parent) = host_path.parent() { self.dir_cache.invalidate(parent); }
        result
    }

    fn delete_dir(&self, path: &str) -> VfsResult<()> {
        let host_path = self.resolve_existing(path)?;
        // A folder holding only the sidecar folder is empty to OS/2: the
        // sidecars go first (only files, which are Warpine's).
        let side = host_path.join(super::file_attrs::SIDECAR_DIR);
        // Every name counts, also one that is not UTF-8 (code review
        // 2026-12-08: such a folder looked empty, and lost its EAs).
        let canon = self.sandboxed_path(&host_path)?;
        let only_sidecars = self.beneath.names(&canon).is_ok_and(|d| {
            d.iter().all(|n| n.eq_ignore_ascii_case(super::file_attrs::SIDECAR_DIR))
        });
        if only_sidecars && self.beneath.symlink_metadata(&side).is_ok_and(|m| m.is_dir()) {
            for (name, meta) in self.beneath.read_dir(&canon.join(super::file_attrs::SIDECAR_DIR)).into_iter().flatten() {
                if meta.is_file() { let _ = self.beneath.unlink(&side.join(name), false); }
            }
            let _ = self.beneath.unlink(&side, true);
        }
        let result = self.beneath.unlink(&host_path, true).map_err(|e| Self::map_io_error(&e));
        if result.is_ok() {
            self.remove_sidecars(&host_path);
            if let Some(parent) = host_path.parent() { self.dir_cache.invalidate(parent); }
        }
        result
    }

    /// Delete a file. A read-only file is refused with
    /// `ERROR_ACCESS_DENIED`, as on OS/2 (the host would unlink it, since
    /// only the directory's permissions count there).
    fn delete(&self, path: &str) -> VfsResult<()> {
        let host_path = self.resolve_existing(path)?;
        if self.beneath.symlink_metadata(&host_path).is_ok_and(|m| m.is_file() && m.permissions().readonly()) {
            return Err(Os2Error::ACCESS_DENIED);
        }
        let result = self.beneath.unlink(&host_path, false).map_err(|e| Self::map_io_error(&e));
        if result.is_ok() {
            self.remove_sidecars(&host_path);
            if let Some(parent) = host_path.parent() { self.dir_cache.invalidate(parent); }
        }
        result
    }

    fn rename(&self, old_path: &str, new_path: &str) -> VfsResult<()> { self.rename_as(old_path, new_path, true) }

    fn rename_new(&self, old_path: &str, new_path: &str) -> VfsResult<()> { self.rename_as(old_path, new_path, false) }

    fn query_path_info(&self, path: &str, _level: u32) -> VfsResult<FileStatus> {
        let host_path = self.resolve_existing(path)?;
        let node = self.node(&host_path)?;
        let meta = File::from(node.try_clone().map_err(|e| Self::map_io_error(&e))?).metadata()
            .map_err(|e| Self::map_io_error(&e))?;
        Ok(self.status_at(&host_path, Some(node.as_fd()), &meta))
    }

    fn query_file_info(&self, handle: VfsFileHandle, _level: u32) -> VfsResult<FileStatus> {
        let entry = self.open_file(handle)?;
        let meta = entry.file.metadata().map_err(|e| Self::map_io_error(&e))?;
        Ok(self.status_at(&entry.host_path, Some(entry.file.as_fd()), &meta))
    }

    /// Set the access and write times of an open file (`FIL_STANDARD`;
    /// the attributes and the creation time are not set).
    fn set_file_info(
        &self,
        handle: VfsFileHandle,
        _level: u32,
        info: &FileStatus,
    ) -> VfsResult<()> {
        let entry = self.open_file(handle)?;
        if let Some((accessed, modified)) = requested_file_times(info) {
            super::vfs_beneath::set_times(entry.file.as_fd(), accessed, modified).map_err(|e| Self::map_io_error(&e))?;
        }
        let meta = entry.file.metadata().map_err(|e| Self::map_io_error(&e))?;
        self.apply_attributes(&entry.host_path, entry.file.as_fd(), &meta, info.attributes)
    }

    /// Set the access and write times and the read-only attribute of a file
    /// or directory by path, as [`set_file_info`](Self::set_file_info) does:
    /// through a descriptor opened beneath the drive's root, never by name
    /// (code review 2026-12-08: a link swapped in reached a host file).
    fn set_path_info(&self, path: &str, _level: u32, info: &FileStatus) -> VfsResult<()> {
        let host_path = self.resolve_existing(path)?;
        let node = self.node(&host_path)?;
        if let Some((accessed, modified)) = requested_file_times(info) {
            super::vfs_beneath::set_times(node.as_fd(), accessed, modified).map_err(|e| Self::map_io_error(&e))?;
        }
        let meta = File::from(node.try_clone().map_err(|e| Self::map_io_error(&e))?).metadata()
            .map_err(|e| Self::map_io_error(&e))?;
        self.apply_attributes(&host_path, node.as_fd(), &meta, info.attributes)
    }

    fn get_ea(&self, path: &str, name: &str) -> VfsResult<EaEntry> {
        let host_path = self.resolve_existing(path)?;
        if self.xattr_supported.load(Ordering::Relaxed) {
            // An EA past the host's limit for one xattr is in the sidecar
            // (round eight R2).
            match Self::xattr_get_ea(self.node(&host_path)?.as_fd(), name) {
                Err(e) if e == Os2Error::EA_NOT_FOUND => sidecar_read_eas(&self.beneath, &host_path)?
                    .into_iter().find(|e| e.name == name).ok_or(Os2Error::EA_NOT_FOUND),
                other => other,
            }
        } else {
            // Sidecar fallback
            let eas = sidecar_read_eas(&self.beneath, &host_path)?;
            eas.into_iter().find(|e| e.name == name).ok_or(Os2Error::EA_NOT_FOUND)
        }
    }

    fn set_ea(&self, path: &str, ea: &EaEntry) -> VfsResult<()> {
        let host_path = self.resolve_existing(path)?;
        if self.xattr_supported.load(Ordering::Relaxed) {
            let node = self.node(&host_path)?;
            let removing = ea.value.is_empty() && ea.flags == 0;
            let result = if removing {
                Self::xattr_remove_ea(node.as_fd(), &ea.name)
            } else {
                match Self::xattr_set_ea(node.as_fd(), ea) {
                    // Past the host's limit for one extended attribute
                    // (ext4: one block, about 4 KB): kept in the sidecar
                    // instead, the xattr of that name removed (round eight
                    // R2; unverified: OS/2's own limit is 64 KB a file).
                    // The sidecar is written first, so a failure there
                    // leaves the old value in place (code review of round
                    // eight).
                    Err(e) if e == Os2Error::DISK_FULL => {
                        self.sidecar_put(&host_path, Some(ea), &ea.name)?;
                        return Self::xattr_remove_ea(node.as_fd(), &ea.name);
                    }
                    other => other,
                }
            };
            // A value kept in the sidecar before goes with this one.
            if result.is_ok() && sidecar_read_eas(&self.beneath, &host_path)?.iter().any(|e| e.name == ea.name) {
                self.sidecar_put(&host_path, None, &ea.name)?;
            }
            result
        } else {
            // Sidecar fallback
            let keep = !ea.value.is_empty() || ea.flags != 0;
            self.sidecar_put(&host_path, keep.then_some(ea), &ea.name)
        }
    }

    fn enum_ea(&self, path: &str) -> VfsResult<Vec<EaEntry>> {
        let host_path = self.resolve_existing(path)?;
        if self.xattr_supported.load(Ordering::Relaxed) {
            // The xattrs, then those past the host's limit (round eight R2).
            let mut eas = Self::xattr_list_eas(self.node(&host_path)?.as_fd())?;
            for side in sidecar_read_eas(&self.beneath, &host_path)? {
                if !eas.iter().any(|e| e.name == side.name) { eas.push(side); }
            }
            Ok(eas)
        } else {
            sidecar_read_eas(&self.beneath, &host_path)
        }
    }

    fn query_fs_info_alloc(&self) -> VfsResult<FsAllocate> {
        let stat = self.beneath.statvfs().map_err(|_| Os2Error::ACCESS_DENIED)?;
        Ok(fs_allocation(stat.f_frsize, stat.f_blocks, stat.f_bavail))
    }

    fn query_fs_info_volume(&self) -> VfsResult<FsVolumeInfo> {
        // Try to read volume label from .vol_label file, beneath the root:
        // a regular file, never through a link, capped.
        let label_path = self.root.join(VOL_LABEL_FILE);
        let label = self.beneath.read_small(&label_path, VOL_LABEL_MAX).ok()
            .and_then(|b| String::from_utf8(b).ok())
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|| self.default_label.clone());

        // Generate a serial number from the root path
        let serial = {
            let path_str = self.root.to_string_lossy();
            let mut hash: u32 = 0;
            for b in path_str.bytes() {
                hash = hash.wrapping_mul(31).wrapping_add(b as u32);
            }
            hash
        };

        Ok(FsVolumeInfo {
            serial_number: serial,
            label,
        })
    }

    fn set_fs_info_volume(&self, label: &str) -> VfsResult<()> {
        // Beneath the root, never through a link (code review 2026-12-08:
        // a link the host put there led the write out of the drive).
        let label_path = self.root.join(VOL_LABEL_FILE);
        self.beneath.write_small(&label_path, label.as_bytes(), VOL_LABEL_MAX).map_err(|e| Self::map_io_error(&e))
    }

    fn fs_name(&self) -> &str {
        "HPFS"
    }

    /// Open-file-description locks (`F_OFD_SETLK`): they belong to the
    /// handle, as OS/2's do, not to the process (code review 2026-12-03:
    /// POSIX locks let two handles of one process overlap, and closing any
    /// handle of the file dropped all of them). A shared lock, or any lock
    /// through a handle opened read-only (which cannot hold a write lock
    /// on Linux; unverified), is a read lock.
    fn set_file_locks(
        &self,
        handle: VfsFileHandle,
        unlock: &[FileLockRange],
        lock: &[FileLockRange],
        shared: bool,
    ) -> VfsResult<()> {
        let entry = self.open_file(handle)?;
        for range in unlock { entry.unlock(*range)?; }
        for range in lock { entry.lock(*range, shared)?; }
        Ok(())
    }

    fn convert_file_lock(&self, handle: VfsFileHandle, range: FileLockRange, shared: bool) -> VfsResult<()> {
        let entry = self.open_file(handle)?;
        let mut held = entry.held();
        let i = held.iter().position(|h| h.range == range).ok_or(Os2Error::LOCK_VIOLATION)?;
        let new = HeldLock { range, shared };
        if !shared && held.iter().enumerate().any(|(j, h)| j != i && h.overlaps(range)) { return Err(Os2Error::LOCK_VIOLATION); }
        entry.take(new)?;
        held[i] = new;
        Ok(())
    }

    fn allows(&self, path: &str, wanted: PathUse) -> bool {
        let host = match self.resolve_existing(path) {
            Ok(host) => host,
            Err(e) => return is_nowhere(e),
        };
        if self.sharing.lock().unwrap().holds(&host) {
            if wanted == PathUse::Remove { return false; }
            if wanted == PathUse::Read && !self.sharing.lock().unwrap().lets_read(&host) { return false; }
            // Its own handle asks what the others are; several cannot tell
            // one another from other programs' (unverified).
            let own: Vec<_> = self.files.lock().unwrap().values().filter(|f| f.host_path == host && !f.stream).cloned().collect();
            return match own.as_slice() { [one] => file_sharing::allows(&one.file, wanted), _ => true };
        }
        self.probe(&host).is_none_or(|f| file_sharing::allows(&f, wanted))
    }

    /// The host file of `rel_path`, inside the drive's directory only (the
    /// same sandbox check as opening it: `..` on a kernel-casefolded
    /// directory or a symbolic link cannot lead outside).
    fn to_host_path(&self, rel_path: &str) -> Option<std::path::PathBuf> {
        self.resolve_existing(rel_path).ok()
    }

    fn to_host_path_for_create(&self, rel_path: &str) -> Option<std::path::PathBuf> {
        self.place_of(rel_path, |name| Ok(names::without_end(name))).ok()
    }

    fn place_on_host(&self, rel_path: &str) -> VfsResult<Option<std::path::PathBuf>> {
        let there = self.resolve_existing(rel_path);
        let place = match there {
            Err(e) if is_nowhere(e) => self.place_of(rel_path, |name| Ok(names::without_end(name))),
            there => there,
        };
        match place {
            Ok(host) => Ok(Some(host)),
            Err(e) if is_nowhere(e) => Ok(None),
            Err(e) => Err(e),
        }
    }
}

/// `file`, which another process has open too, opened once more for this
/// one's range locks. `None` where the host does not let it: the locks are
/// then the other's as well.
fn opened_again(file: &File, mode: OpenMode) -> Option<File> {
    use std::os::fd::AsRawFd;
    File::options().read(true).write(mode != OpenMode::ReadOnly).open(format!("/proc/self/fd/{}", file.as_raw_fd()))
        .inspect_err(|e| log::debug!("an inherited file's locks are its parent's too: {e}")).ok()
}

/// Whether look-up error `e` says that nothing is there, or can be: any
/// other leaves open what is.
fn is_nowhere(e: Os2Error) -> bool {
    [Os2Error::FILE_NOT_FOUND, Os2Error::PATH_NOT_FOUND, Os2Error::INVALID_NAME, Os2Error::FILENAME_EXCED_RANGE].contains(&e)
}

// ── Tests ──

/// `FSALLOCATE`'s counts for a host file system of `blocks` blocks of
/// `frsize` bytes, `available` of them free, in 512-byte sectors. OS/2's
/// counts are 32-bit: a larger file system (more than 2^32 units, 16 TB in
/// 4-KB blocks) gets larger units instead, so units × sectors × bytes still
/// gives its size; the sectors per unit stop at `u32::MAX`, and the counts
/// then at `u32::MAX` (code review 2026-12-05: they were cut to their low
/// 32 bits, giving a small, wrong size).
fn fs_allocation(frsize: u64, blocks: u64, available: u64) -> FsAllocate {
    const SECTOR: u64 = 512;
    let mut per_unit = (frsize / SECTOR).max(1);
    let (mut total, mut free) = (blocks, available.min(blocks));
    while total > u32::MAX as u64 && per_unit <= (u32::MAX as u64) / 2 {
        total = total.div_ceil(2);
        free /= 2;
        per_unit *= 2;
    }
    let cap = |n: u64| n.min(u32::MAX as u64) as u32;
    FsAllocate {
        id_filesystem: 0,
        sectors_per_unit: cap(per_unit),
        total_units: cap(total),
        available_units: cap(free),
        bytes_per_sector: SECTOR as u16,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create_temp_backend() -> (tempfile::TempDir, HostDirBackend) {
        let tmp = tempfile::TempDir::new().unwrap();
        let backend = HostDirBackend::new(tmp.path().to_path_buf()).unwrap();
        (tmp, backend)
    }

    /// A FIFO on a drive never holds the caller (code review 2026-12-11):
    /// `DosOpen` replacing it opens it without waiting for a reader (a
    /// write-only one without a reader is `PIPE_NOT_CONNECTED`, which
    /// `DosOpen` tries again in steps); `open_host_file` refuses it; a copy
    /// to another drive refuses it.
    #[test]
    fn a_fifo_never_blocks_an_open_or_a_copy() {
        let (tmp, b) = create_temp_backend();
        let fifo = std::ffi::CString::new(tmp.path().join("F").as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: mkfifo with a NUL-terminated path owned here.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        let started = std::time::Instant::now();
        let replace = OpenFlags { exist_action: super::super::vfs::ExistAction::Replace, new_action: NewAction::Create };
        assert_eq!(b.open("F", OpenMode::WriteOnly, SharingMode::DenyNone, replace, FileAttribute::NORMAL).err(),
                   Some(Os2Error::PIPE_NOT_CONNECTED));
        assert_eq!(b.open_host_file("F", super::super::vfs::HostOpen::Read).err(), Some(Os2Error::ACCESS_DENIED));
        assert!(b.open_host_file("F", super::super::vfs::HostOpen::Write { append: false }).is_err());
        let (tmp2, other) = create_temp_backend();
        std::fs::write(tmp2.path().join("G"), "g").unwrap();
        assert_eq!(super::super::vfs_copy::copy_in(&b, "F", "G"), Err(Os2Error::ACCESS_DENIED));
        assert_eq!(super::super::vfs_copy::copy_in(&other, "G", "H"), Ok(()));
        assert!(!tmp.path().join("G").exists());
        assert!(started.elapsed() < std::time::Duration::from_secs(2), "nothing waited for the other end");
        // A regular file still opens for writing, not in non-blocking mode.
        fs::write(tmp.path().join("R.TXT"), b"x").unwrap();
        let f = b.open_host_file("R.TXT", super::super::vfs::HostOpen::Write { append: true }).unwrap();
        // SAFETY: F_GETFL only reports the flags of a descriptor owned here.
        let flags = unsafe { libc::fcntl(std::os::fd::AsRawFd::as_raw_fd(&f), libc::F_GETFL) };
        assert_eq!((flags & libc::O_NONBLOCK, flags & libc::O_APPEND), (0, libc::O_APPEND));
    }

    /// to_host_path stays inside the drive: not through `..` (with the
    /// kernel's case folding too) nor through a symbolic link.
    /// FSALLOCATE's counts fit 32 bits: a small disk keeps its blocks as
    /// units; one of more than 2^32 blocks gets larger units, its size in
    /// bytes kept (code review 2026-12-05: the counts were truncated).
    #[test]
    fn fs_allocation_scales_units_to_fit_32_bits() {
        let small = fs_allocation(4096, 1_000_000, 250_000);
        assert_eq!((small.sectors_per_unit, small.total_units, small.available_units), (8, 1_000_000, 250_000));
        let bytes = |a: &FsAllocate, n: u32| n as u64 * a.sectors_per_unit as u64 * a.bytes_per_sector as u64;
        // 20 TB in 4-KB blocks, a quarter free.
        let blocks = 20u64 << 40 >> 12;
        let big = fs_allocation(4096, blocks, blocks / 4);
        assert!(big.total_units as u64 <= u32::MAX as u64 && big.sectors_per_unit > 8);
        assert_eq!(bytes(&big, big.total_units), 20u64 << 40, "the size kept");
        assert_eq!(bytes(&big, big.available_units), 5u64 << 40, "the free space kept");
        // Beyond what any unit size can express: capped, not wrapped.
        let huge = fs_allocation(512, u64::MAX, u64::MAX);
        assert_eq!((huge.sectors_per_unit as u64 * 2 > u32::MAX as u64, huge.total_units), (true, u32::MAX));
        assert_eq!(fs_allocation(0, 10, 20).available_units, 10, "free never above total; a zero block size taken as a sector");
    }

    #[test]
    fn host_paths_stay_inside_the_drive() {
        let outside = tempfile::TempDir::new().unwrap();
        std::fs::write(outside.path().join("secret.dll"), b"x").unwrap();
        let (tmp, backend) = create_temp_backend();
        std::fs::write(tmp.path().join("in.dll"), b"x").unwrap();
        assert!(backend.to_host_path("in.dll").is_some());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(outside.path().join("secret.dll"), tmp.path().join("link.dll")).unwrap();
            assert_eq!(backend.to_host_path("link.dll"), None, "a link out of the drive");
        }
        let up = format!("../{}/secret.dll", outside.path().file_name().unwrap().to_string_lossy());
        assert_eq!(backend.to_host_path(&up), None);
        backend.kernel_casefold.store(true, Ordering::Relaxed);
        assert_eq!(backend.to_host_path(&up), None, "with the kernel's case folding");
        assert!(backend.to_host_path("in.dll").is_some());
    }

    /// With the kernel's case folding a path still resolves to the entry's
    /// own spelling, so one file has one key (code review 2026-12-04).
    #[test]
    fn a_casefolded_drive_keys_files_by_their_own_spelling() {
        let (tmp, backend) = create_temp_backend();
        std::fs::write(tmp.path().join("a.txt"), b"x").unwrap();
        backend.kernel_casefold.store(true, Ordering::Relaxed);
        let upper = backend.to_host_path("A.TXT").expect("found without regard to case");
        assert_eq!(upper, backend.to_host_path("a.txt").unwrap());
        assert!(upper.ends_with("a.txt"), "{}", upper.display());
    }

    // ── Setting file information ──

    fn status(attrs: u32, write: (u16, u16)) -> FileStatus {
        FileStatus {
            creation_date: 0, creation_time: 0, last_access_date: 0, last_access_time: 0,
            last_write_date: write.0, last_write_time: write.1, file_size: 0, file_alloc: 0,
            attributes: FileAttribute(attrs),
        }
    }

    #[test]
    fn read_only_maps_to_the_write_bits() {
        assert_eq!(mode_for_attributes(0o100644, FileAttribute::READONLY), 0o100444);
        assert_eq!(mode_for_attributes(0o100666, FileAttribute(0x21)), 0o100444, "archive ignored");
        assert_eq!(mode_for_attributes(0o100444, FileAttribute::NORMAL), 0o100644);
        assert_eq!(mode_for_attributes(0o100640, FileAttribute(0x06)), 0o100640, "hidden / system ignored");
    }

    #[test]
    fn set_path_info_applies_times_and_read_only() {
        use super::super::clock::{pack_fdate_ftime, LocalTime};
        let (tmp, backend) = create_temp_backend();
        std::fs::write(tmp.path().join("A.TXT"), b"x").unwrap();
        std::fs::create_dir(tmp.path().join("DIR")).unwrap();
        let when = pack_fdate_ftime(&LocalTime::new(2099, 12, 31, 23, 59, 58));
        backend.set_path_info("a.txt", 1, &status(0x01, when)).unwrap();
        let st = backend.query_path_info("A.TXT", 1).unwrap();
        assert_eq!((st.last_write_date, st.last_write_time), when);
        assert_ne!(st.attributes.0 & FileAttribute::READONLY.0, 0, "read-only now");
        assert!(std::fs::OpenOptions::new().write(true).open(tmp.path().join("A.TXT")).is_err());
        // Times 0 / 0 keep the time; no FILE_READONLY makes it writable again.
        backend.set_path_info("a.txt", 1, &status(0x20, (0, 0))).unwrap();
        let st = backend.query_path_info("A.TXT", 1).unwrap();
        assert_eq!(st.attributes.0 & FileAttribute::READONLY.0, 0);
        assert_eq!((st.last_write_date, st.last_write_time), when);
        // A directory keeps its write bits (new files can still be made in it).
        backend.set_path_info("dir", 1, &status(0x11, (0, 0))).unwrap();
        std::fs::write(tmp.path().join("DIR").join("B.TXT"), b"y").unwrap();
        assert_eq!(backend.set_path_info("missing", 1, &status(0, (0, 0))).unwrap_err(), Os2Error::FILE_NOT_FOUND);
        // A read-only file cannot be deleted until the attribute is cleared.
        backend.set_path_info("a.txt", 1, &status(0x01, (0, 0))).unwrap();
        assert_eq!(backend.delete("a.txt").unwrap_err(), Os2Error::ACCESS_DENIED);
        backend.set_path_info("a.txt", 1, &status(0, (0, 0))).unwrap();
        backend.delete("a.txt").unwrap();
    }

    // ── Hidden, system, archive (ADR-0091) ──

    const H: u32 = 0x02;
    const S: u32 = 0x04;
    const A: u32 = 0x20;

    /// The backends to try: extended attributes as detected, and sidecars.
    fn attr_backends() -> Vec<(tempfile::TempDir, HostDirBackend)> {
        let (t1, b1) = create_temp_backend();
        let (t2, b2) = create_temp_backend();
        b2.xattr_supported.store(false, Ordering::Relaxed);
        vec![(t1, b1), (t2, b2)]
    }

    fn open_write(b: &HostDirBackend, path: &str) {
        let flags = OpenFlags::from_raw(0x01); // open if it exists
        let (h, _) = b.open(path, OpenMode::ReadWrite, SharingMode::DenyNone, flags, FileAttribute(0)).unwrap();
        b.close(h).unwrap();
    }

    /// Hidden and system are kept and reported; a cleared archive stays
    /// cleared until the file is written; DosFindFirst's filter sees them.
    #[test]
    fn hidden_system_and_archive_are_kept() {
        for (tmp, b) in attr_backends() {
            std::fs::write(tmp.path().join("F.TXT"), b"x").unwrap();
            std::fs::create_dir(tmp.path().join("D")).unwrap();
            assert_eq!(b.query_path_info("f.txt", 1).unwrap().attributes.0, A, "a file is archived");
            b.set_path_info("f.txt", 1, &status(H | S, (0, 0))).unwrap();
            assert_eq!(b.query_path_info("f.txt", 1).unwrap().attributes.0, H | S);
            // Hidden and system files show only when the filter asks.
            assert_eq!(b.find_first("*.txt", FileAttribute(0)).unwrap_err(), Os2Error::NO_MORE_FILES);
            let (fh, e) = b.find_first("*.txt", FileAttribute(H | S)).unwrap();
            assert_eq!((e.name.as_str(), e.status.attributes.0), ("F.TXT", H | S));
            b.find_close(fh).unwrap();
            // Opened for writing: archived again.
            open_write(&b, "f.txt");
            assert_eq!(b.query_path_info("f.txt", 1).unwrap().attributes.0, H | S | A);
            // A directory: hidden, then nothing.
            b.set_path_info("d", 1, &status(FileAttribute::DIRECTORY.0 | H, (0, 0))).unwrap();
            assert_eq!(b.query_path_info("d", 1).unwrap().attributes.0, FileAttribute::DIRECTORY.0 | H);
            b.set_path_info("d", 1, &status(0, (0, 0))).unwrap();
            assert_eq!(b.query_path_info("d", 1).unwrap().attributes.0, FileAttribute::DIRECTORY.0);
            // Read-only together with hidden, and back.
            b.set_path_info("f.txt", 1, &status(FileAttribute::READONLY.0 | H, (0, 0))).unwrap();
            assert_eq!(b.query_path_info("f.txt", 1).unwrap().attributes.0, FileAttribute::READONLY.0 | H);
            b.set_path_info("f.txt", 1, &status(FileAttribute::READONLY.0 | S, (0, 0))).unwrap();
            assert_eq!(b.query_path_info("f.txt", 1).unwrap().attributes.0, FileAttribute::READONLY.0 | S,
                       "changed while read-only");
            b.set_path_info("f.txt", 1, &status(A, (0, 0))).unwrap();
            assert_eq!(b.query_path_info("f.txt", 1).unwrap().attributes.0, A);
        }
    }

    /// Attributes and EAs go with a rename; a delete leaves no sidecars;
    /// a folder holding only sidecars deletes; the sidecar folder is
    /// neither listed nor reachable.
    #[test]
    fn attributes_follow_renames_and_sidecars_stay_hidden() {
        for (tmp, b) in attr_backends() {
            std::fs::create_dir(tmp.path().join("D")).unwrap();
            std::fs::write(tmp.path().join("D").join("F.TXT"), b"x").unwrap();
            b.set_path_info("d/f.txt", 1, &status(H, (0, 0))).unwrap();
            b.set_ea("d/f.txt", &EaEntry { name: "NOTE".into(), value: b"v".to_vec(), flags: 0 }).unwrap();
            b.rename("d/f.txt", "d/g.txt").unwrap();
            assert_eq!(b.query_path_info("d/g.txt", 1).unwrap().attributes.0, H);
            assert_eq!(b.get_ea("d/g.txt", "NOTE").unwrap().value, b"v");
            let (fh, e) = b.find_first("d/*", FileAttribute(H | FileAttribute::DIRECTORY.0)).unwrap();
            let mut names = vec![e.name];
            while let Ok(e) = b.find_next(fh) { names.push(e.name); }
            b.find_close(fh).unwrap();
            assert_eq!(names, [".", "..", "g.txt"], "never the sidecar folder (the rename's own case)");
            assert!(b.query_path_info("d/.os2ea", 1).is_err(), "the sidecar folder is not reachable");
            assert!(b.query_path_info("d/.OS2EA/g.txt.attr", 1).is_err());
            let side = tmp.path().join("D").join(".os2ea");
            if !b.xattr_supported.load(Ordering::Relaxed) {
                assert!(side.join("g.txt.attr").exists() && side.join("g.txt.ea").exists(), "moved with the rename");
            }
            b.delete("d/g.txt").unwrap();
            assert!(!side.join("g.txt.attr").exists() && !side.join("g.txt.ea").exists(), "no sidecars left");
            b.delete_dir("d").unwrap();
            assert!(!tmp.path().join("D").exists(), "a folder of sidecars only is empty");
        }
    }

    // ── Wildcard matching ──

    /// ADR-0247 decision 4: a name the program's codepage lacks, and one
    /// that is no UTF-8, are listed under stand-ins that open them; a new
    /// file of that name is the same file.
    #[test]
    fn host_names_a_program_cannot_write_have_stand_ins() {
        use std::os::unix::ffi::OsStrExt;
        let (tmp, backend) = create_temp_backend();
        let raw = std::ffi::OsStr::from_bytes(b"caf\xE9");
        std::fs::create_dir(tmp.path().join(raw)).unwrap();
        std::fs::write(tmp.path().join(raw).join("報告.txt"), "text").unwrap();
        backend.show_names_in(&Arc::new(437.into()));
        let first = |pattern: &str| {
            let (h, e) = backend.find_first(pattern, FileAttribute::DIRECTORY).unwrap();
            backend.find_close(h).unwrap();
            e.name
        };
        let folder = first("caf*");
        assert_eq!(folder, names::shown(raw, 437));
        let file = format!("{folder}/{}", first(&format!("{folder}/__*.txt")));
        assert_eq!(first(&file), file.rsplit('/').next().unwrap(), "a search for the name itself");
        assert_eq!(backend.query_path_info(&file.to_uppercase(), 1).unwrap().file_size, 4);
        // "Create if new" opens it, and makes no second file.
        let flags = OpenFlags { exist_action: ExistAction::Open, new_action: NewAction::Create };
        let (h, action) = backend.open(&file, OpenMode::ReadWrite, SharingMode::DenyNone, flags, FileAttribute(0)).unwrap();
        assert_eq!(action, OpenAction::Existed);
        backend.close(h).unwrap();
        backend.rename(&file, &file).unwrap();
        assert!(tmp.path().join(raw).join("報告.txt").exists(), "onto itself changes nothing");
        backend.rename(&file, &format!("{folder}/plain")).unwrap();
        backend.delete(&format!("{folder}/plain")).unwrap();
        backend.delete_dir(&folder).unwrap();
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 0);
    }

    /// ADR-0247 decision 4: what a new name may be, and why a name is not
    /// there; an existing host file is opened whatever its name.
    #[test]
    fn new_names_are_checked_and_missing_folders_named() {
        let (tmp, b) = create_temp_backend();
        std::fs::write(tmp.path().join("a?b"), "x").unwrap();
        let make = |path: &str| {
            let flags = OpenFlags { exist_action: ExistAction::Open, new_action: NewAction::Create };
            b.open(path, OpenMode::ReadWrite, SharingMode::DenyNone, flags, FileAttribute(0)).map(|(h, action)| { b.close(h).unwrap(); action })
        };
        assert_eq!(make("a?b"), Ok(OpenAction::Existed));
        assert_eq!(make("c*d"), Err(Os2Error::INVALID_NAME));
        assert_eq!(make("COM1"), Err(Os2Error::ACCESS_DENIED));
        assert_eq!(b.create_dir("e|f"), Err(Os2Error::INVALID_NAME));
        assert_eq!(b.create_dir("PRN"), Err(Os2Error::ACCESS_DENIED));
        assert_eq!(b.rename("a?b", "g<"), Err(Os2Error::INVALID_NAME));
        assert_eq!(make("dots.. "), Ok(OpenAction::Created));
        assert!(tmp.path().join("dots").exists());
        assert_eq!(make("DOTS."), Ok(OpenAction::Existed));
        assert_eq!(b.create_dir("dots"), Err(Os2Error::ACCESS_DENIED), "there already");
        for missing in ["none/x", "dots/x", "none/deep/x"] {
            assert_eq!(b.query_path_info(missing, 1).err(), Some(Os2Error::PATH_NOT_FOUND), "{missing}");
            assert_eq!(b.delete(missing), Err(Os2Error::PATH_NOT_FOUND), "{missing}");
            assert_eq!(b.delete_dir(missing), Err(Os2Error::PATH_NOT_FOUND), "{missing}");
            assert_eq!(b.rename(missing, "y"), Err(Os2Error::PATH_NOT_FOUND), "{missing}");
        }
        assert_eq!(b.delete("none"), Err(Os2Error::FILE_NOT_FOUND));
        assert_eq!(b.delete("*.txt"), Err(Os2Error::INVALID_NAME));
    }

    /// `DosFindFirst`'s "must have" bits: with their "may have" bit they
    /// leave only entries with the attribute, without it none.
    #[test]
    fn must_have_attributes_narrow_a_search() {
        let is = |entry: u32, filter: u32| attributes_match(FileAttribute(entry), FileAttribute(filter));
        assert!(is(0x10, 0x1010) && !is(0, 0x1010) && !is(0x10, 0x1000));
        assert!(is(0x21, 0x2121) && !is(0x20, 0x2121) && !is(0x20, 0x2000));
        assert!(is(0x21, 0) && !is(0x02, 0) && !is(0x12, 0x10));
    }

    #[test]
    fn test_wildcard_star_star() {
        // HPFS: *.* matches all files, including those without dots
        assert!(wildcard_match("*.*", "test.txt"));
        assert!(wildcard_match("*.*", "README.MD"));
        assert!(wildcard_match("*.*", "Makefile")); // HPFS: matches even without dot
    }

    #[test]
    fn test_wildcard_star_ext() {
        assert!(wildcard_match("*.txt", "test.txt"));
        assert!(wildcard_match("*.txt", "TEST.TXT")); // case-insensitive
        assert!(!wildcard_match("*.txt", "test.doc"));
    }

    #[test]
    fn test_wildcard_question() {
        assert!(wildcard_match("test.???", "test.txt"));
        assert!(wildcard_match("test.???", "test.doc"));
        assert!(!wildcard_match("test.???", "test.java"));
    }

    #[test]
    fn test_wildcard_star_all() {
        assert!(wildcard_match("*", "anything"));
        assert!(wildcard_match("*", "test.txt"));
        assert!(wildcard_match("*", ".hidden"));
    }

    // ── Case-insensitive path resolution ──

    #[test]
    fn test_case_insensitive_lookup() {
        let (tmp, backend) = create_temp_backend();
        // Create a file with mixed case
        let test_file = tmp.path().join("HelloWorld.TXT");
        File::create(&test_file).unwrap();

        // Should find it with different casing
        let cache = DirCache::new();
        let resolved = resolve_path_case_insensitive_cached(&backend.beneath, "helloworld.txt", &cache).unwrap();
        assert!(resolved.is_some());
        let resolved = resolved.unwrap();
        assert!(resolved.exists());
        assert!(resolved.to_string_lossy().contains("HelloWorld.TXT"));
    }

    /// Creating, copying or renaming onto a name that exists in another
    /// case reaches that entry: no second file differing only in case.
    #[test]
    fn a_new_name_in_another_case_is_the_existing_entry() {
        let (tmp, backend) = create_temp_backend();
        fs::write(tmp.path().join("Old.txt"), b"old").unwrap();
        fs::write(tmp.path().join("src.txt"), b"new").unwrap();
        super::super::vfs_copy::copy_in(&backend, "src.txt", "OLD.TXT").unwrap();
        assert_eq!(fs::read(tmp.path().join("Old.txt")).unwrap(), b"new");
        assert!(!tmp.path().join("OLD.TXT").exists(), "no second file");
        assert_eq!(backend.resolve_for_create("old.TXT").unwrap(), tmp.path().canonicalize().unwrap().join("Old.txt"));
    }

    /// ADR-0244: without a descriptor to look with, a file is not "not
    /// found": the profile of a user would be read as empty and saved over,
    /// and a second file made beside one in another case.
    #[test]
    fn a_lookup_without_descriptors_says_so() {
        use super::super::session_threads::tests::without_descriptors;
        without_descriptors("loader::vfs_hostdir::tests::a_lookup_without_descriptors_says_so", |use_up| {
            let (tmp, backend) = create_temp_backend();
            fs::write(tmp.path().join("Os2.ini"), b"kept").unwrap();
            let open = |name: &str| backend.open(name, OpenMode::ReadOnly, SharingMode::DenyNone,
                OpenFlags { exist_action: ExistAction::Open, new_action: NewAction::Fail }, FileAttribute::NORMAL).map(|_| ());
            let all = use_up();
            let found = (open("OS2.INI"), open("Os2.ini"), backend.resolve_for_create("OS2.INI"), backend.rename("Os2.ini", "NEW.INI"));
            drop(all);
            let short = Os2Error::TOO_MANY_OPEN_FILES;
            assert_eq!(found, (Err(short), Err(short), Err(short), Err(short)));
            assert_eq!((open("OS2.INI"), open("NONE.INI")), (Ok(()), Err(Os2Error::FILE_NOT_FOUND)));
        });
    }

    /// The guards of Warpine's own folders refuse when they cannot look:
    /// the host path was none then, and the change was let through.
    #[test]
    fn a_guard_without_descriptors_refuses() {
        use super::super::session_threads::tests::without_descriptors;
        without_descriptors("loader::vfs_hostdir::tests::a_guard_without_descriptors_refuses", |use_up| {
            let (tmp, backend) = create_temp_backend();
            fs::create_dir(tmp.path().join("OS2")).unwrap();
            fs::write(tmp.path().join("OS2/OS2.INI"), b"kept").unwrap();
            let mut dm = super::super::vfs::DriveManager::new();
            dm.mount(2, Box::new(HostDirBackend::new(tmp.path().to_path_buf()).unwrap()));
            dm.protect_from_guest("C:\\OS2").unwrap();
            let asks = || (dm.check_guest_change("C:\\OS2\\OS2.INI"), dm.check_guest_change("C:\\OS2\\NEW.INI"), dm.check_guest_change("C:\\FREE.TXT"),
                           backend.allows("OS2/OS2.INI", PathUse::Remove));
            let all = use_up();
            let short = asks();
            drop(all);
            assert!(short.0.is_err() && short.1.is_err() && !short.3, "{short:?}");
            assert_eq!(asks(), (Err(Os2Error::ACCESS_DENIED), Err(Os2Error::ACCESS_DENIED), Ok(()), true));
        });
    }

    /// A file deleted outside the backend after its directory was cached is
    /// gone at once: a program that makes its lock file when there is none
    /// heard for two seconds that there was one.
    #[test]
    fn a_file_deleted_after_caching_is_gone() {
        let (tmp, backend) = create_temp_backend();
        fs::write(tmp.path().join("LOCK.TMP"), b"").unwrap();
        assert!(backend.query_path_info("none.tmp", 1).is_err() && backend.query_path_info("lock.tmp", 1).is_ok());
        fs::remove_file(tmp.path().join("LOCK.TMP")).unwrap();
        assert_eq!(backend.query_path_info("lock.tmp", 1).map(|_| ()), Err(Os2Error::FILE_NOT_FOUND));
        let made = backend.open("LOCK.TMP", OpenMode::ReadWrite, SharingMode::DenyReadWrite,
                                OpenFlags { exist_action: ExistAction::Fail, new_action: NewAction::Create }, FileAttribute::NORMAL);
        assert_eq!(made.map(|(_, action)| action), Ok(OpenAction::Created));
    }

    /// A file made outside the backend after its directory was cached is
    /// found at once, in any case.
    #[test]
    fn a_file_made_after_caching_is_found() {
        let (tmp, backend) = create_temp_backend();
        File::create(tmp.path().join("Old.txt")).unwrap();
        let cache = DirCache::new();
        assert!(resolve_path_case_insensitive_cached(&backend.beneath, "old.txt", &cache).unwrap().is_some());
        File::create(tmp.path().join("New.TXT")).unwrap();
        let found = resolve_path_case_insensitive_cached(&backend.beneath, "NEW.txt", &cache).unwrap();
        assert_eq!(found, Some(backend.root.join("New.TXT")));
        assert!(resolve_path_case_insensitive_cached(&backend.beneath, "none.txt", &cache).unwrap().is_none());
    }

    #[test]
    fn test_case_insensitive_nested() {
        let (tmp, backend) = create_temp_backend();
        fs::create_dir(tmp.path().join("MyDir")).unwrap();
        File::create(tmp.path().join("MyDir/Test.Txt")).unwrap();

        let cache = DirCache::new();
        let resolved = resolve_path_case_insensitive_cached(&backend.beneath, "mydir/test.txt", &cache).unwrap();
        assert!(resolved.is_some());
        assert!(resolved.unwrap().exists());
    }

    #[test]
    fn test_case_preserving_creation() {
        let (_tmp, backend) = create_temp_backend();

        // Create a file with specific casing
        let (handle, action) = backend.open(
            "MyFile.TXT", OpenMode::ReadWrite, SharingMode::DenyNone,
            OpenFlags::from_raw(0x0012), FileAttribute::NORMAL,
        ).unwrap();
        assert_eq!(action, OpenAction::Created);
        backend.close(handle).unwrap();

        // Verify the file exists with the exact casing given
        let host_path = backend.root.join("MyFile.TXT");
        assert!(host_path.exists());
    }

    // ── File operations (simulates file_test sequence) ──

    #[test]
    fn test_file_test_gate() {
        // This test mirrors samples/file_test/file_test.c exactly:
        // 1. DosOpen("test.txt", CREATE_IF_NEW | REPLACE_IF_EXISTS, READWRITE | DENYNONE)
        // 2. DosWrite("Warpine File Test Data")
        // 3. DosClose
        // 4. DosOpen("test.txt", OPEN_IF_EXISTS, READONLY | DENYWRITE)
        // 5. DosRead → verify 22 bytes
        // 6. DosClose
        let (_tmp, backend) = create_temp_backend();

        // 1. Create file
        let (h1, action) = backend.open(
            "test.txt", OpenMode::ReadWrite, SharingMode::DenyNone,
            OpenFlags::from_raw(0x0012), // CREATE_IF_NEW | REPLACE_IF_EXISTS
            FileAttribute::NORMAL,
        ).unwrap();
        assert_eq!(action, OpenAction::Created);

        // 2. Write data
        let msg = b"Warpine File Test Data";
        let written = backend.write(h1, msg).unwrap();
        assert_eq!(written, 22);

        // 3. Close
        backend.close(h1).unwrap();

        // 4. Reopen for reading
        let (h2, action) = backend.open(
            "test.txt", OpenMode::ReadOnly, SharingMode::DenyWrite,
            OpenFlags::from_raw(0x0001), // OPEN_IF_EXISTS
            FileAttribute::NORMAL,
        ).unwrap();
        assert_eq!(action, OpenAction::Existed);

        // 5. Read back
        let mut buf = [0u8; 100];
        let read_count = backend.read(h2, &mut buf).unwrap();
        assert_eq!(read_count, 22);
        assert_eq!(&buf[..22], msg);

        // 6. Close
        backend.close(h2).unwrap();
    }

    // ── Sharing mode enforcement ──

    #[test]
    fn test_sharing_deny_write() {
        let (_tmp, backend) = create_temp_backend();

        // Open for reading with DENY_WRITE
        let (h1, _) = backend.open(
            "share_test.txt", OpenMode::ReadOnly, SharingMode::DenyWrite,
            OpenFlags::from_raw(0x0012), FileAttribute::NORMAL,
        ).unwrap();

        // Another read-only open should succeed (not denied)
        let result = backend.open(
            "share_test.txt", OpenMode::ReadOnly, SharingMode::DenyNone,
            OpenFlags::from_raw(0x0001), FileAttribute::NORMAL,
        );
        assert!(result.is_ok());
        let (h2, _) = result.unwrap();

        // A write open should fail (SHARING_VIOLATION)
        let result = backend.open(
            "share_test.txt", OpenMode::ReadWrite, SharingMode::DenyNone,
            OpenFlags::from_raw(0x0001), FileAttribute::NORMAL,
        );
        assert_eq!(result.unwrap_err(), Os2Error::SHARING_VIOLATION);

        backend.close(h1).unwrap();
        backend.close(h2).unwrap();

        // After closing, write should succeed
        let result = backend.open(
            "share_test.txt", OpenMode::ReadWrite, SharingMode::DenyNone,
            OpenFlags::from_raw(0x0001), FileAttribute::NORMAL,
        );
        assert!(result.is_ok());
        backend.close(result.unwrap().0).unwrap();
    }

    // ── Directory operations ──

    #[test]
    fn test_create_and_delete_dir() {
        let (_tmp, backend) = create_temp_backend();

        backend.create_dir("TestDir").unwrap();
        let info = backend.query_path_info("TestDir", 1).unwrap();
        assert!(info.attributes.contains(FileAttribute::DIRECTORY));

        backend.delete_dir("TestDir").unwrap();
        assert_eq!(backend.query_path_info("TestDir", 1).unwrap_err(), Os2Error::FILE_NOT_FOUND);
    }

    // ── Directory enumeration ──

    #[test]
    fn test_find_first_next() {
        let (_tmp, backend) = create_temp_backend();

        // Create some files
        backend.open("alpha.txt", OpenMode::ReadWrite, SharingMode::DenyNone,
            OpenFlags::from_raw(0x0012), FileAttribute::NORMAL).map(|(h, _)| backend.close(h)).unwrap().unwrap();
        backend.open("beta.txt", OpenMode::ReadWrite, SharingMode::DenyNone,
            OpenFlags::from_raw(0x0012), FileAttribute::NORMAL).map(|(h, _)| backend.close(h)).unwrap().unwrap();
        backend.open("gamma.doc", OpenMode::ReadWrite, SharingMode::DenyNone,
            OpenFlags::from_raw(0x0012), FileAttribute::NORMAL).map(|(h, _)| backend.close(h)).unwrap().unwrap();

        // Find *.txt
        let (fh, first) = backend.find_first("*.txt", FileAttribute::NORMAL).unwrap();
        let mut names = vec![first.name];
        loop {
            match backend.find_next(fh) {
                Ok(entry) => names.push(entry.name),
                Err(e) if e == Os2Error::NO_MORE_FILES => break,
                Err(e) => panic!("Unexpected error: {:?}", e),
            }
        }
        backend.find_close(fh).unwrap();

        names.sort();
        assert_eq!(names, vec!["alpha.txt", "beta.txt"]);
    }

    // ── Sandbox enforcement ──

    #[test]
    fn test_sandbox_blocks_traversal() {
        let (_tmp, backend) = create_temp_backend();

        // Try to escape via ..
        let result = backend.open(
            "../../etc/passwd", OpenMode::ReadOnly, SharingMode::DenyNone,
            OpenFlags::from_raw(0x0001), FileAttribute::NORMAL,
        );
        // Should fail with FILE_NOT_FOUND (.. past root resolves to root)
        // or ACCESS_DENIED if canonicalization reveals escape
        assert!(result.is_err());
    }

    #[test]
    fn test_sandbox_dotdot_clamped_at_root() {
        let (_tmp, backend) = create_temp_backend();

        // Create a file in the root
        let (h, _) = backend.open(
            "safe.txt", OpenMode::ReadWrite, SharingMode::DenyNone,
            OpenFlags::from_raw(0x0012), FileAttribute::NORMAL,
        ).unwrap();
        backend.close(h).unwrap();

        // Accessing via excessive .. should clamp at root, not escape
        // resolve_path_case_insensitive_cached clamps .. at root
        let result = backend.query_path_info("../../../safe.txt", 1);
        // Should find the file (.. clamped at root)
        assert!(result.is_ok() || result.unwrap_err() == Os2Error::FILE_NOT_FOUND);
    }

    #[test]
    fn test_sandbox_symlink_escape() {
        let (tmp, backend) = create_temp_backend();

        // Create a symlink inside the volume root pointing outside
        let link_path = tmp.path().join("escape_link");
        let _ = std::os::unix::fs::symlink("/etc", &link_path);

        if link_path.exists() {
            // Trying to use the symlink should be blocked by sandbox
            let result = backend.query_path_info("escape_link/hostname", 1);
            assert!(result.is_err(), "Symlink escape should be blocked");
        }
    }

    // ── File metadata ──

    #[test]
    fn test_query_path_info() {
        let (_tmp, backend) = create_temp_backend();

        let (h, _) = backend.open(
            "info_test.txt", OpenMode::ReadWrite, SharingMode::DenyNone,
            OpenFlags::from_raw(0x0012), FileAttribute::NORMAL,
        ).unwrap();
        backend.write(h, b"hello").unwrap();
        backend.close(h).unwrap();

        let status = backend.query_path_info("info_test.txt", 1).unwrap();
        assert_eq!(status.file_size, 5);
        assert!(status.attributes.contains(FileAttribute::ARCHIVE));
        assert!(!status.attributes.contains(FileAttribute::DIRECTORY));
    }

    // ── Filesystem info ──

    #[test]
    fn test_query_fs_info() {
        let (_tmp, backend) = create_temp_backend();

        let alloc = backend.query_fs_info_alloc().unwrap();
        assert_eq!(alloc.bytes_per_sector, 512);
        assert!(alloc.total_units > 0);
        assert!(alloc.available_units > 0);

        let vol = backend.query_fs_info_volume().unwrap();
        assert_eq!(vol.label, "OS2"); // default label

        assert_eq!(backend.fs_name(), "HPFS");
    }

    // ── Rename and copy ──

    #[test]
    fn test_rename_file() {
        let (_tmp, backend) = create_temp_backend();

        let (h, _) = backend.open(
            "old.txt", OpenMode::ReadWrite, SharingMode::DenyNone,
            OpenFlags::from_raw(0x0012), FileAttribute::NORMAL,
        ).unwrap();
        backend.write(h, b"data").unwrap();
        backend.close(h).unwrap();

        backend.rename("old.txt", "new.txt").unwrap();

        assert_eq!(backend.query_path_info("old.txt", 1).unwrap_err(), Os2Error::FILE_NOT_FOUND);
        let status = backend.query_path_info("new.txt", 1).unwrap();
        assert_eq!(status.file_size, 4);
    }

    #[test]
    fn test_copy_file() {
        let (_tmp, backend) = create_temp_backend();

        let (h, _) = backend.open(
            "src.txt", OpenMode::ReadWrite, SharingMode::DenyNone,
            OpenFlags::from_raw(0x0012), FileAttribute::NORMAL,
        ).unwrap();
        backend.write(h, b"copy me").unwrap();
        backend.close(h).unwrap();

        super::super::vfs_copy::copy_in(&backend, "src.txt", "dst.txt").unwrap();

        let status = backend.query_path_info("dst.txt", 1).unwrap();
        assert_eq!(status.file_size, 7);
    }

    // ── HPFS wildcard semantics ──

    #[test]
    fn test_wildcard_star_dot_star_matches_all() {
        // HPFS: *.* matches everything including files without dots
        assert!(wildcard_match("*.*", "Makefile"));
        assert!(wildcard_match("*.*", "README"));
        assert!(wildcard_match("*.*", "test.txt"));
        assert!(wildcard_match("*.*", ".hidden"));
    }

    #[test]
    fn test_wildcard_no_dot_pattern() {
        // Pattern without dot should not match files with dots (unless * covers it)
        assert!(wildcard_match("test*", "test.txt"));
        assert!(wildcard_match("test*", "testing"));
        assert!(!wildcard_match("test", "test.txt"));
    }

    // ── Attribute filtering ──

    #[test]
    fn test_attr_filter_normal_files() {
        // Normal files (ARCHIVE) always pass
        assert!(attributes_match(FileAttribute::ARCHIVE, FileAttribute::NORMAL));
        assert!(attributes_match(FileAttribute::ARCHIVE, FileAttribute::ARCHIVE));
    }

    #[test]
    fn test_attr_filter_directory_excluded_by_default() {
        // Directories excluded unless DIRECTORY bit set in filter
        assert!(!attributes_match(FileAttribute::DIRECTORY, FileAttribute::NORMAL));
        assert!(attributes_match(FileAttribute::DIRECTORY,
            FileAttribute(FileAttribute::DIRECTORY.0 | FileAttribute::NORMAL.0)));
    }

    #[test]
    fn test_attr_filter_hidden_excluded_by_default() {
        assert!(!attributes_match(FileAttribute::HIDDEN, FileAttribute::NORMAL));
        assert!(attributes_match(FileAttribute::HIDDEN,
            FileAttribute(FileAttribute::HIDDEN.0)));
    }

    #[test]
    fn test_find_first_attr_filter_dirs() {
        let (_tmp, backend) = create_temp_backend();

        // Create a file and a directory
        let (h, _) = backend.open(
            "file.txt", OpenMode::ReadWrite, SharingMode::DenyNone,
            OpenFlags::from_raw(0x0012), FileAttribute::NORMAL,
        ).unwrap();
        backend.close(h).unwrap();
        backend.create_dir("subdir").unwrap();

        // Without DIRECTORY in filter, should only get the file
        let (fh, first) = backend.find_first("*", FileAttribute::NORMAL).unwrap();
        let mut names = vec![first.name];
        while let Ok(entry) = backend.find_next(fh) {
            names.push(entry.name);
        }
        backend.find_close(fh).unwrap();
        assert!(names.contains(&"file.txt".to_string()));
        assert!(!names.contains(&"subdir".to_string()));

        // With DIRECTORY in filter, should get both
        let attr_with_dir = FileAttribute(FileAttribute::DIRECTORY.0);
        let (fh2, first2) = backend.find_first("*", attr_with_dir).unwrap();
        let mut names2 = vec![first2.name];
        while let Ok(entry) = backend.find_next(fh2) {
            names2.push(entry.name);
        }
        backend.find_close(fh2).unwrap();
        assert!(names2.contains(&"file.txt".to_string()));
        assert!(names2.contains(&"subdir".to_string()));
        // A drive's root has no "." or "..", a directory below it has both
        // (code review 2026-12-03).
        assert!(!names2.contains(&"..".to_string()) && !names2.contains(&".".to_string()));
        let (fh3, first3) = backend.find_first("subdir/*", attr_with_dir).unwrap();
        let mut names3 = vec![first3.name];
        while let Ok(entry) = backend.find_next(fh3) { names3.push(entry.name); }
        backend.find_close(fh3).unwrap();
        assert!(names3.contains(&"..".to_string()));
    }

    // ── Sharing compatibility ──

    // ── Extended Attributes ──

    #[test]
    fn test_ea_set_and_get() {
        let (_tmp, backend) = create_temp_backend();

        // Create a file to attach EAs to
        let (h, _) = backend.open(
            "ea_test.txt", OpenMode::ReadWrite, SharingMode::DenyNone,
            OpenFlags::from_raw(0x0012), FileAttribute::NORMAL,
        ).unwrap();
        backend.close(h).unwrap();

        // Set an EA
        let ea = EaEntry {
            name: ".TYPE".to_string(),
            value: b"Plain Text".to_vec(),
            flags: 0,
        };
        backend.set_ea("ea_test.txt", &ea).unwrap();

        // Get it back
        let got = backend.get_ea("ea_test.txt", ".TYPE").unwrap();
        assert_eq!(got.name, ".TYPE");
        assert_eq!(got.value, b"Plain Text");
        assert_eq!(got.flags, 0);
    }

    #[test]
    fn test_ea_critical_flag() {
        let (_tmp, backend) = create_temp_backend();

        let (h, _) = backend.open(
            "critical.txt", OpenMode::ReadWrite, SharingMode::DenyNone,
            OpenFlags::from_raw(0x0012), FileAttribute::NORMAL,
        ).unwrap();
        backend.close(h).unwrap();

        // Set a critical EA (flags = 0x80)
        let ea = EaEntry {
            name: ".LONGNAME".to_string(),
            value: b"A Very Long Filename.txt".to_vec(),
            flags: 0x80,
        };
        backend.set_ea("critical.txt", &ea).unwrap();

        let got = backend.get_ea("critical.txt", ".LONGNAME").unwrap();
        assert_eq!(got.flags, 0x80);
        assert_eq!(got.value, b"A Very Long Filename.txt");
    }

    #[test]
    fn test_ea_not_found() {
        let (_tmp, backend) = create_temp_backend();

        let (h, _) = backend.open(
            "noea.txt", OpenMode::ReadWrite, SharingMode::DenyNone,
            OpenFlags::from_raw(0x0012), FileAttribute::NORMAL,
        ).unwrap();
        backend.close(h).unwrap();

        let result = backend.get_ea("noea.txt", ".NONEXISTENT");
        assert_eq!(result.unwrap_err(), Os2Error::EA_NOT_FOUND);
    }

    #[test]
    fn test_ea_enum() {
        let (_tmp, backend) = create_temp_backend();

        let (h, _) = backend.open(
            "multi_ea.txt", OpenMode::ReadWrite, SharingMode::DenyNone,
            OpenFlags::from_raw(0x0012), FileAttribute::NORMAL,
        ).unwrap();
        backend.close(h).unwrap();

        // Set multiple EAs
        backend.set_ea("multi_ea.txt", &EaEntry {
            name: ".TYPE".to_string(), value: b"Plain Text".to_vec(), flags: 0,
        }).unwrap();
        backend.set_ea("multi_ea.txt", &EaEntry {
            name: ".SUBJECT".to_string(), value: b"Test file".to_vec(), flags: 0,
        }).unwrap();

        // Enumerate
        let eas = backend.enum_ea("multi_ea.txt").unwrap();
        assert_eq!(eas.len(), 2);
        let names: Vec<&str> = eas.iter().map(|e| e.name.as_str()).collect();
        assert!(names.contains(&".TYPE"));
        assert!(names.contains(&".SUBJECT"));
    }

    #[test]
    fn test_ea_delete() {
        let (_tmp, backend) = create_temp_backend();

        let (h, _) = backend.open(
            "del_ea.txt", OpenMode::ReadWrite, SharingMode::DenyNone,
            OpenFlags::from_raw(0x0012), FileAttribute::NORMAL,
        ).unwrap();
        backend.close(h).unwrap();

        // Set then delete an EA (empty value + flags=0 means delete)
        backend.set_ea("del_ea.txt", &EaEntry {
            name: ".TYPE".to_string(), value: b"data".to_vec(), flags: 0,
        }).unwrap();
        assert!(backend.get_ea("del_ea.txt", ".TYPE").is_ok());

        backend.set_ea("del_ea.txt", &EaEntry {
            name: ".TYPE".to_string(), value: Vec::new(), flags: 0,
        }).unwrap();
        assert_eq!(backend.get_ea("del_ea.txt", ".TYPE").unwrap_err(), Os2Error::EA_NOT_FOUND);
    }

    #[test]
    fn test_ea_overwrite() {
        let (_tmp, backend) = create_temp_backend();

        let (h, _) = backend.open(
            "overwrite_ea.txt", OpenMode::ReadWrite, SharingMode::DenyNone,
            OpenFlags::from_raw(0x0012), FileAttribute::NORMAL,
        ).unwrap();
        backend.close(h).unwrap();

        // Set EA
        backend.set_ea("overwrite_ea.txt", &EaEntry {
            name: ".TYPE".to_string(), value: b"Original".to_vec(), flags: 0,
        }).unwrap();

        // Overwrite with new value
        backend.set_ea("overwrite_ea.txt", &EaEntry {
            name: ".TYPE".to_string(), value: b"Updated".to_vec(), flags: 0x80,
        }).unwrap();

        let got = backend.get_ea("overwrite_ea.txt", ".TYPE").unwrap();
        assert_eq!(got.value, b"Updated");
        assert_eq!(got.flags, 0x80);
    }

    // ── Filesystem information ──

    #[test]
    fn test_set_and_get_volume_label() {
        let (_tmp, backend) = create_temp_backend();

        // Default label
        let vol = backend.query_fs_info_volume().unwrap();
        assert_eq!(vol.label, "OS2");

        // Set new label
        backend.set_fs_info_volume("MYVOLUME").unwrap();

        // Read it back
        let vol = backend.query_fs_info_volume().unwrap();
        assert_eq!(vol.label, "MYVOLUME");
    }

    // ── File locking ──

    #[test]
    fn test_file_lock_basic() {
        let (_tmp, backend) = create_temp_backend();

        let (h, _) = backend.open(
            "lock_test.txt", OpenMode::ReadWrite, SharingMode::DenyNone,
            OpenFlags::from_raw(0x0012), FileAttribute::NORMAL,
        ).unwrap();
        backend.write(h, b"test data for locking").unwrap();

        // Lock bytes 0-10
        let lock_range = FileLockRange { offset: 0, length: 10 };
        backend.set_file_locks(h, &[], &[lock_range], false).unwrap();

        // Unlock
        backend.set_file_locks(h, &[lock_range], &[], false).unwrap();

        backend.close(h).unwrap();
    }

    /// Code review 2026-12-03: locks belong to the handle (two handles of
    /// one process exclude each other, closing one leaves the other's
    /// lock), shared locks share, and a read-only handle can lock.
    #[test]
    fn file_locks_belong_to_the_handle() {
        let (_tmp, backend) = create_temp_backend();
        let open = |mode| backend.open("locks.txt", mode, SharingMode::DenyNone,
            OpenFlags::from_raw(0x0011), FileAttribute::NORMAL).unwrap().0;
        let a = open(OpenMode::ReadWrite);
        backend.write(a, b"0123456789").unwrap();
        let b = open(OpenMode::ReadWrite);
        let r = open(OpenMode::ReadOnly);
        let range = FileLockRange { offset: 0, length: 4 };
        backend.set_file_locks(a, &[], &[range], false).unwrap();
        assert_eq!(backend.set_file_locks(b, &[], &[range], false), Err(Os2Error::LOCK_VIOLATION), "another handle");
        backend.close(r).unwrap();
        assert_eq!(backend.set_file_locks(b, &[], &[range], false), Err(Os2Error::LOCK_VIOLATION),
                   "closing another handle leaves the lock");
        backend.set_file_locks(a, &[range], &[], false).unwrap();
        let other = FileLockRange { offset: 6, length: 2 };
        backend.set_file_locks(a, &[], &[other], true).unwrap();
        backend.set_file_locks(b, &[], &[other], true).unwrap();
        let r = open(OpenMode::ReadOnly);
        backend.set_file_locks(r, &[], &[range], false).expect("a read-only handle locks");
        for h in [a, b, r] { backend.close(h).unwrap(); }
    }

    /// Code review 2026-12-04: another handle's lock stops reads and
    /// writes in its range (`ERROR_LOCK_VIOLATION`); a shared lock only
    /// writes; the holder's own I/O and I/O outside the range go on.
    #[test]
    fn locked_ranges_refuse_other_handles_io() {
        let (_tmp, backend) = create_temp_backend();
        let open = |mode| backend.open("io.txt", mode, SharingMode::DenyNone,
            OpenFlags::from_raw(0x0011), FileAttribute::NORMAL).unwrap().0;
        let a = open(OpenMode::ReadWrite);
        backend.write(a, b"0123456789").unwrap();
        let b = open(OpenMode::ReadWrite);
        let range = FileLockRange { offset: 0, length: 4 };
        backend.set_file_locks(a, &[], &[range], false).unwrap();
        let mut buf = [0u8; 2];
        assert_eq!(backend.read(b, &mut buf), Err(Os2Error::LOCK_VIOLATION), "read in an exclusive lock");
        assert_eq!(backend.write(b, b"xx"), Err(Os2Error::LOCK_VIOLATION), "write in an exclusive lock");
        backend.seek(a, 0, SeekMode::Begin).unwrap();
        assert_eq!(backend.read(a, &mut buf), Ok(2), "the holder reads");
        backend.seek(b, 6, SeekMode::Begin).unwrap();
        assert_eq!(backend.write(b, b"xx"), Ok(2), "outside the range");
        backend.set_file_locks(a, &[range], &[range], true).unwrap();
        backend.seek(b, 0, SeekMode::Begin).unwrap();
        assert_eq!(backend.read(b, &mut buf), Ok(2), "a shared lock lets others read");
        backend.seek(b, 0, SeekMode::Begin).unwrap();
        assert_eq!(backend.write(b, b"xx"), Err(Os2Error::LOCK_VIOLATION), "but not write");
        for h in [a, b] { backend.close(h).unwrap(); }
    }

    /// ADR-0247: what is unlocked must be locked as it is; a kind changes
    /// with nobody getting in between; an unlocked range leaves the others.
    #[test]
    fn a_handles_locks_are_kept_range_by_range() {
        let (_tmp, backend) = create_temp_backend();
        let open = || backend.open("held.txt", OpenMode::ReadWrite, SharingMode::DenyNone,
            OpenFlags::from_raw(0x0011), FileAttribute::NORMAL).unwrap().0;
        let (a, b) = (open(), open());
        let at = |offset, length| FileLockRange { offset, length };
        let lock = |h, r, shared| backend.set_file_locks(h, &[], &[r], shared);
        let unlock = |h, r| backend.set_file_locks(h, &[r], &[], false);
        assert_eq!(unlock(a, at(0, 4)), Err(Os2Error::LOCK_VIOLATION), "nothing locked");
        lock(a, at(0, 10), true).unwrap();
        lock(a, at(4, 10), true).unwrap();
        assert_eq!(lock(a, at(2, 1), false), Err(Os2Error::LOCK_VIOLATION), "over its own shared one");
        assert_eq!(unlock(a, at(0, 5)), Err(Os2Error::LOCK_VIOLATION), "a part");
        unlock(a, at(0, 10)).unwrap();
        assert_eq!(lock(b, at(8, 1), false), Err(Os2Error::LOCK_VIOLATION), "the second still covers it");
        lock(b, at(0, 4), false).unwrap();
        assert_eq!(backend.convert_file_lock(b, at(0, 3), true), Err(Os2Error::LOCK_VIOLATION));
        backend.convert_file_lock(b, at(0, 4), true).unwrap();
        lock(a, at(0, 4), true).unwrap();
        assert_eq!(backend.convert_file_lock(b, at(0, 4), false), Err(Os2Error::LOCK_VIOLATION), "shared by another now");
        // A shared lock keeps its holder from writing too.
        assert_eq!(backend.write_at(b, 0, b"x"), Err(Os2Error::LOCK_VIOLATION));
        assert_eq!(backend.write_at(b, 20, b"x"), Ok(1));
        assert_eq!(backend.set_file_size(b, 6), Err(Os2Error::LOCK_VIOLATION), "cuts what is locked");
        assert_eq!(backend.query_file_info(b, 1).unwrap().file_size, 21);
    }

    /// Of openers that make one file at once, one has made it.
    #[test]
    fn a_file_is_made_once() {
        let tmp = tempfile::TempDir::new().unwrap();
        let programs: Vec<_> = (0..6).map(|_| HostDirBackend::new(tmp.path().to_path_buf()).unwrap()).collect();
        for round in 0..200 {
            let start = std::sync::Barrier::new(programs.len());
            let made: Vec<_> = std::thread::scope(|s| {
                let running: Vec<_> = programs.iter().map(|b| s.spawn(|| {
                    start.wait();
                    b.open(&format!("lock{round}"), OpenMode::ReadWrite, SharingMode::DenyNone, OpenFlags::from_raw(0x10), FileAttribute::NORMAL).map(|_| ())
                })).collect();
                running.into_iter().map(|r| r.join().unwrap()).collect()
            });
            assert_eq!(made.iter().filter(|m| m.is_ok()).count(), 1, "{round}: {made:?}");
            assert!(made.iter().all(|m| matches!(m, Ok(()) | Err(Os2Error::OPEN_FAILED))), "{made:?}");
        }
    }

    /// A move onto a file made since the look replaces nothing.
    #[test]
    fn a_new_name_replaces_nothing() {
        let (tmp, b) = create_temp_backend();
        for name in ["a", "b"] { fs::write(tmp.path().join(name), name).unwrap(); }
        assert_eq!(b.rename_new("a", "b"), Err(Os2Error::FILE_EXISTS));
        assert_eq!(b.rename_new("a", "A"), Ok(()));
        assert_eq!(b.rename_new("a", "c"), Ok(()));
        assert_eq!(b.rename("c", "b"), Ok(()));
        assert_eq!(fs::read(tmp.path().join("b")).unwrap(), b"a");
    }

    /// A file somebody has locked some of, or keeps for itself, is not
    /// emptied: not by a replacing open, nor by CMD's `>`.
    #[test]
    fn a_file_in_use_is_not_emptied() {
        use super::super::vfs::HostOpen;
        let (tmp, a) = create_temp_backend();
        let b = HostDirBackend::new(tmp.path().to_path_buf()).unwrap();
        fs::write(tmp.path().join("F"), "content").unwrap();
        let open = |by: &HostDirBackend, sharing, flags| by.open("F", OpenMode::ReadWrite, sharing, OpenFlags::from_raw(flags), FileAttribute::NORMAL).map(|(h, _)| h);
        let there = || fs::read(tmp.path().join("F")).unwrap() == b"content";
        let write = |append| b.open_host_file("F", HostOpen::Write { append }).map(|_| ());
        let h = open(&a, SharingMode::DenyNone, 1).unwrap();
        a.set_file_locks(h, &[], &[FileLockRange { offset: 100, length: 1 }], false).unwrap();
        assert_eq!(open(&b, SharingMode::DenyNone, 2), Err(Os2Error::LOCK_VIOLATION));
        assert_eq!(write(false), Err(Os2Error::LOCK_VIOLATION));
        assert_eq!(write(true), Ok(()));
        a.close(h).unwrap();
        let h = open(&a, SharingMode::DenyWrite, 1).unwrap();
        assert_eq!([write(false), write(true)], [Err(Os2Error::SHARING_VIOLATION); 2]);
        assert!(there());
        a.close(h).unwrap();
        // While it is written to, it is in use.
        let out = b.open_host_file("F", HostOpen::Write { append: false }).unwrap();
        assert!(!a.allows("F", PathUse::Remove));
        assert_eq!(open(&a, SharingMode::DenyWrite, 1), Err(Os2Error::SHARING_VIOLATION));
        drop(out);
        assert!(a.allows("F", PathUse::Remove));
    }

    /// A program that keeps a file from everybody's reading keeps it from
    /// itself too, as another open of its own would find.
    #[test]
    fn a_programs_own_handle_may_keep_a_file_from_being_read() {
        let (tmp, b) = create_temp_backend();
        fs::write(tmp.path().join("F"), "0123").unwrap();
        for (sharing, readable) in [(SharingMode::DenyReadWrite, false), (SharingMode::DenyRead, false), (SharingMode::DenyWrite, true), (SharingMode::DenyNone, true)] {
            let h = b.open("F", OpenMode::ReadWrite, sharing, OpenFlags::from_raw(1), FileAttribute::NORMAL).unwrap().0;
            assert_eq!(b.allows("F", PathUse::Read), readable, "{sharing:?}");
            b.close(h).unwrap();
            assert!(b.allows("F", PathUse::Read));
        }
    }

    /// A child keeps its parent's file, not the ranges the parent had
    /// locked and lets go of by closing it.
    #[test]
    fn a_closed_handles_ranges_are_free_though_a_child_has_the_file() {
        let (tmp, a) = create_temp_backend();
        let b = HostDirBackend::new(tmp.path().to_path_buf()).unwrap();
        fs::write(tmp.path().join("F"), "0123").unwrap();
        let open = |by: &HostDirBackend, sharing| by.open("F", OpenMode::ReadWrite, sharing, OpenFlags::from_raw(1), FileAttribute::NORMAL).map(|(h, _)| h);
        let range = FileLockRange { offset: 0, length: 4 };
        let h = open(&a, SharingMode::DenyNone).unwrap();
        a.set_file_locks(h, &[], &[range], false).unwrap();
        let childs = a.clone_host_file(h).unwrap();
        let other = open(&b, SharingMode::DenyNone).unwrap();
        assert_eq!(b.set_file_locks(other, &[], &[range], false), Err(Os2Error::LOCK_VIOLATION));
        a.close(h).unwrap();
        assert_eq!(b.set_file_locks(other, &[], &[range], false), Ok(()));
        b.close(other).unwrap();
        assert_eq!(open(&b, SharingMode::DenyReadWrite), Err(Os2Error::SHARING_VIOLATION), "the child has it open");
        drop(childs);
        assert!(open(&b, SharingMode::DenyReadWrite).is_ok());
    }

    /// Two files shown under one stand-in: it opens neither, rather than
    /// the wrong one.
    #[test]
    fn a_stand_in_of_two_files_names_neither() {
        let (tmp, b) = create_temp_backend();
        let mut seen = HashMap::new();
        let (stand_in, one, two) = (0x4E00u32..0x9FFF).filter_map(char::from_u32).find_map(|c| {
            let name = c.to_string();
            let shown = names::shown(std::ffi::OsStr::new(&name), 437).into_owned();
            seen.insert(shown.clone(), name.clone()).map(|other| (shown, other, name))
        }).expect("20 bits of 20,000 names meet");
        fs::write(tmp.path().join(&one), "one").unwrap();
        assert!(b.query_path_info(&stand_in, 1).is_ok());
        fs::write(tmp.path().join(&two), "two").unwrap();
        b.dir_cache.invalidate(tmp.path());
        assert_eq!(b.delete(&stand_in), Err(Os2Error::ACCESS_DENIED));
        assert_eq!(b.open(&stand_in, OpenMode::ReadWrite, SharingMode::DenyNone, OpenFlags::from_raw(0x12), FileAttribute::NORMAL).err(), Some(Os2Error::ACCESS_DENIED));
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 2);
        assert!(b.query_path_info(&one, 1).is_ok(), "its own name does");
    }

    /// ADR-0247: a write the disk has no room for leaves the file its size
    /// and position; a size it has none for is refused.
    #[test]
    fn a_full_disk_takes_nothing() {
        let (_tmp, backend) = create_temp_backend();
        let (h, _) = backend.open("full.txt", OpenMode::ReadWrite, SharingMode::DenyNone,
            OpenFlags::from_raw(0x0011), FileAttribute::NORMAL).unwrap();
        assert_eq!(backend.write(h, b"01234567"), Ok(8));
        let entry = backend.open_file(h).unwrap();
        for (errno, want) in [(libc::ENOSPC, Os2Error::DISK_FULL), (libc::EIO, Os2Error::WRITE_FAULT)] {
            // Three bytes fit, then no more.
            let rc = entry.write_whole(6, b"abcdefgh", |rest, at| {
                if at >= 9 { return Err(std::io::Error::from_raw_os_error(errno)); }
                std::os::unix::fs::FileExt::write_at(&entry.file, &rest[..3], at)
            });
            assert_eq!(rc, Err(want));
            assert_eq!(entry.file.metadata().unwrap().len(), 8);
        }
        assert_eq!(backend.seek(h, 0, SeekMode::Current), Ok(8));
        assert_eq!(backend.set_file_size(h, 1 << 60), Err(Os2Error::DISK_FULL));
        assert_eq!(backend.query_file_info(h, 1).unwrap().file_size, 8);
        assert_eq!(backend.seek(h, -9, SeekMode::End), Err(Os2Error::NEGATIVE_SEEK));
        assert_eq!(backend.seek(h, 0, SeekMode::Current), Ok(8), "where it was");
    }

    /// ADR-0247: what the host's errors are to a program.
    #[test]
    fn host_errors_have_their_os2_ones() {
        for (errno, want) in [(libc::ENOENT, Os2Error::FILE_NOT_FOUND), (libc::EACCES, Os2Error::ACCESS_DENIED), (libc::EPERM, Os2Error::ACCESS_DENIED),
                              (libc::EROFS, Os2Error::ACCESS_DENIED), (libc::EIO, Os2Error::ACCESS_DENIED), (libc::EEXIST, Os2Error::FILE_EXISTS),
                              (libc::ENOTEMPTY, Os2Error::ACCESS_DENIED), (libc::ENOSPC, Os2Error::DISK_FULL), (libc::EDQUOT, Os2Error::DISK_FULL),
                              (libc::EFBIG, Os2Error::DISK_FULL), (libc::EMFILE, Os2Error::TOO_MANY_OPEN_FILES), (libc::ENFILE, Os2Error::TOO_MANY_OPEN_FILES),
                              (libc::ENOMEM, Os2Error::NOT_ENOUGH_MEMORY), (libc::EINTR, Os2Error::INTERRUPT),
                              (libc::ENAMETOOLONG, Os2Error::FILENAME_EXCED_RANGE)] {
            assert_eq!(HostDirBackend::map_io_error(&std::io::Error::from_raw_os_error(errno)), want, "errno {errno}");
        }
    }

    /// ADR-0247: a file made or replaced has the attributes asked for, and
    /// a replaced one none of the old one's EAs.
    #[test]
    fn a_new_file_has_its_attributes_and_no_old_eas() {
        let (_tmp, backend) = create_temp_backend();
        let open = |flags, attrs| {
            let (h, action) = backend.open("made.txt", OpenMode::ReadWrite, SharingMode::DenyNone, OpenFlags::from_raw(flags), FileAttribute(attrs)).unwrap();
            let status = backend.query_file_info(h, 1).unwrap();
            backend.close(h).unwrap();
            (action, status.attributes.0)
        };
        assert_eq!(open(0x11, 0x02), (OpenAction::Created, 0x22));
        assert_eq!(open(0x11, 0x04), (OpenAction::Existed, 0x22));
        backend.set_ea("made.txt", &EaEntry { name: "KEPT".into(), value: b"x".to_vec(), flags: 0 }).unwrap();
        assert_eq!(open(0x01, 0), (OpenAction::Existed, 0x22));
        assert!(backend.get_ea("made.txt", "KEPT").is_ok());
        assert_eq!(open(0x12, 0x04), (OpenAction::Replaced, 0x24));
        assert!(backend.get_ea("made.txt", "KEPT").is_err());
        assert!(backend.enum_ea("made.txt").unwrap().is_empty());
        assert_eq!(backend.open("made.txt", OpenMode::ReadOnly, SharingMode::DenyNone, OpenFlags::from_raw(0x10), FileAttribute::NORMAL).unwrap_err(), Os2Error::OPEN_FAILED);
        assert_eq!(backend.open("none/made.txt", OpenMode::ReadOnly, SharingMode::DenyNone, OpenFlags::from_raw(0x01), FileAttribute::NORMAL).unwrap_err(), Os2Error::PATH_NOT_FOUND);
    }

    #[test]
    fn test_file_lock_invalid_handle() {
        let (_tmp, backend) = create_temp_backend();

        let lock_range = FileLockRange { offset: 0, length: 10 };
        let result = backend.set_file_locks(VfsFileHandle(999), &[], &[lock_range], false);
        assert_eq!(result.unwrap_err(), Os2Error::INVALID_HANDLE);
    }

    // ── Sidecar EA fallback ──

    /// Round eight R2: an EA past the host's limit for one extended
    /// attribute (ext4: about 4 KB) is kept in the sidecar, read back,
    /// listed, replaced by a small one, and moved and removed with its file.
    /// Two threads setting EAs of one file's sidecar at once keep every
    /// one (code review of round eight: the read, change and write of a
    /// sidecar ran unlocked after the drive manager's lock).
    #[test]
    fn sidecar_writes_on_two_threads_keep_every_ea() {
        let (_tmp, b) = create_temp_backend();
        b.xattr_supported.store(false, Ordering::Relaxed);
        let flags = OpenFlags::from_raw(0x10);
        let (h, _) = b.open("f.txt", OpenMode::ReadWrite, SharingMode::DenyNone, flags, FileAttribute(0)).unwrap();
        b.close(h).unwrap();
        std::thread::scope(|s| {
            for t in 0..2 {
                let b = &b;
                s.spawn(move || for i in 0..25 {
                    b.set_ea("f.txt", &EaEntry { name: format!("T{t}.{i}"), value: vec![t as u8; 100], flags: 0 }).unwrap();
                });
            }
        });
        assert_eq!(b.enum_ea("f.txt").unwrap().len(), 50, "no EA lost");
    }

    /// A file renamed over another does not take the replaced file's
    /// sidecar EAs (code review of round eight).
    #[test]
    fn a_rename_over_a_file_leaves_none_of_its_eas() {
        let (tmp, b) = create_temp_backend();
        b.xattr_supported.store(false, Ordering::Relaxed);
        let flags = OpenFlags::from_raw(0x10);
        for name in ["a.txt", "b.txt"] {
            let (h, _) = b.open(name, OpenMode::ReadWrite, SharingMode::DenyNone, flags, FileAttribute(0)).unwrap();
            b.close(h).unwrap();
        }
        b.set_ea("b.txt", &EaEntry { name: ".ICON".into(), value: vec![1; 10], flags: 0 }).unwrap();
        // The backend may refuse a rename onto an existing name, as
        // DosMove does; the host may still replace one (a save through
        // a temporary file), which move_sidecars sees the same way.
        std::fs::rename(tmp.path().join("a.txt"), tmp.path().join("b.txt")).unwrap();
        b.move_sidecars(&tmp.path().canonicalize().unwrap().join("a.txt"), &tmp.path().canonicalize().unwrap().join("b.txt"));
        assert!(b.enum_ea("b.txt").unwrap().is_empty(), "the replaced file's EAs went with it");
    }

    #[test]
    fn eas_past_the_xattr_limit_go_to_the_sidecar() {
        let (tmp, b) = create_temp_backend();
        if !b.xattr_supported.load(Ordering::Relaxed) { return; }   // sidecars only: covered below
        b.create_dir("d").unwrap();
        let flags = OpenFlags::from_raw(0x10); // create if new
        let (h, _) = b.open("d/big.ico", OpenMode::ReadWrite, SharingMode::DenyNone, flags, FileAttribute(0)).unwrap();
        b.close(h).unwrap();
        let big: Vec<u8> = (0..30_000u32).map(|i| i as u8).collect();
        b.set_ea("d/big.ico", &EaEntry { name: ".ICON".into(), value: big.clone(), flags: 0 }).unwrap();
        b.set_ea("d/big.ico", &EaEntry { name: ".TYPE".into(), value: b"Icon".to_vec(), flags: 0 }).unwrap();
        assert_eq!(b.get_ea("d/big.ico", ".ICON").unwrap().value, big, "the large EA reads back");
        let mut names: Vec<_> = b.enum_ea("d/big.ico").unwrap().into_iter().map(|e| e.name).collect();
        names.sort();
        assert_eq!(names, [".ICON", ".TYPE"], "both are listed once");
        let side = tmp.path().join("d/.os2ea/big.ico.ea");
        let in_sidecar = side.exists();
        b.rename("d/big.ico", "d/moved.ico").unwrap();
        assert_eq!(b.get_ea("d/moved.ico", ".ICON").unwrap().value, big, "it goes with a rename");
        assert_eq!(tmp.path().join("d/.os2ea/moved.ico.ea").exists(), in_sidecar);
        // A small value replaces it as an xattr, and the sidecar's copy goes.
        b.set_ea("d/moved.ico", &EaEntry { name: ".ICON".into(), value: vec![7], flags: 0 }).unwrap();
        assert_eq!(b.get_ea("d/moved.ico", ".ICON").unwrap().value, [7]);
        assert!(!tmp.path().join("d/.os2ea/moved.ico.ea").exists(), "no sidecar left");
        b.set_ea("d/moved.ico", &EaEntry { name: ".ICON".into(), value: big.clone(), flags: 0 }).unwrap();
        b.delete("d/moved.ico").unwrap();
        assert!(!tmp.path().join("d/.os2ea/moved.ico.ea").exists(), "a delete leaves no sidecar");
        let names: Vec<_> = b.find_first("d/*", FileAttribute(0x37)).map(|(_, e)| e.name).into_iter().collect();
        assert!(!names.iter().any(|n| n.eq_ignore_ascii_case(".os2ea")), "the sidecar folder is never listed");
    }

    #[test]
    fn test_ea_sidecar_set_get() {
        let (tmp, backend) = create_temp_backend();
        // Force sidecar mode
        backend.xattr_supported.store(false, Ordering::Relaxed);

        let (h, _) = backend.open(
            "sidecar_test.txt", OpenMode::ReadWrite, SharingMode::DenyNone,
            OpenFlags::from_raw(0x0012), FileAttribute::NORMAL,
        ).unwrap();
        backend.close(h).unwrap();

        // Set EA via sidecar
        backend.set_ea("sidecar_test.txt", &EaEntry {
            name: ".TYPE".to_string(), value: b"Sidecar Data".to_vec(), flags: 0x80,
        }).unwrap();

        // Verify sidecar file exists
        let ea_file = tmp.path().join(".os2ea/sidecar_test.txt.ea");
        assert!(ea_file.exists(), "Sidecar EA file should exist");

        // Read EA back via sidecar
        let got = backend.get_ea("sidecar_test.txt", ".TYPE").unwrap();
        assert_eq!(got.name, ".TYPE");
        assert_eq!(got.value, b"Sidecar Data");
        assert_eq!(got.flags, 0x80);
    }

    #[test]
    fn test_ea_sidecar_enum_and_delete() {
        let (_tmp, backend) = create_temp_backend();
        backend.xattr_supported.store(false, Ordering::Relaxed);

        let (h, _) = backend.open(
            "sidecar_multi.txt", OpenMode::ReadWrite, SharingMode::DenyNone,
            OpenFlags::from_raw(0x0012), FileAttribute::NORMAL,
        ).unwrap();
        backend.close(h).unwrap();

        // Set two EAs
        backend.set_ea("sidecar_multi.txt", &EaEntry {
            name: ".TYPE".to_string(), value: b"text".to_vec(), flags: 0,
        }).unwrap();
        backend.set_ea("sidecar_multi.txt", &EaEntry {
            name: ".SUBJECT".to_string(), value: b"test".to_vec(), flags: 0,
        }).unwrap();

        // Enumerate
        let eas = backend.enum_ea("sidecar_multi.txt").unwrap();
        assert_eq!(eas.len(), 2);

        // Delete one
        backend.set_ea("sidecar_multi.txt", &EaEntry {
            name: ".TYPE".to_string(), value: Vec::new(), flags: 0,
        }).unwrap();

        let eas = backend.enum_ea("sidecar_multi.txt").unwrap();
        assert_eq!(eas.len(), 1);
        assert_eq!(eas[0].name, ".SUBJECT");
    }

    #[test]
    fn test_ea_case_insensitive_path() {
        let (_tmp, backend) = create_temp_backend();

        let (h, _) = backend.open(
            "CaseEA.TXT", OpenMode::ReadWrite, SharingMode::DenyNone,
            OpenFlags::from_raw(0x0012), FileAttribute::NORMAL,
        ).unwrap();
        backend.close(h).unwrap();

        // Set EA using original case
        backend.set_ea("CaseEA.TXT", &EaEntry {
            name: ".TYPE".to_string(), value: b"test".to_vec(), flags: 0,
        }).unwrap();

        // Read EA using different case (case-insensitive path resolution)
        let got = backend.get_ea("caseea.txt", ".TYPE").unwrap();
        assert_eq!(got.value, b"test");
    }

    // ── Code review 2026-12-08: links, sidecars and the label ──

    /// A folder outside the drive holding `victim` ("keep", mode 0644).
    fn outside_victim() -> (tempfile::TempDir, PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let outside = tempfile::TempDir::new().unwrap();
        let victim = outside.path().join("victim");
        fs::write(&victim, b"keep").unwrap();
        fs::set_permissions(&victim, fs::Permissions::from_mode(0o644)).unwrap();
        (outside, victim)
    }

    /// Finding 21 (37b): DosCopy of a link inside the drive copies its
    /// target, as DosOpen opens it; a copy onto such a link writes its
    /// target and keeps the link; a copy of a link out of the drive, or of
    /// a file onto itself through a link, is refused.
    #[test]
    fn a_link_inside_the_drive_is_copied_from_and_onto() {
        let (tmp, backend) = create_temp_backend();
        let (_outside, victim) = outside_victim();
        fs::write(tmp.path().join("REAL.TXT"), b"linked").unwrap();
        std::os::unix::fs::symlink("REAL.TXT", tmp.path().join("LINK.TXT")).unwrap();
        std::os::unix::fs::symlink(&victim, tmp.path().join("OUT.TXT")).unwrap();
        super::super::vfs_copy::copy_in(&backend, "link.txt", "COPY.TXT").unwrap();
        assert_eq!(fs::read(tmp.path().join("COPY.TXT")).unwrap(), b"linked");
        fs::write(tmp.path().join("NEW.TXT"), b"new").unwrap();
        super::super::vfs_copy::copy_in(&backend, "NEW.TXT", "LINK.TXT").unwrap();
        assert_eq!(fs::read(tmp.path().join("REAL.TXT")).unwrap(), b"new");
        assert!(fs::symlink_metadata(tmp.path().join("LINK.TXT")).unwrap().file_type().is_symlink());
        assert_eq!(super::super::vfs_copy::copy_in(&backend, "OUT.TXT", "GOT.TXT").unwrap_err(), Os2Error::ACCESS_DENIED);
        assert_eq!(super::super::vfs_copy::copy_in(&backend, "NEW.TXT", "OUT.TXT").unwrap_err(), Os2Error::ACCESS_DENIED);
        assert!(super::super::vfs_copy::copy_in(&backend, "REAL.TXT", "LINK.TXT").is_err(), "onto itself");
        assert_eq!(fs::read(tmp.path().join("REAL.TXT")).unwrap(), b"new", "not emptied");
        assert_eq!(fs::read(&victim).unwrap(), b"keep");
    }

    /// Finding 4: attributes, times and EAs of a link out of the drive are
    /// neither read nor changed; through a link inside it they are the
    /// target's.
    #[test]
    fn a_status_is_never_changed_through_a_link_out() {
        use std::os::unix::fs::PermissionsExt;
        for (tmp, b) in attr_backends() {
            let (_outside, victim) = outside_victim();
            std::os::unix::fs::symlink(&victim, tmp.path().join("OUT.TXT")).unwrap();
            assert_eq!(b.set_path_info("OUT.TXT", 1, &status(FileAttribute::READONLY.0 | H, (0, 0))).unwrap_err(),
                       Os2Error::ACCESS_DENIED);
            assert!(b.query_path_info("OUT.TXT", 1).is_err());
            let ea = EaEntry { name: "X".into(), value: b"v".to_vec(), flags: 0 };
            assert!(b.set_ea("OUT.TXT", &ea).is_err());
            assert!(b.enum_ea("OUT.TXT").is_err());
            assert_eq!(fs::metadata(&victim).unwrap().permissions().mode() & 0o777, 0o644);
            // A link inside the drive: changed through it (the target with
            // extended attributes; with sidecars, kept under the link's name).
            fs::write(tmp.path().join("REAL.TXT"), b"x").unwrap();
            std::os::unix::fs::symlink("REAL.TXT", tmp.path().join("IN.TXT")).unwrap();
            b.set_path_info("IN.TXT", 1, &status(H, (0, 0))).unwrap();
            assert_eq!(b.query_path_info("IN.TXT", 1).unwrap().attributes.0 & H, H);
        }
    }

    /// Finding 3: the EA sidecar and the volume label file are never
    /// written through a link the host put there, and the sidecar is
    /// capped.
    #[test]
    fn drive_helper_files_are_written_beneath_the_root() {
        let (tmp, backend) = create_temp_backend();
        backend.xattr_supported.store(false, Ordering::Relaxed);
        let (outside, victim) = outside_victim();
        fs::write(tmp.path().join("F.TXT"), b"x").unwrap();
        fs::create_dir(tmp.path().join(super::super::file_attrs::SIDECAR_DIR)).unwrap();
        std::os::unix::fs::symlink(&victim, sidecar_ea_path(&tmp.path().join("F.TXT")).unwrap()).unwrap();
        let ea = EaEntry { name: ".TYPE".into(), value: b"Plain Text".to_vec(), flags: 0 };
        assert!(backend.set_ea("F.TXT", &ea).is_err());
        assert!(backend.get_ea("F.TXT", ".TYPE").is_err(), "nor read through it");
        // The sidecar folder itself a link out of the drive.
        fs::create_dir(tmp.path().join("D")).unwrap();
        fs::write(tmp.path().join("D/G.TXT"), b"x").unwrap();
        std::os::unix::fs::symlink(outside.path(), tmp.path().join("D").join(super::super::file_attrs::SIDECAR_DIR)).unwrap();
        assert!(backend.set_ea("D/G.TXT", &ea).is_err());
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 1, "nothing made outside");
        // The volume label.
        std::os::unix::fs::symlink(&victim, tmp.path().join(VOL_LABEL_FILE)).unwrap();
        assert!(backend.set_fs_info_volume("LINKED").is_err());
        assert_eq!(backend.query_fs_info_volume().unwrap().label, "OS2", "not read through it");
        assert_eq!(fs::read(&victim).unwrap(), b"keep");
        fs::remove_file(tmp.path().join(VOL_LABEL_FILE)).unwrap();
        backend.set_fs_info_volume("MINE").unwrap();
        assert_eq!(backend.query_fs_info_volume().unwrap().label, "MINE");
        // The cap: EAs past 64 KB are refused, the stored ones kept.
        fs::write(tmp.path().join("BIG.TXT"), b"x").unwrap();
        let big = |n: &str| EaEntry { name: n.into(), value: vec![7; 40_000], flags: 0 };
        backend.set_ea("BIG.TXT", &big("ONE")).unwrap();
        assert_eq!(backend.set_ea("BIG.TXT", &big("TWO")).unwrap_err(), Os2Error::DISK_FULL);
        assert_eq!(backend.enum_ea("BIG.TXT").unwrap().len(), 1);
    }

    /// Finding 37a: without `openat2` (the walk following no link stands
    /// in), every operation of a drive still works on plain files and
    /// folders, with extended attributes and with sidecars, and a link out
    /// of the drive is still refused.
    #[test]
    fn a_drive_works_without_openat2() {
        for (tmp, b) in attr_backends() {
            b.beneath.set_openat2(false);
            let (_outside, victim) = outside_victim();
            b.create_dir("Dir").unwrap();
            let (h, _) = b.open("dir/a.txt", OpenMode::ReadWrite, SharingMode::DenyNone,
                                OpenFlags::from_raw(0x0012), FileAttribute::NORMAL).unwrap();
            b.write(h, b"data").unwrap();
            b.close(h).unwrap();
            super::super::vfs_copy::copy_in(&b, "DIR/A.TXT", "dir/b.txt").unwrap();
            b.rename("dir/b.txt", "C.TXT").unwrap();
            assert_eq!(fs::read(tmp.path().join("C.TXT")).unwrap(), b"data");
            b.set_path_info("c.txt", 1, &status(H, (0, 0))).unwrap();
            assert_eq!(b.query_path_info("c.txt", 1).unwrap().attributes.0, H);
            let ea = EaEntry { name: ".TYPE".into(), value: b"Plain Text".to_vec(), flags: 0 };
            b.set_ea("c.txt", &ea).unwrap();
            assert_eq!(b.get_ea("C.TXT", ".TYPE").unwrap().value, b"Plain Text");
            let (fh, e) = b.find_first("dir/*", FileAttribute(0)).unwrap();
            assert_eq!(e.name, "a.txt");
            b.find_close(fh).unwrap();
            b.set_fs_info_volume("NOOPENAT2").unwrap();
            assert_eq!(b.query_fs_info_volume().unwrap().label, "NOOPENAT2");
            assert!(b.query_fs_info_alloc().is_ok());
            b.delete("C.TXT").unwrap();
            b.delete("dir/a.txt").unwrap();
            b.delete_dir("DIR").unwrap();
            // A link out of the drive, at the last name and as a folder.
            std::os::unix::fs::symlink(&victim, tmp.path().join("OUT.TXT")).unwrap();
            std::os::unix::fs::symlink(victim.parent().unwrap(), tmp.path().join("OUTDIR")).unwrap();
            assert!(super::super::vfs_copy::copy_in(&b, "OUT.TXT", "GOT.TXT").is_err());
            assert!(b.set_path_info("OUT.TXT", 1, &status(FileAttribute::READONLY.0, (0, 0))).is_err());
            assert!(b.query_path_info("outdir/victim", 1).is_err());
            assert!(b.open("outdir/victim", OpenMode::ReadWrite, SharingMode::DenyNone,
                           OpenFlags::from_raw(0x0001), FileAttribute::NORMAL).is_err());
            assert!(b.create_dir("outdir/made").is_err());
            assert_eq!(fs::read(&victim).unwrap(), b"keep");
            assert!(!victim.parent().unwrap().join("made").exists());
        }
    }

    /// Finding 36b: a folder holding a file whose name is not UTF-8 (and
    /// that file's EA sidecar) is not empty: deleting it fails and the
    /// sidecar is kept.
    #[test]
    fn a_folder_with_a_name_that_is_not_utf8_keeps_its_sidecars() {
        use std::os::unix::ffi::OsStrExt;
        let (tmp, backend) = create_temp_backend();
        backend.xattr_supported.store(false, Ordering::Relaxed);
        let dir = tmp.path().join("D");
        let side = dir.join(super::super::file_attrs::SIDECAR_DIR);
        fs::create_dir_all(&side).unwrap();
        fs::write(dir.join(std::ffi::OsStr::from_bytes(b"caf\xe9")), b"x").unwrap();
        fs::write(side.join(std::ffi::OsStr::from_bytes(b"caf\xe9.ea")), b"ea").unwrap();
        assert!(backend.delete_dir("D").is_err());
        assert!(side.join(std::ffi::OsStr::from_bytes(b"caf\xe9.ea")).exists(), "its EAs kept");
    }
}
