// SPDX-License-Identifier: GPL-3.0-or-later
//
//! PMWP's Workplace object calls (ADR-0129, ADR-0130): `WinQueryObject`,
//! `WinCreateObject`, `WinDestroyObject` and `WinSetObjectData`, over the
//! user profile where the SDK's `WPAbstract` keeps its objects
//! (`wps_setup.rs` names the format).
//!
//! The Workplace classes are guest code (`libwps`), and there is no
//! Workplace Shell process yet to hold their objects, so the host makes no
//! object itself: `WinCreateObject` writes a record of the class without
//! saved values and queues its title and setup string, and
//! `WinSetObjectData` queues more; `libwps` makes the object
//! (`wpSetupOnce`) or applies what is queued (`wpSetup`) when a process
//! asks for it (`wpclsQueryObject`). The handle is valid at once, in every
//! process; the class is checked only then (it must be registered there
//! and descend from `WPAbstract`).

use super::constants::HINI_USERPROFILE;
use super::mutex_ext::MutexExt;
use super::pmshapi::ProfileTable;
use super::vfs::DriveManager;
use super::wps_setup::{self as setup, APP_FILE_HANDLES, APP_FILE_PATHS, APP_HANDLES, APP_OBJECTS, APP_OBJECT_IDS,
                       APP_PENDING, FILE_HANDLE_CLASS, FIRST_FILE_HANDLE, FIRST_HANDLE, KEY_NEXT, KEY_NEXT_FILE};
use super::Loader;

/// `WinCreateObject`'s flags (Warpine's values: the Reference names them
/// without values).
pub const CO_FAILIFEXISTS: u32 = 0;
pub const CO_REPLACEIFEXISTS: u32 = 1;
pub const CO_UPDATEIFEXISTS: u32 = 2;

/// How many taken handles the allocator steps over before it gives up.
const MAX_HANDLE_PROBES: u32 = 4096;
/// The low word of a handle: its index within its class.
const HANDLE_INDEX_MASK: u32 = 0xFFFF;
/// The last abstract object's handle: abstract handles stay in
/// `0x0002xxxx`, below the file objects' class.
const LAST_HANDLE: u32 = FIRST_HANDLE | HANDLE_INDEX_MASK;
/// The last file object's handle.
const LAST_FILE_HANDLE: u32 = FIRST_FILE_HANDLE | HANDLE_INDEX_MASK;

/// The first handle of `first..=last` from `next` on (wrapping to `first`
/// after `last`) that `taken` refuses, probing at most
/// [`MAX_HANDLE_PROBES`]; and the counter's next value. Code review
/// 2026-12-04: the counters only grew, so abstract handles ran into the
/// file objects' `0x0003xxxx` and file handles, at the end of their
/// class, found none although the first ones were free.
fn probe_handle(first: u32, last: u32, next: u32, taken: impl Fn(u32) -> bool) -> Option<(u32, u32)> {
    let span = last - first + 1;
    let start = if (first..=last).contains(&next) { next - first } else { 0 };
    let h = (0..MAX_HANDLE_PROBES.min(span)).map(|i| first + (start + i) % span).find(|&h| !taken(h))?;
    Some((h, if h == last { first } else { h + 1 }))
}
/// The system folders' object IDs (the PM Reference's predefined IDs,
/// `<LOCATION_DESKTOP>` the active desktop) and their directories
/// (TODO(unverified): Warpine's own places; libwps makes each folder,
/// its parents first, the first time its ID is asked for, from the same
/// table in `sdk/wps/wpdesk.c`).
const SYSTEM_FOLDER_IDS: [(&str, &str); 9] = [
    ("<WP_DESKTOP>", "C:\\Desktop"),
    ("<LOCATION_DESKTOP>", "C:\\Desktop"),
    ("<WP_NOWHERE>", "C:\\Nowhere"),
    ("<WP_OS2SYS>", "C:\\Desktop\\System"),
    ("<WP_CONFIG>", "C:\\Desktop\\System\\System Setup"),
    ("<WP_START>", "C:\\Desktop\\System\\Startup"),
    ("<WP_DRIVES>", "C:\\Desktop\\System\\Drives"),
    ("<WP_TEMPS>", "C:\\Desktop\\Templates"),
    ("<WP_INFO>", "C:\\Desktop\\Information"),
];

/// The longest string these calls read.
const MAX_STRING: usize = 4096;
/// The longest setup string queued for one object.
const MAX_QUEUED: usize = 64 * 1024;

/// The user profile, locked, for one call.
struct Store<'a> {
    profiles: &'a ProfileTable,
    dm: &'a DriveManager,
    /// The process codepage: file names' keys upper-case only its
    /// single-byte characters.
    cp: u32,
    /// The user profile as last read, until the next write (code review
    /// 2026-12-03: every probe of a handle read the whole file again).
    cache: std::cell::RefCell<Option<Vec<super::profile::Profile>>>,
}

impl Store<'_> {
    fn get(&self, app: &[u8], key: &[u8]) -> Option<Vec<u8>> {
        let mut cache = self.cache.borrow_mut();
        if cache.is_none() {
            *cache = Some(self.profiles.load_all(self.dm, HINI_USERPROFILE).ok()?);
        }
        cache.as_ref()?.iter().find_map(|p| p.get(app, key).map(<[u8]>::to_vec))
    }

    fn put(&self, app: &[u8], key: &[u8], value: Option<&[u8]>) -> bool {
        *self.cache.borrow_mut() = None;
        self.profiles.write(self.dm, HINI_USERPROFILE, app, Some(key), value).is_ok()
    }

    /// The key of a file name: its single-byte letters in upper case, a
    /// double-byte character's bytes as they are (code review 2026-12-03:
    /// upper-casing a trail byte made two names one key).
    fn file_key(&self, path: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(path.len());
        let mut i = 0;
        while i < path.len() {
            let b = path[i];
            if super::locale::is_dbcs_lead_byte(b, self.cp) && i + 1 < path.len() {
                out.extend_from_slice(&path[i..i + 2]);
                i += 2;
            } else {
                out.push(b.to_ascii_uppercase());
                i += 1;
            }
        }
        out
    }

    fn stored(&self, h: u32) -> bool {
        self.get(APP_OBJECTS, setup::handle_key(h).as_bytes()).is_some_and(|r| !r.is_empty())
    }

    /// The stored object an object ID names.
    fn by_id(&self, id: &[u8]) -> Option<u32> {
        let h = u32::from_le_bytes(<[u8; 4]>::try_from(self.get(APP_OBJECT_IDS, id)?.as_slice()).ok()?);
        self.stored(h).then_some(h)
    }

    /// A handle no stored object has, the counter moved past it.
    fn new_handle(&self) -> Option<u32> {
        let next = self.get(APP_HANDLES, KEY_NEXT)
            .and_then(|v| <[u8; 4]>::try_from(v.as_slice()).ok())
            .map_or(FIRST_HANDLE, u32::from_le_bytes);
        let (h, after) = probe_handle(FIRST_HANDLE, LAST_HANDLE, next, |h| self.stored(h))?;
        self.put(APP_HANDLES, KEY_NEXT, Some(&after.to_le_bytes())).then_some(h)
    }

    /// The handle of the file or directory at fully qualified `path`
    /// (given at its first request, kept in the user profile).
    fn file_handle(&self, path: &[u8]) -> Option<u32> {
        let key = self.file_key(path);
        if let Some(h) = self.get(APP_FILE_HANDLES, &key).and_then(|v| <[u8; 4]>::try_from(v.as_slice()).ok()) {
            return Some(u32::from_le_bytes(h));
        }
        let next = self.get(APP_HANDLES, KEY_NEXT_FILE)
            .and_then(|v| <[u8; 4]>::try_from(v.as_slice()).ok())
            .map_or(FIRST_FILE_HANDLE, u32::from_le_bytes);
        let (h, after) = probe_handle(FIRST_FILE_HANDLE, LAST_FILE_HANDLE, next, |h| self.file_path(h).is_some())?;
        (self.put(APP_HANDLES, KEY_NEXT_FILE, Some(&after.to_le_bytes()))
            && self.put(APP_FILE_PATHS, setup::handle_key(h).as_bytes(), Some(path))
            && self.put(APP_FILE_HANDLES, &key, Some(&h.to_le_bytes()))).then_some(h)
    }

    /// The path file handle `h` was given for.
    fn file_path(&self, h: u32) -> Option<Vec<u8>> {
        self.get(APP_FILE_PATHS, setup::handle_key(h).as_bytes()).filter(|p| !p.is_empty())
    }

    /// The file handles of `old` and of everything under it (a directory)
    /// re-keyed to the same names under `new`, both fully qualified: the
    /// file or directory moved there. A handle the new name had before (a
    /// file deleted since) names nothing any more. Nothing is written when
    /// no handle is at or under `old`.
    fn follow_move(&self, old: &[u8], new: &[u8]) {
        let Ok(keys) = self.profiles.query_names(self.dm, HINI_USERPROFILE, Some(APP_FILE_HANDLES)) else { return };
        let old_key = self.file_key(old);
        let moved: Vec<(Vec<u8>, u32, Vec<u8>)> = keys.split(|&b| b == 0)
            .filter(|k| k.starts_with(&old_key) && matches!(k.get(old_key.len()), None | Some(b'\\')))
            .filter_map(|k| {
                let h = u32::from_le_bytes(<[u8; 4]>::try_from(self.get(APP_FILE_HANDLES, k)?.as_slice()).ok()?);
                // The rest of the name in the case it was given.
                let path = self.file_path(h).filter(|p| p.len() == k.len()).unwrap_or_else(|| k.to_vec());
                let mut to = new.to_vec();
                to.extend_from_slice(&path[old_key.len()..]);
                Some((k.to_vec(), h, to))
            })
            .collect();
        for (key, _, _) in &moved {
            self.put(APP_FILE_HANDLES, key, None);
        }
        for (_, h, to) in &moved {
            let key = self.file_key(to);
            if let Some(stale) = self.get(APP_FILE_HANDLES, &key).and_then(|v| <[u8; 4]>::try_from(v.as_slice()).ok()) {
                self.put(APP_FILE_PATHS, setup::handle_key(u32::from_le_bytes(stale)).as_bytes(), None);
            }
            self.put(APP_FILE_HANDLES, &key, Some(&h.to_le_bytes()));
            self.put(APP_FILE_PATHS, setup::handle_key(*h).as_bytes(), Some(to));
        }
    }

    /// `more` queued for object `h` (nothing to queue writes nothing).
    fn queue(&self, h: u32, more: &[u8]) -> bool {
        if more.is_empty() { return true; }
        let key = setup::handle_key(h);
        let queued = setup::append(&self.get(APP_PENDING, key.as_bytes()).unwrap_or_default(), more);
        queued.len() <= MAX_QUEUED && self.put(APP_PENDING, key.as_bytes(), Some(&queued))
    }

    /// Object `h` gone: its record, its queue and every ID that names it.
    fn destroy(&self, h: u32) -> bool {
        if !self.stored(h) { return false; }
        let key = setup::handle_key(h);
        let ids = self.profiles.query_names(self.dm, HINI_USERPROFILE, Some(APP_OBJECT_IDS)).unwrap_or_default();
        for id in ids.split(|&b| b == 0).filter(|n| !n.is_empty()) {
            if self.get(APP_OBJECT_IDS, id).is_some_and(|v| v == h.to_le_bytes()) {
                self.put(APP_OBJECT_IDS, id, None);
            }
        }
        self.put(APP_PENDING, key.as_bytes(), None);
        self.put(APP_OBJECTS, key.as_bytes(), None)
    }
}

impl Loader {
    /// A guest string (at most `MAX_STRING` bytes), never from Warpine's
    /// protected memory; empty for NULL.
    fn wps_string(&self, p: u32) -> Option<Vec<u8>> {
        if p == 0 { return Some(Vec::new()); }
        let mut out = Vec::new();
        while out.len() < MAX_STRING {
            let at = p.checked_add(out.len() as u32)?;
            match self.guest_read_buffer(at, 1)?[0] {
                0 => return Some(out),
                b => out.push(b),
            }
        }
        None
    }

    /// Run `f` over the user profile, locked (profiles before drives).
    fn with_wps_store<T>(&self, f: impl FnOnce(&Store) -> T) -> T {
        let profiles = self.shared.profiles.lock_or_recover();
        let dm = self.shared.drive_mgr.lock_or_recover();
        let cp = self.process_codepage();
        f(&Store { profiles: &profiles, dm: &dm, cp, cache: Default::default() })
    }

    /// After `DosMove` of `old` to `new` (fully qualified): the file
    /// handles at and under `old` name the same files under `new`, so a
    /// program's own moves keep the Workplace objects' handles (shadows,
    /// `WinQueryObjectPath`) right. Takes the profiles, then the drives:
    /// the caller holds neither.
    pub(crate) fn wps_files_moved(&self, old: &str, new: &str) {
        let cp = self.process_codepage();
        let (old, new) = (super::codepage::cp_encode(old, cp), super::codepage::cp_encode(new, cp));
        self.with_wps_store(|s| s.follow_move(&old, &new));
    }

    /// WinQueryObject(PCSZ pszObjectID) -> HOBJECT: the handle of the
    /// stored object an object ID (`<NAME>`) names; or, for the fully
    /// qualified name of a file or directory that exists, its file
    /// object's handle, given at the first request and kept (the Reference:
    /// "the fully qualified filename of any file or directory").
    /// NULLHANDLE when it names nothing.
    pub fn win_query_object(&self, psz_id: u32) -> u32 {
        let Some(id) = self.wps_string(psz_id).filter(|i| !i.is_empty()) else { return 0 };
        if id.first() == Some(&b'<') {
            if let Some(h) = self.with_wps_store(|s| s.by_id(&id)) { return h; }
            // A system folder's ID names its directory once it exists
            // (libwps makes the desktop when it is first asked for).
            let Some(&(_, path)) = SYSTEM_FOLDER_IDS.iter().find(|(name, _)| name.as_bytes() == id.as_slice()) else { return 0 };
            let exists = self.shared.drive_mgr.lock_or_recover().query_path_info(path, super::constants::FIL_STANDARD).is_ok();
            return if exists { self.with_wps_store(|s| s.file_handle(path.as_bytes()).unwrap_or(0)) } else { 0 };
        }
        // A fully qualified name ("X:\..."), of something that exists.
        if !(id.len() >= 3 && id[0].is_ascii_alphabetic() && id[1] == b':' && id[2] == b'\\') { return 0; }
        let name = super::codepage::cp_decode(&id, self.process_codepage());
        let exists = self.shared.drive_mgr.lock_or_recover().query_path_info(&name, super::constants::FIL_STANDARD).is_ok();
        if !exists { return 0; }
        self.with_wps_store(|s| s.file_handle(&id).unwrap_or(0))
    }

    /// WinQueryObjectPath(HOBJECT, PSZ pszPathname, ULONG ulSize) -> BOOL:
    /// the fully qualified name a file object's handle was given for,
    /// NUL-terminated, into the caller's `ulSize` bytes. FALSE for a
    /// handle of no file object (an abstract object has no path) or a
    /// buffer too small (TODO(unverified): nothing is written then).
    pub fn win_query_object_path(&self, h: u32, psz: u32, cb: u32) -> u32 {
        if h >> 16 != FILE_HANDLE_CLASS || psz == 0 { return 0; }
        let Some(mut path) = self.with_wps_store(|s| s.file_path(h)) else { return 0 };
        if path.len() + 1 > cb as usize { return 0; }
        path.push(0);
        self.guest_write_bytes(psz, &path).is_some() as u32
    }

    /// WinCreateObject(pszClassName, pszTitle, pszSetupString, pszLocation,
    /// ulFlags) -> HOBJECT: a new object of the class, made when a process
    /// first asks for it (ADR-0130). An object ID in the setup string that
    /// a stored object has already: `CO_FAILIFEXISTS` (and an unknown
    /// flag) gives NULLHANDLE, `CO_UPDATEIFEXISTS` queues the title and
    /// setup for that object and gives its handle, `CO_REPLACEIFEXISTS`
    /// destroys it first. The location is accepted and not used yet (there
    /// are no folders). Carets at the end of the title are dropped (the
    /// setup-string format cannot follow them with another item).
    pub fn win_create_object(&self, p_class: u32, p_title: u32, p_setup: u32, _p_location: u32, flags: u32) -> u32 {
        let (Some(class), Some(title), Some(setup_string)) =
            (self.wps_string(p_class), self.wps_string(p_title), self.wps_string(p_setup)) else { return 0 };
        let Some(record) = setup::new_record(&class) else { return 0 };
        // The title first, so the setup string's own TITLE (later) wins.
        let mut queued = Vec::new();
        if !title.is_empty() {
            queued.extend_from_slice(b"TITLE=");
            queued.extend(setup::title_value(&title));
        }
        let queued = setup::append(&queued, &setup_string);
        let id = setup::scan(&setup_string, b"OBJECTID").filter(|i| !i.is_empty());
        self.with_wps_store(|s| {
            if let Some(old) = id.as_deref().and_then(|i| s.by_id(i)) {
                match flags {
                    CO_UPDATEIFEXISTS => return if s.queue(old, &queued) { old } else { 0 },
                    CO_REPLACEIFEXISTS => { s.destroy(old); }
                    _ => return 0,
                }
            }
            let Some(h) = s.new_handle() else { return 0 };
            let key = setup::handle_key(h);
            if !s.put(APP_OBJECTS, key.as_bytes(), Some(&record)) { return 0; }
            let mapped = id.as_deref().is_none_or(|i| s.put(APP_OBJECT_IDS, i, Some(&h.to_le_bytes())));
            if !mapped || !s.queue(h, &queued) {
                s.destroy(h);
                return 0;
            }
            h
        })
    }

    /// WinDestroyObject(HOBJECT) -> BOOL: the stored object removed, with
    /// what was queued for it and its IDs; FALSE when there is none. A
    /// process that has it awake keeps its copy until it frees it.
    pub fn win_destroy_object(&self, h: u32) -> u32 {
        self.with_wps_store(|s| s.destroy(h)) as u32
    }

    /// WinSetObjectData(HOBJECT, pszSetupString) -> BOOL: the setup string
    /// queued for the stored object; `libwps` applies it (`wpSetup`) when a
    /// process next asks for the object. FALSE when there is no object.
    pub fn win_set_object_data(&self, h: u32, p_setup: u32) -> u32 {
        let Some(setup_string) = self.wps_string(p_setup) else { return 0 };
        self.with_wps_store(|s| s.stored(h) && s.queue(h, &setup_string)) as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::vfs::DriveConfig;
    use crate::loader::vfs_hostdir::HostDirBackend;

    /// A mock loader whose C: (where the user profile lives) is a
    /// temporary directory.
    fn loader() -> (Loader, tempfile::TempDir) {
        let tmp = tempfile::TempDir::new().unwrap();
        let l = Loader::new_mock();
        {
            let mut dm = l.shared.drive_mgr.lock_or_recover();
            dm.set_drive_config(2, DriveConfig { host_path: tmp.path().to_path_buf(), label: "T".into(), read_only: false });
            dm.mount(2, Box::new(HostDirBackend::new(tmp.path().to_path_buf()).unwrap()));
        }
        (l, tmp)
    }

    fn put(l: &Loader, at: u32, s: &str) -> u32 {
        l.guest_write_bytes(at, format!("{s}\0").as_bytes()).unwrap();
        at
    }

    fn get(l: &Loader, app: &[u8], key: &[u8]) -> Option<Vec<u8>> {
        l.with_wps_store(|s| s.get(app, key))
    }

    /// WinQueryObject reads the object-ID map WPAbstract writes, and gives
    /// a handle only while its object is still stored.
    #[test]
    fn object_ids_name_stored_objects() {
        let (l, _tmp) = loader();
        let id = put(&l, 0x0030_0000, "<WP_CARD>");
        assert_eq!(l.win_query_object(id), 0, "nothing mapped");
        l.with_wps_store(|s| s.put(APP_OBJECT_IDS, b"<WP_CARD>", Some(&0x0002_0005u32.to_le_bytes())));
        assert_eq!(l.win_query_object(id), 0, "mapped, but no record");
        l.with_wps_store(|s| s.put(APP_OBJECTS, b"00020005", Some(b"record")));
        assert_eq!(l.win_query_object(id), 0x0002_0005);
        l.with_wps_store(|s| s.put(APP_OBJECT_IDS, b"<WP_CARD>", Some(b"bad")));
        assert_eq!(l.win_query_object(id), 0, "a mapping of the wrong size");
        assert_eq!(l.win_query_object(0), 0, "no ID");
    }

    /// WinQueryObject of a fully qualified name gives the file's object a
    /// handle, kept; WinQueryObjectPath gives the name back.
    #[test]
    fn files_get_handles_and_their_paths_come_back() {
        let (l, tmp) = loader();
        std::fs::write(tmp.path().join("notes.txt"), b"x").unwrap();
        std::fs::create_dir(tmp.path().join("DIR")).unwrap();
        let file = put(&l, 0x0030_0000, "C:\\notes.txt");
        let same = put(&l, 0x0030_0100, "C:\\NOTES.TXT");
        let dir = put(&l, 0x0030_0200, "C:\\DIR");
        let h = l.win_query_object(file);
        assert_eq!(h, FIRST_FILE_HANDLE);
        assert_eq!(l.win_query_object(same), h, "the same file, whatever the case");
        assert_eq!(l.win_query_object(dir), FIRST_FILE_HANDLE + 1, "a directory too");
        for missing in ["C:\\gone.txt", "notes.txt", "C:"] {
            assert_eq!(l.win_query_object(put(&l, 0x0030_0300, missing)), 0, "{missing}");
        }
        let buf = 0x0030_0400;
        assert_eq!(l.win_query_object_path(h, buf, 64), 1);
        assert_eq!(l.guest_read_bytes(buf, 13).unwrap(), b"C:\\notes.txt\0");
        assert_eq!(l.win_query_object_path(h, buf, 12), 0, "no room for the NUL");
        assert_eq!(l.win_query_object_path(FIRST_HANDLE, buf, 64), 0, "an abstract object has no path");
        assert_eq!(l.win_query_object_path(FIRST_FILE_HANDLE + 7, buf, 64), 0, "never given");
    }

    /// <WP_DESKTOP> names the desktop's directory once it exists.
    #[test]
    fn the_desktop_id_names_its_directory() {
        let (l, tmp) = loader();
        let id = put(&l, 0x0030_0000, "<WP_DESKTOP>");
        assert_eq!(l.win_query_object(id), 0, "not made yet");
        std::fs::create_dir(tmp.path().join("Desktop")).unwrap();
        let h = l.win_query_object(id);
        assert_eq!(h >> 16, FILE_HANDLE_CLASS, "a file handle");
        assert_eq!(l.win_query_object(put(&l, 0x0030_0100, "C:\\Desktop")), h, "the same as its path's");
        assert_eq!(l.win_query_object(put(&l, 0x0030_0200, "<LOCATION_DESKTOP>")), h, "the active desktop");
        assert_eq!(l.win_query_object(put(&l, 0x0030_0300, "<WP_NOWHERE>")), 0, "not made yet");
        assert_eq!(l.win_query_object(put(&l, 0x0030_0400, "<WP_UNKNOWN>")), 0);
    }

    /// The other system folder IDs name their directories once they exist.
    #[test]
    fn system_folder_ids_name_their_directories() {
        let (l, tmp) = loader();
        std::fs::create_dir_all(tmp.path().join("Desktop/System/Startup")).unwrap();
        let start = l.win_query_object(put(&l, 0x0030_0000, "<WP_START>"));
        assert_eq!(start, l.win_query_object(put(&l, 0x0030_0100, "C:\\Desktop\\System\\Startup")));
        assert_ne!(start, 0);
        let sys = l.win_query_object(put(&l, 0x0030_0200, "<WP_OS2SYS>"));
        assert!(sys != 0 && sys != start);
        assert_eq!(l.win_query_object(put(&l, 0x0030_0300, "<WP_CONFIG>")), 0, "not made yet");
    }

    /// The path file handle `h` names now (empty when none).
    fn path_of(l: &Loader, h: u32) -> String {
        let buf = 0x0031_0000;
        if l.win_query_object_path(h, buf, 260) == 0 { return String::new(); }
        let bytes = l.guest_read_bytes(buf, 260).unwrap();
        String::from_utf8_lossy(&bytes[..bytes.iter().position(|&b| b == 0).unwrap()]).into_owned()
    }

    fn query(l: &Loader, name: &str) -> u32 {
        l.win_query_object(put(l, 0x0030_0000, name))
    }

    fn dos_move(l: &Loader, old: &str, new: &str) -> u32 {
        l.dos_move(put(l, 0x0030_1000, old), put(l, 0x0030_1100, new))
    }

    /// A program's own DosMove takes the file handles along: a file's, and
    /// a directory's with every handle under it (not a sibling's whose
    /// name only starts the same); the name's case is the caller's.
    #[test]
    fn a_programs_move_takes_the_file_handles_along() {
        let (l, tmp) = loader();
        std::fs::create_dir_all(tmp.path().join("DIR/sub")).unwrap();
        std::fs::create_dir(tmp.path().join("DIRX")).unwrap();
        for f in ["notes.txt", "DIR/inner.txt", "DIR/sub/deep.txt", "DIRX/x.txt"] {
            std::fs::write(tmp.path().join(f), b"x").unwrap();
        }
        let notes = query(&l, "C:\\notes.txt");
        let dir = query(&l, "C:\\DIR");
        let inner = query(&l, "C:\\dir\\Inner.txt");
        let deep = query(&l, "C:\\DIR\\sub\\deep.txt");
        let sibling = query(&l, "C:\\DIRX\\x.txt");
        assert!([notes, dir, inner, deep, sibling].iter().all(|&h| h >> 16 == FILE_HANDLE_CLASS));
        // A file, into a directory with handles of its own.
        assert_eq!(dos_move(&l, "C:\\notes.txt", "C:\\DIR\\Moved.txt"), 0);
        assert_eq!(path_of(&l, notes), "C:\\DIR\\Moved.txt");
        assert_eq!(query(&l, "C:\\dir\\moved.TXT"), notes, "found by its new name");
        assert_eq!(query(&l, "C:\\notes.txt"), 0, "the old name is gone");
        // The directory, everything under it with it.
        assert_eq!(dos_move(&l, "C:\\DIR", "C:\\Renamed"), 0);
        assert_eq!(path_of(&l, dir), "C:\\Renamed");
        assert_eq!(path_of(&l, inner), "C:\\Renamed\\Inner.txt", "the rest in the case it was given");
        assert_eq!(path_of(&l, deep), "C:\\Renamed\\sub\\deep.txt");
        assert_eq!(path_of(&l, notes), "C:\\Renamed\\Moved.txt");
        assert_eq!(query(&l, "C:\\RENAMED\\SUB\\DEEP.TXT"), deep);
        assert_eq!(path_of(&l, sibling), "C:\\DIRX\\x.txt", "a name that only starts the same stays");
        // `.` and `..` resolve to the same names.
        assert_eq!(dos_move(&l, "C:\\Renamed\\sub\\..\\Inner.txt", "C:\\.\\Inner.txt"), 0);
        assert_eq!(path_of(&l, inner), "C:\\Inner.txt");
        // A move that fails changes nothing.
        assert_ne!(dos_move(&l, "C:\\Missing.txt", "C:\\Inner.txt"), 0);
        assert_ne!(dos_move(&l, "C:\\Inner.txt", "C:\\NoDir\\Inner.txt"), 0);
        assert_eq!(path_of(&l, inner), "C:\\Inner.txt");
        // A handle left for a deleted file names nothing once another file
        // moves to its name.
        std::fs::write(tmp.path().join("gone.txt"), b"x").unwrap();
        let gone = query(&l, "C:\\gone.txt");
        std::fs::remove_file(tmp.path().join("gone.txt")).unwrap();
        assert_eq!(dos_move(&l, "C:\\Inner.txt", "C:\\gone.txt"), 0);
        assert_eq!(path_of(&l, gone), "", "the stale handle");
        assert_eq!(query(&l, "C:\\gone.txt"), inner);
    }

    /// Without file handles a move writes nothing to the user profile.
    #[test]
    fn a_move_without_file_handles_writes_no_profile() {
        let (l, tmp) = loader();
        std::fs::write(tmp.path().join("a.txt"), b"x").unwrap();
        assert_eq!(dos_move(&l, "C:\\a.txt", "C:\\b.txt"), 0);
        let names: Vec<_> = std::fs::read_dir(tmp.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, ["b.txt"]);
    }

    #[test]
    fn handle_counters_wrap_within_their_class() {
        // Code review 2026-12-04: the abstract counter ran on into
        // 0x0003xxxx, the file objects' class.
        assert_eq!(probe_handle(FIRST_HANDLE, LAST_HANDLE, LAST_HANDLE, |_| false), Some((LAST_HANDLE, FIRST_HANDLE)));
        assert_eq!(probe_handle(FIRST_HANDLE, LAST_HANDLE, LAST_HANDLE, |h| h == LAST_HANDLE),
                   Some((FIRST_HANDLE, FIRST_HANDLE + 1)), "wraps past the last to a free first");
        assert_eq!(probe_handle(FIRST_HANDLE, LAST_HANDLE, 0x0003_0005, |_| false).map(|r| r.0), Some(FIRST_HANDLE),
                   "a counter outside the class starts again");
        assert_eq!(probe_handle(FIRST_HANDLE, LAST_HANDLE, 0, |_| false).map(|r| r.0), Some(FIRST_HANDLE));
        assert_eq!(probe_handle(FIRST_HANDLE, LAST_HANDLE, FIRST_HANDLE, |_| true), None, "all probed handles taken");
        assert_eq!(probe_handle(FIRST_FILE_HANDLE, LAST_FILE_HANDLE, LAST_FILE_HANDLE, |_| false),
                   Some((LAST_FILE_HANDLE, FIRST_FILE_HANDLE)));
        // Through the API: a counter at the end of the class gives its
        // last handle, then the first again.
        let (l, _tmp) = loader();
        l.with_wps_store(|s| s.put(APP_HANDLES, KEY_NEXT, Some(&LAST_HANDLE.to_le_bytes())));
        let class = put(&l, 0x0030_0000, "Card");
        assert_eq!(l.win_create_object(class, 0, 0, 0, 0), LAST_HANDLE);
        assert_eq!(l.win_create_object(class, 0, 0, 0, 0), FIRST_HANDLE);
    }

    /// WinCreateObject writes an empty record and queues the title and
    /// setup; its flags decide what an ID already taken does;
    /// WinSetObjectData queues more; WinDestroyObject removes everything.
    #[test]
    fn objects_are_created_queued_and_destroyed() {
        let (l, _tmp) = loader();
        let class = put(&l, 0x0030_0000, "Card");
        let title = put(&l, 0x0030_0100, "Lunch;today");
        let setup_string = put(&l, 0x0030_0200, "TEXT=soup;OBJECTID=<WP_C>");
        let id = put(&l, 0x0030_0300, "<WP_C>");
        let h = l.win_create_object(class, title, setup_string, 0, CO_FAILIFEXISTS);
        assert_eq!(h, FIRST_HANDLE);
        assert_eq!(l.win_query_object(id), h);
        let key = setup::handle_key(h);
        assert_eq!(get(&l, APP_OBJECTS, key.as_bytes()), setup::new_record(b"Card"));
        assert_eq!(get(&l, APP_PENDING, key.as_bytes()).as_deref(), Some(&b"TITLE=Lunch^;today;TEXT=soup;OBJECTID=<WP_C>"[..]));
        // The ID is taken: fail, update (queued for the same object),
        // replace (a new object, the old one gone).
        assert_eq!(l.win_create_object(class, 0, setup_string, 0, CO_FAILIFEXISTS), 0);
        assert_eq!(l.win_create_object(class, 0, setup_string, 0, 7), 0, "an unknown flag fails");
        let more = put(&l, 0x0030_0400, "TEXT=stew;OBJECTID=<WP_C>");
        assert_eq!(l.win_create_object(class, 0, more, 0, CO_UPDATEIFEXISTS), h);
        assert!(get(&l, APP_PENDING, key.as_bytes()).unwrap().ends_with(b";TEXT=stew;OBJECTID=<WP_C>"));
        assert_eq!(l.win_set_object_data(h, put(&l, 0x0030_0500, "TEXT=pie")), 1);
        assert!(get(&l, APP_PENDING, key.as_bytes()).unwrap().ends_with(b";TEXT=pie"));
        let h2 = l.win_create_object(class, 0, setup_string, 0, CO_REPLACEIFEXISTS);
        assert!(h2 != 0 && h2 != h);
        assert_eq!(l.win_query_object(id), h2);
        assert!(get(&l, APP_OBJECTS, key.as_bytes()).is_none() && get(&l, APP_PENDING, key.as_bytes()).is_none());
        assert_eq!(l.win_set_object_data(h, setup_string), 0, "no longer stored");
        // Destroy: the record, the queue, the ID.
        assert_eq!(l.win_destroy_object(h2), 1);
        assert_eq!(l.win_query_object(id), 0);
        assert_eq!(l.win_destroy_object(h2), 0, "already gone");
        // No class, a class name too long, an object without an ID.
        assert_eq!(l.win_create_object(0, 0, 0, 0, 0), 0);
        assert_eq!(l.win_create_object(put(&l, 0x0030_0600, &"x".repeat(256)), 0, 0, 0, 0), 0);
        let plain = l.win_create_object(class, 0, 0, 0, 0);
        assert!(plain > h2, "handles are not given twice");
        assert_eq!(get(&l, APP_PENDING, setup::handle_key(plain).as_bytes()), None, "nothing queued");
        // A string in Warpine's protected memory is not read.
        assert_eq!(l.win_create_object(super::super::constants::SYSTEM_AREA_BASE, 0, 0, 0, 0), 0);
    }
}
