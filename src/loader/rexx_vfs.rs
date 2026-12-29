// SPDX-License-Identifier: GPL-3.0-or-later
//
// Files for REXX (ADR-0084, ADR-0085): the stream functions' and
// REXXUTIL's file work, by OS/2 name, through the VFS, so it stays inside
// the drives; and REXXUTIL's screen, extended-attribute and INI work
// (ADR-0084 addendum) over the text screen, the VFS and the profiles. Both
// hosts of the interpreter use it: the built-in CMD.EXE
// (`cmd/rexx_host.rs`) and a program's RexxStart (`rexxapi/host.rs`).

use super::codepage::{cp_decode, cp_encode};
use super::mutex_ext::MutexExt;
use super::rexx::interp::{FileInfo, IniAnswer, IniRequest, IniTarget, OpenFor, ERROR_INVALID_HANDLE};
use super::vfs::{ExistAction, FileAttribute, FileStatus, NewAction, OpenFlags, OpenMode, Os2Error, SeekMode, SharingMode};
use super::SharedState;

/// The attributes a search matches: files and directories, hidden and
/// system ones too.
const ATTR_ALL_ENTRIES: u32 = 0x37;
/// The largest icon file SysSetIcon reads (an `.ICON` EA holds less).
const MAX_ICON_FILE: usize = 1 << 20;

/// The process's drives, for an interpreter; names in `codepage`.
pub struct VfsFiles<'a> {
    pub shared: &'a SharedState,
    pub codepage: u32,
}

/// A VFS file status as the interpreter's description of an entry.
fn file_info(name: Vec<u8>, status: &FileStatus) -> FileInfo {
    FileInfo {
        name, size: status.file_size, date: status.last_write_date, time: status.last_write_time,
        attributes: status.attributes.0,
    }
}

impl VfsFiles<'_> {
    /// A name from the script (its codepage) as an OS/2 path.
    fn os2(&self, name: &[u8]) -> String { cp_decode(name, self.codepage) }

    /// The current directory with its drive: `C:\DIR`, or `C:\` at a
    /// drive's root (DIRECTORY()).
    pub fn current_dir(&self) -> Vec<u8> {
        let dm = self.shared.drive_mgr.lock_or_recover();
        let drive = dm.current_disk();
        cp_encode(&format!("{}:\\{}", (b'A' + drive) as char, dm.current_dir_os2(drive)), self.codepage)
    }

    /// Make `name` the current directory, and its drive, when it names
    /// one, the current drive (a bare `D:` only the drive): 0 or an OS/2
    /// error code; nothing changes on an error.
    pub fn set_current_dir(&self, name: &[u8]) -> u32 {
        let path = self.os2(name);
        let bytes = path.as_bytes();
        let drive = (bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic())
            .then(|| bytes[0].to_ascii_uppercase() - b'A' + 1);
        let mut dm = self.shared.drive_mgr.lock_or_recover();
        if (path.len() > 2 || drive.is_none()) && let Err(e) = dm.set_current_dir(&path) {
            return e.0;
        }
        match drive.map(|d| dm.set_current_disk(d)) {
            Some(Err(e)) => e.0,
            _ => 0,
        }
    }

    pub fn full_name(&self, name: &[u8]) -> Option<Vec<u8>> {
        let (drive, rel) = self.shared.drive_mgr.lock_or_recover().resolve_path(&self.os2(name)).ok()?;
        let rel = super::vfs::normalize_rel_path(&rel)?;
        Some(cp_encode(&format!("{}:\\{}", (b'A' + drive) as char, rel.replace('/', "\\")), self.codepage))
    }

    pub fn file_open(&self, name: &[u8], mode: OpenFor) -> Result<u32, u32> {
        let (access, flags) = match mode {
            OpenFor::Read => (OpenMode::ReadOnly, OpenFlags { exist_action: ExistAction::Open, new_action: NewAction::Fail }),
            OpenFor::Write => (OpenMode::ReadWrite, OpenFlags { exist_action: ExistAction::Open, new_action: NewAction::Create }),
            OpenFor::Replace => (OpenMode::ReadWrite, OpenFlags { exist_action: ExistAction::Replace, new_action: NewAction::Create }),
        };
        let path = self.os2(name);
        super::vfs::open_file(&self.shared.drive_mgr, &path, access, SharingMode::DenyNone, flags, FileAttribute::NORMAL)
            .map(|(h, _)| h).map_err(|e| e.0)
    }

    // A stream's reads and writes run without the drive manager's lock
    // (ADR-0168); the stream's handle is the interpreter's own.
    pub fn file_read(&self, handle: u32, pos: u64, buf: &mut [u8]) -> Result<usize, u32> {
        let target = self.shared.drive_mgr.lock_or_recover().io_target(handle).map_err(|e| e.0)?;
        target.seek(pos as i64, SeekMode::Begin).map_err(|e| e.0)?;
        target.read(buf).map_err(|e| e.0)
    }

    pub fn file_write(&self, handle: u32, pos: u64, data: &[u8]) -> Result<(), u32> {
        let target = self.shared.drive_mgr.lock_or_recover().io_target(handle).map_err(|e| e.0)?;
        target.seek(pos as i64, SeekMode::Begin).map_err(|e| e.0)?;
        let mut done = 0;
        while done < data.len() {
            match target.write(&data[done..]) {
                Ok(0) => return Err(Os2Error::DISK_FULL.0),
                Ok(n) => done += n,
                Err(e) => return Err(e.0),
            }
        }
        Ok(())
    }

    pub fn file_size(&self, handle: u32) -> Result<u64, u32> {
        let dm = self.shared.drive_mgr.lock_or_recover();
        if !dm.is_file(handle) { return Err(ERROR_INVALID_HANDLE); }
        dm.query_file_info(handle, 1).map(|s| s.file_size).map_err(|e| e.0)
    }

    pub fn file_close(&self, handle: u32) {
        let mut dm = self.shared.drive_mgr.lock_or_recover();
        if dm.is_file(handle) { let _ = dm.close_file(handle); }
    }

    pub fn file_info(&self, name: &[u8]) -> Option<FileInfo> {
        let status = self.shared.drive_mgr.lock_or_recover().query_path_info(&self.os2(name), 1).ok()?;
        Some(file_info(self.full_name(name)?, &status))
    }

    pub fn file_find(&self, pattern: &[u8], limit: usize) -> Result<Vec<FileInfo>, u32> {
        let pattern = self.os2(pattern);
        let mut dm = self.shared.drive_mgr.lock_or_recover();
        let (handle, first) = dm.find_first(&pattern, FileAttribute(ATTR_ALL_ENTRIES), 1).map_err(|e| e.0)?;
        let mut found = Vec::new();
        let mut entry = Some(first);
        while let Some(e) = entry {
            if found.len() >= limit { break; }
            if e.name != "." && e.name != ".." { found.push(file_info(cp_encode(&e.name, self.codepage), &e.status)); }
            entry = dm.find_next(handle).ok();
        }
        let _ = dm.find_close(handle);
        Ok(found)
    }

    pub fn file_delete(&self, name: &[u8]) -> u32 {
        let path = self.os2(name);
        self.shared.drive_mgr.lock_or_recover().delete_file(&path).err().map_or(0, |e| e.0)
    }

    pub fn dir_make(&self, name: &[u8]) -> u32 {
        let path = self.os2(name);
        self.shared.drive_mgr.lock_or_recover().create_dir(&path).err().map_or(0, |e| e.0)
    }

    pub fn dir_remove(&self, name: &[u8]) -> u32 {
        let path = self.os2(name);
        self.shared.drive_mgr.lock_or_recover().delete_dir(&path).err().map_or(0, |e| e.0)
    }

    pub fn drives(&self) -> Vec<u8> {
        let map = self.shared.drive_mgr.lock_or_recover().logical_drive_map();
        (0..26u8).filter(|d| map & (1 << d) != 0).map(|d| b'A' + d).collect()
    }
}

impl VfsFiles<'_> {
    // ── The text screen (SysCurPos, SysCurState, SysTextScreenSize / Read) ──

    /// The cursor's row and column, moved to `to` when given (clamped to
    /// the screen): the position before.
    pub fn cursor_pos(&self, to: Option<(u16, u16)>) -> (u16, u16) {
        let mut vio = self.shared.console_mgr.lock_or_recover();
        let before = (vio.cursor_row, vio.cursor_col);
        if let Some((r, c)) = to {
            let (rows, cols) = (vio.rows, vio.cols);
            vio.set_cursor_pos(r.min(rows.saturating_sub(1)), c.min(cols.saturating_sub(1)));
        }
        before
    }

    pub fn cursor_state(&self, visible: bool) {
        self.shared.console_mgr.lock_or_recover().set_cursor_type(visible);
    }

    pub fn screen_size(&self) -> (u16, u16) {
        let vio = self.shared.console_mgr.lock_or_recover();
        (vio.rows, vio.cols)
    }

    /// `len` characters (to the screen's end without one) from `row`,
    /// `col`, in the codepage, a CR LF at each line's end crossed.
    pub fn screen_read(&self, row: u16, col: u16, len: Option<usize>) -> Vec<u8> {
        let vio = self.shared.console_mgr.lock_or_recover();
        let (rows, cols) = (vio.rows, vio.cols);
        if row >= rows || col >= cols { return Vec::new(); }
        let left = (rows - row) as usize * cols as usize - col as usize;
        let mut want = len.unwrap_or(left).min(left);
        let (mut r, mut c) = (row, col);
        let mut text = String::new();
        while want > 0 && r < rows {
            let n = (cols - c) as usize;
            let take = n.min(want);
            // read_cell_str counts bytes: a character and its attribute each.
            text.extend(vio.read_cell_str(r, c, (take * 2).min(u16::MAX as usize) as u16).into_iter().map(|(ch, _)| ch));
            want -= take;
            if take == n && want > 0 { text.push_str("\r\n"); }
            (r, c) = (r + 1, 0);
        }
        cp_encode(&text, self.codepage)
    }

    // ── Extended attributes (SysGetEA, SysPutEA) ──

    /// The backend path of file `name`.
    fn ea_path(&self, name: &[u8]) -> Result<(u8, String), u32> {
        let dm = self.shared.drive_mgr.lock_or_recover();
        let (drive, rel) = dm.resolve_path(&self.os2(name)).map_err(|e| e.0)?;
        let rel = super::vfs::normalize_rel_path(&rel).ok_or(Os2Error::PATH_NOT_FOUND.0)?;
        Ok((drive, rel))
    }

    /// The value of extended attribute `ea` of file `name` (as stored,
    /// its type word included); an OS/2 error code.
    pub fn ea_get(&self, name: &[u8], ea: &[u8]) -> Result<Vec<u8>, u32> {
        let (drive, rel) = self.ea_path(name)?;
        let dm = self.shared.drive_mgr.lock_or_recover();
        let backend = dm.backend(drive).map_err(|e| e.0)?;
        backend.query_path_info(&rel, 1).map_err(|e| e.0)?;
        match backend.get_ea(&rel, &String::from_utf8_lossy(ea)) {
            Ok(entry) => Ok(entry.value),
            // An attribute the file lacks reads as empty, as DosQueryPathInfo
            // gives it (unverified).
            Err(e) if e == Os2Error::EA_NOT_FOUND => Ok(Vec::new()),
            Err(e) => Err(e.0),
        }
    }

    /// Set extended attribute `ea` of file `name` to `value` (an empty
    /// value removes it): 0 or an OS/2 error code.
    pub fn ea_put(&self, name: &[u8], ea: &[u8], value: &[u8]) -> u32 {
        let (drive, rel) = match self.ea_path(name) { Ok(target) => target, Err(e) => return e };
        if ea.is_empty() || ea.len() > 255 { return Os2Error::INVALID_PARAMETER.0; }
        // Checked under the drive lock, written after it (round eight R1).
        let plan = match self.shared.drive_mgr.lock_or_recover().ea_plan(drive, &rel) {
            Ok(p) => p,
            Err(e) => return e.0,
        };
        if let Err(e) = plan.query_path_info(1) { return e.0; }
        let entry = super::vfs::EaEntry { name: String::from_utf8_lossy(ea).into_owned(), value: value.to_vec(), flags: 0 };
        plan.set_ea(&entry).map_or_else(|e| e.0, |()| 0)
    }

    // ── Icons, pipes and messages (round seven K7) ──

    /// SysSetIcon: icon file `icon`'s icon made file `name`'s own
    /// (WinSetFileIcon's `ICON_FILE`, `pm_pointer::set_file_icon`).
    pub fn set_icon(&self, name: &[u8], icon: &[u8]) -> bool {
        let Ok(bytes) = super::vfs::read_whole_file_unlocked(&self.shared.drive_mgr, &self.os2(icon), MAX_ICON_FILE) else { return false };
        super::pm_pointer::set_file_icon(self.shared, &self.os2(name), Some(&bytes)).is_ok()
    }

    /// SysWaitNamedPipe: DosWaitNPipe on pipe `name` (`\PIPE\...`), up
    /// to `msec`; 0 or its error code.
    pub fn wait_pipe(&self, name: &[u8], msec: u32, stop: &dyn Fn() -> bool) -> u32 {
        let name = self.os2(name).replace('/', "\\");
        if !super::npipe::is_pipe_name(&name) { return super::constants::ERROR_BAD_PIPE; }
        let path = match self.shared.npipes.lock_or_recover().socket_path(&name) {
            Ok(p) => p,
            Err(e) => return e,
        };
        super::npipe::wait_for_instance(&path, &name, msec, stop).map_or_else(|e| e, |()| 0)
    }

    /// SysGetMessage: message `number` of `file` (looked for in `C:\`, the
    /// current directory and `dpath`'s), `inserts` put in, or the text
    /// DosGetMessage gives when there is none.
    pub fn message(&self, number: u32, file: &[u8], inserts: &[Vec<u8>], dpath: &[u8]) -> Vec<u8> {
        let bytes = super::msgcalls::message_file_on_drives(&self.shared.drive_mgr, &self.os2(file), &self.os2(dpath));
        let inserts: Vec<Vec<u8>> = inserts.iter().take(super::msgcalls::MAX_INSERTIONS as usize).cloned().collect();
        super::msgcalls::compose_message(bytes.as_deref().map_err(|&why| why), file, number, &inserts, &|| None, self.codepage).1
    }

    // ── INI files (SysIni) ──

    /// Run `req` on the profiles: the user's, the system's, both, or a
    /// file opened for it (and closed after); `None` for SysIni's 'ERROR:'.
    pub fn ini(&self, req: IniRequest) -> Option<IniAnswer> {
        use super::constants::{HINI_PROFILE, HINI_SYSTEMPROFILE, HINI_USERPROFILE};
        let target = match &req {
            IniRequest::Set { target, .. } | IniRequest::Query { target, .. } | IniRequest::DeleteKey { target, .. }
            | IniRequest::DeleteApp { target, .. } | IniRequest::Keys { target, .. } | IniRequest::Apps { target } => target.clone(),
        };
        let (hini, opened) = {
            let mut table = self.shared.profiles.lock_or_recover();
            let dm = self.shared.drive_mgr.lock_or_recover();
            match &target {
                IniTarget::User => (HINI_USERPROFILE, false),
                IniTarget::System => (HINI_SYSTEMPROFILE, false),
                IniTarget::Both => (HINI_PROFILE, false),
                IniTarget::File(f) => (table.open_profile(&dm, &self.os2(f)).ok()?, true),
            }
        };
        let names = |list: Vec<u8>| -> Vec<Vec<u8>> {
            list.split(|&b| b == 0).filter(|n| !n.is_empty()).map(<[u8]>::to_vec).collect()
        };
        // A write's cross-process lock is taken with no lock of this process
        // held (ADR-0193 rule 5), then the table locked again.
        let writes = matches!(req, IniRequest::Set { .. } | IniRequest::DeleteKey { .. } | IniRequest::DeleteApp { .. });
        let held = if writes { super::pmshapi::take_write_lock(&self.shared.profiles, &self.shared.drive_mgr, hini) } else { None };
        let mut table = self.shared.profiles.lock_or_recover();
        let run = |table: &super::pmshapi::ProfileTable| {
            let dm = self.shared.drive_mgr.lock_or_recover();
            match req {
            IniRequest::Set { app, key, value, .. } => table.write(&dm, hini, &app, Some(&key), Some(&value)).ok().map(|()| IniAnswer::Done),
            IniRequest::Query { app, key, .. } => table.query_value(&dm, hini, &app, &key).ok().map(IniAnswer::Value),
            IniRequest::DeleteKey { app, key, .. } => table.query_value(&dm, hini, &app, &key).ok()
                .and_then(|_| table.write(&dm, hini, &app, Some(&key), None).ok()).map(|()| IniAnswer::Done),
            IniRequest::DeleteApp { app, .. } => table.query_names(&dm, hini, Some(&app)).ok()
                .and_then(|_| table.write(&dm, hini, &app, None, None).ok()).map(|()| IniAnswer::Done),
            IniRequest::Keys { app, .. } => table.query_names(&dm, hini, Some(&app)).ok().map(|l| IniAnswer::Names(names(l))),
            IniRequest::Apps { .. } => table.query_names(&dm, hini, None).ok().map(|l| IniAnswer::Names(names(l))),
            }
        };
        let answer = table.holding(held, || run(&table));
        if opened { let _ = table.close_profile(hini); }
        answer
    }
}

