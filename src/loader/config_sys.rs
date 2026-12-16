// SPDX-License-Identifier: GPL-3.0-or-later
//
//! `C:\CONFIG.SYS`: the statements Warpine takes from it (ADR-0032,
//! ADR-0092).
//!
//! - `THREADS=n`: the most threads the whole system — here, one Warpine
//!   session — runs at once (every process needs at least its thread 1).
//!   `session_threads.rs` enforces it.
//! - `LIBPATH=dir;dir;…`: the directories searched for DLLs
//!   (`lx_loader.rs` `find_dll_path`), between BEGINLIBPATH and ENDLIBPATH.
//! - `SET name=value`: a variable of the environment every program starts
//!   with when no parent gives it one (`SET DPATH=` gives the data-file
//!   path `DosGetMessage` and `DosSearchPath` take).
//! - `MAXWAIT=n`: the seconds a ready thread waits before OS/2 raises its
//!   priority; Warpine's threads are host threads, so the value is only
//!   reported (`DosQuerySysInfo` `QSV_MAX_WAIT`). The OS/2 Warp Command
//!   Reference (`CMDREF.INF`, read with `warpine --inf-panel`): "You can
//!   specify a number from 1 through 255", and "the system default is
//!   three seconds". Clamping a value outside the range is Warpine's
//!   choice (**unverified**).
//! - `DEVINFO=KBD,layout,file`: the keyboard layout the session starts
//!   with (ADR-0139, `kbd_layout.rs`); the file (`KEYBOARD.DCP`) is not
//!   read. Without it, the US layout.
//!
//! From public OS/2 documentation (CONFIG.SYS reference of the OS/2 Warp
//! Command Reference and the tuning notes derived from it):
//! - `THREADS=n` sets "the maximum number of threads … that OS/2 can run at
//!   the same time"; the upper bound is 4095, and the kernel's default is 64.
//!   Sources differ on the lower bound (32 in OS/2 2.x notes, 64 in later
//!   ones) and on the upper one (4096 in a WPS settings help, 4095 on
//!   EDM2). A second search (2026-11-25) found the same secondary
//!   consensus for Warp 3, Warp 4 and ArcaOS — 64 to 4095, 64 without the
//!   statement (EDM/2's Config.sys Documentation Project, a CONFIG.SYS
//!   editor's data file, Arca Noae's kernel errata: "The default number of
//!   threads in the ArcaOS kernel is 64, inherited from Warp 4"), 4095 in
//!   IBM's Redbook GG24-3730. IBM's Command Reference itself (`CMDREF.INF`,
//!   "OS/2 Warp Command Reference", 1996, from os2site.com's INF collection,
//!   read with `warpine --inf-panel`, 2026-11-29) confirms both: "The system
//!   supports a maximum of 4095 threads", and "If no THREADS statement is
//!   in the CONFIG.SYS file, the default number of threads is 64". It gives
//!   no lower bound: Warpine's 64 stays **unverified**, and so does
//!   clamping a value outside the range (no source says whether OS/2
//!   rejects or clamps it).
//! - `LIBPATH` lists directories separated by `;`, `.` being the current
//!   directory; it is not an environment variable.
//! - `SET` puts a variable in the environment programs start with.
//!
//! The file is only read (through the VFS, drive C), never written or
//! created. Parsing (unverified details of OS/2's own CONFIG.SYS reader,
//! chosen to match how the statements are commonly written):
//! - keywords are case-insensitive, spaces around `=` are allowed;
//! - lines starting with `REM` are comments;
//! - the last valid `THREADS=` and `LIBPATH=` statements win; a `THREADS=`
//!   whose value is not a number is ignored;
//! - a `SET` name is upper-cased and trimmed, its value trimmed; a later
//!   `SET` of the same name replaces an earlier one, and an empty value
//!   removes the variable; `%name%` is not expanded.
//!
//! Each Warpine process reads the file once, when it first needs it
//! ([`super::SharedState::config_sys`]) — so an edit applies to programs
//! started afterwards, where OS/2 reads it at boot only. The session's
//! thread limit is the exception: its first process passes it on.
//!
//! `WARPINE_THREADS` (environment) overrides the file's `THREADS=` — for
//! tests, and to give a child process its session's limit.

use super::vfs::{DriveManager, ExistAction, FileAttribute, NewAction, OpenFlags, OpenMode, SharingMode};

pub use super::config_sys_parse::*;

/// The text of `C:\CONFIG.SYS` (at most `MAX_CONFIG_SYS` bytes), read
/// through the VFS; `None` when drive C or the file is missing.
pub fn read_config_sys(dm: &DriveManager) -> Option<Vec<u8>> {
    let (drive, rel) = dm.resolve_path(CONFIG_SYS_PATH).ok()?;
    let backend = dm.backend(drive).ok()?;
    // Open only an existing file, read-only: nothing is ever created.
    let flags = OpenFlags { exist_action: ExistAction::Open, new_action: NewAction::Fail };
    let (handle, _) = backend.open(&rel, OpenMode::ReadOnly, SharingMode::DenyNone, flags,
                                   FileAttribute::NORMAL).ok()?;
    let mut data = Vec::new();
    let mut buf = [0u8; 8192];
    while data.len() < MAX_CONFIG_SYS {
        match backend.read(handle, &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let take = n.min(MAX_CONFIG_SYS - data.len());
                data.extend_from_slice(&buf[..take]);
            }
        }
    }
    let _ = backend.close(handle);
    Some(data)
}

/// The limit of a session started now: `WARPINE_THREADS`, else `cfg`
/// (drive C's CONFIG.SYS).
pub fn session_limit(cfg: &ConfigSys) -> u32 {
    limit_of(cfg.threads, std::env::var_os(THREADS_ENV).as_deref())
}

/// CONFIG.SYS of drive C, parsed; empty when there is none.
pub fn load(dm: &DriveManager) -> ConfigSys {
    read_config_sys(dm).map(|t| ConfigSys::parse(&t)).unwrap_or_default()
}

impl super::SharedState {
    /// Drive C's CONFIG.SYS, read the first time it is needed and kept for
    /// the life of this process. Takes `drive_mgr` that once: never call it
    /// under a lock that comes after `drive_mgr`.
    pub fn config_sys(&self) -> std::sync::Arc<ConfigSys> {
        use super::mutex_ext::MutexExt;
        std::sync::Arc::clone(self.config_sys_cell.get_or_init(|| {
            std::sync::Arc::new(load(&self.drive_mgr.lock_or_recover()))
        }))
    }

    /// The keyboard layout `KbdXlate` translates with (ADR-0139): the one
    /// `KEYB` chose in this process or a parent (`WARPINE_KBD_LAYOUT`),
    /// else CONFIG.SYS `DEVINFO=KBD`'s, else US.
    pub fn keyboard_layout(&self) -> &'static super::kbd_layout::Layout {
        use super::kbd_layout;
        use super::mutex_ext::MutexExt;
        if let Some(l) = self.console_mgr.lock_or_recover().kbd.layout { return l; }
        let inherited = std::env::var(super::inherit::KBD_LAYOUT_ENV).ok()
            .and_then(|name| kbd_layout::split_name(&name).and_then(|(c, s)| kbd_layout::find(c, s).ok()));
        let layout = inherited
            .or_else(|| self.config_sys().devinfo_kbd.as_deref().and_then(kbd_layout::from_devinfo))
            .unwrap_or_else(kbd_layout::us);
        self.console_mgr.lock_or_recover().kbd.layout.get_or_insert(layout)
    }

    /// The environment a program starts with when no parent gives one
    /// ([`ConfigSys::environment`]).
    pub fn initial_environment(&self) -> Vec<Vec<u8>> {
        self.config_sys().environment()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn statement_found_case_insensitively_with_spaces() {
        assert_eq!(parse_threads(b"threads=300\r\n"), Some(300));
        assert_eq!(parse_threads(b"  Threads = 128  \r\n"), Some(128));
        assert_eq!(parse_threads(b"\tTHREADS\t=\t70"), Some(70));
    }

    #[test]
    fn rem_lines_and_other_statements_are_skipped() {
        let text = b"REM THREADS=999\r\nrem\tTHREADS=998\r\nPROTECTONLY=YES\r\nTHREADSX=5\r\nREMTHREADS=1\r\n";
        assert_eq!(parse_threads(text), None);
        assert_eq!(parse_threads(b"REM a\nTHREADS=100\n"), Some(100));
    }

    #[test]
    fn last_valid_statement_wins() {
        assert_eq!(parse_threads(b"THREADS=100\nTHREADS=200\n"), Some(200));
        assert_eq!(parse_threads(b"THREADS=100\nTHREADS=abc\nTHREADS=\n"), Some(100));
        assert_eq!(parse_threads(b"THREADS=-5\n"), None);
    }

    #[test]
    fn huge_values_saturate_and_clamp() {
        assert_eq!(parse_threads(b"THREADS=99999999999\n"), Some(99_999_999_999));
        assert_eq!(parse_threads(b"THREADS=9999999999999999999999\n"), None);
        assert_eq!(clamp_threads(99_999_999_999), MAX_THREADS);
        assert_eq!(clamp_threads(0), MIN_THREADS);
        assert_eq!(clamp_threads(70), 70);
    }

    #[test]
    fn limit_from_env_file_or_default() {
        assert_eq!(threads_limit(None, None), DEFAULT_THREADS);
        assert_eq!(threads_limit(Some(b"THREADS=500"), None), 500);
        assert_eq!(threads_limit(Some(b"THREADS=1"), None), MIN_THREADS);
        assert_eq!(threads_limit(Some(b"THREADS=100000"), None), MAX_THREADS);
        assert_eq!(threads_limit(Some(b"THREADS=500"), Some(OsStr::new("70"))), 70);
        assert_eq!(threads_limit(Some(b"THREADS=500"), Some(OsStr::new("junk"))), 500);
        assert_eq!(threads_limit(None, Some(OsStr::new("10"))), MIN_THREADS);
    }

    #[test]
    fn libpath_last_statement_wins_trimmed_and_bounded() {
        let cfg = ConfigSys::parse(b"LIBPATH=C:\\A\r\nrem LIBPATH=C:\\X\r\n libpath = .; C:\\OS2\\DLL ;;C:\\B;\r\n");
        assert_eq!(cfg.libpath, Some(vec![b".".to_vec(), b"C:\\OS2\\DLL".to_vec(), b"C:\\B".to_vec()]));
        assert_eq!(ConfigSys::parse(b"LIBPATH=\n").libpath, Some(vec![]), "an empty LIBPATH searches nothing");
        assert_eq!(ConfigSys::default().libpath_dirs(), vec![DEFAULT_LIBPATH.to_vec()]);
        let many: Vec<u8> = (0..100).flat_map(|i| format!("C:\\D{i};").into_bytes()).collect();
        assert_eq!(split_path_list(&many).len(), MAX_LIBPATH_ENTRIES);
        let long = [b"C:\\".as_slice(), &[b'X'; MAX_LIBPATH_DIR]].concat();
        assert_eq!(split_path_list(&[long.as_slice(), b";C:\\OK"].concat()), vec![b"C:\\OK".to_vec()]);
    }

    #[test]
    fn set_statements_build_the_environment() {
        let cfg = ConfigSys::parse(concat!(
            "SET PATH=C:\\OS2;C:\\\r\n", "set  myVar = spaced value  \r\n", "SET TMP=\r\n",
            "REM SET HIDDEN=1\r\n", "SETX=1\r\n", "SET =nameless\r\n", "SET NOEQUALS\r\n",
            "SET A=1\r\n", "SET A=%PATH%;2\r\n", "SET EQ=a=b\r\n", "SET\tTAB=t\r\n").as_bytes());
        assert_eq!(cfg.environment(), vec![
            b"PATH=C:\\OS2;C:\\".to_vec(), b"COMSPEC=C:\\CMD.EXE".to_vec(), b"OS=OS2".to_vec(),
            b"MYVAR=spaced value".to_vec(), b"A=%PATH%;2".to_vec(), b"EQ=a=b".to_vec(), b"TAB=t".to_vec(),
        ]);
        assert_eq!(ConfigSys::default().environment(),
                   BASE_ENVIRONMENT.iter().map(|s| s.to_vec()).collect::<Vec<_>>());
    }

    #[test]
    fn set_statements_stay_within_an_environment_block() {
        let big = "X".repeat(40 * 1024);
        let cfg = ConfigSys::parse(format!("SET ONE={big}\nSET TWO={big}\nSET THREE=3\n").as_bytes());
        let env = cfg.environment();
        assert!(env.iter().any(|s| s.starts_with(b"ONE=")));
        assert!(!env.iter().any(|s| s.starts_with(b"TWO=")), "too large: ignored");
        assert!(env.iter().any(|s| s == b"THREE=3"));
        assert!(env.iter().map(|s| s.len() + 1).sum::<usize>() < super::super::inherit::MAX_ENV_BLOCK);
    }

    #[test]
    fn statements_are_read_once_per_process() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("CONFIG.SYS"), b"THREADS=99\r\nSET K3=yes\r\n").unwrap();
        let l = super::super::Loader::new_mock();
        { use super::super::mutex_ext::MutexExt; l.shared.drive_mgr.lock_or_recover() }
            .mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).unwrap()));
        assert_eq!(l.shared.config_sys().threads, Some(99));
        assert!(l.shared.initial_environment().contains(&b"K3=yes".to_vec()));
        std::fs::write(dir.path().join("CONFIG.SYS"), b"THREADS=200\r\n").unwrap();
        assert_eq!(l.shared.config_sys().threads, Some(99), "kept from the first read");
    }

    /// `COUNTRY=` and `CODEPAGE=` in the Command Reference's forms give
    /// their first numbers (ADR-0204); the last statement wins.
    #[test]
    fn country_and_codepage_statements_are_read() {
        let cfg = ConfigSys::parse(b"COUNTRY=001,C:\\OS2\\SYSTEM\\COUNTRY.SYS\r\nCODEPAGE=437,850\r\ncountry = 049,X\r\n");
        assert_eq!((cfg.country, cfg.codepage), (Some(49), Some(437)));
        assert_eq!((ConfigSys::parse(b"COUNTRY=abc\n").country, ConfigSys::parse(b"CODEPAGE=0\n").codepage), (None, None));
        let l = super::super::locale::Os2Locale::from_host_and_config(Some(49), Some(850));
        // The variables come first, so only check without them.
        if std::env::var_os(super::super::locale::COUNTRY_VAR).is_none() && std::env::var_os(super::super::locale::CODEPAGE_VAR).is_none() {
            assert_eq!((l.country, l.codepage), (49, 850));
        }
    }

    /// DEVINFO=KBD chooses the starting layout; other devices and unknown
    /// layouts leave US.
    #[test]
    fn devinfo_kbd_chooses_the_layout() {
        let cfg = ConfigSys::parse(b"DEVINFO=SCR,VGA,C:\\OS2\\VIOTBL.DCP\r\nDEVINFO = KBD,GR,C:\\OS2\\KEYBOARD.DCP\r\n");
        assert_eq!(cfg.devinfo_kbd.as_deref(), Some("KBD,GR,C:\\OS2\\KEYBOARD.DCP"));
        assert_eq!(ConfigSys::parse(b"DEVINFO=SCR,VGA,x\n").devinfo_kbd, None);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("CONFIG.SYS"), b"DEVINFO=KBD,FR189,KEYBOARD.DCP\r\n").unwrap();
        let l = super::super::Loader::new_mock();
        { use super::super::mutex_ext::MutexExt; l.shared.drive_mgr.lock_or_recover() }
            .mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).unwrap()));
        assert_eq!(l.shared.keyboard_layout().code, "FR");
        assert_eq!(super::super::Loader::new_mock().shared.keyboard_layout().code, "US");
    }

    /// MAXWAIT= is read like THREADS= (case, spaces, the last valid one)
    /// and reported clamped to 1..=255, 5 without it.
    #[test]
    fn maxwait_is_read_and_clamped() {
        assert_eq!(ConfigSys::parse(b"maxwait = 10\r\n").max_wait(), 10);
        assert_eq!(ConfigSys::parse(b"MAXWAIT=3\nREM MAXWAIT=9\nMAXWAIT=x\n").max_wait(), 3, "the last valid one");
        assert_eq!(ConfigSys::parse(b"MAXWAIT=0\n").max_wait(), MIN_MAXWAIT);
        assert_eq!(ConfigSys::parse(b"MAXWAIT=99999999999\n").max_wait(), MAX_MAXWAIT);
        assert_eq!(ConfigSys::parse(b"MAXWAIT=99999999999999999999\n").max_wait(), DEFAULT_MAXWAIT, "not a number that fits: ignored");
        assert_eq!(ConfigSys::parse(b"THREADS=100\n").max_wait(), DEFAULT_MAXWAIT);
    }

    #[test]
    fn config_sys_read_through_drive_c_only() {
        let dir = tempfile::tempdir().unwrap();
        let mut dm = DriveManager::with_drive_c(dir.path().to_path_buf());
        dm.mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).unwrap()));
        assert_eq!(read_config_sys(&dm), None);
        // Reading a missing file creates nothing.
        assert!(!dir.path().join("CONFIG.SYS").exists());
        std::fs::write(dir.path().join("CONFIG.SYS"), b"THREADS=77\r\n").unwrap();
        assert_eq!(read_config_sys(&dm).as_deref(), Some(&b"THREADS=77\r\n"[..]));
        let text = read_config_sys(&dm);
        assert_eq!(threads_limit(text.as_deref(), None), 77);
    }
}
