// SPDX-License-Identifier: GPL-3.0-or-later
//! Session restore (ADR-0199): the programs open when the session's
//! desktop was shut down, recorded in the user profile so the next
//! session's Workplace Shell can start them again where their windows were.
//!
//! The Shell's Shut down marks the user profile (`WrpWPS:Session`,
//! `Recording` = `1`) before it asks every program to save and close
//! (`WM_SAVEAPPLICATION`, ADR-0190). Each program's own Warpine, taking
//! that message for one of its `FCF_TASKLIST` frames through
//! `WinDispatchMsg`, writes one record of itself there
//! (`session_record`): its program's OS/2 path, its arguments, its current
//! directory and the frame's place. The next `WPSHELL /DESKTOP` clears the
//! mark, reads the records (by its `Restore` setting: `always`, `ask` or
//! `never`), deletes them, and starts the programs with `WinStartApp`, the
//! place as `swpInitial`.
//!
//! A package's process works in its own confined user profile, so it
//! neither sees the mark nor writes a record there: it asks the Shell's bus
//! service instead (`RecordSession`, ADR-0199 addendum), which checks the
//! mark and the caller's package and records the package's program as its
//! `.WAP` in `C:\WARPINE\APPS` (another of its programs through that
//! `.WAP`), restored as that package. Only programs on a drive are
//! recorded, never one in `C:\WARPINE\SHELL`.

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::session_record::*;

impl super::Loader {
    /// `WM_SAVEAPPLICATION` taken for window `hwnd` (`WinDispatchMsg`):
    /// while the Shell's Shut down marks the user profile, record this
    /// program for the next session if `hwnd` is one of its `FCF_TASKLIST`
    /// frames (ADR-0199). Each program is recorded once.
    pub(super) fn record_session_entry(&self, hwnd: u32) {
        // A package's program asks the Shell: its profile is its own.
        if self.shared.exe_drive_path.lock_or_recover().is_some() {
            self.record_package_session(hwnd);
            return;
        }
        let Some(entry) = self.session_entry_for(hwnd) else { return };
        let Some(record) = encode(&entry) else { return };
        let held = super::pmshapi::take_write_lock(&self.shared.profiles, &self.shared.drive_mgr, HINI_USERPROFILE);
        let profiles = self.shared.profiles.lock_or_recover();
        profiles.holding(held, || {
            let dm = self.shared.drive_mgr.lock_or_recover();
            let value = |k: &[u8]| profiles.query_value(&dm, HINI_USERPROFILE, SESSION_APP, k).ok();
            if value(RECORDING_KEY).as_deref().map(|v| v.strip_suffix(&[0]).unwrap_or(v)) != Some(b"1") { return; }
            // This program once, and at most MAX_SESSION_ENTRIES.
            let mut free = None;
            for n in 0..MAX_SESSION_ENTRIES {
                match value(&record_key(n)) {
                    Some(v) => if decode(&v).is_some_and(|e| e.program == entry.program && e.params == entry.params) { return },
                    None => { free.get_or_insert(n); }
                }
            }
            if let Some(n) = free {
                let _ = profiles.write(&dm, HINI_USERPROFILE, SESSION_APP, Some(&record_key(n)), Some(&record));
            }
        });
    }

    /// A package's program, its frame `hwnd` taking `WM_SAVEAPPLICATION`:
    /// asks the Shell to record it (`RecordSession`), which does so only
    /// while its Shut down marks the user profile. Once a process, after
    /// the Shell recorded it or when no Shell answered.
    fn record_package_session(&self, hwnd: u32) {
        use std::sync::atomic::Ordering;
        if self.shared.session_recorded.load(Ordering::SeqCst) { return; }
        let Some((program, params, pos)) = self.package_session_entry(hwnd) else { return };
        let answer = self.workplace().record_session(&program, &params, &pos);
        if answer != Some(false) { self.shared.session_recorded.store(true, Ordering::SeqCst); }
    }

    /// What a package's frame `hwnd` is recorded as: its program's path in
    /// the package, its arguments and its place (`POS`'s text); `None`
    /// when it is no `FCF_TASKLIST` frame or not a package's program.
    pub(super) fn package_session_entry(&self, hwnd: u32) -> Option<(String, Vec<u8>, String)> {
        let (x, y, cx, cy, state) = self.frame_place(hwnd)?;
        let path = self.shared.exe_drive_path.lock_or_recover().clone()?;
        let folder = self.shared.package_folder.lock_or_recover().clone()?;
        // C:\WARPINE\PACKAGES\<ID>\BIN\EDIT.EXE: BIN\EDIT.EXE.
        let program = path.get(folder.len()..).filter(|_| path.get(..folder.len()).is_some_and(|p| p.eq_ignore_ascii_case(&folder)))?
            .strip_prefix('\\')?.to_string();
        let params = self.shared.startup.lock_or_recover().args.trim_ascii().to_vec();
        Some((program, params, format!("{x},{y},{cx},{cy},{state}")))
    }

    /// The place frame `hwnd` is recorded at, `(x, y, cx, cy, state)`:
    /// `None` when it is no `FCF_TASKLIST` frame. A minimized (state 1) or
    /// maximized (2) frame at its normal place.
    fn frame_place(&self, hwnd: u32) -> Option<(i32, i32, i32, i32, u32)> {
        let wm = self.shared.window_mgr.lock_or_recover();
        let w = wm.get_window(hwnd)?;
        if w.frame_flags & FCF_TASKLIST == 0 || !wm.is_frame_window(hwnd) { return None; }
        let state = if w.style & WS_MINIMIZED != 0 { 1 } else if w.style & WS_MAXIMIZED != 0 { 2 } else { 0 };
        let word = |i: i32, d: i32| if state == 0 { d } else { wm.word(hwnd, i).unwrap_or(d) };
        Some((word(QWS_XRESTORE, w.x), word(QWS_YRESTORE, w.y), word(QWS_CXRESTORE, w.cx), word(QWS_CYRESTORE, w.cy), state))
    }

    /// What this program's frame `hwnd` would be recorded as: `None` when it
    /// is no `FCF_TASKLIST` frame or the program is not on a drive.
    pub(super) fn session_entry_for(&self, hwnd: u32) -> Option<SessionEntry> {
        let (x, y, cx, cy, state) = self.frame_place(hwnd)?;
        // Only a program on a drive: its host file mapped through them
        // (`os2_exe_path` would name one outside them `C:\<name>`).
        let exe = self.shared.exe_name.lock_or_recover().clone();
        let (program, dir) = {
            let dm = self.shared.drive_mgr.lock_or_recover();
            let program = std::path::Path::new(&exe).canonicalize().ok().and_then(|p| dm.host_to_os2_path(&p))?;
            let drive = dm.current_disk();
            (program, format!("{}:\\{}", char::from(b'A'.checked_add(drive)?), dm.current_dir_os2(drive)))
        };
        let params = String::from_utf8_lossy(&self.shared.startup.lock_or_recover().args).trim().to_string();
        Some(SessionEntry { program, params, dir, x, y, cx, cy, state })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::pm_frame::FRAME_CLASS;
    use super::super::vfs::DriveConfig;
    use super::super::vfs_hostdir::HostDirBackend;
    use super::super::Loader;

    /// A mock loader whose C: is a temporary directory holding
    /// `APPS\EDIT.EXE`, running that program with `notes.txt`, with a
    /// `FCF_TASKLIST` frame and a plain one.
    fn fixture() -> (Loader, tempfile::TempDir, u32, u32) {
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::create_dir_all(tmp.path().join("APPS")).unwrap();
        std::fs::write(tmp.path().join("APPS/EDIT.EXE"), b"MZ").unwrap();
        let l = Loader::new_mock();
        {
            let mut dm = l.shared.drive_mgr.lock_or_recover();
            dm.set_drive_config(2, DriveConfig { host_path: tmp.path().to_path_buf(), label: "T".into(), read_only: false });
            dm.mount(2, Box::new(HostDirBackend::new(tmp.path().to_path_buf()).unwrap()));
        }
        set_exe(&l, &tmp.path().join("APPS/EDIT.EXE"));
        l.shared.startup.lock_or_recover().args = b" notes.txt".to_vec();
        let (frame, plain) = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            let frame = wm.create_window(FRAME_CLASS.into(), HWND_DESKTOP, hmq);
            let f = wm.get_window_mut(frame).unwrap();
            (f.frame_flags, f.x, f.y, f.cx, f.cy) = (FCF_TITLEBAR | FCF_TASKLIST, 40, 50, 400, 300);
            let plain = wm.create_window(FRAME_CLASS.into(), HWND_DESKTOP, hmq);
            (frame, plain)
        };
        (l, tmp, frame, plain)
    }

    fn set_exe(l: &Loader, path: &std::path::Path) {
        *l.shared.exe_name.lock_or_recover() = path.to_string_lossy().into_owned();
    }

    fn write(l: &Loader, key: &[u8], value: Option<&[u8]>) {
        let profiles = l.shared.profiles.lock_or_recover();
        let dm = l.shared.drive_mgr.lock_or_recover();
        profiles.write(&dm, HINI_USERPROFILE, SESSION_APP, Some(key), value).unwrap();
    }

    fn records(l: &Loader) -> Vec<SessionEntry> {
        let profiles = l.shared.profiles.lock_or_recover();
        let dm = l.shared.drive_mgr.lock_or_recover();
        (0..MAX_SESSION_ENTRIES)
            .filter_map(|n| profiles.query_value(&dm, HINI_USERPROFILE, SESSION_APP, &record_key(n)).ok())
            .map(|v| decode(&v).expect("a record the decoder takes"))
            .collect()
    }

    #[test]
    fn a_task_list_frame_is_captured_with_its_program_and_place() {
        let (l, _tmp, frame, plain) = fixture();
        let e = l.session_entry_for(frame).unwrap();
        assert_eq!((e.program.as_str(), e.params.as_str()), ("C:\\APPS\\EDIT.EXE", "notes.txt"));
        assert!(e.dir.starts_with("C:\\"), "{}", e.dir);
        assert_eq!((e.x, e.y, e.cx, e.cy, e.state), (40, 50, 400, 300, 0));
        assert!(l.session_entry_for(plain).is_none(), "no FCF_TASKLIST, no record");
    }

    #[test]
    fn a_maximized_frame_is_captured_at_its_normal_place() {
        let (l, _tmp, frame, _) = fixture();
        {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            wm.get_window_mut(frame).unwrap().style |= WS_MAXIMIZED;
            for (i, v) in [(QWS_XRESTORE, 10), (QWS_YRESTORE, 20), (QWS_CXRESTORE, 300), (QWS_CYRESTORE, 200)] {
                wm.set_word(frame, i, v);
            }
        }
        let e = l.session_entry_for(frame).unwrap();
        assert_eq!((e.x, e.y, e.cx, e.cy, e.state), (10, 20, 300, 200, 2));
    }

    #[test]
    fn records_are_written_only_while_the_shell_marks_the_profile_and_once() {
        let (l, _tmp, frame, plain) = fixture();
        l.record_session_entry(frame);
        assert!(records(&l).is_empty(), "no Shut down, no record");
        write(&l, RECORDING_KEY, Some(b"1\0"));
        l.record_session_entry(plain);
        l.record_session_entry(frame);
        l.record_session_entry(frame);
        let r = records(&l);
        assert_eq!(r.len(), 1, "{r:?}");
        assert_eq!(r[0].program, "C:\\APPS\\EDIT.EXE");
    }

    #[test]
    fn programs_off_the_drives_and_packages_are_not_recorded() {
        let (l, tmp, frame, _) = fixture();
        write(&l, RECORDING_KEY, Some(b"1"));
        let outside = tempfile::NamedTempFile::new().unwrap();
        set_exe(&l, outside.path());
        assert!(l.session_entry_for(frame).is_none(), "not on a drive");
        l.record_session_entry(frame);
        set_exe(&l, &tmp.path().join("APPS/EDIT.EXE"));
        *l.shared.exe_drive_path.lock_or_recover() = Some("C:\\WARPINE\\PACKAGES\\X\\EDIT.EXE".into());
        l.record_session_entry(frame);
        assert!(records(&l).is_empty());
    }

    /// ADR-0199 addendum: a package's frame is described by its program's
    /// path in the package, its arguments and its place, and asks the
    /// Shell, once; without a Shell to answer, it records nothing itself.
    #[test]
    fn a_packages_program_asks_the_shell_once() {
        use std::sync::atomic::Ordering;
        let (l, _tmp, frame, plain) = fixture();
        write(&l, RECORDING_KEY, Some(b"1"));
        *l.shared.exe_drive_path.lock_or_recover() = Some("C:\\WARPINE\\PACKAGES\\ORG.X\\BIN\\EDIT.EXE".into());
        *l.shared.package_folder.lock_or_recover() = Some("C:\\WARPINE\\PACKAGES\\org.x".into());
        assert_eq!(l.package_session_entry(frame),
                   Some(("BIN\\EDIT.EXE".to_string(), b"notes.txt".to_vec(), "40,50,400,300,0".to_string())));
        assert_eq!(l.package_session_entry(plain), None, "no FCF_TASKLIST");
        l.record_session_entry(frame);
        assert!(records(&l).is_empty(), "not in the profile it may not write");
        assert!(l.shared.session_recorded.load(Ordering::SeqCst), "no Shell answered: not asked again");
        // A program outside the package's folder is no program of it.
        *l.shared.package_folder.lock_or_recover() = Some("C:\\WARPINE\\PACKAGES\\OTHER".into());
        assert_eq!(l.package_session_entry(frame), None);
    }

    #[test]
    fn the_shells_own_programs_are_not_recorded() {
        let (l, tmp, frame, _) = fixture();
        write(&l, RECORDING_KEY, Some(b"1"));
        std::fs::create_dir_all(tmp.path().join("WARPINE/SHELL")).unwrap();
        std::fs::write(tmp.path().join("WARPINE/SHELL/WPSHELL.EXE"), b"MZ").unwrap();
        set_exe(&l, &tmp.path().join("WARPINE/SHELL/WPSHELL.EXE"));
        l.record_session_entry(frame);
        assert!(records(&l).is_empty());
    }

    #[test]
    fn at_most_max_session_entries_are_kept() {
        let (l, _tmp, frame, _) = fixture();
        write(&l, RECORDING_KEY, Some(b"1"));
        let other = encode(&SessionEntry { program: "C:\\OTHER.EXE".into(), params: String::new(), dir: String::new(),
                                           x: 0, y: 0, cx: 1, cy: 1, state: 0 }).unwrap();
        for n in 0..MAX_SESSION_ENTRIES { write(&l, &record_key(n), Some(&other)); }
        l.record_session_entry(frame);
        let r = records(&l);
        assert_eq!(r.len(), MAX_SESSION_ENTRIES);
        assert!(r.iter().all(|e| e.program == "C:\\OTHER.EXE"));
    }
}
