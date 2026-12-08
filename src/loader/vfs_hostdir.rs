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
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Instant, SystemTime};

use std::ffi::CString;

use log::{debug, warn};

use super::vfs::*;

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

fn requested_file_times(info: &FileStatus) -> Option<fs::FileTimes> {
    use super::clock::{fdate_request, FileTimeRequest};
    let mut times = fs::FileTimes::new();
    let mut any = false;
    if let FileTimeRequest::Set(t) = fdate_request(info.last_access_date, info.last_access_time) {
        times = times.set_accessed(t);
        any = true;
    }
    if let FileTimeRequest::Set(t) = fdate_request(info.last_write_date, info.last_write_time) {
        times = times.set_modified(t);
        any = true;
    }
    any.then_some(times)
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

/// A 64-bit offset or length for `fcntl`'s locks, at most `off_t`'s
/// largest (a range past it is cut there).
fn off_t_of(v: u64) -> libc::off_t {
    libc::off_t::try_from(v).unwrap_or(libc::off_t::MAX)
}

// ── Directory listing cache ──

/// Cache entry for a directory listing, used to avoid repeated `readdir()` calls
/// during case-insensitive path resolution.
struct DirCacheEntry {
    /// Lowercased name → original name mapping.
    names: HashMap<String, String>,
    /// When this cache entry was created.
    created: Instant,
}

/// Time-to-live for cached directory listings (2 seconds).
const DIR_CACHE_TTL_MS: u128 = 2000;

/// Thread-safe directory listing cache.
struct DirCache {
    entries: Mutex<HashMap<PathBuf, DirCacheEntry>>,
}

impl DirCache {
    fn new() -> Self {
        DirCache { entries: Mutex::new(HashMap::new()) }
    }

    /// Look up a component case-insensitively using the cache.
    /// Returns the original-cased name if found.
    fn lookup(&self, dir: &Path, component_lower: &str) -> Option<String> {
        let mut cache = self.entries.lock().unwrap();

        // A fresh entry that knows the name answers. A name it does not
        // know is read again: the file may have been made since, outside
        // this backend (a shell redirection, another process).
        if let Some(entry) = cache.get(dir)
            && entry.created.elapsed().as_millis() < DIR_CACHE_TTL_MS
            && let Some(name) = entry.names.get(component_lower) {
                return Some(name.clone());
        }

        // Populate cache from readdir()
        let read_dir = fs::read_dir(dir).ok()?;
        let mut names = HashMap::new();
        for entry in read_dir.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            names.insert(name.to_ascii_lowercase(), name);
        }
        let result = names.get(component_lower).cloned();
        cache.insert(dir.to_path_buf(), DirCacheEntry { names, created: Instant::now() });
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
fn detect_kernel_casefold(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;

    let c_path = match CString::new(path.as_os_str().as_bytes()) {
        Ok(p) => p,
        Err(_) => return false,
    };

    // Try ioctl FS_IOC_GETFLAGS to check for EXT4_CASEFOLD_FL (0x40000000)
    let fd = unsafe { libc::open(c_path.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC) };
    if fd < 0 {
        return false;
    }

    let mut flags: u32 = 0;
    // FS_IOC_GETFLAGS = 0x80046601
    let rc = unsafe { libc::ioctl(fd, 0x80046601, &mut flags) };
    unsafe { libc::close(fd); }

    if rc < 0 {
        return false;
    }

    // EXT4_CASEFOLD_FL = 0x40000000
    (flags & 0x40000000) != 0
}

// ── xattr support detection ──

/// Check if a directory supports extended attributes by attempting a test write.
fn detect_xattr_support(path: &Path) -> bool {
    let c_path = match CString::new(path.as_os_str().as_encoded_bytes()) {
        Ok(p) => p,
        Err(_) => return false,
    };
    let test_name = CString::new("user.os2.ea._test").unwrap();
    let test_val = b"1";

    let rc = unsafe {
        libc::setxattr(c_path.as_ptr(), test_name.as_ptr(),
                      test_val.as_ptr() as *const libc::c_void, 1, 0)
    };
    if rc == 0 {
        // Clean up the test xattr
        unsafe { libc::removexattr(c_path.as_ptr(), test_name.as_ptr()); }
        true
    } else {
        false
    }
}

// ── Sidecar EA storage (.os2ea/) ──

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
fn sidecar_read_eas(host_path: &Path) -> Vec<EaEntry> {
    let ea_path = match sidecar_ea_path(host_path) {
        Some(p) => p,
        None => return Vec::new(),
    };
    let data = match fs::read(&ea_path) {
        Ok(d) => d,
        Err(_) => return Vec::new(),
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
    eas
}

fn sidecar_write_eas(host_path: &Path, eas: &[EaEntry]) -> VfsResult<()> {
    let ea_path = sidecar_ea_path(host_path).ok_or(Os2Error::PATH_NOT_FOUND)?;

    if eas.is_empty() {
        // Remove sidecar file if no EAs remain
        let _ = fs::remove_file(&ea_path);
        return Ok(());
    }

    // Ensure .os2ea/ directory exists
    if let Some(ea_dir) = ea_path.parent() {
        let _ = fs::create_dir_all(ea_dir);
    }

    // A name's length is one byte in the file: a name longer than 255
    // bytes (code-page characters grow in UTF-8) would garble every entry
    // after it (code review 2026-12-03).
    if eas.iter().any(|ea| ea.name.len() > usize::from(u8::MAX)) {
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
    fs::write(&ea_path, &data).map_err(|_| Os2Error::ACCESS_DENIED)
}

// ── Case-insensitive path resolution ──

/// Resolve a single path component case-insensitively within a directory.
///
/// Strategy (from WINE's `lookup_unix_name()`):
/// 1. Try exact match with stat() — fast path
/// 2. Fall back to cached readdir() + case-insensitive comparison
fn resolve_component_case_insensitive(dir: &Path, component: &str, cache: &DirCache) -> Option<String> {
    // Fast path: exact match
    let exact = dir.join(component);
    if exact.exists() {
        return Some(component.to_string());
    }

    // Fallback: use cached directory listing for case-insensitive match
    let lower = component.to_ascii_lowercase();
    cache.lookup(dir, &lower)
}

/// Resolve a full relative path case-insensitively, walking from root.
/// Returns the canonical host path if found, or None.
fn resolve_path_case_insensitive_cached(root: &Path, rel_path: &str, cache: &DirCache) -> Option<PathBuf> {
    if rel_path.is_empty() {
        return Some(root.to_path_buf());
    }

    let mut current = root.to_path_buf();
    for component in rel_path.split('/') {
        if component.is_empty() || component == "." {
            continue;
        }
        if component == ".." {
            // Go up, but never above root
            if current != root {
                current = current.parent()?.to_path_buf();
            }
            continue;
        }
        let resolved = resolve_component_case_insensitive(&current, component, cache)?;
        current = current.join(resolved);
    }
    Some(current)
}

// ── OS/2 wildcard matching (HPFS semantics) ──

/// Match a filename against an OS/2 wildcard pattern (case-insensitive).
///
/// HPFS wildcard rules:
/// - `*` matches any sequence of characters (including dots)
/// - `?` matches any single character
/// - `*.*` matches ALL files (including files without dots) — unlike DOS/FAT
/// - `.` in the pattern only matches `.` in the name (no implicit dot insertion)
/// - Matching is case-insensitive
pub(crate) fn wildcard_match(pattern: &str, name: &str) -> bool {
    let p = pattern.to_ascii_lowercase();
    let n = name.to_ascii_lowercase();

    // HPFS special case: "*.*" matches everything (including files without dots)
    if p == "*.*" {
        return true;
    }

    let p_chars: Vec<char> = p.chars().collect();
    let n_chars: Vec<char> = n.chars().collect();
    wildcard_match_recursive(&p_chars, &n_chars)
}

fn wildcard_match_recursive(pattern: &[char], name: &[char]) -> bool {
    match (pattern.first(), name.first()) {
        (None, None) => true,
        (Some('*'), _) => {
            // '*' matches zero or more characters
            wildcard_match_recursive(&pattern[1..], name) ||
            (!name.is_empty() && wildcard_match_recursive(pattern, &name[1..]))
        }
        (Some('?'), Some(_)) => {
            wildcard_match_recursive(&pattern[1..], &name[1..])
        }
        (Some(pc), Some(nc)) if *pc == *nc => {
            wildcard_match_recursive(&pattern[1..], &name[1..])
        }
        _ => false,
    }
}

// ── Attribute filtering ──

/// Check if a directory entry's attributes pass the OS/2 DosFindFirst filter.
///
/// OS/2 attribute filtering rules:
/// - Normal files (no special attributes) are always included
/// - Hidden, system, and directory entries are only included if the
///   corresponding bit is set in the attribute filter
/// - The filter acts as an "include these types too" mask, not "must have"
pub(crate) fn attributes_match(entry_attrs: FileAttribute, filter: FileAttribute) -> bool {
    // These attribute types are excluded by default — only included if filter requests them
    let gated = FileAttribute::HIDDEN.0 | FileAttribute::SYSTEM.0 | FileAttribute::DIRECTORY.0;
    let entry_gated = entry_attrs.0 & gated;

    // If the entry has any gated attributes, the filter must include them
    entry_gated == 0 || (entry_gated & filter.0) == entry_gated
}

// ── Sharing mode tracking ──

/// Tracks open files and their sharing modes for violation detection.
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

        for &(_, existing_mode, existing_sharing) in existing.iter() {
            // Check if the new open conflicts with an existing open
            if !is_sharing_compatible(existing_mode, existing_sharing, mode, sharing) {
                return Err(Os2Error::SHARING_VIOLATION);
            }
        }

        existing.push((handle_id, mode, sharing));
        Ok(())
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

/// Check if two open modes and sharing modes are compatible.
fn is_sharing_compatible(
    existing_mode: OpenMode, existing_sharing: SharingMode,
    new_mode: OpenMode, new_sharing: SharingMode,
) -> bool {
    // Check: does the existing open's sharing mode allow the new open's access mode?
    let existing_allows_new = match existing_sharing {
        SharingMode::DenyReadWrite => false, // deny all
        SharingMode::DenyWrite => {
            new_mode == OpenMode::ReadOnly
        }
        SharingMode::DenyRead => {
            new_mode == OpenMode::WriteOnly
        }
        SharingMode::DenyNone => true,
    };

    // Check: does the new open's sharing mode allow the existing open's access mode?
    let new_allows_existing = match new_sharing {
        SharingMode::DenyReadWrite => false,
        SharingMode::DenyWrite => {
            existing_mode == OpenMode::ReadOnly
        }
        SharingMode::DenyRead => {
            existing_mode == OpenMode::WriteOnly
        }
        SharingMode::DenyNone => true,
    };

    existing_allows_new && new_allows_existing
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
}

/// Whether `len` bytes from `file`'s position may be read (`write`: written)
/// through it: no other handle holds a lock there that forbids it, as
/// `DosRead` / `DosWrite` refuse with `ERROR_LOCK_VIOLATION` (code review
/// 2026-12-04: the host's locks are advisory, so they stopped nothing). A
/// shared lock of another handle forbids writing, an exclusive one both;
/// the handle's own locks never stand in its way.
fn range_free_of_others_locks(file: &File, len: usize, write: bool) -> bool {
    use std::os::unix::io::AsRawFd;
    if len == 0 { return true; }
    let fd = file.as_raw_fd();
    // SAFETY: lseek on our own open descriptor; it only reports the offset.
    let pos = unsafe { libc::lseek(fd, 0, libc::SEEK_CUR) };
    if pos < 0 { return true; }
    let mut probe = libc::flock {
        l_type: if write { libc::F_WRLCK } else { libc::F_RDLCK } as i16,
        l_whence: libc::SEEK_SET as i16,
        l_start: pos,
        l_len: libc::off_t::try_from(len).unwrap_or(libc::off_t::MAX),
        l_pid: 0,
    };
    // SAFETY: a live flock for the call; OFD locks need l_pid 0. F_OFD_GETLK
    // only reports, and ignores this descriptor's own locks.
    let rc = unsafe { libc::fcntl(fd, libc::F_OFD_GETLK, &mut probe) };
    rc < 0 || probe.l_type == libc::F_UNLCK as i16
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
    /// The root held open: every open, listing, copy, rename, delete and
    /// new folder walks from it beneath the root (`vfs_beneath.rs`), so a
    /// link swapped in after a path was checked cannot lead out.
    beneath: super::vfs_beneath::RootDir,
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
        let has_casefold = detect_kernel_casefold(&root);
        if has_casefold {
            debug!("Kernel casefold detected on {}", root.display());
        }
        let has_xattr = detect_xattr_support(&root);
        if !has_xattr {
            debug!("xattr not supported on {}, using sidecar .os2ea/ for EAs", root.display());
        }
        let beneath = super::vfs_beneath::RootDir::open(&root).map_err(|_| Os2Error::PATH_NOT_FOUND)?;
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
        })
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
    fn resolve_ci(&self, rel_path: &str) -> Option<PathBuf> {
        if self.kernel_casefold.load(Ordering::Relaxed) {
            // Kernel handles case-insensitivity — just join and check
            // existence; `.` and `..` resolved first, so the host is never
            // asked about a path above the drive's root (code review
            // 2026-12-03: whether it existed answered for host files).
            // The entries' own spelling where it can be found, so that one
            // file has one path (code review 2026-12-04: "A.TXT" and
            // "a.txt" were two keys, so DosCopy of one onto the other
            // emptied it and sharing modes could be passed by case).
            let rel = super::vfs::normalize_rel_path(rel_path)?;
            if let Some(found) = resolve_path_case_insensitive_cached(&self.root, &rel, &self.dir_cache) {
                return Some(found);
            }
            let candidate = self.root.join(rel);
            if candidate.exists() { Some(candidate) } else { None }
        } else {
            resolve_path_case_insensitive_cached(&self.root, rel_path, &self.dir_cache)
        }
    }

    fn resolve_existing(&self, rel_path: &str) -> VfsResult<PathBuf> {
        let resolved = self.resolve_ci(rel_path)
            .ok_or(Os2Error::FILE_NOT_FOUND)?;
        self.enforce_sandbox(&resolved)?;
        Ok(resolved)
    }

    /// Resolve a path for creating a new file: parent must exist (case-insensitive),
    /// filename is preserved as-is.
    fn resolve_for_create(&self, rel_path: &str) -> VfsResult<PathBuf> {
        if rel_path.is_empty() {
            return Err(Os2Error::PATH_NOT_FOUND);
        }

        // Split into parent dir and filename
        let (parent_rel, filename) = match rel_path.rfind('/') {
            Some(pos) => (&rel_path[..pos], &rel_path[pos + 1..]),
            None => ("", rel_path),
        };

        // Validate filename length (HPFS: 254 chars max)
        if filename.len() > 254 {
            return Err(Os2Error::FILENAME_EXCED_RANGE);
        }

        let parent = if parent_rel.is_empty() {
            self.root.clone()
        } else {
            self.resolve_ci(parent_rel)
                .ok_or(Os2Error::PATH_NOT_FOUND)?
        };

        if !parent.is_dir() {
            return Err(Os2Error::PATH_NOT_FOUND);
        }

        // An entry that exists in another case is the same file (OS/2's
        // names are case-insensitive): never a second one beside it.
        let filename = resolve_component_case_insensitive(&parent, filename, &self.dir_cache)
            .unwrap_or_else(|| filename.to_string());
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
    /// checked to lie inside the drive and outside its sidecar folder.
    fn sandboxed_path(&self, path: &Path) -> VfsResult<PathBuf> {
        // For existing paths, canonicalize (follows symlinks) and check prefix
        let check_path = if path.exists() {
            path.canonicalize().map_err(|_| Os2Error::PATH_NOT_FOUND)?
        } else {
            // A dangling symbolic link is no new file: creating "through" it
            // would make the file at its target, wherever that lies.
            if path.symlink_metadata().is_ok() {
                warn!("SECURITY: Dangling link blocked: {}", path.display());
                return Err(Os2Error::ACCESS_DENIED);
            }
            // For new files, canonicalize the parent (which must exist)
            let parent = path.parent().ok_or(Os2Error::PATH_NOT_FOUND)?;
            if !parent.exists() {
                return Err(Os2Error::PATH_NOT_FOUND);
            }
            let canon_parent = parent.canonicalize().map_err(|_| Os2Error::PATH_NOT_FOUND)?;
            // Verify parent is within sandbox before joining filename
            if !canon_parent.starts_with(&self.root) {
                warn!("SECURITY: Parent path traversal blocked: {} (root={})",
                      canon_parent.display(), self.root.display());
                return Err(Os2Error::ACCESS_DENIED);
            }
            let filename = path.file_name().ok_or(Os2Error::PATH_NOT_FOUND)?;
            canon_parent.join(filename)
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

    /// The status of `host` (with metadata `meta`): the host's, with the
    /// hidden / system / archive attributes kept beside it (`file_attrs.rs`).
    fn status_at(&self, host: &Path, meta: &fs::Metadata) -> FileStatus {
        let mut s = metadata_to_file_status(meta);
        let stored = super::file_attrs::read(host, self.xattr_supported.load(Ordering::Relaxed));
        s.attributes = FileAttribute(super::file_attrs::apply(s.attributes.0, stored, meta.is_dir()));
        s
    }

    /// Keep the hidden / system / archive attributes of `attrs` for `host`.
    fn keep_attributes(&self, host: &Path, is_dir: bool, attrs: FileAttribute) -> VfsResult<()> {
        super::file_attrs::write(host, self.xattr_supported.load(Ordering::Relaxed), is_dir, attrs.0)
            .map_err(|_| Os2Error::ACCESS_DENIED)
    }

    /// Set all of `attrs` on `host` (metadata `meta`): read-only as the
    /// host's write bits, the rest kept beside it. An extended attribute
    /// needs write permission, so a read-only file is made writable for the
    /// moment, and its final permissions come last.
    fn apply_attributes(&self, host: &Path, meta: &fs::Metadata, attrs: FileAttribute) -> VfsResult<()> {
        use std::os::unix::fs::PermissionsExt;
        let was = meta.permissions();
        let unlocked = !meta.is_dir() && was.readonly() && self.xattr_supported.load(Ordering::Relaxed);
        if unlocked {
            fs::set_permissions(host, fs::Permissions::from_mode(was.mode() | 0o200))
                .map_err(|e| Self::map_io_error(&e))?;
        }
        let kept = self.keep_attributes(host, meta.is_dir(), attrs);
        let last = requested_permissions(meta, attrs).or(unlocked.then_some(was));
        if let Some(perm) = last {
            fs::set_permissions(host, perm).map_err(|e| Self::map_io_error(&e))?;
        }
        kept
    }

    /// A file opened for writing is archived again (when its archive
    /// attribute was cleared).
    fn mark_archived(&self, host: &Path) {
        let xattr = self.xattr_supported.load(Ordering::Relaxed);
        if let Some(a) = super::file_attrs::read(host, xattr)
            && a & FileAttribute::ARCHIVE.0 == 0 {
            let _ = super::file_attrs::write(host, xattr, false, a | FileAttribute::ARCHIVE.0);
        }
    }

    /// The sidecar files of `host` (its EAs and its attributes; only used
    /// without extended attributes).
    fn sidecars(host: &Path) -> [Option<PathBuf>; 2] {
        [sidecar_ea_path(host), super::file_attrs::sidecar_path(host)]
    }

    /// Move `old`'s sidecars to `new` (a rename), when they are files.
    fn move_sidecars(&self, old: &Path, new: &Path) {
        if self.xattr_supported.load(Ordering::Relaxed) { return; }
        for (from, to) in Self::sidecars(old).into_iter().zip(Self::sidecars(new)) {
            if let (Some(from), Some(to)) = (from, to) && from.is_file() {
                if let Some(dir) = to.parent() && !dir.is_dir() { let _ = self.beneath.mkdir(dir, 0o777); }
                let _ = self.beneath.rename(&from, &to);
            }
        }
    }

    /// Remove `host`'s sidecars (a delete).
    fn remove_sidecars(&self, host: &Path) {
        if self.xattr_supported.load(Ordering::Relaxed) { return; }
        for side in Self::sidecars(host).into_iter().flatten() {
            if side.symlink_metadata().is_ok() { let _ = self.beneath.unlink(&side, false); }
        }
    }

    /// Convert a std::io::Error to an Os2Error.
    fn map_io_error(e: &std::io::Error) -> Os2Error {
        use std::io::ErrorKind;
        match e.kind() {
            ErrorKind::NotFound => Os2Error::FILE_NOT_FOUND,
            ErrorKind::PermissionDenied => Os2Error::ACCESS_DENIED,
            ErrorKind::AlreadyExists => Os2Error::FILE_EXISTS,
            ErrorKind::DirectoryNotEmpty => Os2Error::DIRECTORY_NOT_EMPTY,
            _ => {
                // Check for disk full via raw OS error
                if let Some(os_err) = e.raw_os_error() {
                    if os_err == libc::ENOSPC { return Os2Error::DISK_FULL; }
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

    /// Get a single extended attribute from a host path via xattr.
    fn xattr_get_ea(host_path: &Path, ea_name: &str) -> VfsResult<EaEntry> {
        let xattr_name = format!("{}{}", Self::EA_XATTR_PREFIX, ea_name);
        let c_path = CString::new(host_path.as_os_str().as_encoded_bytes())
            .map_err(|_| Os2Error::INVALID_PARAMETER)?;
        let c_xattr = CString::new(xattr_name.as_bytes())
            .map_err(|_| Os2Error::INVALID_PARAMETER)?;

        // First call: get size
        let size = unsafe {
            libc::getxattr(c_path.as_ptr(), c_xattr.as_ptr(), std::ptr::null_mut(), 0)
        };
        if size < 0 {
            let errno = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
            return if errno == libc::ENODATA || errno == libc::ENOTSUP {
                Err(Os2Error::EA_NOT_FOUND)
            } else {
                Err(Os2Error::ACCESS_DENIED)
            };
        }
        if size == 0 {
            return Ok(EaEntry { name: ea_name.to_string(), value: Vec::new(), flags: 0 });
        }

        // Second call: get data
        let mut buf = vec![0u8; size as usize];
        let got = unsafe {
            libc::getxattr(c_path.as_ptr(), c_xattr.as_ptr(),
                          buf.as_mut_ptr() as *mut libc::c_void, buf.len())
        };
        if got < 0 {
            return Err(Os2Error::ACCESS_DENIED);
        }
        buf.truncate(got as usize);

        // First byte is flags, rest is value
        let flags = if !buf.is_empty() { buf[0] } else { 0 };
        let value = if buf.len() > 1 { buf[1..].to_vec() } else { Vec::new() };

        Ok(EaEntry { name: ea_name.to_string(), value, flags })
    }

    /// Set a single extended attribute on a host path via xattr.
    fn xattr_set_ea(host_path: &Path, ea: &EaEntry) -> VfsResult<()> {
        let xattr_name = format!("{}{}", Self::EA_XATTR_PREFIX, ea.name);
        let c_path = CString::new(host_path.as_os_str().as_encoded_bytes())
            .map_err(|_| Os2Error::INVALID_PARAMETER)?;
        let c_xattr = CString::new(xattr_name.as_bytes())
            .map_err(|_| Os2Error::INVALID_PARAMETER)?;

        // Encode: [flags_u8][value_bytes...]
        let mut data = Vec::with_capacity(1 + ea.value.len());
        data.push(ea.flags);
        data.extend_from_slice(&ea.value);

        let rc = unsafe {
            libc::setxattr(c_path.as_ptr(), c_xattr.as_ptr(),
                          data.as_ptr() as *const libc::c_void, data.len(), 0)
        };
        if rc < 0 {
            let errno = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
            return if errno == libc::ENOTSUP {
                debug!("xattr not supported on {}, EA '{}' not stored",
                       host_path.display(), ea.name);
                Err(Os2Error::ACCESS_DENIED)
            } else if errno == libc::ENOSPC || errno == libc::E2BIG {
                Err(Os2Error::DISK_FULL)
            } else {
                Err(Os2Error::ACCESS_DENIED)
            };
        }
        Ok(())
    }

    /// Remove a single extended attribute from a host path.
    fn xattr_remove_ea(host_path: &Path, ea_name: &str) -> VfsResult<()> {
        let xattr_name = format!("{}{}", Self::EA_XATTR_PREFIX, ea_name);
        let c_path = CString::new(host_path.as_os_str().as_encoded_bytes())
            .map_err(|_| Os2Error::INVALID_PARAMETER)?;
        let c_xattr = CString::new(xattr_name.as_bytes())
            .map_err(|_| Os2Error::INVALID_PARAMETER)?;

        let rc = unsafe { libc::removexattr(c_path.as_ptr(), c_xattr.as_ptr()) };
        if rc < 0 {
            let errno = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
            if errno != libc::ENODATA {
                return Err(Os2Error::ACCESS_DENIED);
            }
        }
        Ok(())
    }

    /// List all OS/2 extended attributes on a host path.
    fn xattr_list_eas(host_path: &Path) -> VfsResult<Vec<EaEntry>> {
        let c_path = CString::new(host_path.as_os_str().as_encoded_bytes())
            .map_err(|_| Os2Error::INVALID_PARAMETER)?;

        // First call: get buffer size
        let size = unsafe { libc::listxattr(c_path.as_ptr(), std::ptr::null_mut(), 0) };
        if size < 0 {
            let errno = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
            if errno == libc::ENOTSUP {
                return Ok(Vec::new());
            }
            return Err(Os2Error::ACCESS_DENIED);
        }
        if size == 0 {
            return Ok(Vec::new());
        }

        // Second call: get names (null-separated list)
        let mut buf = vec![0u8; size as usize];
        let got = unsafe {
            libc::listxattr(c_path.as_ptr(), buf.as_mut_ptr() as *mut libc::c_char, buf.len())
        };
        if got < 0 {
            return Err(Os2Error::ACCESS_DENIED);
        }
        buf.truncate(got as usize);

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
                && let Ok(ea) = Self::xattr_get_ea(host_path, ea_name) {
                    eas.push(ea);
            }
        }

        Ok(eas)
    }
}

impl VfsBackend for HostDirBackend {
    fn open(
        &self,
        path: &str,
        mode: OpenMode,
        sharing: SharingMode,
        flags: OpenFlags,
        _attributes: FileAttribute,
    ) -> VfsResult<(VfsFileHandle, OpenAction)> {
        // Try case-insensitive resolution of existing file
        let existing = self.resolve_ci(path);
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
                return Err(Os2Error::FILE_EXISTS);
            }
            // File does not exist
            (None, _, NewAction::Create) => {
                let p = self.resolve_for_create(path)?;
                (p, OpenAction::Created)
            }
            (None, _, NewAction::Fail) => {
                return Err(Os2Error::FILE_NOT_FOUND);
            }
        };

        // Check sharing mode compatibility
        let handle_id = self.alloc_id();
        {
            let mut sharing_table = self.sharing.lock().unwrap();
            sharing_table.check_and_add(&host_path, handle_id, mode, sharing)?;
        }

        // The open flags: creating or truncating needs write access on
        // Linux.
        let writes = mode != OpenMode::ReadOnly || action != OpenAction::Existed;
        let mut flags = match (mode, writes) {
            (OpenMode::WriteOnly, _) => libc::O_WRONLY,
            (OpenMode::ReadOnly, false) => libc::O_RDONLY,
            _ => libc::O_RDWR,
        };
        if action == OpenAction::Created { flags |= libc::O_CREAT; }
        if action == OpenAction::Replaced { flags |= libc::O_CREAT | libc::O_TRUNC; }

        // The checked canonical path, opened beneath the drive's root with
        // its last part not followed if it is a link: a link swapped in
        // after the check cannot lead outside the drive (code review
        // 2026-12-03; vfs_beneath.rs). A link the check already followed
        // is opened at its target.
        let open_path = self.sandboxed_path(&host_path).unwrap_or_else(|_| host_path.clone());
        let file = self.beneath.open_file(&open_path, flags, 0o666).map_err(|e| {
            // Clean up sharing table on failure
            let mut sharing_table = self.sharing.lock().unwrap();
            sharing_table.remove(&host_path, handle_id);
            Self::map_io_error(&e)
        })?;

        // Invalidate cache if we created or replaced a file
        if (action == OpenAction::Created || action == OpenAction::Replaced)
            && let Some(parent) = host_path.parent() {
                self.dir_cache.invalidate(parent);
        }
        // Writing archives the file again (its attribute was kept cleared).
        if mode != OpenMode::ReadOnly || action == OpenAction::Replaced {
            self.mark_archived(&host_path);
        }
        self.files.lock().unwrap().insert(handle_id, Arc::new(OpenFileState { file, host_path }));
        Ok((VfsFileHandle(handle_id), action))
    }

    fn close(&self, handle: VfsFileHandle) -> VfsResult<()> {
        let entry = self.files.lock().unwrap().remove(&handle.0)
            .ok_or(Os2Error::INVALID_HANDLE)?;
        self.sharing.lock().unwrap().remove(&entry.host_path, handle.0);
        Ok(())
    }

    // The I/O below runs on the open file's `Arc`, after the map's lock
    // (ADR-0168): `&File` reads, writes and seeks; the host file's one
    // position is the handle's, shared by the process's threads as OS/2's.
    fn read(&self, handle: VfsFileHandle, buf: &mut [u8]) -> VfsResult<usize> {
        let entry = self.open_file(handle)?;
        if !range_free_of_others_locks(&entry.file, buf.len(), false) {
            return Err(Os2Error::LOCK_VIOLATION);
        }
        (&entry.file).read(buf).map_err(|e| Self::map_io_error(&e))
    }

    fn write(&self, handle: VfsFileHandle, buf: &[u8]) -> VfsResult<usize> {
        let entry = self.open_file(handle)?;
        if !range_free_of_others_locks(&entry.file, buf.len(), true) {
            return Err(Os2Error::LOCK_VIOLATION);
        }
        (&entry.file).write(buf).map_err(|e| Self::map_io_error(&e))
    }

    fn seek(&self, handle: VfsFileHandle, offset: i64, mode: SeekMode) -> VfsResult<u64> {
        let entry = self.open_file(handle)?;
        let seek_from = match mode {
            SeekMode::Begin => SeekFrom::Start(offset as u64),
            SeekMode::Current => SeekFrom::Current(offset),
            SeekMode::End => SeekFrom::End(offset),
        };
        (&entry.file).seek(seek_from).map_err(|e| Self::map_io_error(&e))
    }

    fn set_file_size(&self, handle: VfsFileHandle, size: u64) -> VfsResult<()> {
        self.open_file(handle)?.file.set_len(size).map_err(|e| Self::map_io_error(&e))
    }

    fn flush(&self, handle: VfsFileHandle) -> VfsResult<()> {
        (&self.open_file(handle)?.file).flush().map_err(|e| Self::map_io_error(&e))
    }

    fn clone_host_file(&self, handle: VfsFileHandle) -> Option<File> {
        self.files.lock().unwrap().get(&handle.0)?.file.try_clone().ok()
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
            self.resolve_ci(dir_part)
                .ok_or(Os2Error::PATH_NOT_FOUND)?
        };
        self.enforce_sandbox(&dir_path)?;

        if !dir_path.is_dir() {
            return Err(Os2Error::PATH_NOT_FOUND);
        }

        // Collect all matching entries (wildcard + attribute filter), the
        // folder read beneath the drive's root (vfs_beneath.rs).
        let canon_dir = self.sandboxed_path(&dir_path)?;
        let listed = self.beneath.read_dir(&canon_dir).map_err(|e| Self::map_io_error(&e))?;
        let mut entries = Vec::new();

        for (name, meta) in listed {
            // The sidecar folder is never listed.
            if name.eq_ignore_ascii_case(super::file_attrs::SIDECAR_DIR) { continue; }
            if wildcard_match(file_pattern, &name) {
                let status = self.status_at(&dir_path.join(&name), &meta);
                if attributes_match(status.attributes, attr_filter) {
                    entries.push(DirEntry { name, status });
                }
            }
        }

        // Also check for "." and ".." if pattern matches
        // "." and ".." are directories, so they require DIRECTORY in the attr filter
        // A drive's root has no "." or ".." entries, as on OS/2 (code
        // review 2026-12-03: ".." there read the host directory above).
        let at_root = dir_path == self.root;
        if !at_root && wildcard_match(file_pattern, ".") && attr_filter.contains(FileAttribute::DIRECTORY)
            && let Ok(meta) = fs::metadata(&dir_path) {
                entries.insert(0, DirEntry {
                    name: ".".to_string(),
                    status: self.status_at(&dir_path, &meta),
                });
        }
        if !at_root && wildcard_match(file_pattern, "..") && attr_filter.contains(FileAttribute::DIRECTORY) {
            let parent = dir_path.parent().unwrap_or(&dir_path);
            if let Ok(meta) = fs::metadata(parent) {
                let insert_pos = if entries.first().is_some_and(|e| e.name == ".") { 1 } else { 0 };
                entries.insert(insert_pos, DirEntry {
                    name: "..".to_string(),
                    status: self.status_at(parent, &meta),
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
        let result = self.beneath.mkdir(&host_path, 0o777).map_err(|e| Self::map_io_error(&e));
        if result.is_ok()
            && let Some(parent) = host_path.parent() { self.dir_cache.invalidate(parent); }
        result
    }

    fn delete_dir(&self, path: &str) -> VfsResult<()> {
        let host_path = self.resolve_existing(path)?;
        // A folder holding only the sidecar folder is empty to OS/2: the
        // sidecars go first (only files, which are Warpine's).
        let side = host_path.join(super::file_attrs::SIDECAR_DIR);
        let canon = self.sandboxed_path(&host_path)?;
        let only_sidecars = self.beneath.read_dir(&canon).is_ok_and(|d| {
            d.iter().all(|e| e.0.eq_ignore_ascii_case(super::file_attrs::SIDECAR_DIR))
        });
        if only_sidecars && side.is_dir() && !side.is_symlink() {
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
        if fs::symlink_metadata(&host_path).is_ok_and(|m| m.is_file() && m.permissions().readonly()) {
            return Err(Os2Error::ACCESS_DENIED);
        }
        let result = self.beneath.unlink(&host_path, false).map_err(|e| Self::map_io_error(&e));
        if result.is_ok() {
            self.remove_sidecars(&host_path);
            if let Some(parent) = host_path.parent() { self.dir_cache.invalidate(parent); }
        }
        result
    }

    fn rename(&self, old_path: &str, new_path: &str) -> VfsResult<()> {
        let old_host = self.resolve_existing(old_path)?;
        // An existing target is replaced (the profiles' atomic save;
        // DosMove refuses it first, `DriveManager::rename_file`); the same
        // entry under another case is a rename that takes the caller's
        // spelling of the name (the Reference: DosMove "can be used to
        // change the case of a file").
        let same = self.resolve_existing(new_path).is_ok_and(|existing| existing == old_host);
        let new_host = match new_path.rsplit('/').next().filter(|n| same && !n.is_empty() && *n != "." && *n != "..") {
            Some(name) => old_host.with_file_name(name),
            None => self.resolve_for_create(new_path)?,
        };
        self.enforce_sandbox(&new_host)?;
        let result = self.beneath.rename(&old_host, &new_host).map_err(|e| Self::map_io_error(&e));
        if result.is_ok() {
            // EAs and attributes go with it (extended attributes do anyway).
            self.move_sidecars(&old_host, &new_host);
            if let Some(p) = old_host.parent() { self.dir_cache.invalidate(p); }
            if let Some(p) = new_host.parent() { self.dir_cache.invalidate(p); }
        }
        result
    }

    fn copy(&self, src_path: &str, dst_path: &str) -> VfsResult<()> {
        let src_host = self.resolve_existing(src_path)?;
        let dst_host = self.resolve_for_create(dst_path)?;
        self.beneath.copy(&src_host, &dst_host).map_err(|e| Self::map_io_error(&e))?;
        if let Some(parent) = dst_host.parent() { self.dir_cache.invalidate(parent); }
        Ok(())
    }

    fn query_path_info(&self, path: &str, _level: u32) -> VfsResult<FileStatus> {
        let host_path = self.resolve_existing(path)?;
        let meta = fs::metadata(&host_path).map_err(|e| Self::map_io_error(&e))?;
        Ok(self.status_at(&host_path, &meta))
    }

    fn query_file_info(&self, handle: VfsFileHandle, _level: u32) -> VfsResult<FileStatus> {
        let entry = self.open_file(handle)?;
        let meta = entry.file.metadata().map_err(|e| Self::map_io_error(&e))?;
        Ok(self.status_at(&entry.host_path, &meta))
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
        if let Some(times) = requested_file_times(info) {
            entry.file.set_times(times).map_err(|e| Self::map_io_error(&e))?;
        }
        let meta = entry.file.metadata().map_err(|e| Self::map_io_error(&e))?;
        self.apply_attributes(&entry.host_path, &meta, info.attributes)
    }

    /// Set the access and write times and the read-only attribute of a file
    /// or directory by path, as [`set_file_info`](Self::set_file_info) does.
    fn set_path_info(&self, path: &str, _level: u32, info: &FileStatus) -> VfsResult<()> {
        let host_path = self.resolve_existing(path)?;
        if let Some(times) = requested_file_times(info) {
            File::open(&host_path)
                .and_then(|f| f.set_times(times))
                .map_err(|e| Self::map_io_error(&e))?;
        }
        let meta = fs::metadata(&host_path).map_err(|e| Self::map_io_error(&e))?;
        self.apply_attributes(&host_path, &meta, info.attributes)
    }

    fn get_ea(&self, path: &str, name: &str) -> VfsResult<EaEntry> {
        let host_path = self.resolve_existing(path)?;
        if self.xattr_supported.load(Ordering::Relaxed) {
            Self::xattr_get_ea(&host_path, name)
        } else {
            // Sidecar fallback
            let eas = sidecar_read_eas(&host_path);
            eas.into_iter().find(|e| e.name == name).ok_or(Os2Error::EA_NOT_FOUND)
        }
    }

    fn set_ea(&self, path: &str, ea: &EaEntry) -> VfsResult<()> {
        let host_path = self.resolve_existing(path)?;
        if self.xattr_supported.load(Ordering::Relaxed) {
            if ea.value.is_empty() && ea.flags == 0 {
                Self::xattr_remove_ea(&host_path, &ea.name)
            } else {
                Self::xattr_set_ea(&host_path, ea)
            }
        } else {
            // Sidecar fallback
            let mut eas = sidecar_read_eas(&host_path);
            eas.retain(|e| e.name != ea.name);
            if !ea.value.is_empty() || ea.flags != 0 {
                eas.push(ea.clone());
            }
            sidecar_write_eas(&host_path, &eas)
        }
    }

    fn enum_ea(&self, path: &str) -> VfsResult<Vec<EaEntry>> {
        let host_path = self.resolve_existing(path)?;
        if self.xattr_supported.load(Ordering::Relaxed) {
            Self::xattr_list_eas(&host_path)
        } else {
            Ok(sidecar_read_eas(&host_path))
        }
    }

    fn query_fs_info_alloc(&self) -> VfsResult<FsAllocate> {
        // SAFETY: statvfs is plain old data; all-zero bytes are a valid value.
        let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
        let c_path = std::ffi::CString::new(self.root.to_string_lossy().as_bytes())
            .map_err(|_| Os2Error::PATH_NOT_FOUND)?;
        // SAFETY: c_path is a NUL-terminated string that outlives the call,
        // and stat is a valid, writable statvfs.
        let rc = unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) };
        if rc != 0 {
            return Err(Os2Error::ACCESS_DENIED);
        }
        Ok(fs_allocation(stat.f_frsize as u64, stat.f_blocks as u64, stat.f_bavail as u64))
    }

    fn query_fs_info_volume(&self) -> VfsResult<FsVolumeInfo> {
        // Try to read volume label from .vol_label file
        let label_path = self.root.join(".vol_label");
        let label = fs::read_to_string(&label_path)
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| "OS2".to_string());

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
        let label_path = self.root.join(".vol_label");
        fs::write(&label_path, label).map_err(|e| Self::map_io_error(&e))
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
        use std::os::unix::io::AsRawFd;

        let files = self.files.lock().unwrap();
        let entry = files.get(&handle.0).ok_or(Os2Error::INVALID_HANDLE)?;
        let fd = entry.file.as_raw_fd();
        // SAFETY: F_GETFL on our own open descriptor.
        let writable = unsafe { libc::fcntl(fd, libc::F_GETFL) } & libc::O_ACCMODE != libc::O_RDONLY;
        let set = |kind: i32, range: &FileLockRange| {
            let flock = libc::flock {
                l_type: kind as i16,
                l_whence: libc::SEEK_SET as i16,
                l_start: off_t_of(range.offset),
                l_len: off_t_of(range.length),
                l_pid: 0,
            };
            // SAFETY: a live flock for the call; OFD locks need l_pid 0.
            unsafe { libc::fcntl(fd, libc::F_OFD_SETLK, &flock) }
        };

        for range in unlock {
            if set(libc::F_UNLCK, range) < 0 {
                return Err(Os2Error::LOCK_VIOLATION);
            }
        }
        let kind = if shared || !writable { libc::F_RDLCK } else { libc::F_WRLCK };
        for range in lock {
            if set(kind, range) < 0 {
                let errno = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
                if errno == libc::EACCES || errno == libc::EAGAIN {
                    return Err(Os2Error::LOCK_VIOLATION);
                }
                return Err(Os2Error::ACCESS_DENIED);
            }
        }

        Ok(())
    }

    /// The host file of `rel_path`, inside the drive's directory only (the
    /// same sandbox check as opening it: `..` on a kernel-casefolded
    /// directory or a symbolic link cannot lead outside).
    fn to_host_path(&self, rel_path: &str) -> Option<std::path::PathBuf> {
        self.resolve_existing(rel_path).ok()
    }

    fn to_host_path_for_create(&self, rel_path: &str) -> Option<std::path::PathBuf> {
        self.resolve_for_create(rel_path).ok()
    }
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
        let (tmp, _backend) = create_temp_backend();
        // Create a file with mixed case
        let test_file = tmp.path().join("HelloWorld.TXT");
        File::create(&test_file).unwrap();

        // Should find it with different casing
        let cache = DirCache::new();
        let resolved = resolve_path_case_insensitive_cached(tmp.path(), "helloworld.txt", &cache);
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
        backend.copy("src.txt", "OLD.TXT").unwrap();
        assert_eq!(fs::read(tmp.path().join("Old.txt")).unwrap(), b"new");
        assert!(!tmp.path().join("OLD.TXT").exists(), "no second file");
        assert_eq!(backend.resolve_for_create("old.TXT").unwrap(), tmp.path().canonicalize().unwrap().join("Old.txt"));
    }

    /// A file made outside the backend after its directory was cached is
    /// found at once, in any case.
    #[test]
    fn a_file_made_after_caching_is_found() {
        let (tmp, _backend) = create_temp_backend();
        File::create(tmp.path().join("Old.txt")).unwrap();
        let cache = DirCache::new();
        assert!(resolve_path_case_insensitive_cached(tmp.path(), "old.txt", &cache).is_some());
        File::create(tmp.path().join("New.TXT")).unwrap();
        let found = resolve_path_case_insensitive_cached(tmp.path(), "NEW.txt", &cache);
        assert_eq!(found, Some(tmp.path().join("New.TXT")));
        assert!(resolve_path_case_insensitive_cached(tmp.path(), "none.txt", &cache).is_none());
    }

    #[test]
    fn test_case_insensitive_nested() {
        let (tmp, _backend) = create_temp_backend();
        fs::create_dir(tmp.path().join("MyDir")).unwrap();
        File::create(tmp.path().join("MyDir/Test.Txt")).unwrap();

        let cache = DirCache::new();
        let resolved = resolve_path_case_insensitive_cached(tmp.path(), "mydir/test.txt", &cache);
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

        backend.copy("src.txt", "dst.txt").unwrap();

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

    #[test]
    fn test_sharing_compatibility() {
        // DenyNone allows anything
        assert!(is_sharing_compatible(
            OpenMode::ReadWrite, SharingMode::DenyNone,
            OpenMode::ReadWrite, SharingMode::DenyNone,
        ));

        // DenyReadWrite blocks everything
        assert!(!is_sharing_compatible(
            OpenMode::ReadOnly, SharingMode::DenyReadWrite,
            OpenMode::ReadOnly, SharingMode::DenyNone,
        ));

        // DenyWrite allows read-only
        assert!(is_sharing_compatible(
            OpenMode::ReadOnly, SharingMode::DenyWrite,
            OpenMode::ReadOnly, SharingMode::DenyNone,
        ));

        // DenyWrite blocks write
        assert!(!is_sharing_compatible(
            OpenMode::ReadOnly, SharingMode::DenyWrite,
            OpenMode::WriteOnly, SharingMode::DenyNone,
        ));
    }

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

    #[test]
    fn test_file_lock_invalid_handle() {
        let (_tmp, backend) = create_temp_backend();

        let lock_range = FileLockRange { offset: 0, length: 10 };
        let result = backend.set_file_locks(VfsFileHandle(999), &[], &[lock_range], false);
        assert_eq!(result.unwrap_err(), Os2Error::INVALID_HANDLE);
    }

    // ── Sidecar EA fallback ──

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
}
