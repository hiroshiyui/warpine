// SPDX-License-Identifier: GPL-3.0-or-later

//! A Warpine Application Package as a read-only folder (ADR-0165, item 2;
//! step 2a): [`PackageBackend`] serves a package's entries through the VFS,
//! and [`MountedBackend`] puts it inside another drive's tree at a mount
//! point (`C:\WARPINE\PACKAGES\<ID>`), the rest of the drive going to that
//! drive's own backend.
//!
//! The package was checked when it was parsed (`wap::zip`, the same reader
//! `wap verify` uses): its names are safe, unique case-insensitively, and
//! its entries bounded. A file is inflated and its CRC checked when it is
//! opened. Every change is refused with `ERROR_WRITE_PROTECT`, as on
//! read-only media (Warpine's choice, unverified). Names compare
//! case-insensitively, as on HPFS.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use super::vfs::{DirEntry, EaEntry, FileAttribute, FileLockRange, FileStatus, FsAllocate, FsVolumeInfo, OpenAction,
                 OpenFlags, OpenMode, Os2Error, SeekMode, SharingMode, VfsBackend, VfsFileHandle, VfsFindHandle,
                 VfsResult, ExistAction};
use super::names::wildcard_match;
use super::vfs_hostdir::attributes_match;
use super::MutexExt;
use crate::wap::zip;

/// A file or folder of the package.
struct Node {
    /// Its last name part, as the package spells it.
    name: String,
    /// The entry's index, `None` for a folder.
    entry: Option<usize>,
    size: u64,
}

/// An open file: its contents and position.
struct OpenFile {
    data: Arc<Vec<u8>>,
    pos: u64,
}

/// A package's entries as a read-only volume.
pub struct PackageBackend {
    data: Vec<u8>,
    entries: Vec<zip::Entry>,
    /// Folded path (no leading or trailing `/`; "" the root) → node.
    nodes: BTreeMap<String, Node>,
    files: Mutex<HashMap<u64, OpenFile>>,
    /// Each entry's inflated bytes while an open file holds them, shared
    /// by every open of it (code review, round five: each open inflated
    /// its own copy, and a guest can write a `.WAP` to its drive).
    inflated: Mutex<HashMap<usize, std::sync::Weak<Vec<u8>>>>,
    finds: Mutex<HashMap<u64, (Vec<DirEntry>, usize)>>,
    next: Mutex<u64>,
}

/// The status a package's files and folders report: read-only, with the
/// date the packager gives every entry (1980-01-01, `wap`'s fixed date).
fn status(node: &Node) -> FileStatus {
    let date = (1 << 5) | 1;
    let attributes = if node.entry.is_none() { FileAttribute(FileAttribute::DIRECTORY.0 | FileAttribute::READONLY.0) }
                     else { FileAttribute::READONLY };
    FileStatus { creation_date: date, last_access_date: date, last_write_date: date,
                 file_size: node.size, file_alloc: node.size, attributes, ..FileStatus::default() }
}

/// A relative path as the nodes are keyed: `/`-separated, folded.
fn key(path: &str) -> String {
    zip::fold(path.trim_matches('/'))
}

impl PackageBackend {
    /// A volume of package `data`; an error when it is no valid package.
    pub fn new(data: Vec<u8>) -> Result<PackageBackend, zip::ZipError> {
        let entries = zip::Archive::parse(&data)?.into_entries();
        let mut nodes = BTreeMap::new();
        nodes.insert(String::new(), Node { name: String::new(), entry: None, size: 0 });
        for (i, e) in entries.iter().enumerate() {
            let path = e.name.trim_end_matches('/');
            // Every folder above it, implied or listed.
            let parts: Vec<&str> = path.split('/').collect();
            for depth in 1..parts.len() {
                let dir = parts[..depth].join("/");
                nodes.entry(zip::fold(&dir)).or_insert(Node { name: parts[depth - 1].to_string(), entry: None, size: 0 });
            }
            let name = parts.last().copied().unwrap_or_default().to_string();
            let node = if e.is_dir() { Node { name, entry: None, size: 0 } } else { Node { name, entry: Some(i), size: e.size } };
            // A file named as a folder is (a folder entry's own `/`) cannot
            // be told apart: the reader refused duplicates already.
            nodes.insert(zip::fold(path), node);
        }
        Ok(PackageBackend { data, entries, nodes, files: Mutex::default(), inflated: Mutex::default(), finds: Mutex::default(), next: Mutex::new(1) })
    }

    fn next_id(&self) -> u64 {
        let mut n = self.next.lock_or_recover();
        *n += 1;
        *n
    }

    fn node(&self, path: &str) -> Option<&Node> {
        self.nodes.get(&key(path))
    }

    /// FILE_NOT_FOUND when the folder holding `path` exists, else
    /// PATH_NOT_FOUND.
    fn missing(&self, path: &str) -> Os2Error {
        let k = key(path);
        let parent = k.rsplit_once('/').map_or("", |(p, _)| p);
        if self.nodes.get(parent).is_some_and(|n| n.entry.is_none()) { Os2Error::FILE_NOT_FOUND } else { Os2Error::PATH_NOT_FOUND }
    }
}

/// Most bytes a package's open files hold inflated at once, every entry
/// counted once however often it is open (Warpine's own bound, unverified;
/// code review, round five).
pub const MAX_INFLATED_BYTES: u64 = 256 << 20;

impl PackageBackend {
    /// Entry `i` (`size` bytes inflated) for an open file: the bytes
    /// another open of it holds, else inflated now, within
    /// [`MAX_INFLATED_BYTES`] (`NOT_ENOUGH_MEMORY` past it).
    fn inflate(&self, i: usize, size: u64) -> VfsResult<Arc<Vec<u8>>> {
        self.inflate_within(i, size, MAX_INFLATED_BYTES)
    }

    /// [`Self::inflate`] within `cap` bytes.
    fn inflate_within(&self, i: usize, size: u64, cap: u64) -> VfsResult<Arc<Vec<u8>>> {
        let mut held = self.inflated.lock_or_recover();
        held.retain(|_, w| w.strong_count() > 0);
        if let Some(data) = held.get(&i).and_then(std::sync::Weak::upgrade) { return Ok(data); }
        let in_use: u64 = held.values().filter_map(std::sync::Weak::upgrade).map(|d| d.len() as u64).sum();
        if in_use.saturating_add(size) > cap { return Err(Os2Error::NOT_ENOUGH_MEMORY); }
        let data = Arc::new(zip::read_entry(&self.data, &self.entries[i]).map_err(|_| Os2Error::OPEN_FAILED)?);
        held.insert(i, Arc::downgrade(&data));
        Ok(data)
    }
}

impl VfsBackend for PackageBackend {
    fn open(&self, path: &str, mode: OpenMode, _sharing: SharingMode, flags: OpenFlags, _attributes: FileAttribute)
        -> VfsResult<(VfsFileHandle, OpenAction)> {
        let Some(node) = self.node(path) else {
            return Err(match flags.new_action {
                super::vfs::NewAction::Create => Os2Error::WRITE_PROTECT,
                super::vfs::NewAction::Fail => self.missing(path),
            });
        };
        let Some(i) = node.entry else { return Err(Os2Error::ACCESS_DENIED) };
        match flags.exist_action {
            ExistAction::Fail => return Err(Os2Error::OPEN_FAILED),
            ExistAction::Replace => return Err(Os2Error::WRITE_PROTECT),
            ExistAction::Open => {}
        }
        if mode != OpenMode::ReadOnly { return Err(Os2Error::WRITE_PROTECT); }
        let data = self.inflate(i, node.size)?;
        let id = self.next_id();
        self.files.lock_or_recover().insert(id, OpenFile { data, pos: 0 });
        Ok((VfsFileHandle(id), OpenAction::Existed))
    }

    fn close(&self, handle: VfsFileHandle) -> VfsResult<()> {
        self.files.lock_or_recover().remove(&handle.0).map(|_| ()).ok_or(Os2Error::INVALID_HANDLE)
    }

    fn read(&self, handle: VfsFileHandle, buf: &mut [u8]) -> VfsResult<usize> {
        let mut files = self.files.lock_or_recover();
        let f = files.get_mut(&handle.0).ok_or(Os2Error::INVALID_HANDLE)?;
        let start = usize::try_from(f.pos).unwrap_or(usize::MAX).min(f.data.len());
        let n = buf.len().min(f.data.len() - start);
        buf[..n].copy_from_slice(&f.data[start..start + n]);
        f.pos += n as u64;
        Ok(n)
    }

    fn write(&self, handle: VfsFileHandle, _buf: &[u8]) -> VfsResult<usize> {
        if !self.files.lock_or_recover().contains_key(&handle.0) { return Err(Os2Error::INVALID_HANDLE); }
        Err(Os2Error::ACCESS_DENIED)
    }

    fn seek(&self, handle: VfsFileHandle, offset: i64, mode: SeekMode) -> VfsResult<u64> {
        let mut files = self.files.lock_or_recover();
        let f = files.get_mut(&handle.0).ok_or(Os2Error::INVALID_HANDLE)?;
        let base = match mode { SeekMode::Begin => 0, SeekMode::Current => f.pos as i64, SeekMode::End => f.data.len() as i64 };
        let to = base.checked_add(offset).filter(|&p| p >= 0).ok_or(Os2Error(super::constants::ERROR_NEGATIVE_SEEK))?;
        f.pos = to as u64;
        Ok(f.pos)
    }

    fn set_file_size(&self, _handle: VfsFileHandle, _size: u64) -> VfsResult<()> { Err(Os2Error::ACCESS_DENIED) }

    fn flush(&self, _handle: VfsFileHandle) -> VfsResult<()> { Ok(()) }

    fn find_first(&self, pattern: &str, attributes: FileAttribute) -> VfsResult<(VfsFindHandle, DirEntry)> {
        let (dir, name_pattern) = pattern.rsplit_once('/').unwrap_or(("", pattern));
        let dir_key = key(dir);
        if !self.nodes.get(&dir_key).is_some_and(|n| n.entry.is_none()) { return Err(Os2Error::PATH_NOT_FOUND); }
        let prefix = if dir_key.is_empty() { String::new() } else { format!("{dir_key}/") };
        let mut found: Vec<DirEntry> = self.nodes.iter()
            .filter(|(k, _)| !k.is_empty() && k.strip_prefix(&prefix).is_some_and(|rest| !rest.contains('/')))
            .map(|(_, n)| DirEntry { name: n.name.clone(), status: status(n) })
            .filter(|e| wildcard_match(name_pattern, &e.name) && attributes_match(e.status.attributes, attributes))
            .collect();
        // A folder's own "." and "..", as HPFS lists them (not at the root).
        if !dir_key.is_empty() && attributes.contains(FileAttribute::DIRECTORY) {
            let folder = Node { name: String::new(), entry: None, size: 0 };
            for dot in ["..", "."] {
                if wildcard_match(name_pattern, dot) { found.insert(0, DirEntry { name: dot.to_string(), status: status(&folder) }); }
            }
        }
        if found.is_empty() { return Err(Os2Error::NO_MORE_FILES); }
        let first = found[0].clone();
        let id = self.next_id();
        self.finds.lock_or_recover().insert(id, (found, 1));
        Ok((VfsFindHandle(id), first))
    }

    fn find_next(&self, handle: VfsFindHandle) -> VfsResult<DirEntry> {
        let mut finds = self.finds.lock_or_recover();
        let (list, at) = finds.get_mut(&handle.0).ok_or(Os2Error::INVALID_HANDLE)?;
        let e = list.get(*at).cloned().ok_or(Os2Error::NO_MORE_FILES)?;
        *at += 1;
        Ok(e)
    }

    fn find_unread(&self, handle: VfsFindHandle, count: usize) -> VfsResult<()> {
        let mut finds = self.finds.lock_or_recover();
        let (_, at) = finds.get_mut(&handle.0).ok_or(Os2Error::INVALID_HANDLE)?;
        *at = at.saturating_sub(count);
        Ok(())
    }

    fn find_close(&self, handle: VfsFindHandle) -> VfsResult<()> {
        self.finds.lock_or_recover().remove(&handle.0).map(|_| ()).ok_or(Os2Error::INVALID_HANDLE)
    }

    fn create_dir(&self, _path: &str) -> VfsResult<()> { Err(Os2Error::WRITE_PROTECT) }
    fn delete_dir(&self, _path: &str) -> VfsResult<()> { Err(Os2Error::WRITE_PROTECT) }
    fn delete(&self, _path: &str) -> VfsResult<()> { Err(Os2Error::WRITE_PROTECT) }
    fn rename(&self, _old: &str, _new: &str) -> VfsResult<()> { Err(Os2Error::WRITE_PROTECT) }

    fn query_path_info(&self, path: &str, _level: u32) -> VfsResult<FileStatus> {
        self.node(path).map(status).ok_or_else(|| self.missing(path))
    }

    fn query_file_info(&self, handle: VfsFileHandle, _level: u32) -> VfsResult<FileStatus> {
        let files = self.files.lock_or_recover();
        let f = files.get(&handle.0).ok_or(Os2Error::INVALID_HANDLE)?;
        let len = f.data.len() as u64;
        Ok(status(&Node { name: String::new(), entry: Some(0), size: len }))
    }

    fn set_file_info(&self, _h: VfsFileHandle, _level: u32, _info: &FileStatus) -> VfsResult<()> { Err(Os2Error::WRITE_PROTECT) }
    fn set_path_info(&self, _path: &str, _level: u32, _info: &FileStatus) -> VfsResult<()> { Err(Os2Error::WRITE_PROTECT) }

    /// A package's files carry no extended attributes.
    fn get_ea(&self, path: &str, _name: &str) -> VfsResult<EaEntry> {
        self.node(path).ok_or_else(|| self.missing(path))?;
        Err(Os2Error::EA_NOT_FOUND)
    }

    fn set_ea(&self, _path: &str, _ea: &EaEntry) -> VfsResult<()> { Err(Os2Error::WRITE_PROTECT) }

    fn enum_ea(&self, path: &str) -> VfsResult<Vec<EaEntry>> {
        self.node(path).ok_or_else(|| self.missing(path))?;
        Ok(Vec::new())
    }

    fn query_fs_info_alloc(&self) -> VfsResult<FsAllocate> {
        let total: u64 = self.entries.iter().map(|e| e.size).sum();
        Ok(FsAllocate { id_filesystem: 0, sectors_per_unit: 1, total_units: total.div_ceil(512).min(u64::from(u32::MAX)) as u32,
                        available_units: 0, bytes_per_sector: 512 })
    }

    fn query_fs_info_volume(&self) -> VfsResult<FsVolumeInfo> {
        Ok(FsVolumeInfo { serial_number: 0, label: "PACKAGE".into() })
    }

    fn set_fs_info_volume(&self, _label: &str) -> VfsResult<()> { Err(Os2Error::WRITE_PROTECT) }

    fn fs_name(&self) -> &str { "WAP" }

    fn set_file_locks(&self, handle: VfsFileHandle, _unlock: &[FileLockRange], _lock: &[FileLockRange], _shared: bool) -> VfsResult<()> {
        // Nothing can change a package's files: every lock holds at once.
        if self.files.lock_or_recover().contains_key(&handle.0) { Ok(()) } else { Err(Os2Error::INVALID_HANDLE) }
    }

    fn convert_file_lock(&self, handle: VfsFileHandle, range: FileLockRange, shared: bool) -> VfsResult<()> {
        self.set_file_locks(handle, &[], &[range], shared)
    }
}

/// How many bits of a handle name the backend it belongs to: the base
/// drive's handles keep the low bits, a mount's carry its number above.
const MOUNT_SHIFT: u32 = 48;
const MOUNT_MASK: u64 = (1 << MOUNT_SHIFT) - 1;

/// The folder of drive C packages are mounted in, one folder per package
/// named by its ID (ADR-0165, item 2; Warpine's own, unverified).
pub const PACKAGES_FOLDER: &str = "WARPINE\\PACKAGES";
/// The folder of drive C holding each package's data folder, named by its
/// ID (ADR-0165, item 6; Warpine's own, unverified).
pub const DATA_FOLDER: &str = "WARPINE\\DATA";
/// The drive packages are mounted on (C:).
const PACKAGES_DRIVE: u8 = 2;

impl PackageBackend {
    /// The contents of file `path` in the package (`/` or `\\` between its
    /// parts, any case), when it is a file of at most `max` bytes.
    pub fn file(&self, path: &str, max: u64) -> Option<Vec<u8>> {
        let node = self.node(&path.replace('\\', "/")).filter(|n| n.size <= max)?;
        zip::read_entry(&self.data, self.entries.get(node.entry?)?).ok()
    }

    /// A package's manifest, read and checked (`WAP.TOML`).
    pub fn manifest(&self) -> Result<crate::wap::manifest::Manifest, String> {
        use crate::wap::manifest::{self, MANIFEST_NAME, MAX_MANIFEST};
        let node = self.node(MANIFEST_NAME).filter(|n| n.size <= MAX_MANIFEST as u64)
            .ok_or_else(|| format!("no {MANIFEST_NAME} in the package"))?;
        let entry = node.entry.and_then(|i| self.entries.get(i)).ok_or_else(|| format!("{MANIFEST_NAME} is a folder"))?;
        let bytes = zip::read_entry(&self.data, entry).map_err(|e| format!("{MANIFEST_NAME}: {e}"))?;
        let text = std::str::from_utf8(&bytes).map_err(|_| format!("{MANIFEST_NAME} is not UTF-8"))?;
        manifest::parse(text).map_err(|e| e.to_string())
    }
}

/// The extension of a package's file (ADR-0165).
pub const PACKAGE_EXTENSION: &str = ".WAP";

/// Package file `wap`, read whole (at most [`zip::MAX_TOTAL_SIZE`] bytes)
/// as a volume.
fn open_package_file(wap: &std::path::Path) -> std::io::Result<PackageBackend> {
    use std::io::Read;
    let mut data = Vec::new();
    std::fs::File::open(wap)?.take(zip::MAX_TOTAL_SIZE + 1).read_to_end(&mut data)?;
    if data.len() as u64 > zip::MAX_TOTAL_SIZE {
        return Err(std::io::Error::other("the package is too large"));
    }
    PackageBackend::new(data).map_err(|e| std::io::Error::other(format!("not a package: {e}")))
}

/// A program inside package file `wap`, named from outside the package
/// (ADR-0170 addendum: `C:\WARPINE\APPS\X.WAP\BIN\TOOL.EXE`): its path
/// in the package (`/` between its parts, spelled as the package spells
/// it), when `program` names a file there.
pub fn program_in_package(wap: &std::path::Path, program: &str) -> Option<String> {
    crate::wap::manifest::check_package_path(program).ok()?;
    let path = crate::wap::manifest::package_path(program);
    let backend = open_package_file(wap).ok()?;
    backend.node(&path).filter(|n| n.entry.is_some())?;
    Some(backend.spelled(&path).unwrap_or(path))
}

/// The contents of file `program` (a path in the package) in package
/// file `wap`, at most `max` bytes.
pub fn read_from_package(wap: &std::path::Path, program: &str, max: u64) -> std::io::Result<Vec<u8>> {
    open_package_file(wap)?.file(program, max)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, format!("{program} is not in the package")))
}

/// A package mounted for its program to run (ADR-0165, step 2b).
#[derive(Debug)]
pub struct MountedPackage {
    pub manifest: crate::wap::manifest::Manifest,
    /// The program's OS/2 path (`C:\WARPINE\PACKAGES\<ID>\PROG.EXE`).
    pub program: String,
    /// The package's folder (`C:\WARPINE\PACKAGES\<ID>`).
    pub folder: String,
    /// Its signatures, checked (step 7, ADR-0226).
    pub signed: crate::wap::sig::Checked,
    /// The package's DLLs, found by file name anywhere in it (item 3; one
    /// per module name, as `wap build` holds): module name (upper case,
    /// no `.DLL`) → OS/2 path.
    pub dlls: HashMap<String, String>,
}

impl PackageBackend {
    /// `path` (`/` between parts) as the package spells it, when it names
    /// an entry.
    fn spelled(&self, path: &str) -> Option<String> {
        let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
        (1..=parts.len()).map(|n| self.node(&parts[..n].join("/")).map(|node| node.name.clone()))
            .collect::<Option<Vec<_>>>().map(|names| names.join("/"))
    }

    /// The package's DLLs by module name, each at its path in the package
    /// (`/` between parts); the first of two of one name.
    fn dlls(&self) -> HashMap<String, String> {
        let mut dlls = HashMap::new();
        for e in self.entries.iter().filter(|e| !e.is_dir()) {
            let file = e.name.rsplit('/').next().unwrap_or(&e.name);
            if zip::fold(file).ends_with(".DLL") {
                dlls.entry(crate::wap::imports::module_key(file)).or_insert_with(|| e.name.clone());
            }
        }
        dlls
    }
}

/// The package that started this process, when one did: the ID of the
/// data folder its starter left writable in `GUEST_READ_ONLY_ENV`'s
/// `folders` (a package's process, or one it started, passes them on).
pub fn starter_package(folders: &str) -> Option<String> {
    let prefix = format!("C:\\{DATA_FOLDER}\\");
    folders.split(';').filter_map(|f| f.strip_prefix(super::inherit::GUEST_WRITABLE_MARK))
        .find_map(|f| f.get(..prefix.len()).filter(|p| p.eq_ignore_ascii_case(&prefix)).map(|_| f[prefix.len()..].to_string()))
}

/// Whether package `id` may start, `starter` (from [`starter_package`])
/// having started it (code review 2026-12-06). Another package's process
/// could write a `.WAP` of any unsigned ID and start it, taking that
/// package's data folder and profile; so a package started by another
/// must be the starter's own ID, or signed by the key its ID was already
/// held to (`pinned_before`, `package_keys`' `Standing::known`), which
/// only the package's author holds.
/// `allowed`: the user allowed `starter` to start `id` whatever its
/// signature (`start_allowed`, round eight K3).
pub fn may_start_from(starter: Option<&str>, id: &str, signed: &crate::wap::sig::Checked, pinned_before: bool,
                      allowed: bool) -> Result<(), String> {
    match starter {
        Some(s) if !s.eq_ignore_ascii_case(id) && !allowed
            && !(pinned_before && (signed.openpgp.is_some() || signed.old != crate::wap::sig::Status::Unsigned)) => Err(format!(
            "started by package {s}: another package may only start one signed by a key Warpine knows (run it \
             once yourself first), or one you allowed it to start: warpine {ALLOW_START_SWITCH} {} {id}",
            s.to_ascii_lowercase())),
        _ => Ok(()),
    }
}

/// `warpine --allow-package-start STARTER TARGET`: the user lets package
/// `STARTER` start package `TARGET`, signed or not (round eight K3).
pub const ALLOW_START_SWITCH: &str = "--allow-package-start";
/// `warpine --forbid-package-start STARTER TARGET`: takes it back.
pub const FORBID_START_SWITCH: &str = "--forbid-package-start";
/// The user's allowances, one `STARTER TARGET` line each, in the keys
/// directory (read only to packages' processes); not an ID's name, as
/// IDs start with a letter.
const ALLOWED_STARTS: &str = ".allowed-starts";
/// The most allowances kept (a longer file is read up to here).
const MAX_ALLOWED_STARTS: usize = 1024;
/// The most bytes of the allowances' file read: room for every allowance
/// of two IDs at their longest.
const MAX_ALLOWED_STARTS_BYTES: usize = MAX_ALLOWED_STARTS * (2 * crate::wap::manifest::MAX_ID + 2);

/// The allowances recorded in `dir`, lower-cased pairs; a line that is
/// not two IDs is left out.
fn allowed_starts(dir: &std::path::Path) -> Vec<(String, String)> {
    use std::io::Read;
    let mut data = Vec::new();
    let Ok(file) = std::fs::File::open(dir.join(ALLOWED_STARTS)) else { return Vec::new() };
    if file.take(MAX_ALLOWED_STARTS_BYTES as u64 + 1).read_to_end(&mut data).is_err() { return Vec::new(); }
    allowances_of(&data)
}

/// The allowances in the file's first bytes `data`: a line cut by the
/// bound is left out, as its second ID could be another's beginning.
fn allowances_of(data: &[u8]) -> Vec<(String, String)> {
    let whole = if data.len() > MAX_ALLOWED_STARTS_BYTES {
        let kept = &data[..MAX_ALLOWED_STARTS_BYTES];
        &kept[..kept.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1)]
    } else { data };
    let text = String::from_utf8_lossy(whole);
    text.lines().filter_map(allowance_of).take(MAX_ALLOWED_STARTS).collect()
}

/// The allowance in `line`, if it is one.
fn allowance_of(line: &str) -> Option<(String, String)> {
    let mut w = line.split_whitespace();
    let (a, b) = (w.next()?.to_ascii_lowercase(), w.next()?.to_ascii_lowercase());
    (w.next().is_none() && crate::wap::manifest::check_id(&a).is_ok() && crate::wap::manifest::check_id(&b).is_ok()).then_some((a, b))
}

/// Whether the user allowed package `starter` to start package `id`.
pub fn start_allowed(dir: &std::path::Path, starter: &str, id: &str) -> bool {
    let pair = (starter.to_ascii_lowercase(), id.to_ascii_lowercase());
    allowed_starts(dir).contains(&pair)
}

/// Record (`allow`) or take back the user's allowance for `starter` to
/// start `id`, under the keys directory's lock, the file replaced whole. The
/// file has no version: a line that is no allowance, a later Warpine's most
/// likely, stays as it is (ADR-0252).
pub fn set_start_allowed(dir: &std::path::Path, starter: &str, id: &str, allow: bool) -> Result<(), String> {
    // IDs are lower case; the user may type them otherwise.
    let (starter, id) = (&starter.to_ascii_lowercase(), &id.to_ascii_lowercase());
    for i in [starter, id] { crate::wap::manifest::check_id(i)?; }
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let lock = std::fs::File::open(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    lock.lock().map_err(|e| format!("{}: {e}", dir.display()))?;
    let pair = (starter.clone(), id.clone());
    let mut all: Vec<(String, String)> = allowed_starts(dir).into_iter().filter(|p| *p != pair).collect();
    if allow {
        if all.len() >= MAX_ALLOWED_STARTS { return Err(format!("at most {MAX_ALLOWED_STARTS} allowances")); }
        all.push(pair);
    }
    let others = match std::fs::read_to_string(dir.join(ALLOWED_STARTS)) {
        Ok(t) if t.len() > MAX_ALLOWED_STARTS_BYTES => return Err(format!("{}: too large", dir.join(ALLOWED_STARTS).display())),
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("{}: {e}", dir.join(ALLOWED_STARTS).display())),
    };
    let text: String = others.lines().filter(|l| !l.trim().is_empty() && allowance_of(l).is_none()).map(|l| format!("{l}\n"))
        .chain(all.iter().map(|(a, b)| format!("{a} {b}\n"))).collect();
    let tmp = dir.join(format!("{ALLOWED_STARTS}.new"));
    std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, dir.join(ALLOWED_STARTS)))
        .map_err(|e| format!("{}: {e}", dir.display()))
}

/// What Warpine's own process needs on drive C beside a package's grants
/// (step 6): the user and system profiles, saved by a file renamed into
/// place, and the system DLLs, in `C:\OS2` (read and write), and
/// `CONFIG.SYS` (read).
const WARPINE_OWN: [(&str, bool); 2] = [(SYSTEM_FOLDER, false), (CONFIG_SYS, true)];

/// The system's configuration file, read by packages and never changed
/// by them (`inherit::protect_from_guest`).
pub const CONFIG_SYS: &str = "C:\\CONFIG.SYS";
/// Warpine's own folder of profiles and system DLLs: writable to Landlock
/// for Warpine's saves, but kept from a package's guest in the drives
/// (`DriveManager::protect_from_guest`, ADR-0165 addendum).
pub const SYSTEM_FOLDER: &str = "C:\\OS2";
/// Warpine's own folder of the shell, the tools, packages and their data:
/// kept from a package's guest but for its own data folder (ADR-0165
/// addendum, code review 2026-12-06).
pub const WARPINE_FOLDER: &str = "C:\\WARPINE";

/// The folders a package's guest may not change, for
/// `inherit::protect_from_guest`: `C:\OS2` and `C:\WARPINE`, but for its
/// own data folder; other packages' data folders not even read, nor the
/// profiles' lock files (code review 2026-12-12: a package holding one
/// made every profile writer of the session wait).
pub fn kept_from_package(id: &str) -> String {
    use super::inherit::{GUEST_HIDDEN_MARK, GUEST_WRITABLE_MARK};
    format!("{SYSTEM_FOLDER};{GUEST_HIDDEN_MARK}{SYSTEM_FOLDER}\\{LOCK_FOLDER_NAME};{WARPINE_FOLDER};\
             {GUEST_HIDDEN_MARK}C:\\{DATA_FOLDER};{GUEST_WRITABLE_MARK}C:\\{DATA_FOLDER}\\{id}")
}

/// The folders kept from a program started with a permissions file
/// (ADR-0211 decision 6): Warpine's own, as from a package, with no data
/// folder of its own left to it.
pub fn kept_from_program() -> String {
    use super::inherit::GUEST_HIDDEN_MARK;
    format!("{SYSTEM_FOLDER};{GUEST_HIDDEN_MARK}{SYSTEM_FOLDER}\\{LOCK_FOLDER_NAME};{WARPINE_FOLDER}")
}

/// The profiles' lock folder in [`SYSTEM_FOLDER`] (`profile::lock`).
pub const LOCK_FOLDER_NAME: &str = "LOCKS";

/// What package `id` may do with file `path` that the Workplace Shell is
/// asked to open for it (ADR-0167 step 3, `WrpBusQueryCallerAccess`):
/// `WRPBUS_ACCESS_READ` and `_WRITE` flags. Within its data folder both;
/// within a write grant both, a read grant reading; nothing elsewhere in
/// `C:\WARPINE` (other packages' data, Warpine's programs), and only
/// reading in `C:\OS2` and `CONFIG.SYS`, which the drives keep from it. Every
/// folder and the file are compared by their real host names (links
/// followed, `std::fs::canonicalize`), so neither `..` nor a host link in a
/// granted folder leads out of it; a file that does not exist gives 0.
/// `resolve` maps an OS/2 path to its host path (the drive manager's
/// lock held only while it runs: the comparison reads the host's folders).
pub fn package_access(resolve: &dyn Fn(&str) -> Option<std::path::PathBuf>, id: &str, read: &[String], write: &[String],
                      path: &str) -> u32 {
    use super::bus_api::{WRPBUS_ACCESS_READ as READ, WRPBUS_ACCESS_WRITE as WRITE};
    let real = |os2: &str| {
        let os2 = if os2.len() == 2 { format!("{os2}\\") } else { os2.to_string() };
        resolve(&os2).and_then(|h| std::fs::canonicalize(h).ok())
    };
    let Some(file) = real(path) else { return 0 };
    let within = |os2: &str| real(os2).is_some_and(|d| file.starts_with(d));
    if within(&format!("C:\\{DATA_FOLDER}\\{id}")) { return READ | WRITE; }
    if within(WARPINE_FOLDER) { return 0; }
    let mut access = 0;
    if write.iter().any(|w| within(w)) { access |= READ | WRITE; }
    if read.iter().any(|r| within(r)) { access |= READ; }
    if within(SYSTEM_FOLDER) || within("C:\\CONFIG.SYS") { access &= !WRITE; }
    access
}

/// A package's own user profile, in its data folder (ADR-0165 addendum).
pub fn package_profile(id: &str) -> String {
    format!("C:\\{DATA_FOLDER}\\{id}\\OS2.INI")
}

/// Where the keys packages were first signed with are kept (step 7): in
/// Warpine's state directory but outside its crash directory, which every
/// confined process may write (code review 2026-12-06); `sandbox::policy`
/// gives it read only, so a package's process can check a key but never
/// change one. `None` without a state directory (neither
/// `XDG_STATE_HOME` nor `HOME`): no package runs then.
pub fn package_keys_dir() -> Option<std::path::PathBuf> {
    let crash = super::crash_dump::crash_dir();
    let mut name = crash.file_name()?.to_os_string();
    name.push("-package-keys");
    Some(crash.with_file_name(name)).filter(|d| d.is_absolute())
}

/// Whether a package's grants (`granted_host_paths`) would let it write
/// in folder `keys`, one of Warpine's own (the pinned keys; a write grant
/// of a drive holding Warpine's state directory, or of something in that
/// folder): such a package is not run.
pub fn grants_reach_keys(granted: &[(std::path::PathBuf, bool)], keys: &std::path::Path) -> bool {
    let keys = super::vfs::canonical_as_far_as_exists(keys);
    granted.iter().filter(|(_, read_only)| !read_only).any(|(path, _)| {
        let path = path.canonicalize().unwrap_or_else(|_| path.clone());
        keys.starts_with(&path) || path.starts_with(&keys)
    })
}

/// Whether a program's grants would let it write the file `kept` in its own
/// `folder`, itself or with the folder; what else is in the folder may be
/// granted.
pub fn grants_reach_file(granted: &[(std::path::PathBuf, bool)], folder: &std::path::Path, kept: &std::path::Path) -> bool {
    let (folder, kept) = (super::vfs::canonical_as_far_as_exists(folder), super::vfs::canonical_as_far_as_exists(kept));
    granted.iter().filter(|(_, read_only)| !read_only).any(|(path, _)| {
        let path = path.canonicalize().unwrap_or_else(|_| path.clone());
        folder.starts_with(&path) || path == kept
    })
}

/// `granted` with no write grant reaching into `guarded` (code review
/// 2026-12-06: a write grant of `C:\` let Landlock reach Warpine's own
/// programs in `C:\WARPINE`, which the unconfined Workplace Shell runs,
/// so only the drives' check kept a guest from them). A write grant of a
/// folder holding `guarded` becomes a read grant of it and write grants of
/// each of its entries but the one on the way to `guarded`, in turn
/// split; entries made later, and new files beside that way, are not
/// writable. A write grant inside `guarded` becomes read-only, except
/// `own` (the package's data folder) and what lies in it (code review
/// 2026-12-08: a grant of `C:\WARPINE\SHELL`, or of another drive whose
/// root is that folder on the host, kept Landlock's write access to
/// programs that unconfined processes run). Other grants stay as they are.
pub fn keep_writes_from(granted: Vec<(std::path::PathBuf, bool)>, guarded: &std::path::Path, own: Option<&std::path::Path>)
    -> Vec<(std::path::PathBuf, bool)> {
    let guarded = super::vfs::canonical_as_far_as_exists(guarded);
    let own = own.map(super::vfs::canonical_as_far_as_exists);
    let mut out = Vec::new();
    for (path, read_only) in granted {
        let canonical = path.canonicalize().unwrap_or_else(|_| path.clone());
        if !read_only && canonical.starts_with(&guarded) && canonical != guarded {
            let in_own = own.as_ref().is_some_and(|o| canonical.starts_with(o));
            out.push((path, !in_own));
            continue;
        }
        if read_only || !guarded.starts_with(&canonical) {
            out.push((path, read_only));
            continue;
        }
        // Down from the grant toward `guarded`: each folder on the way read
        // only, its other entries writable.
        let mut dir = canonical;
        out.push((dir.clone(), true));
        while dir != guarded {
            let Ok(entries) = std::fs::read_dir(&dir) else { break };
            let mut next = None;
            for entry in entries.flatten() {
                let child = entry.path();
                if guarded.starts_with(&child) { next = Some(child); } else { out.push((child, false)); }
            }
            match next {
                Some(n) => { dir = n; out.push((dir.clone(), true)); }
                None => break,
            }
        }
    }
    out
}

/// The host folders and files a package's process may reach (ADR-0165,
/// item 5; step 6), each with whether it is read-only, for its Landlock
/// rules in place of its drives: the folders its manifest lets it read
/// (read-only) and write, its data folder `data` (read and write), and
/// [`WARPINE_OWN`]. A drive (`D:`) is its root. Paths that lie on no drive
/// or do not exist are left out (Landlock needs them to exist), but the
/// folders of `permissions.create`, which are made first.
pub fn granted_host_paths(dm: &super::vfs::DriveManager, permissions: &crate::wap::manifest::Permissions, data: Option<&str>)
    -> Vec<(std::path::PathBuf, bool)> {
    // Format 4's `:create` folders, made before they are resolved
    // (ADR-0211); one that cannot be made is left out as any missing path.
    for path in &permissions.create {
        if let Some(drive) = path.bytes().next().and_then(|b| b.to_ascii_uppercase().checked_sub(b'A'))
            && let Err(e) = dm.make_folders(drive, path.get(2..).unwrap_or("")) {
            log::warn!("cannot make the granted folder {path}: {e:?}");
        }
    }
    let write = permissions.write.iter().map(|p| (p.as_str(), false));
    let read = permissions.read.iter().map(|p| (p.as_str(), true));
    // No data folder: a program with a permissions file (decision 6).
    let own = data.map(|d| (d, false)).into_iter().chain(WARPINE_OWN);
    write.chain(read).chain(own)
        .filter_map(|(path, read_only)| {
            let path = if path.len() == 2 { format!("{path}\\") } else { path.to_string() };
            // A drive mapped read-only (ADR-0204) stays so whatever the
            // manifest asks (code review 2026-12-17).
            let drive_read_only = path.bytes().next().and_then(|b| b.to_ascii_uppercase().checked_sub(b'A'))
                .and_then(|d| dm.drive_config(d)).is_some_and(|c| c.read_only);
            dm.resolve_to_host_path(&path).map(|host| (host, read_only || drive_read_only))
        })
        .collect()
}

/// Make package `id`'s data folder, `C:\WARPINE\DATA\<ID>`, where
/// missing, and make it the current drive and directory (ADR-0165, item 6;
/// step 4): its program starts there, whatever a parent gave. Gives the
/// folder's OS/2 path.
pub fn enter_data_folder(dm: &mut super::vfs::DriveManager, id: &str) -> Result<String, String> {
    let folder = format!("{DATA_FOLDER}\\{id}");
    let path = format!("C:\\{folder}");
    dm.make_folders(PACKAGES_DRIVE, &folder)
        .and_then(|()| dm.set_current_disk(PACKAGES_DRIVE + 1))
        .and_then(|()| dm.set_current_dir(&path))
        .map_err(|e| format!("cannot make the data folder {path}: {e}"))?;
    Ok(path)
}

/// The temporary folder of a package's process, in its data folder
/// (`C:\WARPINE\DATA\<ID>\TMP`, round nine follow-ups): the base
/// environment's `C:\TMP` is outside its grants, so the C runtime's
/// `tmpfile` / `tmpnam` would fail there. Made when missing.
pub fn make_temp_folder(dm: &super::vfs::DriveManager, id: &str) -> Result<String, String> {
    let folder = format!("{DATA_FOLDER}\\{id}\\{PACKAGE_TEMP_FOLDER}");
    let path = format!("C:\\{folder}");
    dm.make_folders(PACKAGES_DRIVE, &folder).map_err(|e| format!("cannot make the temporary folder {path}: {e}"))?;
    Ok(path)
}

/// The name of a package's temporary folder inside its data folder.
pub const PACKAGE_TEMP_FOLDER: &str = "TMP";

/// `env` with `TMP` naming `dir` (added when missing) and a `TEMP` there
/// too, names compared without case as OS/2's are.
pub fn with_temp_folder(env: Vec<Vec<u8>>, dir: &str) -> Vec<Vec<u8>> {
    let named = |s: &[u8], name: &[u8]| s.len() > name.len() && s[name.len()] == b'='
        && s[..name.len()].eq_ignore_ascii_case(name);
    let mut out: Vec<Vec<u8>> = env.into_iter().filter(|s| !named(s, b"TMP") && !named(s, b"TEMP")).collect();
    out.push(format!("TMP={dir}").into_bytes());
    out.push(format!("TEMP={dir}").into_bytes());
    out
}

/// Package `data`'s signatures, checked: with what is known of its
/// OpenPGP signer's key from other packages and imports (ADR-0226).
pub fn check_signatures(data: &[u8]) -> Result<crate::wap::sig::Checked, String> {
    let archive = zip::Archive::parse(data).map_err(|e| format!("not a package: {e}"))?;
    let known = |primary: &[u8; 32]| super::package_keys::PackageKeys::here().map_or(Ok(None), |keys| keys.certificate(primary));
    crate::wap::sig::check_all(&archive, &known, crate::wap::sig::now())
}

/// Package `data`'s manifest and signatures, checked, without mounting it.
pub fn inspect(data: Vec<u8>) -> Result<(crate::wap::manifest::Manifest, crate::wap::sig::Checked), String> {
    let signed = check_signatures(&data)?;
    let manifest = PackageBackend::new(data).map_err(|e| format!("not a package: {e}"))?.manifest()?;
    Ok((manifest, signed))
}

/// Package `data`'s manifest alone, its signatures not looked at: to find
/// a package among others before it is checked.
pub fn manifest_of(data: Vec<u8>) -> Result<crate::wap::manifest::Manifest, String> {
    PackageBackend::new(data).map_err(|e| format!("not a package: {e}"))?.manifest()
}

/// Mount package `data` on drive C at `C:\WARPINE\PACKAGES\<ID>` (ADR-0165,
/// step 2b): read and check its manifest, then mount it read-only. The
/// program to run is the manifest's, or `program` (a path in the package,
/// `/` or `\` between its parts: another program the package's process
/// started from it).
pub fn mount_package(dm: &mut super::vfs::DriveManager, data: Vec<u8>, program: Option<&str>)
    -> Result<MountedPackage, String> {
    // A signature that does not hold refuses the package (step 7).
    let signed = check_signatures(&data)?;
    let backend = PackageBackend::new(data).map_err(|e| format!("not a package: {e}"))?;
    let manifest = backend.manifest()?;
    let named = program.unwrap_or(&manifest.program);
    crate::wap::manifest::check_package_path(named)?;
    let program = crate::wap::manifest::package_path(named);
    let program = match backend.node(&program) {
        Some(node) if node.entry.is_some() => backend.spelled(&program).unwrap_or(program),
        _ => return Err(format!("the program {named} is not in the package")),
    };
    let point = format!("{PACKAGES_FOLDER}\\{}", manifest.id);
    let os2 = |p: &str| format!("C:\\{point}\\{}", p.replace('/', "\\"));
    let dlls = backend.dlls().into_iter().map(|(k, p)| (k, os2(&p))).collect();
    dm.mount_folder(PACKAGES_DRIVE, &point, Box::new(backend))
        .map_err(|e| format!("cannot mount the package at C:\\{point}: {e}"))?;
    Ok(MountedPackage { program: os2(&program), folder: format!("C:\\{point}"), manifest, signed, dlls })
}

/// A drive's backend with read-only folders mounted into its tree.
pub struct MountedBackend {
    base: std::sync::Arc<dyn VfsBackend>,
    /// (folded mount point without slashes at either end, its backend).
    mounts: Vec<(String, Box<dyn VfsBackend>)>,
}

impl MountedBackend {
    pub fn new(base: std::sync::Arc<dyn VfsBackend>) -> MountedBackend {
        MountedBackend { base, mounts: Vec::new() }
    }

    /// Mount `backend` at `point` (relative, `/`-separated, as the drive's
    /// paths are).
    pub fn mount(&mut self, point: &str, backend: Box<dyn VfsBackend>) {
        self.mounts.push((key(point), backend));
    }

    /// The backend `path` belongs to (0 the base, `i + 1` mount `i`) and
    /// the path within it.
    fn route<'p>(&self, path: &'p str) -> (usize, std::borrow::Cow<'p, str>) {
        // `..` and `.` resolved first, so `X/../<point>` reaches the mount
        // and `<point>/..` the base, never the mount point's host folder
        // behind the mount (code review 2026-12-06).
        let Some(normal) = super::vfs::normalize_rel_path(path) else { return (0, path.into()) };
        // A name's dots and spaces at the end are none of it (`names.rs`).
        let parts: Vec<&str> = normal.split('/').map(super::names::without_end).filter(|p| !p.is_empty()).collect();
        for (i, (point, _)) in self.mounts.iter().enumerate() {
            // Compared part by part, so a folding that changes a part's
            // length (a ligature, ß) cannot shift the rest.
            let point_parts: Vec<&str> = point.split('/').collect();
            if parts.len() >= point_parts.len()
                && parts.iter().zip(&point_parts).all(|(p, q)| zip::fold(p) == *q) {
                return (i + 1, parts[point_parts.len()..].join("/").into());
            }
        }
        (0, path.into())
    }

    fn backend(&self, which: usize) -> &dyn VfsBackend {
        if which == 0 { self.base.as_ref() } else { self.mounts[which - 1].1.as_ref() }
    }

    fn tag(which: usize, inner: u64) -> VfsResult<u64> {
        if inner > MOUNT_MASK { return Err(Os2Error::TOO_MANY_OPEN_FILES); }
        Ok(((which as u64) << MOUNT_SHIFT) | inner)
    }

    fn untag(&self, h: u64) -> VfsResult<(usize, u64)> {
        let which = (h >> MOUNT_SHIFT) as usize;
        if which > self.mounts.len() { return Err(Os2Error::INVALID_HANDLE); }
        Ok((which, h & MOUNT_MASK))
    }

    /// For a call naming two paths: both in the base, else the change is
    /// refused (a mount is read-only, and nothing moves across it).
    fn both_in_base(&self, a: &str, b: &str) -> VfsResult<()> {
        if self.route(a).0 == 0 && self.route(b).0 == 0 { Ok(()) } else { Err(Os2Error::WRITE_PROTECT) }
    }
}

impl VfsBackend for MountedBackend {
    fn open(&self, path: &str, mode: OpenMode, sharing: SharingMode, flags: OpenFlags, attributes: FileAttribute)
        -> VfsResult<(VfsFileHandle, OpenAction)> {
        let (w, rel) = self.route(path);
        let (h, action) = self.backend(w).open(&rel, mode, sharing, flags, attributes)?;
        Ok((VfsFileHandle(Self::tag(w, h.0)?), action))
    }
    fn close(&self, h: VfsFileHandle) -> VfsResult<()> {
        let (w, i) = self.untag(h.0)?;
        self.backend(w).close(VfsFileHandle(i))
    }
    fn read(&self, h: VfsFileHandle, buf: &mut [u8]) -> VfsResult<usize> {
        let (w, i) = self.untag(h.0)?;
        self.backend(w).read(VfsFileHandle(i), buf)
    }
    fn write(&self, h: VfsFileHandle, buf: &[u8]) -> VfsResult<usize> {
        let (w, i) = self.untag(h.0)?;
        self.backend(w).write(VfsFileHandle(i), buf)
    }
    fn seek(&self, h: VfsFileHandle, offset: i64, mode: SeekMode) -> VfsResult<u64> {
        let (w, i) = self.untag(h.0)?;
        self.backend(w).seek(VfsFileHandle(i), offset, mode)
    }
    fn set_file_size(&self, h: VfsFileHandle, size: u64) -> VfsResult<()> {
        let (w, i) = self.untag(h.0)?;
        self.backend(w).set_file_size(VfsFileHandle(i), size)
    }
    fn flush(&self, h: VfsFileHandle) -> VfsResult<()> {
        let (w, i) = self.untag(h.0)?;
        self.backend(w).flush(VfsFileHandle(i))
    }
    fn find_first(&self, pattern: &str, attributes: FileAttribute) -> VfsResult<(VfsFindHandle, DirEntry)> {
        let (w, rel) = self.route(pattern);
        let (h, e) = self.backend(w).find_first(&rel, attributes)?;
        Ok((VfsFindHandle(Self::tag(w, h.0)?), e))
    }
    fn find_next(&self, h: VfsFindHandle) -> VfsResult<DirEntry> {
        let (w, i) = self.untag(h.0)?;
        self.backend(w).find_next(VfsFindHandle(i))
    }
    fn find_unread(&self, h: VfsFindHandle, count: usize) -> VfsResult<()> {
        let (w, i) = self.untag(h.0)?;
        self.backend(w).find_unread(VfsFindHandle(i), count)
    }
    fn find_close(&self, h: VfsFindHandle) -> VfsResult<()> {
        let (w, i) = self.untag(h.0)?;
        self.backend(w).find_close(VfsFindHandle(i))
    }
    fn create_dir(&self, path: &str) -> VfsResult<()> {
        let (w, rel) = self.route(path);
        self.backend(w).create_dir(&rel)
    }
    fn delete_dir(&self, path: &str) -> VfsResult<()> {
        let (w, rel) = self.route(path);
        // The mount point itself stays while the package is mounted.
        if w != 0 && rel.is_empty() { return Err(Os2Error::ACCESS_DENIED); }
        self.backend(w).delete_dir(&rel)
    }
    fn delete(&self, path: &str) -> VfsResult<()> {
        let (w, rel) = self.route(path);
        self.backend(w).delete(&rel)
    }
    fn rename(&self, old: &str, new: &str) -> VfsResult<()> {
        self.both_in_base(old, new)?;
        self.base.rename(old, new)
    }
    fn rename_new(&self, old: &str, new: &str) -> VfsResult<()> {
        self.both_in_base(old, new)?;
        self.base.rename_new(old, new)
    }
    fn query_path_info(&self, path: &str, level: u32) -> VfsResult<FileStatus> {
        let (w, rel) = self.route(path);
        self.backend(w).query_path_info(&rel, level)
    }
    fn query_file_info(&self, h: VfsFileHandle, level: u32) -> VfsResult<FileStatus> {
        let (w, i) = self.untag(h.0)?;
        self.backend(w).query_file_info(VfsFileHandle(i), level)
    }
    fn set_file_info(&self, h: VfsFileHandle, level: u32, info: &FileStatus) -> VfsResult<()> {
        let (w, i) = self.untag(h.0)?;
        self.backend(w).set_file_info(VfsFileHandle(i), level, info)
    }
    fn set_path_info(&self, path: &str, level: u32, info: &FileStatus) -> VfsResult<()> {
        let (w, rel) = self.route(path);
        self.backend(w).set_path_info(&rel, level, info)
    }
    fn get_ea(&self, path: &str, name: &str) -> VfsResult<EaEntry> {
        let (w, rel) = self.route(path);
        self.backend(w).get_ea(&rel, name)
    }
    fn set_ea(&self, path: &str, ea: &EaEntry) -> VfsResult<()> {
        let (w, rel) = self.route(path);
        self.backend(w).set_ea(&rel, ea)
    }
    fn enum_ea(&self, path: &str) -> VfsResult<Vec<EaEntry>> {
        let (w, rel) = self.route(path);
        self.backend(w).enum_ea(&rel)
    }
    fn query_fs_info_alloc(&self) -> VfsResult<FsAllocate> { self.base.query_fs_info_alloc() }
    fn query_fs_info_volume(&self) -> VfsResult<FsVolumeInfo> { self.base.query_fs_info_volume() }
    fn set_fs_info_volume(&self, label: &str) -> VfsResult<()> { self.base.set_fs_info_volume(label) }
    fn fs_name(&self) -> &str { self.base.fs_name() }
    fn set_file_locks(&self, h: VfsFileHandle, unlock: &[FileLockRange], lock: &[FileLockRange], shared: bool) -> VfsResult<()> {
        let (w, i) = self.untag(h.0)?;
        self.backend(w).set_file_locks(VfsFileHandle(i), unlock, lock, shared)
    }
    fn convert_file_lock(&self, h: VfsFileHandle, range: FileLockRange, shared: bool) -> VfsResult<()> {
        let (w, i) = self.untag(h.0)?;
        self.backend(w).convert_file_lock(VfsFileHandle(i), range, shared)
    }
    fn read_at(&self, h: VfsFileHandle, offset: u64, buf: &mut [u8]) -> VfsResult<usize> {
        let (w, i) = self.untag(h.0)?;
        self.backend(w).read_at(VfsFileHandle(i), offset, buf)
    }
    fn write_at(&self, h: VfsFileHandle, offset: u64, buf: &[u8]) -> VfsResult<usize> {
        let (w, i) = self.untag(h.0)?;
        self.backend(w).write_at(VfsFileHandle(i), offset, buf)
    }
    fn allows(&self, path: &str, wanted: super::file_sharing::PathUse) -> bool {
        let (w, rel) = self.route(path);
        self.backend(w).allows(&rel, wanted)
    }
    fn to_host_path(&self, rel: &str) -> Option<std::path::PathBuf> {
        match self.route(rel) { (0, _) => self.base.to_host_path(rel), _ => None }
    }
    fn to_host_path_for_create(&self, rel: &str) -> Option<std::path::PathBuf> {
        match self.route(rel) { (0, _) => self.base.to_host_path_for_create(rel), _ => None }
    }
    fn place_on_host(&self, rel: &str) -> VfsResult<Option<std::path::PathBuf>> {
        match self.route(rel) { (0, _) => self.base.place_on_host(rel), _ => Ok(None) }
    }
    fn clone_host_file(&self, h: VfsFileHandle) -> Option<std::fs::File> {
        let (w, i) = self.untag(h.0).ok()?;
        if w == 0 { self.base.clone_host_file(VfsFileHandle(i)) } else { None }
    }
    fn adopt_host_file(&self, path: &str, file: std::fs::File, mode: OpenMode, sharing: SharingMode) -> VfsResult<VfsFileHandle> {
        match self.route(path) {
            (0, _) => Ok(VfsFileHandle(Self::tag(0, self.base.adopt_host_file(path, file, mode, sharing)?.0)?)),
            _ => Err(Os2Error::WRITE_PROTECT),
        }
    }
    fn inherit_host_file(&self, path: &str, file: std::fs::File, mode: OpenMode, sharing: SharingMode) -> VfsResult<VfsFileHandle> {
        match self.route(path) {
            (0, _) => Ok(VfsFileHandle(Self::tag(0, self.base.inherit_host_file(path, file, mode, sharing)?.0)?)),
            _ => Err(Os2Error::ACCESS_DENIED),
        }
    }
    fn open_host_file(&self, rel: &str, how: super::vfs::HostOpen) -> VfsResult<std::fs::File> {
        match self.route(rel) { (0, _) => self.base.open_host_file(rel, how), _ => Err(Os2Error::ACCESS_DENIED) }
    }
    fn show_names_in(&self, codepage: &std::sync::Arc<std::sync::atomic::AtomicU32>) { self.base.show_names_in(codepage) }
    fn data_file(&self, h: VfsFileHandle) -> Option<std::fs::File> {
        let (w, i) = self.untag(h.0).ok()?;
        if w == 0 { self.base.data_file(VfsFileHandle(i)) } else { None }
    }
    fn stream_file(&self, h: VfsFileHandle) -> Option<std::fs::File> {
        let (w, i) = self.untag(h.0).ok()?;
        if w == 0 { self.base.stream_file(VfsFileHandle(i)) } else { None }
    }
}

#[cfg(test)]
mod tests {
    /// ADR-0167 step 3: a package's access to a file the Shell would open
    /// for it, by real host names: its data folder and write grants both
    /// ways, read grants reading; nothing beside them, through `..`, or
    /// through a host link out of a grant; nothing in another package's
    /// data, and only reading in C:\OS2.
    #[test]
    fn a_package_may_open_only_within_its_grants() {
        use super::super::bus_api::{WRPBUS_ACCESS_READ as R, WRPBUS_ACCESS_WRITE as W};
        let c = tempfile::tempdir().unwrap();
        for d in ["DOCS", "OUT", "OTHER", "OS2", "WARPINE/DATA/org.example.app", "WARPINE/DATA/org.example.else"] {
            std::fs::create_dir_all(c.path().join(d)).unwrap();
        }
        for f in ["DOCS/A.TXT", "OUT/B.TXT", "OTHER/C.TXT", "OS2/D.INI", "WARPINE/DATA/org.example.app/E.TXT",
                  "WARPINE/DATA/org.example.else/F.TXT"] {
            std::fs::write(c.path().join(f), "x").unwrap();
        }
        std::os::unix::fs::symlink(c.path().join("OTHER"), c.path().join("DOCS/LINK")).unwrap();
        let root = c.path().to_path_buf();
        let resolve = move |p: &str| p.strip_prefix("C:\\").map(|rel| root.join(rel.replace('\\', "/")));
        let access = |path: &str| package_access(&resolve, "org.example.app", &["C:\\DOCS".into(), "C:".into()],
                                                 &["C:\\OUT".into(), "C:\\OS2".into()], path);
        assert_eq!(access("C:\\DOCS\\A.TXT"), R, "a read grant");
        assert_eq!(access("C:\\OUT\\B.TXT"), R | W, "a write grant");
        assert_eq!(access("C:\\WARPINE\\DATA\\org.example.app\\E.TXT"), R | W, "its data folder");
        assert_eq!(access("C:\\WARPINE\\DATA\\org.example.else\\F.TXT"), 0, "another's data, under its C: grant");
        assert_eq!(access("C:\\OS2\\D.INI"), R, "C:\\OS2 only read");
        assert_eq!(access("C:\\DOCS\\NONE.TXT"), 0, "no such file");
        let narrow = |path: &str| package_access(&resolve, "org.example.app", &["C:\\DOCS".into()], &[], path);
        assert_eq!(narrow("C:\\OTHER\\C.TXT"), 0, "beside its grant");
        assert_eq!(narrow("C:\\DOCS\\..\\OTHER\\C.TXT"), 0, "through ..");
        assert_eq!(narrow("C:\\DOCS\\LINK\\C.TXT"), 0, "through a host link out of the grant");
        assert_eq!(narrow("C:\\DOCS\\A.TXT"), R);
    }

    use super::*;
    use crate::loader::vfs::{NewAction, SharingMode};

    fn package() -> Vec<u8> {
        let files: Vec<(String, Vec<u8>)> = [("WAP.TOML", &b"[package]\n"[..]), ("BIN/Hello.EXE", b"MZ hello"),
            ("LIB/", b""), ("LIB/GREET.DLL", &[7u8; 300][..]), ("Docs/Read Me.txt", b"read me")]
            .iter().map(|(n, d)| (n.to_string(), d.to_vec())).collect();
        zip::write(&files).unwrap()
    }

    fn read_only() -> (OpenMode, SharingMode, OpenFlags, FileAttribute) {
        (OpenMode::ReadOnly, SharingMode::DenyNone, OpenFlags { exist_action: ExistAction::Open, new_action: NewAction::Fail },
         FileAttribute::NORMAL)
    }

    fn read_all(b: &dyn VfsBackend, path: &str) -> VfsResult<Vec<u8>> {
        let (m, s, f, a) = read_only();
        let (h, action) = b.open(path, m, s, f, a)?;
        assert_eq!(action, OpenAction::Existed);
        let mut out = vec![0u8; 1000];
        let n = b.read(h, &mut out)?;
        b.close(h)?;
        out.truncate(n);
        Ok(out)
    }

    fn list(b: &dyn VfsBackend, pattern: &str) -> Vec<String> {
        let Ok((h, first)) = b.find_first(pattern, FileAttribute::DIRECTORY) else { return Vec::new() };
        let mut names = vec![first.name];
        while let Ok(e) = b.find_next(h) { names.push(e.name); }
        b.find_close(h).unwrap();
        names
    }

    /// A package's files read case-insensitively, folders listed with
    /// wild cards, and every change refused.
    #[test]
    fn a_package_reads_and_refuses_changes() {
        let p = PackageBackend::new(package()).unwrap();
        assert_eq!(read_all(&p, "bin/hello.exe").unwrap(), b"MZ hello");
        assert_eq!(read_all(&p, "DOCS/READ ME.TXT").unwrap(), b"read me");
        assert_eq!(list(&p, "*"), ["BIN", "Docs", "LIB", "WAP.TOML"]);
        assert_eq!(list(&p, "lib/*.dll"), ["GREET.DLL"]);
        assert_eq!(list(&p, "LIB/*"), [".", "..", "GREET.DLL"]);
        let st = p.query_path_info("LIB/GREET.DLL", 1).unwrap();
        assert_eq!((st.file_size, st.attributes), (300, FileAttribute::READONLY));
        assert!(p.query_path_info("BIN", 1).unwrap().attributes.contains(FileAttribute::DIRECTORY));
        assert_eq!(p.query_path_info("BIN/NONE.EXE", 1).unwrap_err(), Os2Error::FILE_NOT_FOUND);
        assert_eq!(p.query_path_info("NOPE/X", 1).unwrap_err(), Os2Error::PATH_NOT_FOUND);
        let (m, s, _, a) = read_only();
        let create = OpenFlags { exist_action: ExistAction::Open, new_action: NewAction::Create };
        assert_eq!(p.open("NEW.TXT", OpenMode::ReadWrite, s, create, a).unwrap_err(), Os2Error::WRITE_PROTECT);
        let open = OpenFlags { exist_action: ExistAction::Open, new_action: NewAction::Fail };
        assert_eq!(p.open("WAP.TOML", OpenMode::ReadWrite, s, open, a).unwrap_err(), Os2Error::WRITE_PROTECT);
        let replace = OpenFlags { exist_action: ExistAction::Replace, new_action: NewAction::Fail };
        assert_eq!(p.open("WAP.TOML", m, s, replace, a).unwrap_err(), Os2Error::WRITE_PROTECT);
        assert_eq!(p.open("BIN", m, s, open, a).unwrap_err(), Os2Error::ACCESS_DENIED);
        for r in [p.delete("WAP.TOML"), p.create_dir("X"), p.delete_dir("BIN"), p.rename("WAP.TOML", "A"), super::super::vfs_copy::copy_in(&p, "WAP.TOML", "B")] {
            assert_eq!(r.unwrap_err(), Os2Error::WRITE_PROTECT);
        }
        assert_eq!(p.get_ea("WAP.TOML", ".TYPE").unwrap_err(), Os2Error::EA_NOT_FOUND);
        assert!(p.enum_ea("WAP.TOML").unwrap().is_empty());
    }

    /// Seeking, reading past the end, and handles that are not open.
    #[test]
    fn package_files_seek_and_end() {
        let p = PackageBackend::new(package()).unwrap();
        let (m, s, f, a) = read_only();
        let (h, _) = p.open("LIB/GREET.DLL", m, s, f, a).unwrap();
        assert_eq!(p.seek(h, -10, SeekMode::End).unwrap(), 290);
        let mut buf = [0u8; 64];
        assert_eq!(p.read(h, &mut buf).unwrap(), 10);
        assert_eq!(p.read(h, &mut buf).unwrap(), 0, "at the end");
        assert!(p.seek(h, -1, SeekMode::Begin).is_err());
        assert_eq!(p.query_file_info(h, 1).unwrap().file_size, 300);
        assert_eq!(p.write(h, b"x").unwrap_err(), Os2Error::ACCESS_DENIED);
        p.close(h).unwrap();
        assert_eq!(p.read(h, &mut buf).unwrap_err(), Os2Error::INVALID_HANDLE);
        assert!(PackageBackend::new(b"not a package".to_vec()).is_err());
    }

    /// A mount routes its folder to the package and the rest to the base;
    /// handles of the two never mix; nothing moves into the package.
    #[test]
    fn a_mounted_package_sits_in_the_drive() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("WARPINE/PACKAGES/org.example.hello")).unwrap();
        std::fs::write(dir.path().join("OWN.TXT"), b"the drive's").unwrap();
        let base = super::super::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).unwrap();
        let mut m = MountedBackend::new(std::sync::Arc::new(base));
        m.mount("WARPINE/PACKAGES/org.example.hello", Box::new(PackageBackend::new(package()).unwrap()));
        assert_eq!(read_all(&m, "OWN.TXT").unwrap(), b"the drive's");
        assert_eq!(read_all(&m, "warpine/packages/ORG.EXAMPLE.HELLO/bin/hello.exe").unwrap(), b"MZ hello");
        assert_eq!(list(&m, "WARPINE/PACKAGES/*"), [".", "..", "org.example.hello"], "the mount point in its folder");
        assert_eq!(list(&m, "WARPINE/PACKAGES/org.example.hello/*"), ["BIN", "Docs", "LIB", "WAP.TOML"]);
        let (mo, s, f, a) = read_only();
        let (h1, _) = m.open("OWN.TXT", mo, s, f, a).unwrap();
        let (h2, _) = m.open("WARPINE/PACKAGES/org.example.hello/WAP.TOML", mo, s, f, a).unwrap();
        assert_ne!(h1, h2);
        // Its files take locks, also changed ones: nobody writes them.
        let range = FileLockRange { offset: 0, length: 10 };
        m.set_file_locks(h2, &[], &[range], false).unwrap();
        assert_eq!(m.convert_file_lock(h2, range, true), Ok(()));
        // A dot at a name's end is none of it.
        assert_eq!(list(&m, "WARPINE/PACKAGES./org.example.hello./*"), ["BIN", "Docs", "LIB", "WAP.TOML"]);
        let mut buf = [0u8; 3];
        assert_eq!(m.read(h2, &mut buf).unwrap(), 3);
        assert_eq!(&buf, b"[pa");
        m.close(h1).unwrap();
        m.close(h2).unwrap();
        assert_eq!(m.rename("OWN.TXT", "WARPINE/PACKAGES/org.example.hello/OWN.TXT").unwrap_err(), Os2Error::WRITE_PROTECT);
        assert_eq!(super::super::vfs_copy::copy_in(&m, "OWN.TXT", "WARPINE/PACKAGES/org.example.hello/X").unwrap_err(), Os2Error::WRITE_PROTECT);
        assert_eq!(m.delete_dir("WARPINE/PACKAGES/org.example.hello").unwrap_err(), Os2Error::ACCESS_DENIED);
        // `..` resolved before routing: no way around the mount to the host
        // folder behind it (code review 2026-12-06).
        assert_eq!(read_all(&m, "WARPINE/PACKAGES/X/../org.example.hello/BIN/HELLO.EXE").unwrap(), b"MZ hello");
        assert_eq!(m.delete_dir("WARPINE/PACKAGES/./X/../org.example.hello").unwrap_err(), Os2Error::ACCESS_DENIED);
        assert_eq!(super::super::vfs_copy::copy_in(&m, "OWN.TXT", "WARPINE/X/../PACKAGES/org.example.hello/X").unwrap_err(), Os2Error::WRITE_PROTECT);
        assert!(m.to_host_path("WARPINE/PACKAGES/Y/../org.example.hello/WAP.TOML").is_none());
        assert!(m.to_host_path("WARPINE/PACKAGES/org.example.hello/WAP.TOML").is_none(), "no host path inside");
        assert!(m.to_host_path("OWN.TXT").is_some());
        assert_eq!(m.close(VfsFileHandle(9 << MOUNT_SHIFT)).unwrap_err(), Os2Error::INVALID_HANDLE);
    }

    /// The drive manager mounts a package as a folder of drive C, making
    /// the mount point; OS/2 paths reach both the drive and the package.
    #[test]
    fn the_drive_manager_mounts_a_package_on_drive_c() {
        use crate::loader::vfs::DriveManager;
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("OWN.TXT"), b"own").unwrap();
        let mut dm = DriveManager::new();
        dm.mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).unwrap()));
        dm.mount_folder(2, "WARPINE\\PACKAGES\\org.example.hello", Box::new(PackageBackend::new(package()).unwrap())).unwrap();
        assert!(dir.path().join("WARPINE/PACKAGES/org.example.hello").is_dir(), "the mount point is made");
        let (drive, rel) = dm.resolve_path("C:\\WARPINE\\PACKAGES\\ORG.EXAMPLE.HELLO\\LIB\\GREET.DLL").unwrap();
        assert_eq!(dm.backend(drive).unwrap().query_path_info(&rel, 1).unwrap().file_size, 300);
        let (drive, rel) = dm.resolve_path("C:\\OWN.TXT").unwrap();
        assert!(dm.backend(drive).unwrap().query_path_info(&rel, 1).is_ok());
        assert_eq!(dm.mount_folder(7, "X", Box::new(PackageBackend::new(package()).unwrap())).unwrap_err(), Os2Error::INVALID_DRIVE);
    }

    /// ADR-0170 addendum 2026-12-13: a file inside a `.WAP` of a drive is
    /// read by its OS/2 path through the package's file (DosOpen read-only,
    /// DosQueryPathInfo, whole-file reads); every change refused; a missing
    /// entry, a junk `.WAP` and a folder named `.WAP` are no package; a
    /// `.WAP` replaced since is read again; a view no handle uses is given
    /// to another package once all are kept.
    #[test]
    fn the_opens_of_an_entry_share_its_inflated_bytes_within_a_bound() {
        // Code review, round five: every open inflated its own copy.
        let p = PackageBackend::new(package()).unwrap();
        let (m, s, f, a) = read_only();
        let (h1, _) = p.open("LIB/GREET.DLL", m, s, f, a).unwrap();
        let (h2, _) = p.open("lib/greet.dll", m, s, f, a).unwrap();
        {
            let files = p.files.lock_or_recover();
            assert!(Arc::ptr_eq(&files[&h1.0].data, &files[&h2.0].data), "one inflated copy for both opens");
        }
        // Within a bound counting each entry once: GREET.DLL's 300 bytes
        // held, an 8-byte entry more does not fit in 305.
        let i = p.node("BIN/Hello.EXE").and_then(|n| n.entry).unwrap();
        assert_eq!(p.inflate_within(i, 8, 305).unwrap_err(), Os2Error::NOT_ENOUGH_MEMORY);
        let g = p.node("LIB/GREET.DLL").and_then(|n| n.entry).unwrap();
        assert!(p.inflate_within(g, 300, 305).is_ok(), "the one held is shared, not counted twice");
        p.close(h1).unwrap();
        p.close(h2).unwrap();
        assert!(p.inflate_within(i, 8, 305).is_ok(), "freed with its last open");
    }

    #[test]
    fn packages_are_read_once_and_their_views_let_go() {
        // Code review, round five: read under the drive manager's lock at
        // every look, and views kept after their last handle.
        use crate::loader::vfs::{DriveManager, NewAction, SharingMode};
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("APPS")).unwrap();
        std::fs::write(dir.path().join("APPS/X.WAP"), package()).unwrap();
        let dm = super::super::mutex_ext::Ordered::new({
            let mut dm = DriveManager::new();
            dm.mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).unwrap()));
            dm
        }, super::super::LOCK_LEVEL_DRIVE_MGR, "drive_mgr");
        use super::super::mutex_ext::MutexExt;
        let path = "C:\\APPS\\X.WAP\\LIB\\GREET.DLL";
        assert!(dm.lock_or_recover().package_to_ready(path).is_some(), "not read yet");
        super::super::vfs::ready_package(&dm, path);
        assert_eq!(dm.lock_or_recover().package_looks(), 1, "read once, with the lock let go");
        assert!(dm.lock_or_recover().package_to_ready(path).is_none(), "kept: nothing more to read");
        assert_eq!(dm.lock_or_recover().query_path_info(path, 1).unwrap().file_size, 300);
        assert_eq!(super::super::vfs::read_whole_file_unlocked(&dm, path, 1000).unwrap().len(), 300);
        assert_eq!(dm.lock_or_recover().package_looks(), 1, "the looks share it");
        // A view for a handle takes the look, and gives it back at its close.
        let (m, s, f, a) = read_only();
        let h = dm.lock_or_recover().open_file(path, m, s, f, a).unwrap().0;
        assert!(dm.lock_or_recover().package_view_held(0));
        assert_eq!(dm.lock_or_recover().package_looks(), 0, "moved into the view, not read again");
        dm.lock_or_recover().close_file(h).unwrap();
        assert!(!dm.lock_or_recover().package_view_held(0), "let go with its last handle");
        assert_eq!(dm.lock_or_recover().package_looks(), 1);
        // "Create if new" on a file the package has opens it (code review,
        // round five); on one it lacks, nothing is made.
        let create = OpenFlags { exist_action: ExistAction::Open, new_action: NewAction::Create };
        let h = dm.lock_or_recover().open_file(path, OpenMode::ReadOnly, SharingMode::DenyNone, create, a).unwrap().0;
        dm.lock_or_recover().close_file(h).unwrap();
        assert_eq!(dm.lock_or_recover().open_file("C:\\APPS\\X.WAP\\NEW.TXT", OpenMode::ReadOnly, SharingMode::DenyNone, create, a)
                   .unwrap_err(), Os2Error::WRITE_PROTECT);
    }

    /// Code review, round six: a package being read outside the drive
    /// manager's lock is read by no other call meanwhile (it reads under
    /// the lock instead, one at a time), the bytes in flight are counted
    /// and given back however the read ends, and an open that fails inside
    /// a package lets its view go.
    #[test]
    fn reads_in_flight_are_bounded_and_failed_opens_keep_no_view() {
        use crate::loader::vfs::{DriveManager, NewAction, SharingMode};
        use super::super::mutex_ext::MutexExt;
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("APPS")).unwrap();
        let bytes = package();
        std::fs::write(dir.path().join("APPS/X.WAP"), &bytes).unwrap();
        let dm = super::super::mutex_ext::Ordered::new({
            let mut dm = DriveManager::new();
            dm.mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).unwrap()));
            dm
        }, super::super::LOCK_LEVEL_DRIVE_MGR, "drive_mgr");
        let path = "C:\\APPS\\X.WAP\\LIB\\GREET.DLL";
        let first = dm.lock_or_recover().package_to_ready(path).expect("reserved");
        assert_eq!(dm.lock_or_recover().package_bytes_in_flight(), bytes.len() as u64);
        assert!(dm.lock_or_recover().package_to_ready(path).is_none(), "being read: no second read outside the lock");
        // Another thread's ready step finds it in flight and reads nothing.
        std::thread::scope(|s| { s.spawn(|| super::super::vfs::ready_package(&dm, path)); });
        assert_eq!(dm.lock_or_recover().package_looks(), 0);
        drop(first);
        assert_eq!(dm.lock_or_recover().package_bytes_in_flight(), 0, "given back unread");
        let ready = dm.lock_or_recover().package_to_ready(path).expect("reserved again").load().unwrap();
        assert_eq!(dm.lock_or_recover().package_bytes_in_flight(), bytes.len() as u64, "held until kept");
        dm.lock_or_recover().insert_ready(ready);
        assert_eq!(dm.lock_or_recover().package_bytes_in_flight(), 0, "given back once kept");
        assert_eq!(dm.lock_or_recover().package_looks(), 1);
        // A failed open inside the package keeps no view.
        let (m, s, f, a) = read_only();
        assert!(dm.lock_or_recover().open_file("C:\\APPS\\X.WAP\\NONE.TXT", m, s, f, a).is_err());
        assert!(!dm.lock_or_recover().package_view_held(0), "a missing entry");
        let create = OpenFlags { exist_action: ExistAction::Open, new_action: NewAction::Create };
        assert_eq!(dm.lock_or_recover().open_file("C:\\APPS\\X.WAP\\NEW.TXT", OpenMode::ReadOnly, SharingMode::DenyNone, create, a)
                   .unwrap_err(), Os2Error::WRITE_PROTECT);
        assert!(!dm.lock_or_recover().package_view_held(0), "a refused change");
        assert_eq!(dm.lock_or_recover().package_looks(), 1, "back among the looks");
    }

    /// Round six S1: a search through a `.WAP` of a drive lists the
    /// package's entries (its root, a sub-folder, a pattern), read-only,
    /// and nothing outside it; its view stays while the search is open and
    /// is let go with it.
    #[test]
    fn a_search_inside_a_wap_lists_the_package() {
        use crate::loader::vfs::DriveManager;
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("APPS")).unwrap();
        std::fs::write(dir.path().join("APPS/X.WAP"), package()).unwrap();
        std::fs::write(dir.path().join("APPS/OUTSIDE.TXT"), b"not in it").unwrap();
        let mut dm = DriveManager::new();
        dm.mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).unwrap()));
        let all = FileAttribute(FileAttribute::DIRECTORY.0 | FileAttribute::READONLY.0);
        let list = |dm: &mut DriveManager, spec: &str| -> Vec<(String, bool)> {
            let Ok((h, first)) = dm.find_first(spec, all, 1) else { return Vec::new() };
            let mut names = vec![first];
            while let Ok(e) = dm.find_next(h) { names.push(e); }
            assert!(dm.package_view_held(0), "the view is kept while the search is open");
            dm.find_close(h).unwrap();
            let mut out: Vec<(String, bool)> = names.into_iter().filter(|e| e.name != "." && e.name != "..")
                .map(|e| (e.name, e.status.attributes.contains(FileAttribute::DIRECTORY))).collect();
            out.sort();
            out
        };
        assert_eq!(list(&mut dm, "C:\\APPS\\X.WAP\\*"), vec![("BIN".into(), true), ("Docs".into(), true),
            ("LIB".into(), true), ("WAP.TOML".into(), false)]);
        assert!(!dm.package_view_held(0), "let go with the search");
        assert_eq!(list(&mut dm, "C:\\APPS\\X.WAP\\LIB\\*.DLL"), vec![("GREET.DLL".into(), false)]);
        assert_eq!(list(&mut dm, "C:\\APPS\\X.WAP\\BIN\\*.TXT"), Vec::<(String, bool)>::new());
        assert!(!list(&mut dm, "C:\\APPS\\X.WAP\\*").iter().any(|(n, _)| n == "OUTSIDE.TXT"), "nothing outside");
        let (h, e) = dm.find_first("C:\\APPS\\X.WAP\\WAP.TOML", all, 1).unwrap();
        assert!(e.status.attributes.contains(FileAttribute::READONLY), "read-only");
        dm.find_close(h).unwrap();
    }

    #[test]
    fn files_inside_a_wap_of_a_drive_are_read_through_it() {
        use crate::loader::vfs::{DriveManager, NewAction, SharingMode, MAX_PACKAGE_VIEWS};
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("APPS/FOLDER.WAP")).unwrap();
        std::fs::write(dir.path().join("APPS/FOLDER.WAP/IN.TXT"), b"plain").unwrap();
        std::fs::write(dir.path().join("APPS/X.WAP"), package()).unwrap();
        std::fs::write(dir.path().join("APPS/JUNK.WAP"), b"not a package").unwrap();
        let mut dm = DriveManager::new();
        dm.mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).unwrap()));
        let (m, s, f, a) = read_only();
        let read = |dm: &mut DriveManager, path: &str| -> VfsResult<Vec<u8>> {
            let (h, _) = dm.open_file(path, m, s, f, a)?;
            let mut buf = vec![0u8; 400];
            let n = dm.read_file(h, &mut buf)?;
            dm.close_file(h)?;
            buf.truncate(n);
            Ok(buf)
        };
        assert_eq!(read(&mut dm, "C:\\APPS\\X.WAP\\Docs\\Read Me.txt").unwrap(), b"read me");
        assert_eq!(read(&mut dm, "c:\\apps\\x.wap\\lib\\greet.dll").unwrap().len(), 300, "case does not matter");
        assert_eq!(dm.query_path_info("C:\\APPS\\X.WAP\\LIB\\GREET.DLL", 1).unwrap().file_size, 300);
        assert_eq!(dm.read_whole_file("C:\\APPS\\X.WAP\\BIN\\Hello.EXE", 100).unwrap(), b"MZ hello");
        assert!(dm.query_path_info("C:\\APPS\\X.WAP\\BIN\\NONE.EXE", 1).is_err(), "a missing entry");
        assert!(read(&mut dm, "C:\\APPS\\X.WAP\\NONE.TXT").is_err());
        assert!(read(&mut dm, "C:\\APPS\\JUNK.WAP\\IN.TXT").is_err(), "a junk .WAP is no package");
        assert_eq!(read(&mut dm, "C:\\APPS\\FOLDER.WAP\\IN.TXT").unwrap(), b"plain", "a folder named .WAP is a folder");
        // Nothing inside changes.
        let write = OpenFlags { exist_action: ExistAction::Open, new_action: NewAction::Create };
        assert_eq!(dm.open_file("C:\\APPS\\X.WAP\\NEW.TXT", OpenMode::ReadWrite, SharingMode::DenyNone, write, a).unwrap_err(),
                   Os2Error::WRITE_PROTECT);
        assert_eq!(dm.open_file("C:\\APPS\\X.WAP\\Docs\\Read Me.txt", OpenMode::WriteOnly, s, f, a).unwrap_err(),
                   Os2Error::WRITE_PROTECT);
        // Replaced since: the new one is read.
        let files: Vec<(String, Vec<u8>)> = vec![("WAP.TOML".into(), b"[package]\n".to_vec()), ("NEW.TXT".into(), b"new".to_vec())];
        std::fs::write(dir.path().join("APPS/X.WAP"), zip::write(&files).unwrap()).unwrap();
        assert_eq!(read(&mut dm, "C:\\APPS\\X.WAP\\NEW.TXT").unwrap(), b"new");
        // More packages than views: those no handle uses are given again;
        // with a handle open on each, one more is refused.
        let mut open = Vec::new();
        for k in 0..MAX_PACKAGE_VIEWS {
            std::fs::write(dir.path().join(format!("APPS/P{k}.WAP")), package()).unwrap();
            open.push(dm.open_file(&format!("C:\\APPS\\P{k}.WAP\\Docs\\Read Me.txt"), m, s, f, a).unwrap().0);
        }
        std::fs::write(dir.path().join("APPS/ONE_MORE.WAP"), package()).unwrap();
        assert_eq!(dm.open_file("C:\\APPS\\ONE_MORE.WAP\\Docs\\Read Me.txt", m, s, f, a).unwrap_err(),
                   Os2Error::TOO_MANY_OPEN_FILES);
        let mut buf = [0u8; 7];
        assert_eq!(dm.read_file(open[1], &mut buf).unwrap(), 7, "the views kept serve their handles");
        dm.close_file(open[0]).unwrap();
        assert_eq!(read(&mut dm, "C:\\APPS\\ONE_MORE.WAP\\Docs\\Read Me.txt").unwrap(), b"read me", "a slot freed");
    }

    /// `warpine NAME.WAP`'s mount (ADR-0165, step 2b): the manifest read,
    /// the program's OS/2 path, the DLLs found anywhere in the package;
    /// files read whole through the drive, host or package, within a
    /// limit; a package without its manifest or program refused.
    #[test]
    fn a_package_mounts_for_its_program() {
        use crate::loader::vfs::DriveManager;
        use crate::wap::manifest::template;
        let pack = |files: &[(&str, &[u8])]| zip::write(&files.iter().map(|(n, d)| (n.to_string(), d.to_vec())).collect::<Vec<_>>()).unwrap();
        let manifest = template("org.example.hello", "Hello", "BIN\\HELLO.EXE");
        let good = pack(&[("WAP.TOML", manifest.as_bytes()), ("BIN/HELLO.EXE", b"MZ hello"), ("LIB/GREET.DLL", b"g"),
                          ("LIB/More/other.dll", b"o")]);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("OWN.TXT"), b"own").unwrap();
        let mut dm = DriveManager::new();
        dm.mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).unwrap()));

        let p = mount_package(&mut dm, good.clone(), None).unwrap();
        assert_eq!(p.manifest.id, "org.example.hello");
        assert_eq!(p.program, "C:\\WARPINE\\PACKAGES\\org.example.hello\\BIN\\HELLO.EXE");
        assert_eq!(p.dlls.get("GREET").map(String::as_str), Some("C:\\WARPINE\\PACKAGES\\org.example.hello\\LIB\\GREET.DLL"));
        assert_eq!(p.dlls.get("OTHER").map(String::as_str), Some("C:\\WARPINE\\PACKAGES\\org.example.hello\\LIB\\More\\other.dll"));
        assert_eq!(p.dlls.len(), 2);
        assert_eq!(p.folder, "C:\\WARPINE\\PACKAGES\\org.example.hello");

        assert_eq!(dm.read_whole_file(&p.program, 100).unwrap(), b"MZ hello");
        assert_eq!(dm.read_whole_file("c:\\warpine\\packages\\ORG.EXAMPLE.HELLO\\lib\\greet.dll", 100).unwrap(), b"g");
        assert_eq!(dm.read_whole_file(&p.program, 3).unwrap_err(), Os2Error::NOT_ENOUGH_MEMORY);
        assert!(dm.read_whole_file("C:\\WARPINE\\PACKAGES\\org.example.hello\\LIB", 100).is_err(), "a folder");
        assert_eq!(dm.read_whole_file("C:\\OWN.TXT", 100).unwrap(), b"own", "the drive's own files too");
        assert!(dm.is_file_path(&p.program) && dm.is_file_path("C:\\OWN.TXT"));
        assert!(!dm.is_file_path("C:\\WARPINE\\PACKAGES\\org.example.hello\\BIN") && !dm.is_file_path("C:\\NONE"));

        let mut dm = DriveManager::new();
        dm.mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).unwrap()));
        let no_manifest = pack(&[("BIN/HELLO.EXE", b"MZ")]);
        assert!(mount_package(&mut dm, no_manifest, None).unwrap_err().contains("WAP.TOML"));
        let no_program = pack(&[("WAP.TOML", manifest.as_bytes())]);
        assert!(mount_package(&mut dm, no_program, None).unwrap_err().contains("HELLO.EXE"));
        assert!(mount_package(&mut dm, b"not a zip".to_vec(), None).unwrap_err().starts_with("not a package"));
        // A later format, or a key its own format does not name (ADR-0165
        // addendum): refused, so the program never runs.
        let later = manifest.replace("format = \"1\"", &format!("format = \"{}\"", crate::wap::manifest::FORMAT + 1));
        let later = pack(&[("WAP.TOML", later.as_bytes()), ("BIN/HELLO.EXE", b"MZ")]);
        assert!(mount_package(&mut dm, later, None).unwrap_err().contains("needs a newer Warpine"));
        let extra = manifest.replace("format = \"1\"", "format = \"1\"\nsandbox = \"off\"");
        let extra = pack(&[("WAP.TOML", extra.as_bytes()), ("BIN/HELLO.EXE", b"MZ")]);
        assert!(mount_package(&mut dm, extra, None).unwrap_err().contains("unknown key \"sandbox\" in [package] in format 1"));
        // Another of its programs, named by its parent (a child started from
        // the package): in the package, and nowhere else.
        let p = mount_package(&mut dm, good.clone(), Some("lib\\greet.dll")).unwrap();
        assert_eq!(p.program, "C:\\WARPINE\\PACKAGES\\org.example.hello\\LIB\\GREET.DLL");
        for bad in ["../OWN.TXT", "LIB/NONE.EXE", "LIB", "", "C:\\OWN.TXT"] {
            assert!(mount_package(&mut DriveManager::new(), good.clone(), Some(bad)).is_err(), "{bad}");
        }
    }

    /// A package's data folder (ADR-0165, step 4): made on drive C with the
    /// folders above it, the current drive and directory, made again
    /// without harm; a file in its way refused.
    #[test]
    fn a_package_gets_its_data_folder() {
        use crate::loader::vfs::DriveManager;
        let dir = tempfile::tempdir().unwrap();
        let mut dm = DriveManager::new();
        dm.mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).unwrap()));
        dm.mount(3, Box::new(super::super::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).unwrap()));
        dm.set_current_disk(4).unwrap();
        assert_eq!(enter_data_folder(&mut dm, "org.example.hello").unwrap(), "C:\\WARPINE\\DATA\\org.example.hello");
        assert!(dir.path().join("WARPINE/DATA/org.example.hello").is_dir());
        assert_eq!((dm.current_disk(), dm.current_dir_os2(2).as_str()), (2, "WARPINE\\DATA\\org.example.hello"));
        std::fs::write(dir.path().join("WARPINE/DATA/org.example.hello/KEPT.INI"), b"k").unwrap();
        dm.set_current_dir("C:\\").unwrap();
        enter_data_folder(&mut dm, "org.example.hello").unwrap();
        assert_eq!(dm.current_dir_os2(2), "WARPINE\\DATA\\org.example.hello");
        assert!(dir.path().join("WARPINE/DATA/org.example.hello/KEPT.INI").is_file(), "its files kept");
        std::fs::write(dir.path().join("WARPINE/DATA/org.example.file"), b"x").unwrap();
        assert!(enter_data_folder(&mut dm, "org.example.file").unwrap_err().contains("C:\\WARPINE\\DATA\\org.example.file"));
    }

    /// A package's temporary folder: made in its data folder, kept when
    /// made again, and named by `TMP` and `TEMP` in place of the base
    /// environment's (names without case, other strings kept in order).
    #[test]
    fn a_package_gets_its_temporary_folder() {
        use crate::loader::vfs::DriveManager;
        let dir = tempfile::tempdir().unwrap();
        let mut dm = DriveManager::new();
        dm.mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).unwrap()));
        let tmp = make_temp_folder(&dm, "org.example.hello").unwrap();
        assert_eq!(tmp, "C:\\WARPINE\\DATA\\org.example.hello\\TMP");
        assert!(dir.path().join("WARPINE/DATA/org.example.hello/TMP").is_dir());
        std::fs::write(dir.path().join("WARPINE/DATA/org.example.hello/TMP/T.TMP"), b"t").unwrap();
        make_temp_folder(&dm, "org.example.hello").unwrap();
        assert!(dir.path().join("WARPINE/DATA/org.example.hello/TMP/T.TMP").is_file());
        let env = vec![b"PATH=C:\\".to_vec(), b"tmp=C:\\TMP".to_vec(), b"TEMP=D:\\".to_vec(),
                       b"TMPDIR=X".to_vec(), b"OS=OS2".to_vec()];
        assert_eq!(with_temp_folder(env, &tmp),
                   vec![b"PATH=C:\\".to_vec(), b"TMPDIR=X".to_vec(), b"OS=OS2".to_vec(),
                        b"TMP=C:\\WARPINE\\DATA\\org.example.hello\\TMP".to_vec(),
                        b"TEMP=C:\\WARPINE\\DATA\\org.example.hello\\TMP".to_vec()]);
    }

    /// A package's grants as host paths for its Landlock rules (ADR-0165
    /// step 6): write grants read-write, read grants read-only, a drive as
    /// its root, the data folder and Warpine's own C:\OS2 and CONFIG.SYS;
    /// missing folders and drives left out.
    /// A package whose write grants reach Warpine's state directory (the
    /// pinned keys) is not run; read grants and grants beside it are fine
    /// (code review 2026-12-06).
    #[test]
    fn grants_reaching_the_keys_are_found() {
        let home = tempfile::tempdir().unwrap();
        let keys = home.path().join(".local/state/warpine-package-keys");
        std::fs::create_dir_all(&keys).unwrap();
        std::fs::create_dir_all(home.path().join("docs")).unwrap();
        let docs = (home.path().join("docs"), false);
        assert!(!grants_reach_keys(&[docs.clone(), (home.path().to_path_buf(), true)], &keys));
        assert!(grants_reach_keys(&[docs, (home.path().to_path_buf(), false)], &keys), "a drive of $HOME, writable");
        assert!(grants_reach_keys(&[(keys.clone(), false)], &keys.join("org.example.app")), "the folder itself");
        assert!(grants_reach_keys(&[(keys.join("org.example.app"), false)], &keys), "something in it");
        // A program's permissions file, in the program's own folder.
        let (folder, saved) = (home.path().join("docs"), home.path().join("docs/SAVED"));
        std::fs::create_dir(&saved).unwrap();
        let kept = folder.join("PROG.PERMISSIONS");
        std::fs::write(&kept, b"").unwrap();
        assert!(!grants_reach_file(&[(saved, false), (kept.clone(), true)], &folder, &kept));
        assert!(grants_reach_file(&[(folder.clone(), false)], &folder, &kept));
        assert!(grants_reach_file(&[(kept.clone(), false)], &folder, &kept), "the file itself");
    }

    #[test]
    fn a_packages_grants_become_host_paths() {
        use crate::loader::vfs::DriveManager;
        use crate::wap::manifest::Permissions;
        let c = tempfile::tempdir().unwrap();
        let d = tempfile::tempdir().unwrap();
        for f in ["DOCS/NOTES", "OS2", "WARPINE/DATA/org.example.app"] { std::fs::create_dir_all(c.path().join(f)).unwrap(); }
        std::fs::write(c.path().join("CONFIG.SYS"), b"").unwrap();
        let mut dm = DriveManager::new();
        dm.mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(c.path().to_path_buf()).unwrap()));
        dm.mount(3, Box::new(super::super::vfs_hostdir::HostDirBackend::new(d.path().to_path_buf()).unwrap()));
        let perms = Permissions { read: vec!["C:\\DOCS".into(), "D:".into(), "C:\\GONE".into(), "Q:".into()],
                                  write: vec!["C:\\DOCS\\NOTES".into()], ..Permissions::default() };
        let got = granted_host_paths(&dm, &perms, Some("C:\\WARPINE\\DATA\\org.example.app"));
        let canon = |p: std::path::PathBuf| p.canonicalize().unwrap();
        let got: Vec<_> = got.into_iter().map(|(p, ro)| (canon(p), ro)).collect();
        assert_eq!(got, vec![
            (canon(c.path().join("DOCS/NOTES")), false),
            (canon(c.path().join("DOCS")), true),
            (canon(d.path().to_path_buf()), true),
            (canon(c.path().join("WARPINE/DATA/org.example.app")), false),
            (canon(c.path().join("OS2")), false),
            (canon(c.path().join("CONFIG.SYS")), true),
        ]);
        // Format 4's `:create` (ADR-0211): the folder is made, then granted.
        let made = Permissions { write: vec!["C:\\Documents\\New\\Sub".into()], create: vec!["C:\\Documents\\New\\Sub".into()],
                                 ..Permissions::default() };
        let got = granted_host_paths(&dm, &made, Some("C:\\NONE"));
        assert!(c.path().join("Documents/New/Sub").is_dir());
        assert_eq!(got.first().map(|(p, ro)| (canon(p.clone()), *ro)), Some((canon(c.path().join("Documents/New/Sub")), false)));
        assert_eq!(granted_host_paths(&dm, &Permissions::default(), Some("C:\\NONE")).len(), 2, "nothing granted: Warpine's own");
        // A program with a permissions file has no data folder.
        let own = granted_host_paths(&dm, &Permissions::default(), None);
        assert_eq!(own.len(), 2, "Warpine's own alone");
        assert_eq!(granted_host_paths(&dm, &perms, None).len() + 1,
                   granted_host_paths(&dm, &perms, Some("C:\\WARPINE\\DATA\\org.example.app")).len(), "and no data folder");
    }

    /// Signatures before a package runs (ADR-0165 step 7): a signed
    /// package mounts with its key, one whose signature does not hold is
    /// refused.
    #[test]
    fn signed_packages_mount_with_their_key() {
        use crate::loader::vfs::DriveManager;
        use crate::wap::sig::{self, Status};
        let manifest = crate::wap::manifest::template("org.example.signed", "Signed", "APP.EXE");
        let files: Vec<(String, Vec<u8>)> = vec![("WAP.TOML".into(), manifest.into_bytes()), ("APP.EXE".into(), b"MZ".to_vec())];
        let with = |seed: &[u8; 32], files: &[(String, Vec<u8>)]| {
            let d = sig::digest(files.iter().map(|(n, c)| (n.as_str(), c.as_slice())));
            let mut all = files.to_vec();
            all.push(("WAP.SIG".into(), sig::encode(&sig::sign(seed, &d))));
            zip::write(&all).unwrap()
        };
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("c")).unwrap();
        let mount = |data: Vec<u8>| {
            let mut dm = DriveManager::new();
            dm.mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(dir.path().join("c")).unwrap()));
            mount_package(&mut dm, data, None)
        };
        let a = [3u8; 32];
        assert_eq!(mount(with(&a, &files)).unwrap().signed.old, Status::Signed(sig::public_key(&a)));
        assert_eq!(mount(zip::write(&files).unwrap()).unwrap().signed.old, Status::Unsigned);
        let mut tampered = files.clone();
        tampered[1].1 = b"MZ changed".to_vec();
        let d = sig::digest(files.iter().map(|(n, c)| (n.as_str(), c.as_slice())));
        tampered.push(("WAP.SIG".into(), sig::encode(&sig::sign(&a, &d))));
        assert!(mount(zip::write(&tampered).unwrap()).unwrap_err().contains("does not match"));
    }

    /// Code review 2026-12-06: a write grant holding `C:\WARPINE` writes
    /// everything but the way to it, which stays read only.
    #[test]
    fn write_grants_keep_out_of_warpines_folder() {
        let c = tempfile::tempdir().unwrap();
        for d in ["WARPINE/SHELL", "WARPINE/DATA/my.app", "DOCS", "OS2"] { std::fs::create_dir_all(c.path().join(d)).unwrap(); }
        std::fs::write(c.path().join("NOTE.TXT"), b"x").unwrap();
        let root = c.path().canonicalize().unwrap();
        let data = root.join("WARPINE/DATA/my.app");
        let out = keep_writes_from(vec![(root.clone(), false), (data.clone(), false), (root.join("DOCS"), true)], &root.join("WARPINE"), Some(&data));
        let writable = |p: &std::path::Path| out.iter().any(|(g, ro)| !ro && p.starts_with(g));
        assert!(writable(&root.join("DOCS/A.TXT")) && writable(&root.join("NOTE.TXT")) && writable(&root.join("OS2")));
        assert!(!writable(&root.join("WARPINE/SHELL/WPSHELL.EXE")) && !writable(&root.join("NEW.TXT")));
        assert!(writable(&data.join("NOTES")), "its data folder");
        assert!(out.contains(&(root.clone(), true)) && out.contains(&(root.join("DOCS"), true)));
        let narrow = keep_writes_from(vec![(root.join("DOCS"), false)], &root.join("WARPINE"), Some(&data));
        assert_eq!(narrow, vec![(root.join("DOCS"), false)], "a grant beside it is kept");
    }

    /// Code review 2026-12-08: a write grant inside `C:\WARPINE` (refused
    /// in a manifest, but reachable through another drive whose root is
    /// that folder on the host, or a host link) becomes read-only; the
    /// package's own data folder stays writable.
    #[test]
    fn write_grants_inside_warpines_folder_become_read_only() {
        let c = tempfile::tempdir().unwrap();
        for d in ["WARPINE/SHELL", "WARPINE/BIN", "WARPINE/DATA/my.app/SUB", "DOCS"] { std::fs::create_dir_all(c.path().join(d)).unwrap(); }
        let root = c.path().canonicalize().unwrap();
        let data = root.join("WARPINE/DATA/my.app");
        std::os::unix::fs::symlink(root.join("WARPINE/BIN"), root.join("DOCS/BINLINK")).unwrap();
        let granted = vec![
            (root.join("WARPINE/SHELL"), false),
            (root.join("DOCS/BINLINK"), false),
            (data.clone(), false),
            (data.join("SUB"), false),
            (root.join("WARPINE/BIN"), true),
        ];
        let out = keep_writes_from(granted, &root.join("WARPINE"), Some(&data));
        assert_eq!(out, vec![
            (root.join("WARPINE/SHELL"), true),
            (root.join("DOCS/BINLINK"), true),
            (data.clone(), false),
            (data.join("SUB"), false),
            (root.join("WARPINE/BIN"), true),
        ]);
        let none = keep_writes_from(vec![(data.clone(), false)], &root.join("WARPINE"), None);
        assert_eq!(none, vec![(data, true)], "without a data folder nothing inside is writable");
    }

    /// Code review 2026-12-06: a package's process wrote an unsigned
    /// `.WAP` of another package's ID and started it, taking that
    /// package's data folder. A package started by another runs only as
    /// the starter's own ID, or signed by a key already held for its ID.
    #[test]
    fn a_package_cannot_start_another_under_a_borrowed_id() {
        use crate::loader::package_keys::tests::signed;
        let unsigned = signed(None, None);
        let folders = r"C:\OS2;C:\WARPINE;!C:\WARPINE\DATA;+C:\WARPINE\DATA\org.example.a";
        assert_eq!(starter_package(folders).as_deref(), Some("org.example.a"));
        assert_eq!(starter_package(r"C:\OS2"), None, "no package started it");
        let starter = starter_package(folders);
        let key = signed(None, Some(5));
        assert!(may_start_from(None, "org.example.v", &unsigned, false, false).is_ok(), "started by the user");
        assert!(may_start_from(starter.as_deref(), "ORG.example.A", &unsigned, false, false).is_ok(), "its own ID");
        assert!(may_start_from(starter.as_deref(), "org.example.v", &unsigned, false, false).is_err(), "unsigned, another ID");
        assert!(may_start_from(starter.as_deref(), "org.example.v", &key, false, false).is_err(), "a key first seen now");
        assert!(may_start_from(starter.as_deref(), "org.example.v", &key, true, false).is_ok(), "signed by the key held");
        assert!(may_start_from(starter.as_deref(), "org.example.v", &signed(Some("good"), None), true, false).is_ok(), "an OpenPGP one");
        assert!(may_start_from(starter.as_deref(), "org.example.v", &signed(Some("good"), None), false, false).is_err());
        let e = may_start_from(starter.as_deref(), "org.example.v", &unsigned, false, false).unwrap_err();
        assert!(e.contains("--allow-package-start org.example.a org.example.v"), "the refusal names the way: {e}");
        assert!(may_start_from(starter.as_deref(), "org.example.v", &unsigned, false, true).is_ok(), "allowed by the user");
    }

    /// Round eight K3: the user's allowances for one package to start
    /// another, kept per pair, taken back, IDs checked, case ignored.
    #[test]
    fn allowances_to_start_a_package_are_kept_per_pair() {
        let dir = tempfile::tempdir().unwrap();
        let keys = dir.path().join("keys");
        assert!(!start_allowed(&keys, "org.example.a", "org.example.v"), "none recorded");
        set_start_allowed(&keys, "org.example.a", "org.example.v", true).unwrap();
        set_start_allowed(&keys, "org.example.a", "org.example.v", true).unwrap();
        set_start_allowed(&keys, "org.example.b", "org.example.v", true).unwrap();
        assert!(start_allowed(&keys, "ORG.EXAMPLE.A", "org.example.v"), "case ignored");
        assert!(!start_allowed(&keys, "org.example.v", "org.example.a"), "one way only");
        assert_eq!(std::fs::read_to_string(keys.join(ALLOWED_STARTS)).unwrap().lines().count(), 2, "kept once");
        set_start_allowed(&keys, "ORG.Example.A", "org.example.v", true).unwrap();
        assert_eq!(std::fs::read_to_string(keys.join(ALLOWED_STARTS)).unwrap().lines().count(), 2, "case ignored when kept");
        set_start_allowed(&keys, "Org.Example.A", "org.example.v", false).unwrap();
        assert!(!start_allowed(&keys, "org.example.a", "org.example.v"), "taken back");
        assert!(start_allowed(&keys, "org.example.b", "org.example.v"), "the other kept");
        assert!(set_start_allowed(&keys, "../x", "org.example.v", true).is_err(), "not an ID");
        // What a later Warpine wrote there stays (ADR-0252).
        let file = keys.join(ALLOWED_STARTS);
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, format!("{text}org.example.a org.example.v until 2030\n")).unwrap();
        set_start_allowed(&keys, "org.example.c", "org.example.v", true).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("org.example.a org.example.v until 2030\n") && text.contains("org.example.c org.example.v\n"), "{text}");
        assert!(!start_allowed(&keys, "org.example.a", "org.example.v"), "but allows nothing here");
        // A line that is not two IDs is left out.
        std::fs::write(keys.join(ALLOWED_STARTS), "junk\norg.example.c org.example.d extra\norg.example.e org.example.f\n").unwrap();
        assert_eq!(allowed_starts(&keys), vec![("org.example.e".to_string(), "org.example.f".to_string())]);
    }

    /// Full review 2026-12-17: the file is read through a bound, and a
    /// line the bound cuts is left out, as its second ID could be the
    /// beginning of another (`org.example.abc` cut to `org.example.ab`).
    #[test]
    fn the_allowances_file_is_read_up_to_its_bound() {
        let line = "org.example.a org.example.abc\n";
        let mut data = "x".repeat(MAX_ALLOWED_STARTS_BYTES - line.len() - 1);
        data.push('\n');
        data.push_str(line);
        assert_eq!(allowances_of(data.as_bytes()), vec![("org.example.a".to_string(), "org.example.abc".to_string())],
                   "a whole line at the bound's end is read");
        let mut cut = "x".repeat(MAX_ALLOWED_STARTS_BYTES - line.len() + 2);
        cut.push('\n');
        cut.push_str(line);
        assert!(allowances_of(cut.as_bytes()).is_empty(), "the cut line is left out");
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(ALLOWED_STARTS), cut.as_bytes()).unwrap();
        assert!(allowed_starts(dir.path()).is_empty(), "read through the bound from a file");
    }
}

