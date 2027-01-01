// SPDX-License-Identifier: GPL-3.0-or-later
//
// `DosCopy` (ADR-0247 decision 3): a file or a folder with everything in
// it, copied within a drive or between two, as the Control Program
// Reference describes the call and its options. CMD.EXE's COPY and XCOPY
// and a dropped file are copied here too.
//
// Each file is looked up under the drive manager's lock
// (`DriveManager::copy_plan`) and copied after it, so the process's other
// threads keep their files meanwhile (ADR-0168, step 2). Both files are
// opened as `DosOpen` opens them: beneath their drive's root (ADR-0009),
// and refused when a program has them open against it (ADR-0247).

use super::constants::{DCPY_APPEND, DCPY_EXISTING, DCPY_FAILEAS};
use super::mutex_ext::{MutexExt, Ordered};
use super::vfs::*;

/// Bytes moved between two looks at whether to stop, where the host cannot
/// copy by itself.
const COPY_STEP: usize = 64 * 1024;

/// Every kind of entry, for a folder's list.
const EVERY_ENTRY: FileAttribute = FileAttribute(FileAttribute::HIDDEN.0 | FileAttribute::SYSTEM.0 | FileAttribute::DIRECTORY.0);

/// Where the drives are: behind their lock, held for `f` alone.
pub(crate) trait Drives {
    fn with<R>(&self, f: impl FnOnce(&DriveManager) -> R) -> R;
}

impl Drives for Ordered<DriveManager> {
    fn with<R>(&self, f: impl FnOnce(&DriveManager) -> R) -> R { f(&self.lock_or_recover()) }
}

/// Unit tests that own their drives.
#[cfg(test)]
impl Drives for DriveManager {
    fn with<R>(&self, f: impl FnOnce(&DriveManager) -> R) -> R { f(self) }
}

/// Copy `src` to `dst` as `DosCopy` does with `option` (`DCPY_*`), given up
/// with `ERROR_INTERRUPT` once `stop` says so.
pub fn copy_unlocked(dm: &Ordered<DriveManager>, src: &str, dst: &str, option: u32, stop: &dyn Fn() -> bool) -> VfsResult<()> {
    // A source inside a package, read with the lock let go (round six).
    ready_package(dm, src);
    copy_with(dm, src, dst, option, stop)
}

pub(crate) fn copy_with(dm: &impl Drives, src: &str, dst: &str, option: u32, stop: &dyn Fn() -> bool) -> VfsResult<()> {
    if option & !(DCPY_EXISTING | DCPY_APPEND | DCPY_FAILEAS) != 0 { return Err(Os2Error::INVALID_PARAMETER); }
    let (src, dst) = dm.with(|dm| Ok((dm.qualified_name(src)?, dm.qualified_name(dst)?)))?;
    Copy { dm, option, stop }.entry(&src, &dst, false)
}

/// Copy file `src` to `dst`, both of `backend` (its unit tests).
#[cfg(test)]
pub(crate) fn copy_in(backend: &dyn VfsBackend, src: &str, dst: &str) -> VfsResult<()> {
    let ends = Ends { src: backend, dst: backend, rel_src: src, rel_dst: dst, onto_itself: false, into_itself: false };
    let status = backend.query_path_info(src, 1)?;
    Copy { dm: &DriveManager::new(), option: DCPY_EXISTING, stop: &|| false }.file(&ends, &status, false)
}

/// Give the content of file `src` to `take`, piece by piece: a copy to a
/// device.
pub fn copy_to_device(dm: &Ordered<DriveManager>, src: &str, stop: &dyn Fn() -> bool,
                      take: &mut dyn FnMut(&[u8]) -> VfsResult<()>) -> VfsResult<()> {
    ready_package(dm, src);
    let ReadPlan { backend, rel, .. } = dm.lock_or_recover().read_plan(src, 0)?;
    if backend.query_path_info(&rel, 1)?.attributes.contains(FileAttribute::DIRECTORY) { return Err(Os2Error::DIRECTORY); }
    let from = Open::source(&*backend, &rel)?;
    let mut buf = vec![0u8; COPY_STEP];
    loop {
        if stop() { return Err(Os2Error::INTERRUPT); }
        match backend.read(from.handle, &mut buf)? {
            0 => return Ok(()),
            n => take(&buf[..n])?,
        }
    }
}

/// Both ends of one entry's copy ([`CopyPlan`]).
struct Ends<'a> {
    src: &'a dyn VfsBackend,
    dst: &'a dyn VfsBackend,
    rel_src: &'a str,
    rel_dst: &'a str,
    onto_itself: bool,
    into_itself: bool,
}

/// A backend's open file, closed when dropped.
struct Open<'a> {
    backend: &'a dyn VfsBackend,
    handle: VfsFileHandle,
}

impl<'a> Open<'a> {
    fn new(backend: &'a dyn VfsBackend, rel: &str, mode: OpenMode, sharing: SharingMode, flags: OpenFlags) -> VfsResult<(Self, OpenAction)> {
        let (handle, action) = backend.open(rel, mode, sharing, flags, FileAttribute::NORMAL)
            // A FIFO nobody reads.
            .map_err(|e| if e == Os2Error::PIPE_NOT_CONNECTED { Os2Error::ACCESS_DENIED } else { e })?;
        let open = Open { backend, handle };
        // A FIFO or a device is not copied (code review 2026-12-11: a device
        // on a drive was copied until the disk was full).
        if backend.stream_file(handle).is_some() { return Err(Os2Error::ACCESS_DENIED); }
        Ok((open, action))
    }

    /// Refused only when somebody denies reading: a file open for writing
    /// that denies nothing is copied as it is (unverified).
    fn source(backend: &'a dyn VfsBackend, rel: &str) -> VfsResult<Self> {
        let flags = OpenFlags { exist_action: ExistAction::Open, new_action: NewAction::Fail };
        Ok(Self::new(backend, rel, OpenMode::ReadOnly, SharingMode::DenyNone, flags)?.0)
    }
}

impl Drop for Open<'_> {
    fn drop(&mut self) { let _ = self.backend.close(self.handle); }
}

/// What a path of the target names.
enum Target { Nothing, File(FileStatus), Folder }

fn target_at(backend: &dyn VfsBackend, rel: &str) -> VfsResult<Target> {
    match backend.query_path_info(rel, 1) {
        Ok(st) if st.attributes.contains(FileAttribute::DIRECTORY) => Ok(Target::Folder),
        Ok(st) => Ok(Target::File(st)),
        Err(e) if e == Os2Error::FILE_NOT_FOUND || e == Os2Error::PATH_NOT_FOUND => Ok(Target::Nothing),
        Err(e) => Err(e),
    }
}

/// Give `rel` the times and the attributes of `from`. What the host does
/// not let this user set stays as it is (unverified), as for a file of
/// another user's.
fn put_status(backend: &dyn VfsBackend, rel: &str, from: &FileStatus) {
    let _ = backend.set_path_info(rel, 1, from);
}

struct Copy<'a, D: Drives> {
    dm: &'a D,
    option: u32,
    stop: &'a dyn Fn() -> bool,
}

impl<D: Drives> Copy<'_, D> {
    /// Copy whatever `src` names (full paths); `within` a folder that is
    /// being copied.
    fn entry(&self, src: &str, dst: &str, within: bool) -> VfsResult<()> {
        if (self.stop)() { return Err(Os2Error::INTERRUPT); }
        // The longest path bounds the folders in one another too, links back
        // up among them.
        let plan = self.dm.with(|dm| dm.copy_plan(src, dst))?;
        let plan = &Ends {
            src: &*plan.src, dst: &*plan.dst, rel_src: &plan.rel_src, rel_dst: &plan.rel_dst,
            onto_itself: plan.onto_itself, into_itself: plan.into_itself,
        };
        let from = plan.src.query_path_info(plan.rel_src, 1)?;
        if from.attributes.contains(FileAttribute::DIRECTORY) {
            self.folder(plan, &from, src, dst)
        } else {
            self.file(plan, &from, within)
        }
    }

    fn file(&self, plan: &Ends, status: &FileStatus, within: bool) -> VfsResult<()> {
        let (src, dst) = (plan.src, plan.dst);
        // "This is ignored when copying a directory, or if the target file
        // does not exist."
        let mut append = self.option & DCPY_APPEND != 0 && !within;
        let replace = self.option & DCPY_EXISTING != 0;
        // The host would empty a file replaced by itself.
        if plan.onto_itself { return Err(Os2Error::ACCESS_DENIED); }
        match target_at(dst, plan.rel_dst)? {
            Target::Nothing => append = false,
            // A folder's files whose names are there already are left out,
            // a single file's copy fails.
            _ if within && !replace => return Ok(()),
            Target::Folder => return Err(Os2Error::ACCESS_DENIED),
            Target::File(_) if !append && !replace => return Err(Os2Error::ACCESS_DENIED),
            Target::File(st) if st.attributes.contains(FileAttribute::READONLY) => return Err(Os2Error::ACCESS_DENIED),
            Target::File(_) => {}
        }
        let from = Open::source(src, plan.rel_src)?;
        let flags = OpenFlags {
            exist_action: if append { ExistAction::Open } else if replace { ExistAction::Replace } else { ExistAction::Fail },
            new_action: if append { NewAction::Fail } else { NewAction::Create },
        };
        let (to, _) = Open::new(dst, plan.rel_dst, OpenMode::ReadWrite, SharingMode::DenyReadWrite, flags)
            // Made by somebody else a moment ago.
            .map_err(|e| if e == Os2Error::OPEN_FAILED || e == Os2Error::FILE_EXISTS { Os2Error::ACCESS_DENIED } else { e })?;
        let old_size = if append { dst.seek(to.handle, 0, SeekMode::End)? } else { 0 };
        let copied = self.content(&from, &to, append.then_some(old_size)).and_then(|()| {
            if append { return Ok(()); }
            // Without read-only first: the EAs need a file that can be
            // written.
            let writable = FileStatus { attributes: FileAttribute(status.attributes.0 & !FileAttribute::READONLY.0), ..status.clone() };
            put_status(dst, plan.rel_dst, &writable);
            copy_eas(plan)
        });
        if let Err(e) = copied {
            // "Deletes the file from the target path", or "resizes the
            // target file to its original size".
            if append {
                let _ = dst.set_file_size(to.handle, old_size);
            } else {
                // While it is still open, so that it is nobody else's.
                let _ = dst.delete(plan.rel_dst);
                drop(to);
            }
            return Err(e);
        }
        put_status(dst, plan.rel_dst, status);
        Ok(())
    }

    /// Copy the bytes of `from` to `to`, behind the `old` ones of a file
    /// appended to. A new one gets the host's permissions of `from` too.
    fn content(&self, from: &Open, to: &Open, old: Option<u64>) -> VfsResult<()> {
        // By the host itself, which keeps holes and shares blocks.
        if let (Some(a), Some(b)) = (from.backend.data_file(from.handle), to.backend.data_file(to.handle)) {
            // As a read of it would answer.
            if !super::file_sharing::range_is_free(&a, 0, u64::MAX, false) { return Err(Os2Error::LOCK_VIOLATION); }
            return super::vfs_beneath::copy_data(&a, &b, old.unwrap_or(0), self.stop)
                .and_then(|()| if old.is_none() { b.set_permissions(a.metadata()?.permissions()) } else { Ok(()) })
                .map_err(|e| super::vfs_hostdir::HostDirBackend::map_io_error(&e));
        }
        let mut buf = vec![0u8; COPY_STEP];
        loop {
            if (self.stop)() { return Err(Os2Error::INTERRUPT); }
            let n = from.backend.read(from.handle, &mut buf)?;
            if n == 0 { return Ok(()); }
            let mut done = 0;
            while done < n {
                match to.backend.write(to.handle, &buf[done..n])? {
                    0 => return Err(Os2Error::DISK_FULL),
                    w => done += w,
                }
            }
        }
    }

    fn folder(&self, plan: &Ends, status: &FileStatus, src: &str, dst: &str) -> VfsResult<()> {
        if plan.into_itself { return Err(Os2Error::DIRECTORY); }
        // Before the target is made: were it in the source after all (by a
        // link), it is not copied into itself without end.
        let names = names_in(plan.src, plan.rel_src)?;
        let made = match target_at(plan.dst, plan.rel_dst)? {
            Target::File(_) => return Err(Os2Error::DIRECTORY),
            Target::Folder => false,
            Target::Nothing => {
                plan.dst.create_dir(plan.rel_dst)?;
                copy_eas(plan)?;
                true
            }
        };
        for name in names {
            let inside = |dir: &str| format!("{}\\{name}", dir.trim_end_matches('\\'));
            let (from, to) = (inside(src), inside(dst));
            // What the program cannot see is no part of the folder to it.
            if self.dm.with(|dm| dm.hidden_from_guest(&from)) { continue; }
            self.entry(&from, &to, true)?;
        }
        if made { put_status(plan.dst, plan.rel_dst, status); }
        Ok(())
    }
}

/// The names in folder `rel`, without `.` and `..`.
fn names_in(backend: &dyn VfsBackend, rel: &str) -> VfsResult<Vec<String>> {
    let pattern = if rel.is_empty() { "*".to_string() } else { format!("{}/*", rel.trim_end_matches('/')) };
    let (find, first) = match backend.find_first(&pattern, EVERY_ENTRY) {
        Ok(found) => found,
        Err(e) if e == Os2Error::NO_MORE_FILES || e == Os2Error::FILE_NOT_FOUND => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut names = Vec::new();
    let mut next = Ok(first);
    while let Ok(entry) = next {
        if entry.name != "." && entry.name != ".." { names.push(entry.name); }
        next = backend.find_next(find);
    }
    let _ = backend.find_close(find);
    Ok(names)
}

/// Copy the extended attributes of `plan`'s source to its target, which has
/// none. Every drive that can be written keeps them.
fn copy_eas(plan: &Ends) -> VfsResult<()> {
    for ea in plan.src.enum_ea(plan.rel_src)? { plan.dst.set_ea(plan.rel_dst, &ea)?; }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::vfs_hostdir::HostDirBackend;
    use super::*;

    /// Drives C and D in folders of their own, `files` on C.
    fn drives(files: &[(&str, &str)]) -> (DriveManager, tempfile::TempDir, tempfile::TempDir) {
        let (c, d) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        for (name, text) in files {
            let path = c.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let mut dm = DriveManager::new();
        dm.mount(2, Box::new(HostDirBackend::new(c.path().into()).unwrap()));
        dm.mount(3, Box::new(HostDirBackend::new(d.path().into()).unwrap()));
        (dm, c, d)
    }

    fn copy(dm: &DriveManager, src: &str, dst: &str, option: u32) -> u32 {
        copy_with(dm, src, dst, option, &|| false).err().map_or(0, |e| e.0)
    }

    fn text(dir: &tempfile::TempDir, name: &str) -> String { std::fs::read_to_string(dir.path().join(name)).unwrap_or_default() }

    const DENIED: u32 = Os2Error::ACCESS_DENIED.0;

    #[test]
    fn an_existing_file_is_replaced_or_appended_to_only_when_asked() {
        let (dm, c, _d) = drives(&[("a", "new"), ("b", "old old"), ("ro", "keep")]);
        assert_eq!(copy(&dm, "C:\\A", "C:\\B", 0), DENIED);
        assert_eq!(copy(&dm, "C:\\A", "C:\\B", DCPY_FAILEAS), DENIED);
        assert_eq!(text(&c, "b"), "old old");
        assert_eq!(copy(&dm, "C:\\A", "C:\\B", 8), Os2Error::INVALID_PARAMETER.0);
        assert_eq!(copy(&dm, "C:\\A", "C:\\B", DCPY_APPEND), 0);
        assert_eq!(text(&c, "b"), "old oldnew");
        assert_eq!(copy(&dm, "C:\\A", "C:\\B", DCPY_EXISTING), 0);
        assert_eq!(text(&c, "b"), "new");
        assert_eq!(copy(&dm, "C:\\A", "C:\\N", DCPY_APPEND), 0, "made when there is none");
        assert_eq!(text(&c, "N"), "new");
        let mut st = dm.query_path_info("C:\\RO", 1).unwrap();
        st.attributes = FileAttribute::READONLY;
        dm.set_path_info("C:\\RO", 1, &st).unwrap();
        for option in [DCPY_EXISTING, DCPY_APPEND] { assert_eq!(copy(&dm, "C:\\A", "C:\\RO", option), DENIED); }
        assert_eq!(copy(&dm, "C:\\A", "C:\\A", DCPY_APPEND), DENIED, "onto itself");
        assert_eq!(copy(&dm, "C:\\A", "C:\\NONE\\A", 0), Os2Error::PATH_NOT_FOUND.0);
    }

    #[test]
    fn a_folder_goes_with_what_is_in_it() {
        let (dm, c, d) = drives(&[("src/one", "1"), ("src/sub/two", "2"), ("src/sub/deep/three", "3")]);
        std::fs::create_dir(c.path().join("src/empty")).unwrap();
        dm.backend(2).unwrap().set_ea("SRC", &EaEntry { name: "NOTE".into(), value: b"x".to_vec(), flags: 0 }).unwrap();
        assert_eq!(copy(&dm, "C:\\SRC", "D:\\NEW", 0), 0);
        assert_eq!((text(&d, "NEW/one"), text(&d, "NEW/sub/two"), text(&d, "NEW/sub/deep/three")), ("1".into(), "2".into(), "3".into()));
        assert!(d.path().join("NEW/empty").is_dir());
        assert_eq!(dm.backend(3).unwrap().get_ea("NEW", "NOTE").unwrap().value, b"x");
        // Into the folder that is there: names there already stay, or are
        // replaced; never appended to.
        std::fs::write(d.path().join("NEW/one"), "mine").unwrap();
        std::fs::remove_file(d.path().join("NEW/sub/two")).unwrap();
        assert_eq!(copy(&dm, "C:\\SRC", "D:\\NEW", DCPY_APPEND), 0);
        assert_eq!((text(&d, "NEW/one"), text(&d, "NEW/sub/two")), ("mine".into(), "2".into()));
        assert_eq!(copy(&dm, "C:\\SRC", "D:\\NEW", DCPY_EXISTING), 0);
        assert_eq!(text(&d, "NEW/one"), "1");
        // Folder and file do not replace each other.
        std::fs::write(d.path().join("file"), "f").unwrap();
        assert_eq!(copy(&dm, "C:\\SRC", "D:\\FILE", DCPY_EXISTING), Os2Error::DIRECTORY.0);
        assert_eq!(copy(&dm, "D:\\FILE", "C:\\SRC", DCPY_EXISTING), DENIED);
    }

    /// Not into itself, by its name, by another drive or by a link.
    #[test]
    fn a_folder_is_not_copied_into_itself() {
        let (mut dm, c, d) = drives(&[("src/one", "1")]);
        dm.mount(4, Box::new(HostDirBackend::new(c.path().join("src")).unwrap()));
        std::os::unix::fs::symlink("src", c.path().join("link")).unwrap();
        for target in ["C:\\SRC", "C:\\SRC\\SUB", "E:\\SUB", "C:\\LINK\\SUB"] {
            assert_eq!(copy(&dm, "C:\\SRC", target, DCPY_EXISTING), Os2Error::DIRECTORY.0, "{target}");
        }
        assert_eq!(std::fs::read_dir(c.path().join("src")).unwrap().count(), 1, "nothing made");
        // A link back up ends at the longest path, or where the host follows
        // no more links: which is first depends on the folder's order.
        std::os::unix::fs::symlink("..", c.path().join("src/up")).unwrap();
        let rc = copy(&dm, "C:\\SRC", "D:\\SRC", 0);
        let ends = [Os2Error::FILENAME_EXCED_RANGE, Os2Error::FILE_NOT_FOUND, Os2Error::PATH_NOT_FOUND, Os2Error::ACCESS_DENIED];
        assert!(ends.iter().any(|e| e.0 == rc), "{rc}");
        assert!(std::fs::read_dir(d.path().join("SRC")).unwrap().next().is_some(), "it went some way");
    }

    /// A copy that fails leaves no half of a file, and an appended one as
    /// it was.
    #[test]
    fn a_failed_copy_is_taken_back() {
        let (dm, c, _d) = drives(&[("big", "0123456789"), ("b", "old")]);
        let looks = std::cell::Cell::new(0);
        // The first look is before the file is opened.
        let stop = || { looks.set(looks.get() + 1); looks.get() > 1 };
        for (dst, option) in [("C:\\NEW", 0), ("C:\\B", DCPY_APPEND), ("C:\\B", DCPY_EXISTING)] {
            looks.set(0);
            assert_eq!(copy_with(&dm, "C:\\BIG", dst, option, &stop), Err(Os2Error::INTERRUPT));
            if option == DCPY_APPEND { assert_eq!(text(&c, "b"), "old"); }
        }
        assert!(!c.path().join("NEW").exists() && !c.path().join("b").exists());
    }

    /// The sharing modes hold for both files, also those of this process.
    #[test]
    fn open_files_are_not_copied_against_their_sharing_mode() {
        let (mut dm, _c, _d) = drives(&[("a", "a"), ("b", "b")]);
        let open = |dm: &mut DriveManager, name: &str, sharing| dm.open_file(name, OpenMode::ReadWrite, sharing, OpenFlags::from_raw(1), FileAttribute::NORMAL).unwrap().0;
        let h = open(&mut dm, "C:\\A", SharingMode::DenyReadWrite);
        assert_eq!(copy(&dm, "C:\\A", "C:\\N", 0), Os2Error::SHARING_VIOLATION.0);
        assert_eq!(copy(&dm, "C:\\B", "C:\\A", DCPY_EXISTING), Os2Error::SHARING_VIOLATION.0);
        assert!(dm.query_path_info("C:\\N", 1).is_err());
        dm.close_file(h).unwrap();
        let h = open(&mut dm, "C:\\A", SharingMode::DenyNone);
        assert_eq!(copy(&dm, "C:\\A", "C:\\N", 0), 0, "open, but anybody may read it");
        dm.set_file_locks(h, &[], &[super::super::vfs::FileLockRange { offset: 0, length: 1 }], false).unwrap();
        assert_eq!(copy(&dm, "C:\\A", "C:\\M", 0), Os2Error::LOCK_VIOLATION.0, "but for a range");
        assert!(dm.query_path_info("C:\\M", 1).is_err());
        dm.close_file(h).unwrap();
    }

    #[test]
    fn times_and_attributes_come_along() {
        let (dm, _c, _d) = drives(&[("a", "a"), ("dir/x", "x")]);
        let when = crate::loader::clock::pack_fdate_ftime(&crate::loader::clock::LocalTime::new(1999, 12, 31, 23, 58, 4));
        for (from, to) in [("C:\\A", "D:\\A"), ("C:\\DIR", "D:\\DIR")] {
            let mut st = dm.query_path_info(from, 1).unwrap();
            (st.last_write_date, st.last_write_time) = when;
            st.attributes.0 |= FileAttribute::READONLY.0 | FileAttribute::HIDDEN.0;
            dm.set_path_info(from, 1, &st).unwrap();
            let want = dm.query_path_info(from, 1).unwrap();
            assert_eq!(copy(&dm, from, to, 0), 0);
            let got = dm.query_path_info(to, 1).unwrap();
            assert_eq!((got.last_write_date, got.last_write_time, got.attributes), (when.0, when.1, want.attributes), "{to}");
        }
    }
}
