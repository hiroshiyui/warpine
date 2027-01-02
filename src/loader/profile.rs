// SPDX-License-Identifier: GPL-3.0-or-later
//
// PM profiles stored through the VFS: loading and saving Warpine's text
// format (`profile_text.rs`, re-exported here: the model and the format,
// pure, so the fuzz target `profile` includes it alone).

use super::vfs::{DriveManager, ExistAction, FileAttribute, NewAction, OpenFlags, OpenMode,
                 SharingMode, VfsBackend};

pub use super::profile_text::*;

// ── Storage through the VFS ──────────────────────────────────────────────────

/// Why a profile could not be loaded or saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreError {
    /// The path is not on a mounted drive or the file cannot be read.
    Open,
    /// The file is not a Warpine profile, or a newer Warpine's.
    Corrupt(ParseError),
    /// The file could not be written.
    Write,
}

/// Suffix of the temporary file a profile is written to before it replaces
/// the profile (`rename` is atomic on the host).
const TEMP_SUFFIX: &str = ".~wp";

/// Read a whole file of at most [`MAX_PROFILE_FILE`] bytes; `Ok(None)` when
/// it does not exist.
fn read_file(backend: &dyn VfsBackend, rel: &str) -> Result<Option<Vec<u8>>, StoreError> {
    read_start(backend, rel, usize::MAX)
}

/// The same, ending once at least `enough` bytes are read.
fn read_start(backend: &dyn VfsBackend, rel: &str, enough: usize) -> Result<Option<Vec<u8>>, StoreError> {
    let flags = OpenFlags { exist_action: ExistAction::Open, new_action: NewAction::Fail };
    let handle = match backend.open(rel, OpenMode::ReadOnly, SharingMode::DenyNone, flags,
                                    FileAttribute::NORMAL) {
        Ok((h, _)) => h,
        // Its folder may be missing too, until the first write.
        Err(super::vfs::Os2Error::FILE_NOT_FOUND | super::vfs::Os2Error::PATH_NOT_FOUND) => return Ok(None),
        Err(_) => return Err(StoreError::Open),
    };
    let mut data = Vec::new();
    let mut buf = [0u8; 8192];
    let result = loop {
        match backend.read(handle, &mut buf) {
            Ok(0) => break Ok(()),
            _ if data.len() >= enough => break Ok(()),
            Ok(n) if data.len() + n <= MAX_PROFILE_FILE => data.extend_from_slice(&buf[..n]),
            _ => break Err(StoreError::Open),
        }
    };
    let _ = backend.close(handle);
    result.map(|()| Some(data))
}

/// Replace file `rel` with `data`, or with `replace` off make it, leaving
/// one that is there: write a temporary file next to it, then rename it.
fn write_file_atomic(backend: &dyn VfsBackend, rel: &str, data: &[u8], replace: bool) -> Result<(), StoreError> {
    let tmp = format!("{rel}{TEMP_SUFFIX}");
    let flags = OpenFlags { exist_action: ExistAction::Replace, new_action: NewAction::Create };
    let (handle, _) = backend.open(&tmp, OpenMode::WriteOnly, SharingMode::DenyReadWrite, flags,
                                   FileAttribute::NORMAL).map_err(|_| StoreError::Write)?;
    let mut written = 0;
    let mut ok = true;
    while written < data.len() {
        match backend.write(handle, &data[written..]) {
            Ok(0) | Err(_) => { ok = false; break; }
            Ok(n) => written += n,
        }
    }
    ok &= backend.flush(handle).is_ok();
    ok &= backend.close(handle).is_ok();
    let renamed = if !ok { false } else if replace { backend.rename(&tmp, rel).is_ok() } else {
        match backend.rename_new(&tmp, rel) {
            Err(super::vfs::Os2Error::FILE_EXISTS) => { let _ = backend.delete(&tmp); return Ok(()); }
            done => done.is_ok(),
        }
    };
    if renamed { return Ok(()); }
    let _ = backend.delete(&tmp);
    Err(StoreError::Write)
}

/// The backend and volume-relative path of OS/2 path `os2_path`.
fn locate<'a>(dm: &'a DriveManager, os2_path: &str) -> Result<(&'a dyn VfsBackend, String), StoreError> {
    let (drive, rel) = dm.resolve_path(os2_path).map_err(|_| StoreError::Open)?;
    let backend = dm.backend(drive).map_err(|_| StoreError::Open)?;
    Ok((backend, rel))
}

/// The folder holding the profiles' lock files (ADR-0130 addendum):
/// Warpine's own, so none is left beside a program's profile.
const LOCK_FOLDER: &str = "C:\\OS2\\LOCKS";
/// How long a writer waits for another process's lock before it writes
/// without one (a process that hangs holding it must not stop the others).
const LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(5);
/// How often it tries again meanwhile.
const LOCK_POLL: std::time::Duration = std::time::Duration::from_millis(2);

/// A profile's lock, held through an open-file-description lock on the
/// first byte of its lock file (`set_file_locks`): released when the
/// handle closes, also when the process dies.
pub struct ProfileLock {
    backend: std::sync::Arc<dyn super::vfs::VfsBackend>,
    handle: super::vfs::VfsFileHandle,
}

impl std::fmt::Debug for ProfileLock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProfileLock").field("handle", &self.handle).finish_non_exhaustive()
    }
}

/// The lock file of the profile at `os2_path`: in [`LOCK_FOLDER`], named
/// by an FNV-1a hash of the file's drive and lower-case path, so every
/// process names the same one.
fn lock_file(dm: &DriveManager, os2_path: &str) -> Option<String> {
    let (drive, rel) = dm.resolve_path(os2_path).ok()?;
    let id = format!("{}:{}", (b'A' + drive) as char, rel.to_ascii_lowercase());
    let hash = id.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    Some(format!("{LOCK_FOLDER}\\{hash:016X}.LCK"))
}

/// Take the lock of the profile at OS/2 path `os2_path`, waiting for
/// another process's for at most [`LOCK_WAIT`]; `None` when there is no
/// lock folder yet (nothing written: `make_parent` makes it first) or the
/// wait ran out.
pub fn lock(dm: &DriveManager, os2_path: &str) -> Option<ProfileLock> {
    let (backend, rel) = lock_target(dm, os2_path)?;
    wait_for_lock(backend, &rel, os2_path)
}

/// [`lock`], with the drive manager's lock held only to find the lock
/// file: the wait for another process happens without it (ADR-0193 rule
/// 5; code review 2026-12-12: every file call of the waiting process
/// stopped meanwhile).
pub fn lock_outside(drive_mgr: &super::mutex_ext::Ordered<DriveManager>, os2_path: &str) -> Option<ProfileLock> {
    use super::mutex_ext::MutexExt;
    let (backend, rel) = lock_target(&drive_mgr.lock_or_recover(), os2_path)?;
    wait_for_lock(backend, &rel, os2_path)
}

/// Whether the lock folder exists (something was written before).
pub fn lock_folder_exists(dm: &DriveManager) -> bool {
    let Ok((drive, rel)) = dm.resolve_path_unchecked(LOCK_FOLDER) else { return false };
    dm.backend(drive).is_ok_and(|b| b.query_path_info(&rel, 1).is_ok())
}

/// The backend and path of the lock file of the profile at `os2_path`.
fn lock_target(dm: &DriveManager, os2_path: &str) -> Option<(std::sync::Arc<dyn super::vfs::VfsBackend>, String)> {
    // Warpine's own file, in a folder a package's guest may not reach
    // (`vfs_package::kept_from_package`): resolved past that.
    let (drive, rel) = dm.resolve_path_unchecked(&lock_file(dm, os2_path)?).ok()?;
    Some((dm.backend_arc(drive)?, rel))
}

/// Open the lock file `rel` on `backend` and take its lock, waiting for
/// another process's for at most [`LOCK_WAIT`].
fn wait_for_lock(backend: std::sync::Arc<dyn super::vfs::VfsBackend>, rel: &str, os2_path: &str) -> Option<ProfileLock> {
    let flags = OpenFlags { exist_action: ExistAction::Open, new_action: NewAction::Create };
    let deadline = std::time::Instant::now() + LOCK_WAIT;
    // Two writers may make the lock file at once, and one open then fail:
    // tried again until the deadline. No lock folder at all: none.
    if backend.query_path_info(rel.rsplit_once('/').map_or("", |(d, _)| d), 1).is_err() { return None; }
    let handle = loop {
        match backend.open(rel, OpenMode::ReadWrite, SharingMode::DenyNone, flags, FileAttribute::NORMAL) {
            Ok((h, _)) => break h,
            Err(_) if std::time::Instant::now() < deadline => std::thread::sleep(LOCK_POLL),
            Err(_) => return None,
        }
    };
    let first = [super::vfs::FileLockRange { offset: 0, length: 1 }];
    loop {
        if backend.set_file_locks(handle, &[], &first, false).is_ok() {
            return Some(ProfileLock { backend, handle });
        }
        if std::time::Instant::now() >= deadline {
            log::warn!("profile {os2_path}: another process holds its lock; writing without it");
            let _ = backend.close(handle);
            return None;
        }
        std::thread::sleep(LOCK_POLL);
    }
}

/// Before a write: make the folder of the profile at `os2_path` when it
/// is one of Warpine's own (`own`: a first write of `C:\OS2\OS2.INI`)
/// and the lock folder, so the lock can be taken and the first writers
/// are kept apart too.
pub fn make_parent(dm: &DriveManager, os2_path: &str, own: bool) {
    let make = |path: &str| {
        if let Ok((backend, rel)) = locate(dm, path)
            && let Some(pos) = rel.rfind('/')
            && backend.query_path_info(&rel[..pos], 1).is_err()
        {
            let _ = backend.create_dir(&rel[..pos]);
        }
    };
    if own { make(os2_path); }
    if let Some(lock) = lock_file(dm, os2_path) {
        // C:\OS2 first, then its LOCKS.
        make(LOCK_FOLDER);
        make(&lock);
    }
}

/// Release `lock` (its handle closed); no lock of Warpine's is needed.
pub fn unlock(lock: ProfileLock) {
    let _ = lock.backend.close(lock.handle);
}

/// Load the profile at OS/2 path `os2_path`; a missing file is an empty
/// profile.
pub fn load(dm: &DriveManager, os2_path: &str) -> Result<Profile, StoreError> {
    let (backend, rel) = locate(dm, os2_path)?;
    match read_file(backend, &rel)? {
        None => Ok(Profile::default()),
        Some(text) => Profile::parse(&text).map_err(StoreError::Corrupt),
    }
}

/// The format of the profile at OS/2 path `os2_path`, when a newer Warpine
/// wrote it (ADR-0252). Its start alone is read.
pub fn later_at(dm: &DriveManager, os2_path: &str) -> Option<u32> {
    let (backend, rel) = locate(dm, os2_path).ok()?;
    later_format(&read_start(backend, &rel, PROFILE_MAGIC.len() * 2).ok()??)
}

/// The user's or the system's profile on the drive C in host folder `dir`
/// that a newer Warpine wrote, with its format.
pub fn newer_on(dir: &std::path::Path) -> Option<(&'static str, u32)> {
    const DRIVE_C: u8 = 2;
    let mut dm = DriveManager::new();
    dm.mount(DRIVE_C, Box::new(super::vfs_hostdir::HostDirBackend::new(dir.to_path_buf()).ok()?));
    [super::pmshapi::USER_PROFILE_PATH, super::pmshapi::SYSTEM_PROFILE_PATH].into_iter().find_map(|p| Some((p, later_at(&dm, p)?)))
}

/// Whether a file exists at OS/2 path `os2_path`.
pub fn exists(dm: &DriveManager, os2_path: &str) -> bool {
    locate(dm, os2_path).is_ok_and(|(backend, rel)| backend.query_path_info(&rel, 1).is_ok())
}

/// Save `profile` at OS/2 path `os2_path`, atomically. With `make_parent`,
/// the parent directory is created first when missing (`C:\OS2`).
pub fn save(dm: &DriveManager, os2_path: &str, profile: &Profile, make_parent: bool)
    -> Result<(), StoreError>
{
    let (backend, rel) = locate(dm, os2_path)?;
    if make_parent
        && let Some(pos) = rel.rfind('/')
        && backend.query_path_info(&rel[..pos], 1).is_err()
    {
        let _ = backend.create_dir(&rel[..pos]);
    }
    write_file_atomic(backend, &rel, &profile.serialize(), true)
}

/// Make an empty profile at OS/2 path `os2_path`, unless another process
/// has made one there meanwhile: what that one wrote stays.
pub fn create(dm: &DriveManager, os2_path: &str) -> Result<(), StoreError> {
    let (backend, rel) = locate(dm, os2_path)?;
    write_file_atomic(backend, &rel, &Profile::default().serialize(), false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::vfs::DriveConfig;
    use crate::loader::vfs_hostdir::HostDirBackend;

    fn sample() -> Profile {
        let mut p = Profile::default();
        p.set(b"App", b"Key", b"value\0");
        p.set(b"App", b"Blob", &[0, 1, 0xFF, b'"', b'\\', b'\n']);
        p.set(b"Other \"quoted\"", b"k", b"");
        p
    }

    /// A newer Warpine's profile (ADR-0252) is known by its first line.
    #[test]
    fn a_newer_profile_is_named() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(newer_on(dir.path()), None);
        assert_eq!(newer_on(&dir.path().join("none")), None);
        std::fs::create_dir(dir.path().join("OS2")).unwrap();
        std::fs::write(dir.path().join("OS2/os2.ini"), PROFILE_MAGIC).unwrap();
        assert_eq!(newer_on(dir.path()), None);
        std::fs::write(dir.path().join("OS2/OS2SYS.INI"), format!("; warpine-profile 2\n{}", "\u{FF}".repeat(40_000))).unwrap();
        assert_eq!(newer_on(dir.path()), Some((crate::loader::pmshapi::SYSTEM_PROFILE_PATH, 2)));
        assert!(matches!(load(&drive(dir.path()), "C:\\OS2\\OS2SYS.INI"), Err(StoreError::Corrupt(ParseError { reason: NEWER, .. }))));
    }

    fn drive(dir: &std::path::Path) -> DriveManager {
        let mut dm = DriveManager::new();
        dm.set_drive_config(2, DriveConfig { host_path: dir.to_path_buf(), label: "T".into(),
                                             read_only: false });
        dm.mount(2, Box::new(HostDirBackend::new(dir.to_path_buf()).unwrap()));
        dm
    }

    /// Opening a new profile does not empty one that another process made
    /// at the same moment.
    #[test]
    fn a_profile_made_meanwhile_keeps_what_is_in_it() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dm = drive(tmp.path());
        create(&dm, "C:\\NEW.INI").unwrap();
        assert_eq!(load(&dm, "C:\\NEW.INI").unwrap(), Profile::default());
        save(&dm, "C:\\NEW.INI", &sample(), false).unwrap();
        create(&dm, "C:\\NEW.INI").unwrap();
        assert_eq!(load(&dm, "C:\\NEW.INI").unwrap(), sample());
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 1, "no temporary file left");
    }

    /// Code review 2026-12-12: a package's guest cannot reach the lock
    /// files (it could hold one and stall every writer of the session),
    /// while Warpine's own lock taking there still works.
    #[test]
    fn a_package_cannot_reach_the_lock_files_but_warpine_still_locks() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut dm = drive(tmp.path());
        save(&dm, "C:\\OS2\\OS2.INI", &sample(), true).unwrap();
        std::fs::create_dir_all(tmp.path().join("OS2/LOCKS")).unwrap();
        let lock_path = lock_file(&dm, "C:\\OS2\\OS2.INI").unwrap();
        assert_eq!(lock_path.rsplit_once('\\').unwrap().0,
                   format!("{}\\{}", super::super::vfs_package::SYSTEM_FOLDER, super::super::vfs_package::LOCK_FOLDER_NAME));
        // The folders a package's guest is kept out of (applied directly:
        // `inherit::protect_from_guest` also sets the process's own).
        for hidden in crate::loader::vfs_package::kept_from_package("org.x").split(';')
            .filter_map(|f| f.strip_prefix(crate::loader::inherit::GUEST_HIDDEN_MARK)) {
            dm.hide_from_guest(hidden).unwrap();
        }
        assert!(dm.resolve_path(&lock_path).is_err(), "the guest is kept from it");
        let held = lock(&dm, "C:\\OS2\\OS2.INI").expect("Warpine still takes the lock");
        unlock(held);
    }

    #[test]
    fn save_and_load_through_the_vfs() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dm = drive(tmp.path());
        assert!(!exists(&dm, "C:\\OS2\\OS2.INI"));
        assert_eq!(load(&dm, "C:\\OS2\\OS2.INI").unwrap(), Profile::default());
        let p = sample();
        assert_eq!(save(&dm, "C:\\OS2\\OS2.INI", &p, false), Err(StoreError::Write),
                   "no parent directory");
        save(&dm, "C:\\OS2\\OS2.INI", &p, true).unwrap();
        assert!(exists(&dm, "C:\\os2\\os2.ini"));
        assert_eq!(load(&dm, "c:\\os2\\OS2.INI").unwrap(), p);
        // Only the profile is left: the temporary file was renamed.
        let names: Vec<_> = std::fs::read_dir(tmp.path().join("OS2")).unwrap()
            .flatten().map(|e| e.file_name()).collect();
        assert_eq!(names, vec![std::ffi::OsString::from("OS2.INI")]);
        // Saving again replaces the file.
        save(&dm, "C:\\OS2\\OS2.INI", &Profile::default(), true).unwrap();
        assert_eq!(load(&dm, "C:\\OS2\\OS2.INI").unwrap(), Profile::default());
    }

    #[test]
    fn load_reports_corrupt_files_and_unmounted_drives() {
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::write(tmp.path().join("BIN.INI"), b"\xFF\xFF\xFF\xFF").unwrap();
        let dm = drive(tmp.path());
        assert!(matches!(load(&dm, "C:\\BIN.INI"), Err(StoreError::Corrupt(_))));
        assert_eq!(load(&dm, "Q:\\X.INI"), Err(StoreError::Open));
        assert_eq!(save(&dm, "Q:\\X.INI", &Profile::default(), true), Err(StoreError::Open));
    }

    #[test]
    fn paths_cannot_leave_the_drive() {
        let tmp = tempfile::TempDir::new().unwrap();
        let inner = tmp.path().join("c");
        std::fs::create_dir(&inner).unwrap();
        let dm = drive(&inner);
        // `..` stops at the drive's root.
        let _ = save(&dm, "C:\\..\\ESCAPE.INI", &sample(), false);
        assert!(!tmp.path().join("ESCAPE.INI").exists());
        assert_eq!(load(&dm, "C:\\..\\..\\ESCAPE.INI").unwrap(), sample());
    }
}
