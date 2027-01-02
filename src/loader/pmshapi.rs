// SPDX-License-Identifier: GPL-3.0-or-later
//
// PMSHAPI profile calls (`Prf*`): PrfOpenProfile / PrfCloseProfile,
// PrfQueryProfileInt / String / Size / Data and PrfWriteProfileString /
// Data, after the IBM PM Reference.
//
// The user profile is `C:\OS2\OS2.INI`, the system profile
// `C:\OS2\OS2SYS.INI`; other profiles are the files the program names,
// found through the VFS like `DosOpen`'s. They are stored in Warpine's own
// text format (`profile.rs`). Every call reads the file again and every
// write replaces it atomically, so processes sharing a profile see each
// other's changes; the table lock serialises the threads of one process.

use std::collections::HashMap;

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::guest_ptr::GuestPtr;
use super::profile::{self, Profile, StoreError, MAX_PROFILE_VALUE};
use super::vfs::DriveManager;
use super::pm_switch::PROG_PM;
use super::pm_startapp::{PROG_FULLSCREEN, PROG_WINDOWABLEVIO};

// PROGDETAILS field offsets (<pmwin.h>), as `pm_startapp.rs` reads them.
const PD_PROGC: u32 = 4;
const PD_TITLE: u32 = 12;
const PD_EXECUTABLE: u32 = 16;
const PD_PARAMETERS: u32 = 20;
const PD_STARTUP_DIR: u32 = 24;
/// `PROGDETAILS`' fixed part: its members to `swpInitial`'s end.
const PROGDETAILS_SIZE: u32 = 72;
/// A `PROGTITLE`: `hprog`, `progt` (`progc`, `fbVisible`), `pszTitle`.
const PROGTITLE_SIZE: u32 = 16;
/// The same at a WE program's width (`os2/pmshl.h` at 64 bits, 4-byte
/// packed: each pointer 8 bytes from offset 12; ADR-0180 addendum part 15).
pub(crate) const PROGDETAILS_SIZE_WE: u32 = 96;
pub(crate) const PROGTITLE_SIZE_WE: u32 = 20;
/// The first pointer of both structures, at both widths.
const FIRST_POINTER: u32 = 12;

/// How a program list query lays its structures out: at a 32-bit
/// program's width, or a WE one's, whose pointers are 8 bytes wide and
/// the program's own addresses: one below 4 GB raised (`we_raise`), one
/// in a buffer in the reservation area as it is (round nine follow-ups,
/// ADR-0213 stage 6).
struct ListLayout<'a> {
    we: bool,
    raise: &'a dyn Fn(u64) -> u64,
}

impl ListLayout<'_> {
    fn details_size(&self) -> u32 { if self.we { PROGDETAILS_SIZE_WE } else { PROGDETAILS_SIZE } }
    fn title_size(&self) -> u32 { if self.we { PROGTITLE_SIZE_WE } else { PROGTITLE_SIZE } }
    /// Where the pointer at 32-bit offset `off` lies at this width.
    fn pointer_at(&self, off: u32) -> usize {
        (if self.we { FIRST_POINTER + (off - FIRST_POINTER) * 2 } else { off }) as usize
    }
    /// Write the pointer to guest address `addr` at `out[at..]`.
    fn put_pointer(&self, out: &mut [u8], at: usize, addr: u64) {
        if self.we {
            out[at..at + 8].copy_from_slice(&(self.raise)(addr).to_le_bytes());
        } else {
            out[at..at + 4].copy_from_slice(&(addr as u32).to_le_bytes());
        }
    }
}

/// A program object's `PROGDETAILS` at `base` with its strings after it.
fn definition_image(lay: &ListLayout, base: u64, progc: u32, strings: [&[u8]; 4]) -> Vec<u8> {
    let fixed = lay.details_size();
    let mut out = vec![0u8; fixed as usize];
    out[0..4].copy_from_slice(&fixed.to_le_bytes());
    out[PD_PROGC as usize..PD_PROGC as usize + 4].copy_from_slice(&progc.to_le_bytes());
    for (field, text) in [PD_TITLE, PD_EXECUTABLE, PD_PARAMETERS, PD_STARTUP_DIR].into_iter().zip(strings) {
        let at = base.wrapping_add(out.len() as u64);
        lay.put_pointer(&mut out, lay.pointer_at(field), at);
        out.extend_from_slice(text);
        out.push(0);
    }
    out
}

/// A `PROGTITLE` per program (handle, `progc`, title) at `base`, their
/// titles after them.
fn titles_image(lay: &ListLayout, base: u64, programs: &[(u32, u32, &[u8])]) -> Vec<u8> {
    let one = lay.title_size() as usize;
    let mut out = vec![0u8; programs.len() * one];
    for (i, (h, progc, title)) in programs.iter().enumerate() {
        let at = i * one;
        out[at..at + 4].copy_from_slice(&h.to_le_bytes());
        out[at + 4..at + 8].copy_from_slice(&progc.to_le_bytes());
        let text = base.wrapping_add(out.len() as u64);
        lay.put_pointer(&mut out, at + FIRST_POINTER as usize, text);
        out.extend_from_slice(title);
        out.push(0);
    }
    out
}
/// The value of `key` in `app`: what the profile has, else what the system
/// itself has to say. That is the default queue and printer (application
/// `PM_SPOOLER`), Warpine's PDF printer (ADR-0238): no installation wrote
/// them down.
fn stored_value(table: &ProfileTable, dm: &super::vfs::DriveManager, hini: u32, app: &[u8], key: &[u8]) -> PrfResult<Vec<u8>> {
    /// A name of the list these keys hold ends in a semicolon.
    const DEFAULT_PRINTER: &[u8] = b"PDF;\0";
    let found = table.query_value(dm, hini, app, key);
    let system = hini == HINI_PROFILE || hini == HINI_SYSTEMPROFILE;
    match (&found, app, key) {
        (Err(PMERR_NOT_IN_IDX), b"PM_SPOOLER", b"QUEUE" | b"PRINTER") if system => Ok(DEFAULT_PRINTER.to_vec()),
        _ => found,
    }
}

/// `PROG_DEFAULT` (`pmshl.h`).
const PROG_DEFAULT: u32 = 0;


/// OS/2 path of the user profile (`HINI_USERPROFILE`).
pub const USER_PROFILE_PATH: &str = "C:\\OS2\\OS2.INI";
/// OS/2 path of the system profile (`HINI_SYSTEMPROFILE`).
pub const SYSTEM_PROFILE_PATH: &str = "C:\\OS2\\OS2SYS.INI";

/// First handle `PrfOpenProfile` returns (clear of the `HINI_*` values).
const FIRST_PROFILE_HANDLE: u32 = 0x0001_0000;

/// A profile the process opened with `PrfOpenProfile`.
struct OpenProfile {
    /// Absolute OS/2 path (`X:\DIR\NAME.INI`), independent of later
    /// changes of the current directory.
    path: String,
    /// `(drive, lower-case volume path)`: the file's identity.
    id: (u8, String),
    /// Open count: opening an open file again returns its handle.
    refs: u32,
}

/// The cross-process lock of a profile, taken for a writer before it
/// locks the profile table (`take_write_lock`, `ProfileTable::holding`).
pub struct HeldWrite {
    key: String,
    /// `None`: another process did not let go of it in time. The write
    /// goes on without it, and does not wait again with this process's
    /// locks held.
    lock: Option<profile::ProfileLock>,
}

/// The cross-process lock of the profile `hini` is written to, taken with
/// no lock of this process held while it waits (ADR-0193 rule 5): the
/// profile table only to name the file, the drive manager only to open its
/// lock. `None` when `hini` names no profile written to or no lock folder
/// exists yet (nothing written: a first write locks in `write`).
pub fn take_write_lock(profiles: &super::mutex_ext::Ordered<ProfileTable>,
                       drive_mgr: &super::mutex_ext::Ordered<DriveManager>, hini: u32) -> Option<HeldWrite> {
    let path = profiles.lock_or_recover().write_path(hini).ok()?;
    if !profile::lock_folder_exists(&drive_mgr.lock_or_recover()) { return None; }
    let lock = profile::lock_outside(drive_mgr, &path);
    Some(HeldWrite { key: path.to_ascii_uppercase(), lock })
}

/// Profiles opened by the process (`SharedState::profiles`). Its lock is
/// taken before `drive_mgr`.
pub struct ProfileTable {
    open: HashMap<u32, OpenProfile>,
    next: u32,
    /// The user profile's absolute OS/2 path: `USER_PROFILE_PATH` until
    /// `PrfReset` names another (the session's choice, `USER_PROFILE_TABLE`).
    user: String,
    /// A package's process, or one it started (ADR-0165 addendum): no
    /// profile is Warpine's own to write for it, so those in `C:\OS2` are
    /// read only (the session's objects, the classes the unconfined
    /// Workplace Shell loads), and the session's user profile is neither
    /// followed nor chosen.
    confined: bool,
    /// The profiles whose cross-process lock this process holds, by
    /// upper-case path, with how deep (ADR-0130 addendum): the lock is
    /// taken once and kept until the outermost holder is done.
    held: std::cell::RefCell<Vec<(String, Option<profile::ProfileLock>, u32)>>,
}

impl Default for ProfileTable {
    fn default() -> Self {
        ProfileTable { open: HashMap::new(), next: FIRST_PROFILE_HANDLE, user: USER_PROFILE_PATH.into(), confined: false,
                       held: Default::default() }
    }
}

impl ProfileTable {
    /// Confine this process's profiles (a package's, ADR-0165 addendum),
    /// its user profile `user` when given (the package's own).
    pub fn confine(&mut self, user: Option<String>) {
        self.confined = true;
        if let Some(user) = user { self.user = user; }
    }
}

/// The session table naming the user profile `PrfReset` chose (one line:
/// the absolute OS/2 path); no table: `USER_PROFILE_PATH`.
pub const USER_PROFILE_TABLE: &str = "user-profile";
use super::pm_records::{parse_profile_path, MAX_PROFILE_PATH};

/// Why a `Prf*` call failed: the `PMERR_*` code for `WinGetLastError`.
type PrfResult<T> = Result<T, u32>;

/// The identity of OS/2 path `os2_path` and its absolute form.
fn file_id(dm: &DriveManager, os2_path: &str) -> Option<((u8, String), String)> {
    let (drive, rel) = dm.resolve_path(os2_path).ok()?;
    let abs = format!("{}:\\{}", (b'A' + drive) as char, rel.replace('/', "\\"));
    Some(((drive, rel.to_ascii_lowercase()), abs))
}

fn store_error(e: StoreError) -> u32 {
    match e {
        StoreError::Open => PMERR_OPENING_INI_FILE,
        StoreError::Corrupt(_) => PMERR_INI_FILE_CORRUPT,
        StoreError::Write => PMERR_INI_WRITE_FAIL,
    }
}

impl ProfileTable {
    /// The files `hini` reads from, in search order.
    fn read_paths(&self, hini: u32) -> PrfResult<Vec<String>> {
        match hini {
            HINI_PROFILE => Ok(vec![self.user.clone(), SYSTEM_PROFILE_PATH.into()]),
            HINI_USERPROFILE => Ok(vec![self.user.clone()]),
            HINI_SYSTEMPROFILE => Ok(vec![SYSTEM_PROFILE_PATH.into()]),
            h => self.open.get(&h).map(|p| vec![p.path.clone()]).ok_or(PMERR_INVALID_INI_FILE_HANDLE),
        }
    }

    /// The file `hini` writes to: `HINI_PROFILE` writes the user profile.
    fn write_path(&self, hini: u32) -> PrfResult<String> {
        Ok(match hini {
            HINI_PROFILE | HINI_USERPROFILE => self.user.clone(),
            HINI_SYSTEMPROFILE => SYSTEM_PROFILE_PATH.into(),
            h => self.open.get(&h).map(|p| p.path.clone()).ok_or(PMERR_INVALID_INI_FILE_HANDLE)?,
        })
    }

    /// `PrfOpenProfile`: open (creating it when missing) profile file
    /// `os2_path`.
    pub fn open_profile(&mut self, dm: &DriveManager, os2_path: &str) -> PrfResult<u32> {
        let (id, abs) = file_id(dm, os2_path).ok_or(PMERR_OPENING_INI_FILE)?;
        for special in [self.user.as_str(), SYSTEM_PROFILE_PATH] {
            if file_id(dm, special).is_some_and(|(sid, _)| sid == id) {
                return Err(PMERR_INI_FILE_IS_SYS_OR_USER);
            }
        }
        if let Some((&h, p)) = self.open.iter_mut().find(|(_, p)| p.id == id) {
            p.refs += 1;
            return Ok(h);
        }
        // Read it now so a file that is not a profile fails here.
        profile::load(dm, &abs).map_err(store_error)?;
        if !profile::exists(dm, &abs) {
            // A file the program names is the program's: not in a folder kept
            // from it (a package's C:\OS2, ADR-0165 addendum).
            dm.check_guest_change(&abs).map_err(|_| PMERR_OPENING_INI_FILE)?;
            profile::create(dm, &abs).map_err(|_| PMERR_OPENING_INI_FILE)?;
        }
        let h = self.next;
        self.next += 1;
        self.open.insert(h, OpenProfile { path: abs, id, refs: 1 });
        Ok(h)
    }

    /// `PrfCloseProfile`.
    pub fn close_profile(&mut self, hini: u32) -> PrfResult<()> {
        let p = self.open.get_mut(&hini).ok_or(PMERR_INVALID_INI_FILE_HANDLE)?;
        p.refs -= 1;
        if p.refs == 0 {
            self.open.remove(&hini);
        }
        Ok(())
    }

    /// The profiles `hini` reads, loaded.
    pub(crate) fn load_all(&self, dm: &DriveManager, hini: u32) -> PrfResult<Vec<Profile>> {
        self.read_paths(hini)?.iter()
            .map(|p| profile::load(dm, p).map_err(store_error))
            .collect()
    }

    /// The value of `key` of `app` in the profiles of `hini` (first found).
    pub fn query_value(&self, dm: &DriveManager, hini: u32, app: &[u8], key: &[u8])
        -> PrfResult<Vec<u8>>
    {
        self.load_all(dm, hini)?.iter()
            .find_map(|p| p.get(app, key).map(<[u8]>::to_vec))
            .ok_or(PMERR_NOT_IN_IDX)
    }

    /// The application names of `hini` (or, with `app`, its key names) as a
    /// double-NUL-terminated list; names found in several profiles appear
    /// once.
    pub fn query_names(&self, dm: &DriveManager, hini: u32, app: Option<&[u8]>)
        -> PrfResult<Vec<u8>>
    {
        let profiles = self.load_all(dm, hini)?;
        let mut names: Vec<&[u8]> = Vec::new();
        let mut found = app.is_none();
        for p in &profiles {
            let list: Vec<&[u8]> = match app {
                None => p.app_names().collect(),
                Some(a) => match p.key_names(a) {
                    Some(keys) => { found = true; keys }
                    None => continue,
                },
            };
            for n in list {
                if !names.contains(&n) {
                    names.push(n);
                }
            }
        }
        if !found {
            return Err(PMERR_NOT_IN_IDX);
        }
        Ok(profile::name_list(names))
    }

    /// Run `f` holding the cross-process lock of the profile at `path`
    /// (ADR-0130 addendum): every writer of the file takes it for its whole
    /// read, change and save, so two processes never lose each other's
    /// keys. Re-entrant in this process (the profile table's mutex keeps
    /// its threads apart).
    pub fn with_lock<T>(&self, dm: &DriveManager, path: &str, f: impl FnOnce() -> T) -> T {
        let key = path.to_ascii_uppercase();
        let nested = {
            let mut held = self.held.borrow_mut();
            match held.iter_mut().find(|(p, _, _)| *p == key) {
                Some(h) => { h.2 += 1; true }
                None => false,
            }
        };
        if !nested {
            let lock = profile::lock(dm, path);
            self.held.borrow_mut().push((key.clone(), lock, 1));
        }
        let r = f();
        let released = {
            let mut held = self.held.borrow_mut();
            let i = held.iter().position(|(p, _, _)| *p == key).expect("held");
            held[i].2 -= 1;
            (held[i].2 == 0).then(|| held.remove(i).1).flatten()
        };
        if let Some(lock) = released { profile::unlock(lock); }
        r
    }

    /// Run `f` holding `held`, the cross-process lock `take_write_lock`
    /// took before this table was locked: writes inside `f` (`write`,
    /// `with_lock`) nest in it. With `None` (no lock folder yet, nothing
    /// written) `f` runs as it is, a first write locking in `write`.
    pub fn holding<T>(&self, held: Option<HeldWrite>, f: impl FnOnce() -> T) -> T {
        let Some(HeldWrite { key, lock }) = held else { return f() };
        self.held.borrow_mut().push((key.clone(), lock, 1));
        let r = f();
        let released = {
            let mut held = self.held.borrow_mut();
            let i = held.iter().position(|(p, _, _)| *p == key).expect("held");
            held[i].2 -= 1;
            (held[i].2 == 0).then(|| held.remove(i).1).flatten()
        };
        if let Some(lock) = released { profile::unlock(lock); }
        r
    }

    /// The user profile's path (the file `HINI_USERPROFILE` writes).
    pub fn user_path(&self) -> &str { &self.user }

    /// Write (`Some` value) or delete (`None`) `key` of `app`; without a
    /// key, delete the whole application.
    pub fn write(&self, dm: &DriveManager, hini: u32, app: &[u8], key: Option<&[u8]>,
                 value: Option<&[u8]>) -> PrfResult<()>
    {
        let path = self.write_path(hini)?;
        // Warpine's own profiles' folder is made before the lock is taken,
        // so the first writers are kept apart too.
        profile::make_parent(dm, &path, hini == HINI_PROFILE || hini == HINI_USERPROFILE || hini == HINI_SYSTEMPROFILE);
        self.with_lock(dm, &path, || self.write_locked(dm, hini, &path, app, key, value))
    }

    /// `write`, its profile's lock held.
    fn write_locked(&self, dm: &DriveManager, hini: u32, path: &str, app: &[u8], key: Option<&[u8]>,
                    value: Option<&[u8]>) -> PrfResult<()>
    {
        let path = path.to_string();
        let mut p = profile::load(dm, &path).map_err(store_error)?;
        let changed = match (key, value) {
            (None, _) => p.delete_app(app),
            (Some(k), None) => p.delete_key(app, k),
            (Some(k), Some(v)) => { p.set(app, k, v); true }
        };
        if !changed {
            // Deleting what is not there leaves the file as it is.
            return Ok(());
        }
        let special = hini == HINI_PROFILE || hini == HINI_USERPROFILE || hini == HINI_SYSTEMPROFILE;
        // Warpine's own profiles are written for the program; any other is
        // the program's file, held to the folders kept from it (a package's
        // C:\OS2, ADR-0165 addendum).
        let warpine_own = !self.confined
            && (hini == HINI_SYSTEMPROFILE || (special && self.user.eq_ignore_ascii_case(USER_PROFILE_PATH)));
        if !warpine_own { dm.check_guest_change(&path).map_err(|_| PMERR_INI_WRITE_FAIL)?; }
        profile::save(dm, &path, &p, special).map_err(store_error)
    }
}

/// Copy as much of `data` as fits into `max` bytes.
fn fit(data: &[u8], max: u32) -> &[u8] {
    &data[..data.len().min(max as usize)]
}

/// A string result truncated to `max` bytes, still NUL-terminated.
fn fit_string(s: &[u8], max: u32) -> Vec<u8> {
    let mut out = s.to_vec();
    out.push(0);
    if out.len() > max as usize {
        out.truncate(max as usize);
        if let Some(last) = out.last_mut() {
            *last = 0;
        }
    }
    out
}

impl super::Loader {
    /// A guest string as bytes (no codepage decoding): `Ok(None)` for a NULL
    /// pointer, `Err` when it is out of guest memory or longer than a
    /// profile value may be.
    fn prf_string(&self, ptr: u32) -> PrfResult<Option<Vec<u8>>> {
        if ptr == 0 {
            return Ok(None);
        }
        // A page at a time: one read of the whole bound failed for a short
        // string just below memory the guest cannot read (code review
        // 2026-12-03).
        self.guest_cstr(ptr, MAX_PROFILE_VALUE).map(Some).ok_or(PMERR_INVALID_PARM)
    }

    /// The process's profile table, locked, with the session's user profile
    /// (`PrfReset` in any process of the session) brought in.
    fn profile_table(&self) -> super::mutex_ext::OrderedGuard<'_, ProfileTable> {
        let chosen = self.session_user_profile();
        let mut table = self.shared.profiles.lock_or_recover();
        if let Some(path) = chosen && !table.confined {
            table.user = path;
        }
        table
    }

    /// The user profile the session's `USER_PROFILE_TABLE` names, if any.
    fn session_user_profile(&self) -> Option<String> {
        let slots = self.shared.thread_slots.lock_or_recover();
        let t = slots.session()?.tables().ok()?;
        parse_profile_path(&t.read(USER_PROFILE_TABLE, MAX_PROFILE_PATH + 1).ok()??)
    }

    /// PrfQueryProfile(hab, pPrfProfile) → BOOL: the names of the user and
    /// system profiles into the `PRFPROFILE`. A length of 0 asks for the
    /// bytes a name needs (its NUL included, unverified); a buffer too small
    /// gets the name cut to fit (NUL-terminated) and the call fails with
    /// `PMERR_BUFFER_TOO_SMALL` (unverified).
    pub fn prf_query_profile(&self, tid: u32, _hab: u32, p_profile: u32) -> u32 {
        let r = (|| {
            if p_profile == 0 || self.guest_read_bytes(p_profile, PRFPROFILE_SIZE as usize).is_none() {
                return Err(PMERR_INVALID_PARM);
            }
            let user = self.profile_table().user.clone();
            let cp = self.shared.active_codepage.load(std::sync::atomic::Ordering::Relaxed);
            let mut fits = true;
            for (off, name) in [(0, user.as_str()), (8, SYSTEM_PROFILE_PATH)] {
                let mut bytes = super::codepage::cp_encode(name, cp);
                bytes.push(0);
                let cch = self.guest_read::<u32>(p_profile.wrapping_add(off)).ok_or(PMERR_INVALID_PARM)?;
                if cch == 0 {
                    self.guest_write::<u32>(p_profile.wrapping_add(off), bytes.len() as u32).ok_or(PMERR_INVALID_PARM)?;
                    continue;
                }
                let psz = self.guest_read::<u32>(p_profile.wrapping_add(off).wrapping_add(4)).ok_or(PMERR_INVALID_PARM)?;
                if bytes.len() > cch as usize {
                    fits = false;
                    bytes.truncate(cch as usize - 1);
                    bytes.push(0);
                }
                self.prf_put(GuestPtr::narrow(psz), &bytes)?;
            }
            if fits { Ok(1) } else { Err(PMERR_BUFFER_TOO_SMALL) }
        })();
        self.prf_result(tid, r)
    }

    /// A program type's `PROG_*` value: its saved one, else the one its
    /// queued `PROGTYPE=` names (`PROG_DEFAULT` for another).
    fn progc_of(f: &super::wps_setup::ProgramFields) -> u32 {
        match (f.progc, f.progtype.as_deref()) {
            (Some(c), _) => c,
            (None, Some(t)) if t.eq_ignore_ascii_case(b"PM") => PROG_PM,
            (None, Some(t)) if t.eq_ignore_ascii_case(b"WINDOWABLEVIO") => PROG_WINDOWABLEVIO,
            (None, Some(t)) if t.eq_ignore_ascii_case(b"FULLSCREEN") => PROG_FULLSCREEN,
            _ => PROG_DEFAULT,
        }
    }

    /// The buffer rules both queries share (TODO(unverified): only their
    /// parameters are public, from the Redbook's trace points, so they
    /// follow `PrfQueryProfileData`'s: no buffer or no room asked gives the
    /// size needed; a buffer too small writes nothing, 0 with
    /// `PMERR_BUFFER_TOO_SMALL`). A WE program's buffer is its own,
    /// wherever it has it (`we_sized::REGISTRY_WHOLE`), written at its
    /// width (round nine follow-ups).
    fn program_list_out(&self, p: GuestPtr, cb: u32, image: impl FnOnce(u64) -> Vec<u8>, size: usize) -> PrfResult<u32> {
        let size32 = u32::try_from(size).map_err(|_| PMERR_INVALID_PARM)?;
        if p.is_null() || cb == 0 { return Ok(size32); }
        if cb < size32 { return Err(PMERR_BUFFER_TOO_SMALL); }
        // The image's pointers name the program's buffer.
        let base = match p { GuestPtr::Narrow(low) => u64::from(low), GuestPtr::Wide(va) => va };
        let bytes = image(base);
        if !bytes.is_empty() { self.write_bytes_at(p, &bytes).ok_or(PMERR_INVALID_PARM)?; }
        Ok(size32)
    }

    /// PrfQueryDefinition(hini, hprog, pDetails, cchBufferMax) → the bytes
    /// of the program object's `PROGDETAILS` (round nine K5): `Length` its
    /// fixed part, the program type, then the title, executable,
    /// parameters and start-up directory as strings after it (no icon or
    /// environment, an initial `SWP` of zeros, `fbVisible` `SHE_VISIBLE`).
    pub(crate) fn prf_query_definition(&self, tid: u32, hini: u32, hprog: u32, p: GuestPtr, cb: u32) -> u32 {
        let r = (|| {
            Self::program_list_profile(hini)?;
            let f = self.workplace().program_fields(hprog).ok_or(PMERR_INVALID_PROGRAM_HANDLE)?;
            let strings: [&[u8]; 4] = [&f.title, &f.exe, &f.params, &f.dir];
            let raise = |a: u64| u32::try_from(a).map_or(a, |low| self.we_raise(low));
            let lay = ListLayout { we: self.is_we(), raise: &raise };
            let size = lay.details_size() as usize + strings.iter().map(|t| t.len() + 1).sum::<usize>();
            self.program_list_out(p, cb, |base| definition_image(&lay, base, Self::progc_of(&f), strings), size)
        })();
        self.prf_result(tid, r)
    }

    /// PrfQueryProgramTitles(hini, hprogGroup, pTitles, cchBufferMax,
    /// pulCount) → the bytes of a `PROGTITLE` per program object in the
    /// group (`SGH_ROOT` or NULLHANDLE: the desktop), by handle, their
    /// titles after them; `*pulCount` their number (round nine K5). In a
    /// package's process, its own program objects on the desktop for
    /// `SGH_ROOT`, from the Shell, and none for another group
    /// (TODO(unverified): ADR-0170 addendum 2026-12-18).
    pub(crate) fn prf_query_program_titles(&self, tid: u32, hini: u32, group: u32, p: GuestPtr, cb: u32, p_count: u32) -> u32 {
        let r = (|| {
            Self::program_list_profile(hini)?;
            let wp = self.workplace();
            let root = group == SGH_ROOT || group == 0;
            let programs = match wp.package_desktop_programs() {
                // A package's process: its own objects, the Shell's; it
                // names no other folder (ADR-0170 addendum 2026-12-18).
                Some(own) => if root { own } else { Vec::new() },
                None => {
                    // The desktop's folder handle, as `PrfAddProgram` placed
                    // it there, whether or not its directory exists yet.
                    let folder = if root { wp.folder_handle(b"<WP_DESKTOP>").unwrap_or(0) } else { group };
                    wp.programs_in(folder)
                }
            };
            let raise = |a: u64| u32::try_from(a).map_or(a, |low| self.we_raise(low));
            let lay = ListLayout { we: self.is_we(), raise: &raise };
            let fixed = programs.len() * lay.title_size() as usize;
            let size = fixed + programs.iter().map(|(_, f)| f.title.len() + 1).sum::<usize>();
            if p_count != 0 { self.guest_write::<u32>(p_count, programs.len() as u32).ok_or(PMERR_INVALID_PARM)?; }
            let list: Vec<(u32, u32, &[u8])> = programs.iter().map(|(h, f)| (*h, Self::progc_of(f), f.title.as_slice())).collect();
            self.program_list_out(p, cb, |base| titles_image(&lay, base, &list), size)
        })();
        self.prf_result(tid, r)
    }

    /// The program list is the user profile's: `HINI_PROFILE` or
    /// `HINI_USERPROFILE` (TODO(unverified): another handle is
    /// `PMERR_INVALID_INI_FILE_HANDLE`).
    fn program_list_profile(hini: u32) -> PrfResult<()> {
        if hini == HINI_PROFILE || hini == HINI_USERPROFILE { Ok(()) } else { Err(PMERR_INVALID_INI_FILE_HANDLE) }
    }

    /// The setup string and title of a `WPProgram` for `PROGDETAILS` at
    /// `p`: `EXENAME`, `PARAMETERS`, `STARTUPDIR` and `PROGTYPE` (the
    /// types `WPProgram` knows: PM, windowable VIO, full screen), each
    /// escaped. No executable is `PMERR_INVALID_PARM`. In a package's
    /// process neither `STARTUPDIR` nor `PROGTYPE`: the Shell, which makes
    /// its objects, takes them from the package (its data folder, its
    /// program) and refuses them (ADR-0170 step 2 and its addendum
    /// 2026-12-18).
    fn program_setup(&self, p: u32) -> PrfResult<(Vec<u8>, Vec<u8>)> {
        let package = self.shared.bus.lock_or_recover().policy.is_some();
        if p == 0 { return Err(PMERR_INVALID_PARM); }
        let word = |off: u32| self.guest_read::<u32>(p.wrapping_add(off)).ok_or(PMERR_INVALID_PARM);
        let text = |off: u32| -> PrfResult<Option<Vec<u8>>> { self.prf_string(word(off)?) };
        let exe = text(PD_EXECUTABLE)?.filter(|e| !e.is_empty()).ok_or(PMERR_INVALID_PARM)?;
        let mut setup = Vec::new();
        let cp = self.process_codepage();
        let is_lead = |b: u8| super::locale::is_dbcs_lead_byte(b, cp);
        let mut item = |key: &[u8], value: &[u8]| {
            if !setup.is_empty() { setup.push(b';'); }
            setup.extend_from_slice(key);
            setup.push(b'=');
            // Escaped, and without carets at its end, which would join
            // the next item to it.
            setup.extend(super::wps_setup::title_value(value, &is_lead));
        };
        item(b"EXENAME", &exe);
        if let Some(v) = text(PD_PARAMETERS)?.filter(|v| !v.is_empty()) { item(b"PARAMETERS", &v); }
        if let Some(v) = text(PD_STARTUP_DIR)?.filter(|v| !v.is_empty() && !package) { item(b"STARTUPDIR", &v); }
        let progtype: &[u8] = match word(PD_PROGC)? {
            PROG_PM => b"PM",
            PROG_WINDOWABLEVIO => b"WINDOWABLEVIO",
            PROG_FULLSCREEN => b"FULLSCREEN",
            _ => b"",
        };
        if !progtype.is_empty() && !package { item(b"PROGTYPE", progtype); }
        setup.push(b';');
        Ok((setup, text(PD_TITLE)?.unwrap_or_default()))
    }

    /// PrfAddProgram(hini, pDetails, hprogGroup) → HPROGRAM: a `WPProgram`
    /// object made from the details, in the group: `SGH_ROOT` (or
    /// NULLHANDLE) is the desktop, another handle a folder object it is
    /// moved into. The handle is the object's (TODO(unverified): 1.x's
    /// program handles are Warpine's object handles; a group that is no
    /// folder fails with `PMERR_INVALID_PROGRAM_HANDLE`, the object made
    /// for it destroyed).
    pub fn prf_add_program(&self, tid: u32, hini: u32, p_details: u32, group: u32) -> u32 {
        let r = (|| {
            Self::program_list_profile(hini)?;
            let (setup, title) = self.program_setup(p_details)?;
            let wp = self.workplace();
            let h = wp.create_object(b"WPProgram", &title, &setup, b"<WP_DESKTOP>", super::pmwp_objects::CO_FAILIFEXISTS);
            if h == 0 { return Err(PMERR_INVALID_PROGRAM_HANDLE); }
            if group == SGH_ROOT || group == 0 { return Ok(h); }
            match wp.move_object(h, group) {
                0 => { wp.destroy_object(h); Err(PMERR_INVALID_PROGRAM_HANDLE) }
                moved => Ok(moved),
            }
        })();
        self.prf_result(tid, r)
    }

    /// PrfChangeProgram(hini, hprog, pDetails) → BOOL: the program object's
    /// title and details set from `pDetails` (`WinSetObjectData`).
    pub fn prf_change_program(&self, tid: u32, hini: u32, hprog: u32, p_details: u32) -> u32 {
        let r = (|| {
            Self::program_list_profile(hini)?;
            let (mut setup, title) = self.program_setup(p_details)?;
            let cp = self.process_codepage();
            if !title.is_empty() {
                setup.extend_from_slice(b"TITLE=");
                setup.extend(super::wps_setup::title_value(&title, &|b| super::locale::is_dbcs_lead_byte(b, cp)));
                setup.push(b';');
            }
            if self.workplace().set_object_data(hprog, &setup) { Ok(1) } else { Err(PMERR_INVALID_PROGRAM_HANDLE) }
        })();
        self.prf_result(tid, r)
    }

    /// PrfRemoveProgram(hini, hprog) and PrfDestroyGroup(hini, hprogGroup)
    /// → BOOL: the object destroyed (`WinDestroyObject`); a group with what
    /// it holds. `SGH_ROOT` is never destroyed.
    pub fn prf_remove_program(&self, tid: u32, hini: u32, h: u32) -> u32 {
        let r = (|| {
            Self::program_list_profile(hini)?;
            if h == 0 || h == SGH_ROOT || !self.workplace().destroy_object(h) { return Err(PMERR_INVALID_PROGRAM_HANDLE); }
            Ok(1)
        })();
        self.prf_result(tid, r)
    }

    /// PrfReset(hab, pPrfProfile) → BOOL: make `pszUserName` the user
    /// profile of the session (made when missing; relative to the current
    /// directory), then post `PL_ALTERED` to every message queue of the
    /// session. Only the user profile can change: `pszSysName` must name the
    /// system profile (else `PMERR_INVALID_PARM`, unverified), and the user
    /// profile cannot be the system profile (`PMERR_INI_FILE_IS_SYS_OR_USER`,
    /// unverified); a file that cannot be made or read as a profile is
    /// `PMERR_OPENING_INI_FILE`.
    pub fn prf_reset(&self, tid: u32, _hab: u32, p_profile: u32) -> u32 {
        let r = (|| {
            if p_profile == 0 { return Err(PMERR_INVALID_PARM); }
            let cp = self.shared.active_codepage.load(std::sync::atomic::Ordering::Relaxed);
            let name_at = |off: u32| -> PrfResult<String> {
                let psz = self.guest_read::<u32>(p_profile.wrapping_add(off).wrapping_add(4)).ok_or(PMERR_INVALID_PARM)?;
                let raw = self.prf_string(psz)?.filter(|n| !n.is_empty()).ok_or(PMERR_INVALID_PARM)?;
                Ok(super::codepage::cp_decode(&raw, cp))
            };
            let (user, sys) = (name_at(0)?, name_at(8)?);
            let abs = {
                let table = self.profile_table();
                // A package's process does not choose the session's user
                // profile, which the unconfined shell reads (ADR-0165
                // addendum).
                if table.confined { return Err(PMERR_OPENING_INI_FILE); }
                let dm = self.shared.drive_mgr.lock_or_recover();
                let (sys_id, _) = file_id(&dm, SYSTEM_PROFILE_PATH).ok_or(PMERR_OPENING_INI_FILE)?;
                if file_id(&dm, &sys).map(|(id, _)| id) != Some(sys_id.clone()) {
                    return Err(PMERR_INVALID_PARM);
                }
                let (id, abs) = file_id(&dm, &user).ok_or(PMERR_OPENING_INI_FILE)?;
                if id == sys_id { return Err(PMERR_INI_FILE_IS_SYS_OR_USER); }
                if abs.len() > MAX_PROFILE_PATH { return Err(PMERR_OPENING_INI_FILE); }
                profile::load(&dm, &abs).map_err(|_| PMERR_OPENING_INI_FILE)?;
                if !profile::exists(&dm, &abs) {
                    dm.check_guest_change(&abs).map_err(|_| PMERR_OPENING_INI_FILE)?;
                    profile::create(&dm, &abs).map_err(|_| PMERR_OPENING_INI_FILE)?;
                }
                drop(table);
                abs
            };
            {
                let slots = self.shared.thread_slots.lock_or_recover();
                if let Some(t) = slots.session().and_then(|s| s.tables().ok()) {
                    t.write(USER_PROFILE_TABLE, format!("{abs}\n").as_bytes()).map_err(|_| PMERR_OPENING_INI_FILE)?;
                }
            }
            self.shared.profiles.lock_or_recover().user = abs;
            Ok(1)
        })();
        if r == Ok(1) {
            // Every program of the session re-reads its settings.
            let _ = self.win_broadcast_msg(tid, HWND_DESKTOP, PL_ALTERED, 0, 0, super::pm_message::BMSG_POSTQUEUE);
        }
        self.prf_result(tid, r)
    }

    /// Record the failure of a `Prf*` call and return 0 (FALSE / NULLHANDLE).
    fn prf_result(&self, tid: u32, r: PrfResult<u32>) -> u32 {
        r.unwrap_or_else(|code| { self.pm_error(tid, code); 0 })
    }

    /// Write `data` to the guest at `ptr`.
    fn prf_put(&self, p: GuestPtr, data: &[u8]) -> PrfResult<()> {
        if data.is_empty() {
            return Ok(());
        }
        if p.is_null() {
            return Err(PMERR_INVALID_PARM);
        }
        self.write_bytes_at(p, data).ok_or(PMERR_INVALID_PARM)
    }

    /// PrfOpenProfile(hab, pszFileName) → HINI.
    pub fn prf_open_profile(&self, tid: u32, _hab: u32, psz_file: u32) -> u32 {
        let r = (|| {
            let name = self.prf_string(psz_file)?.ok_or(PMERR_INVALID_PARM)?;
            let name = super::codepage::cp_decode(&name, self.shared.active_codepage
                .load(std::sync::atomic::Ordering::Relaxed));
            let mut table = self.profile_table();
            let dm = self.shared.drive_mgr.lock_or_recover();
            table.open_profile(&dm, &name)
        })();
        self.prf_result(tid, r)
    }

    /// PrfCloseProfile(hini) → BOOL.
    pub fn prf_close_profile(&self, tid: u32, hini: u32) -> u32 {
        let r = self.profile_table().close_profile(hini).map(|()| 1);
        self.prf_result(tid, r)
    }

    /// PrfQueryProfileString(hini, pszApp, pszKey, pszDefault, pBuffer,
    /// ulBufferMax) → bytes returned.
    #[allow(clippy::too_many_arguments)] // the API's six arguments
    pub(crate) fn prf_query_profile_string(&self, tid: u32, hini: u32, psz_app: u32, psz_key: u32,
                                    psz_default: u32, p_buf: GuestPtr, max: u32) -> u32 {
        let r = (|| {
            let app = self.prf_string(psz_app)?;
            let key = match app { Some(_) => self.prf_string(psz_key)?, None => None };
            let default = self.prf_string(psz_default)?;
            let table = self.profile_table();
            let dm = self.shared.drive_mgr.lock_or_recover();
            match (&app, &key) {
                (Some(a), Some(k)) => {
                    let found = match stored_value(&table, &dm, hini, a, k) {
                        Err(code) if code != PMERR_NOT_IN_IDX => return Err(code),
                        r => r,
                    };
                    drop(dm);
                    let text = match (&found, &default) {
                        (Ok(v), _) => profile::value_as_str(v).to_vec(),
                        (Err(_), Some(d)) => d.clone(),
                        (Err(_), None) => Vec::new(),
                    };
                    let out = if found.is_err() && default.is_none() {
                        Vec::new()
                    } else {
                        fit_string(&text, max)
                    };
                    self.prf_put(p_buf, &out)?;
                    if let Err(code) = found {
                        // Not found: the default is returned and the reason
                        // recorded.
                        self.pm_error(tid, code);
                    } else if out.len() <= text.len() {
                        // What fits is returned, and that more is there told.
                        self.pm_error(tid, PMERR_BUFFER_TOO_SMALL);
                    }
                    Ok(out.len() as u32)
                }
                _ => {
                    // Enumeration: the list without its final NUL, or what
                    // fits.
                    let list = table.query_names(&dm, hini, app.as_deref())?;
                    drop(dm);
                    let out = fit(&list, max);
                    self.prf_put(p_buf, out)?;
                    if out.len() < list.len() { self.pm_error(tid, PMERR_BUFFER_TOO_SMALL); }
                    Ok(if out.len() == list.len() { list.len() as u32 - 1 } else { out.len() as u32 })
                }
            }
        })();
        self.prf_result(tid, r)
    }

    /// PrfQueryProfileInt(hini, pszApp, pszKey, lDefault) → LONG.
    pub fn prf_query_profile_int(&self, tid: u32, hini: u32, psz_app: u32, psz_key: u32,
                                 default: u32) -> u32 {
        let r = (|| {
            let app = self.prf_string(psz_app)?.ok_or(PMERR_INVALID_PARM)?;
            let key = self.prf_string(psz_key)?.ok_or(PMERR_INVALID_PARM)?;
            let table = self.profile_table();
            let dm = self.shared.drive_mgr.lock_or_recover();
            table.query_value(&dm, hini, &app, &key)
        })();
        match r {
            Ok(v) => profile::parse_profile_int(&v) as u32,
            Err(code) => { self.pm_error(tid, code); default }
        }
    }

    /// PrfQueryProfileSize(hini, pszApp, pszKey, pulDataSize) → BOOL.
    pub fn prf_query_profile_size(&self, tid: u32, hini: u32, psz_app: u32, psz_key: u32,
                                  pul_size: u32) -> u32 {
        let r = (|| {
            if pul_size == 0 { return Err(PMERR_INVALID_PARM); }
            let size = self.prf_query(hini, psz_app, psz_key)?.len() as u32;
            self.guest_write::<u32>(pul_size, size).ok_or(PMERR_INVALID_PARM)?;
            Ok(1)
        })();
        self.prf_result(tid, r)
    }

    /// The data `PrfQueryProfileData` / `Size` return: a value, or a name
    /// list (whole, final NUL included).
    fn prf_query(&self, hini: u32, psz_app: u32, psz_key: u32) -> PrfResult<Vec<u8>> {
        let app = self.prf_string(psz_app)?;
        let key = match app { Some(_) => self.prf_string(psz_key)?, None => None };
        let table = self.profile_table();
        let dm = self.shared.drive_mgr.lock_or_recover();
        match (app, key) {
            (Some(a), Some(k)) => stored_value(&table, &dm, hini, &a, &k),
            (app, _) => table.query_names(&dm, hini, app.as_deref()),
        }
    }

    /// PrfQueryProfileData(hini, pszApp, pszKey, pBuffer, pulBufferMax) →
    /// BOOL; `*pulBufferMax` becomes the bytes written.
    pub(crate) fn prf_query_profile_data(&self, tid: u32, hini: u32, psz_app: u32, psz_key: u32,
                                  p_buf: GuestPtr, pul_max: u32) -> u32 {
        let r = (|| {
            let max = self.guest_read::<u32>(pul_max).filter(|_| pul_max != 0)
                .ok_or(PMERR_INVALID_PARM)?;
            let enumerating = psz_app == 0 || psz_key == 0;
            let data = self.prf_query(hini, psz_app, psz_key)?;
            let out = fit(&data, max);
            self.prf_put(p_buf, out)?;
            // A whole list is counted without its final NUL.
            let count = if enumerating && out.len() == data.len() { out.len() - 1 } else { out.len() };
            self.guest_write::<u32>(pul_max, count as u32).ok_or(PMERR_INVALID_PARM)?;
            Ok(1)
        })();
        self.prf_result(tid, r)
    }

    /// PrfWriteProfileString(hini, pszApp, pszKey, pszData) → BOOL. NULL
    /// data deletes the key, a NULL key the application.
    pub fn prf_write_profile_string(&self, tid: u32, hini: u32, psz_app: u32, psz_key: u32,
                                    psz_data: u32) -> u32 {
        let r = (|| {
            let app = self.prf_string(psz_app)?.ok_or(PMERR_INVALID_PARM)?;
            let key = self.prf_string(psz_key)?;
            // A string is stored with its terminating NUL.
            let data = self.prf_string(psz_data)?.map(|mut d| { d.push(0); d });
            if data.as_ref().is_some_and(|d| d.len() > MAX_PROFILE_VALUE) {
                return Err(PMERR_INVALID_PARM);
            }
            self.prf_write(hini, &app, key.as_deref(), data.as_deref())
        })();
        self.prf_result(tid, r)
    }

    /// PrfWriteProfileData(hini, pszApp, pszKey, pData, ulDataLen) → BOOL.
    /// NULL data deletes the key, a NULL key the application.
    pub(crate) fn prf_write_profile_data(&self, tid: u32, hini: u32, psz_app: u32, psz_key: u32,
                                  p_data: GuestPtr, len: u32) -> u32 {
        let r = (|| {
            let app = self.prf_string(psz_app)?.ok_or(PMERR_INVALID_PARM)?;
            let key = self.prf_string(psz_key)?;
            let data = if p_data.is_null() {
                None
            } else {
                if len as usize > MAX_PROFILE_VALUE { return Err(PMERR_INVALID_PARM); }
                Some(self.read_bytes_at(p_data, len as usize).ok_or(PMERR_INVALID_PARM)?)
            };
            self.prf_write(hini, &app, key.as_deref(), data.as_deref())
        })();
        self.prf_result(tid, r)
    }

    fn prf_write(&self, hini: u32, app: &[u8], key: Option<&[u8]>, data: Option<&[u8]>)
        -> PrfResult<u32>
    {
        // The other processes' writers are waited for before this
        // process's table is locked (ADR-0193 rule 5).
        let held = take_write_lock(&self.shared.profiles, &self.shared.drive_mgr, hini);
        let table = self.profile_table();
        table.holding(held, || {
            let dm = self.shared.drive_mgr.lock_or_recover();
            table.write(&dm, hini, app, key, data).map(|()| 1)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
        use crate::loader::vfs::DriveConfig;
    use crate::loader::vfs_hostdir::HostDirBackend;
    use crate::loader::vm_backend::mock::MockVcpu;
    use crate::loader::{ApiResult, Loader};

    const TID: u32 = 1;
    /// Scratch guest memory for strings and buffers.
    const STR_A: u32 = 0x0010_0000;
    const STR_B: u32 = 0x0010_1000;
    const STR_C: u32 = 0x0010_2000;
    const BUF: u32 = 0x0010_3000;
    const PUL: u32 = 0x0010_8000;

    /// A mock loader whose C: is a temporary directory.
    fn loader() -> (Loader, tempfile::TempDir) {
        let tmp = tempfile::TempDir::new().unwrap();
        let loader = Loader::new_mock();
        {
            let mut dm = loader.shared.drive_mgr.lock_or_recover();
            dm.set_drive_config(2, DriveConfig { host_path: tmp.path().to_path_buf(),
                                                 label: "T".into(), read_only: false });
            dm.mount(2, Box::new(HostDirBackend::new(tmp.path().to_path_buf()).unwrap()));
        }
        (loader, tmp)
    }

    /// ADR-0193 rule 5: a writer waiting for another process's profile
    /// lock does not hold its drive manager's lock meanwhile, so the
    /// process's file calls go on.
    #[test]
    fn a_writer_waiting_for_the_profile_lock_leaves_the_drives_free() {
        let (a, tmp) = loader();
        let b = Loader::new_mock();
        {
            let mut dm = b.shared.drive_mgr.lock_or_recover();
            dm.set_drive_config(2, DriveConfig { host_path: tmp.path().to_path_buf(), label: "T".into(), read_only: false });
            dm.mount(2, Box::new(HostDirBackend::new(tmp.path().to_path_buf()).unwrap()));
        }
        let user = a.shared.profiles.lock_or_recover().user_path().to_string();
        // A first write makes the lock folder; then process a holds the lock.
        {
            let profiles = a.shared.profiles.lock_or_recover();
            let dm = a.shared.drive_mgr.lock_or_recover();
            profiles.write(&dm, HINI_USERPROFILE, b"App", Some(b"Key"), Some(b"v")).unwrap();
        }
        let held = crate::loader::profile::lock_outside(&a.shared.drive_mgr, &user).expect("a holds it");
        std::thread::scope(|s| {
            let waiter = s.spawn(|| {
                let held = take_write_lock(&b.shared.profiles, &b.shared.drive_mgr, HINI_USERPROFILE);
                let profiles = b.shared.profiles.lock_or_recover();
                profiles.holding(held, || {
                    let dm = b.shared.drive_mgr.lock_or_recover();
                    profiles.write(&dm, HINI_USERPROFILE, b"App", Some(b"Other"), Some(b"w")).is_ok()
                })
            });
            std::thread::sleep(std::time::Duration::from_millis(200));
            assert!(b.shared.drive_mgr.try_lock().is_some(), "b's drives are free while it waits");
            assert!(b.shared.profiles.try_lock().is_some(), "and its profile table (its other profile calls go on)");
            crate::loader::profile::unlock(held);
            assert!(waiter.join().unwrap(), "b writes once a lets go");
        });
    }

    /// A lock that another process kept too long is not waited for again
    /// inside the call, with this process's own locks held.
    #[test]
    fn a_lock_waited_for_in_vain_is_not_waited_for_twice() {
        let (a, _tmp) = loader();
        let profiles = a.shared.profiles.lock_or_recover();
        let dm = a.shared.drive_mgr.lock_or_recover();
        profiles.write(&dm, HINI_USERPROFILE, b"App", Some(b"Key"), Some(b"v")).unwrap();
        let path = profiles.user_path().to_string();
        let other = profile::lock(&dm, &path).expect("held by another");
        let given_up = HeldWrite { key: path.to_ascii_uppercase(), lock: None };
        let start = std::time::Instant::now();
        profiles.holding(Some(given_up), || profiles.write(&dm, HINI_USERPROFILE, b"App", Some(b"Key"), Some(b"w"))).unwrap();
        assert!(start.elapsed() < std::time::Duration::from_secs(3), "waited again");
        profile::unlock(other);
    }

    /// Two processes writing the user profile at once (two loaders on one
    /// drive C: two drive managers, two profile tables) lose none of each
    /// other's keys: every write holds the profile's cross-process lock
    /// for its read, change and save (ADR-0130 addendum).
    #[test]
    fn concurrent_writers_of_one_profile_lose_no_keys() {
        let (a, tmp) = loader();
        let b = Loader::new_mock();
        {
            let mut dm = b.shared.drive_mgr.lock_or_recover();
            dm.set_drive_config(2, DriveConfig { host_path: tmp.path().to_path_buf(), label: "T".into(), read_only: false });
            dm.mount(2, Box::new(HostDirBackend::new(tmp.path().to_path_buf()).unwrap()));
        }
        const N: usize = 40;
        std::thread::scope(|s| {
            for (l, tag) in [(&a, "A"), (&b, "B")] {
                s.spawn(move || {
                    for i in 0..N {
                        let profiles = l.shared.profiles.lock_or_recover();
                        let dm = l.shared.drive_mgr.lock_or_recover();
                        profiles.write(&dm, HINI_USERPROFILE, b"Race", Some(format!("{tag}{i}").as_bytes()), Some(b"v")).unwrap_or_else(|e| panic!("write {tag}{i}: {e:#x}"));
                    }
                });
            }
        });
        let profiles = a.shared.profiles.lock_or_recover();
        let dm = a.shared.drive_mgr.lock_or_recover();
        for tag in ["A", "B"] {
            for i in 0..N {
                assert!(profiles.query_value(&dm, HINI_USERPROFILE, b"Race", format!("{tag}{i}").as_bytes()).is_ok(), "{tag}{i} lost");
            }
        }
        // The lock is held across nested writes of one holder.
        let user = profiles.user_path().to_string();
        profiles.with_lock(&dm, &user, || {
            profiles.write(&dm, HINI_USERPROFILE, b"Race", Some(b"inner"), Some(b"1")).unwrap();
        });
        assert!(profiles.query_value(&dm, HINI_USERPROFILE, b"Race", b"inner").is_ok());
    }

    fn put(l: &Loader, at: u32, s: &[u8]) -> u32 {
        l.guest_write_bytes(at, s).unwrap();
        l.guest_write::<u8>(at + s.len() as u32, 0).unwrap();
        at
    }

    /// In a package's process (C:\OS2 kept from the guest, ADR-0165
    /// addendum) a profile the program names may not be made or written
    /// there, while Warpine's own user and system profiles still are, and
    /// a profile elsewhere is the program's to write.
    #[test]
    fn a_package_writes_its_profiles_but_not_into_c_os2() {
        let (l, tmp) = loader();
        let mut dm = l.shared.drive_mgr.lock_or_recover();
        let mut table = ProfileTable::default();
        dm.protect_from_guest(r"C:\OS2").unwrap();
        assert_eq!(table.open_profile(&dm, r"C:\OS2\NEW.INI"), Err(PMERR_OPENING_INI_FILE));
        assert!(!tmp.path().join("OS2/NEW.INI").exists());
        for hini in [HINI_USERPROFILE, HINI_SYSTEMPROFILE] {
            assert_eq!(table.write(&dm, hini, b"App", Some(b"Key"), Some(b"v\0")), Ok(()), "{hini:#x}");
        }
        assert!(tmp.path().join("OS2/OS2.INI").exists() && tmp.path().join("OS2/OS2SYS.INI").exists());
        let h = table.open_profile(&dm, r"C:\MINE.INI").unwrap();
        assert_eq!(table.write(&dm, h, b"App", Some(b"Key"), Some(b"v\0")), Ok(()));
        // A profile of the program's in C:\OS2 from before reads, but is
        // not written.
        drop(table);
        let mut table = ProfileTable::default();
        crate::loader::vfs_copy::copy_in(dm.backend(2).unwrap(), "MINE.INI", "OS2/OLD.INI").unwrap();
        let h = table.open_profile(&dm, r"C:\OS2\OLD.INI").unwrap();
        assert_eq!(table.write(&dm, h, b"App", Some(b"Key"), Some(b"w\0")), Err(PMERR_INI_WRITE_FAIL));
        drop(dm);
    }

    /// A package's process (ADR-0165 addendum, code review 2026-12-06):
    /// its user profile is its own, in its data folder, and Warpine's
    /// profiles in C:\OS2 (the session's objects, the classes the shell
    /// loads) are read only; a process it started, without a profile of
    /// its own, writes neither.
    #[test]
    fn a_package_keeps_its_own_user_profile() {
        let (l, tmp) = loader();
        let dm = l.shared.drive_mgr.lock_or_recover();
        dm.backend(2).unwrap().create_dir("DATA").unwrap();
        let mut dm = dm;
        dm.protect_from_guest(r"C:\OS2").unwrap();
        let mut table = ProfileTable::default();
        table.confine(Some(r"C:\DATA\OS2.INI".into()));
        assert_eq!(table.write(&dm, HINI_USERPROFILE, b"App", Some(b"Key"), Some(b"v\0")), Ok(()));
        assert!(tmp.path().join("DATA/OS2.INI").exists(), "its own");
        assert_eq!(table.write(&dm, HINI_SYSTEMPROFILE, b"App", Some(b"Key"), Some(b"v\0")), Err(PMERR_INI_WRITE_FAIL));
        assert!(!tmp.path().join("OS2/OS2SYS.INI").exists());
        let mut child = ProfileTable::default();
        child.confine(None);
        for hini in [HINI_USERPROFILE, HINI_SYSTEMPROFILE, HINI_PROFILE] {
            assert_eq!(child.write(&dm, hini, b"App", Some(b"Key"), Some(b"v\0")), Err(PMERR_INI_WRITE_FAIL), "{hini:#x}");
        }
        assert!(!tmp.path().join("OS2/OS2.INI").exists());
        drop(dm);
    }

    /// Round nine K5: the queries' failures: no such program object, a
    /// profile that holds no program list; an empty group lists nothing.
    #[test]
    fn the_program_list_queries_fail_cleanly() {
        let l = Loader::new_mock();
        assert_eq!(l.prf_query_definition(TID, HINI_USERPROFILE, 0x0002_7777, crate::loader::guest_ptr::GuestPtr::narrow(0), 0), 0);
        assert_eq!(last_error(&l), PMERR_INVALID_PROGRAM_HANDLE);
        assert_eq!(l.prf_query_definition(TID, HINI_SYSTEMPROFILE, 0x0002_7777, crate::loader::guest_ptr::GuestPtr::narrow(0), 0), 0);
        assert_eq!(last_error(&l), PMERR_INVALID_INI_FILE_HANDLE);
        assert_eq!(l.prf_query_program_titles(TID, HINI_SYSTEMPROFILE, SGH_ROOT, crate::loader::guest_ptr::GuestPtr::narrow(0), 0, 0), 0);
        assert_eq!(last_error(&l), PMERR_INVALID_INI_FILE_HANDLE);
        assert_eq!(l.prf_query_program_titles(TID, HINI_USERPROFILE, 0x0003_7777, crate::loader::guest_ptr::GuestPtr::narrow(0), 0, 0), 0, "a group with no programs");
    }

    fn last_error(l: &Loader) -> u32 {
        l.shared.pm_errors.take(TID) & 0xFFFF
    }

    fn read(l: &Loader, at: u32, n: u32) -> Vec<u8> {
        l.guest_read_bytes(at, n as usize).unwrap()
    }

    fn write_string(l: &Loader, hini: u32, app: &[u8], key: &[u8], data: &[u8]) -> u32 {
        l.prf_write_profile_string(TID, hini, put(l, STR_A, app), put(l, STR_B, key),
                                   put(l, STR_C, data))
    }

    fn query_string(l: &Loader, hini: u32, app: Option<&[u8]>, key: Option<&[u8]>,
                    default: Option<&[u8]>, max: u32) -> (u32, Vec<u8>) {
        l.guest_write_bytes(BUF, &[0xAA; 64]).unwrap();
        let n = l.prf_query_profile_string(TID, hini, app.map_or(0, |a| put(l, STR_A, a)),
            key.map_or(0, |k| put(l, STR_B, k)), default.map_or(0, |d| put(l, STR_C, d)), GuestPtr::narrow(BUF), max);
        (n, read(l, BUF, n))
    }

    /// A `PRFPROFILE` at `at` (`BUF`): lengths and buffers.
    fn prfprofile(l: &Loader, at: u32, user: (u32, u32), sys: (u32, u32)) {
        for (off, v) in [(0, user.0), (4, user.1), (8, sys.0), (12, sys.1)] {
            l.guest_write::<u32>(at + off, v).unwrap();
        }
    }

    /// PrfQueryProfile: lengths for 0, the names, a short buffer cut and
    /// refused; PrfReset: the system profile must be named, a new user
    /// profile is made and used, the system profile cannot be the user's.
    #[test]
    fn query_profile_and_reset_name_the_user_profile() {
        let (l, tmp) = loader();
        prfprofile(&l, BUF, (0, 0), (0, 0));
        assert_eq!(l.prf_query_profile(TID, 0, BUF), 1);
        assert_eq!(l.guest_read::<u32>(BUF), Some(USER_PROFILE_PATH.len() as u32 + 1));
        assert_eq!(l.guest_read::<u32>(BUF + 8), Some(SYSTEM_PROFILE_PATH.len() as u32 + 1));
        prfprofile(&l, BUF, (64, STR_A), (64, STR_B));
        assert_eq!(l.prf_query_profile(TID, 0, BUF), 1);
        assert_eq!(read(&l, STR_A, 15), b"C:\\OS2\\OS2.INI\0");
        prfprofile(&l, BUF, (3, STR_A), (64, STR_B));
        assert_eq!(l.prf_query_profile(TID, 0, BUF), 0);
        assert_eq!(last_error(&l), PMERR_BUFFER_TOO_SMALL);
        assert_eq!(read(&l, STR_A, 3), b"C:\0", "cut, NUL-terminated");
        assert_eq!(l.prf_query_profile(TID, 0, 0), 0);
        assert_eq!(last_error(&l), PMERR_INVALID_PARM);

        let user = put(&l, STR_A, b"C:\\HOME.INI");
        prfprofile(&l, BUF, (0, user), (0, put(&l, STR_B, b"C:\\ELSE.INI")));
        assert_eq!(l.prf_reset(TID, 0, BUF), 0, "another system profile");
        assert_eq!(last_error(&l), PMERR_INVALID_PARM);
        prfprofile(&l, BUF, (0, put(&l, STR_C, b"C:\\OS2\\OS2SYS.INI")), (0, put(&l, STR_B, b"c:\\os2\\os2sys.ini")));
        assert_eq!(l.prf_reset(TID, 0, BUF), 0, "the system profile as the user's");
        assert_eq!(last_error(&l), PMERR_INI_FILE_IS_SYS_OR_USER);
        prfprofile(&l, BUF, (0, user), (0, put(&l, STR_B, b"c:\\os2\\os2sys.ini")));
        // A package's process does not choose the session's user profile
        // (ADR-0165 addendum).
        l.shared.profiles.lock_or_recover().confined = true;
        assert_eq!(l.prf_reset(TID, 0, BUF), 0, "a package's");
        assert_eq!(last_error(&l), PMERR_OPENING_INI_FILE);
        assert!(!tmp.path().join("HOME.INI").exists());
        l.shared.profiles.lock_or_recover().confined = false;
        assert_eq!(l.prf_reset(TID, 0, BUF), 1);
        assert!(tmp.path().join("HOME.INI").exists(), "made");
        assert_eq!(write_string(&l, HINI_USERPROFILE, b"App", b"Key", b"v"), 1);
        assert!(std::fs::read_to_string(tmp.path().join("HOME.INI")).unwrap().contains("\"Key\" = \"v\\0\""));
        prfprofile(&l, BUF, (64, BUF + 0x100), (64, BUF + 0x200));
        assert_eq!(l.prf_query_profile(TID, 0, BUF), 1);
        assert_eq!(read(&l, BUF + 0x100, 12), b"C:\\HOME.INI\0");
    }

    /// ADR-0238: the default printer is the PDF printer until a profile
    /// says otherwise; no other key of the spooler's is made up.
    #[test]
    fn the_default_printer_is_the_pdf_printer() {
        let (l, _tmp) = loader();
        let ask = |hini: u32, key: &[u8]| query_string(&l, hini, Some(b"PM_SPOOLER"), Some(key), Some(b"none"), 64).1;
        for key in [&b"QUEUE"[..], b"PRINTER"] {
            assert_eq!((ask(HINI_PROFILE, key), ask(HINI_SYSTEMPROFILE, key)), (b"PDF;\0".to_vec(), b"PDF;\0".to_vec()));
            assert_eq!(ask(HINI_USERPROFILE, key), b"none\0", "the user profile has none");
        }
        assert_eq!(ask(HINI_PROFILE, b"DIR"), b"none\0");
        assert_eq!(write_string(&l, HINI_SYSTEMPROFILE, b"PM_SPOOLER", b"QUEUE", b"MINE;"), 1);
        assert_eq!((ask(HINI_PROFILE, b"QUEUE"), ask(HINI_PROFILE, b"PRINTER")), (b"MINE;\0".to_vec(), b"PDF;\0".to_vec()));
    }

    #[test]
    fn strings_are_written_and_read_back() {
        let (l, tmp) = loader();
        assert_eq!(write_string(&l, HINI_USERPROFILE, b"App", b"Key", b"hello"), 1);
        assert_eq!(query_string(&l, HINI_USERPROFILE, Some(b"App"), Some(b"Key"), None, 64),
                   (6, b"hello\0".to_vec()));
        // HINI_PROFILE searches the user profile too.
        assert_eq!(query_string(&l, HINI_PROFILE, Some(b"App"), Some(b"Key"), None, 64).1, b"hello\0");
        // Not in the system profile.
        assert_eq!(query_string(&l, HINI_SYSTEMPROFILE, Some(b"App"), Some(b"Key"), None, 64).0, 0);
        assert_eq!(last_error(&l), PMERR_NOT_IN_IDX);
        // Stored in Warpine's text format under C:\OS2.
        let text = std::fs::read_to_string(tmp.path().join("OS2/OS2.INI")).unwrap();
        assert!(text.contains("[\"App\"]\n\"Key\" = \"hello\\0\""), "{text}");
        // The size includes the NUL.
        assert_eq!(l.prf_query_profile_size(TID, HINI_USERPROFILE, put(&l, STR_A, b"App"),
                                            put(&l, STR_B, b"Key"), PUL), 1);
        assert_eq!(l.guest_read::<u32>(PUL), Some(6));
    }

    #[test]
    fn missing_keys_return_the_default() {
        let (l, _tmp) = loader();
        assert_eq!(query_string(&l, HINI_PROFILE, Some(b"No"), Some(b"Key"), Some(b"dflt"), 64),
                   (5, b"dflt\0".to_vec()));
        assert_eq!(last_error(&l), PMERR_NOT_IN_IDX);
        assert_eq!(query_string(&l, HINI_PROFILE, Some(b"No"), Some(b"Key"), None, 64).0, 0);
        assert_eq!(l.prf_query_profile_int(TID, HINI_PROFILE, put(&l, STR_A, b"No"),
                                           put(&l, STR_B, b"Key"), -7i32 as u32), -7i32 as u32);
        assert_eq!(last_error(&l), PMERR_NOT_IN_IDX);
    }

    #[test]
    fn long_strings_are_truncated_and_terminated() {
        let (l, _tmp) = loader();
        write_string(&l, HINI_USERPROFILE, b"App", b"Key", b"abcdef");
        assert_eq!(query_string(&l, HINI_USERPROFILE, Some(b"App"), Some(b"Key"), None, 4),
                   (4, b"abc\0".to_vec()));
        assert_eq!(last_error(&l), PMERR_BUFFER_TOO_SMALL, "more is there");
        assert_eq!(query_string(&l, HINI_USERPROFILE, Some(b"App"), Some(b"Key"), None, 0).0, 0);
        assert_eq!(last_error(&l), PMERR_BUFFER_TOO_SMALL);
        assert_eq!(query_string(&l, HINI_USERPROFILE, Some(b"App"), Some(b"Key"), None, 7).0, 7);
        assert_eq!(last_error(&l), 0, "all of it");
    }

    #[test]
    fn integers_are_converted() {
        let (l, _tmp) = loader();
        write_string(&l, HINI_USERPROFILE, b"App", b"N", b"-42xyz");
        write_string(&l, HINI_USERPROFILE, b"App", b"T", b"text");
        let q = |key: &[u8]| l.prf_query_profile_int(TID, HINI_PROFILE, put(&l, STR_A, b"App"),
                                                     put(&l, STR_B, key), 99);
        assert_eq!(q(b"N") as i32, -42);
        assert_eq!(q(b"T"), 0);
    }

    #[test]
    fn enumeration_lists_applications_and_keys() {
        let (l, _tmp) = loader();
        write_string(&l, HINI_USERPROFILE, b"A1", b"k1", b"x");
        write_string(&l, HINI_USERPROFILE, b"A1", b"k2", b"x");
        write_string(&l, HINI_USERPROFILE, b"A2", b"k", b"x");
        write_string(&l, HINI_SYSTEMPROFILE, b"S", b"k", b"x");
        write_string(&l, HINI_SYSTEMPROFILE, b"A1", b"k3", b"x");
        let (n, list) = query_string(&l, HINI_USERPROFILE, None, None, None, 64);
        assert_eq!((n, read(&l, BUF, 7)), (6, b"A1\0A2\0\0".to_vec()));
        assert_eq!(list, b"A1\0A2\0");
        // Both profiles, each name once, user first.
        let (n, _) = query_string(&l, HINI_PROFILE, None, None, None, 64);
        assert_eq!(read(&l, BUF, n + 1), b"A1\0A2\0S\0\0");
        let (n, _) = query_string(&l, HINI_PROFILE, Some(b"A1"), None, None, 64);
        assert_eq!(read(&l, BUF, n + 1), b"k1\0k2\0k3\0\0");
        // Truncated: what fits, without the double NUL.
        let (n, list) = query_string(&l, HINI_USERPROFILE, None, None, None, 4);
        assert_eq!((n, list), (4, b"A1\0A".to_vec()));
        // Keys of a missing application.
        assert_eq!(query_string(&l, HINI_USERPROFILE, Some(b"None"), None, Some(b"d"), 64).0, 0);
        assert_eq!(last_error(&l), PMERR_NOT_IN_IDX);
        // Sizes cover the whole list.
        assert_eq!(l.prf_query_profile_size(TID, HINI_USERPROFILE, 0, 0, PUL), 1);
        assert_eq!(l.guest_read::<u32>(PUL), Some(7));
    }

    #[test]
    fn binary_data_round_trips_and_truncates() {
        let (l, _tmp) = loader();
        let blob = [0u8, 1, 2, 0xFF, b'"', 0];
        l.guest_write_bytes(STR_C, &blob).unwrap();
        assert_eq!(l.prf_write_profile_data(TID, HINI_USERPROFILE, put(&l, STR_A, b"App"),
                                            put(&l, STR_B, b"Blob"), GuestPtr::narrow(STR_C), blob.len() as u32), 1);
        let query = |max: u32| {
            l.guest_write::<u32>(PUL, max).unwrap();
            let ok = l.prf_query_profile_data(TID, HINI_PROFILE, put(&l, STR_A, b"App"),
                                              put(&l, STR_B, b"Blob"), GuestPtr::narrow(BUF), PUL);
            let n = l.guest_read::<u32>(PUL).unwrap();
            (ok, read(&l, BUF, n))
        };
        assert_eq!(query(64), (1, blob.to_vec()));
        assert_eq!(query(3), (1, blob[..3].to_vec()));
        // An empty value is a value.
        assert_eq!(l.prf_write_profile_data(TID, HINI_USERPROFILE, put(&l, STR_A, b"App"),
                                            put(&l, STR_B, b"Empty"), GuestPtr::narrow(STR_C), 0), 1);
        assert_eq!(l.prf_query_profile_size(TID, HINI_USERPROFILE, put(&l, STR_A, b"App"),
                                            put(&l, STR_B, b"Empty"), PUL), 1);
        assert_eq!(l.guest_read::<u32>(PUL), Some(0));
        // Too long, or out of guest memory.
        assert_eq!(l.prf_write_profile_data(TID, HINI_USERPROFILE, put(&l, STR_A, b"App"),
                                            put(&l, STR_B, b"Big"), GuestPtr::narrow(STR_C),
                                            MAX_PROFILE_VALUE as u32 + 1), 0);
        assert_eq!(last_error(&l), PMERR_INVALID_PARM);
        assert_eq!(l.prf_write_profile_data(TID, HINI_USERPROFILE, put(&l, STR_A, b"App"),
                                            put(&l, STR_B, b"Big"), GuestPtr::narrow(0xFFFF_FF00), 0x200), 0);
        assert_eq!(last_error(&l), PMERR_INVALID_PARM);
        // The output buffer out of guest memory.
        l.guest_write::<u32>(PUL, 64).unwrap();
        assert_eq!(l.prf_query_profile_data(TID, HINI_PROFILE, put(&l, STR_A, b"App"),
                                            put(&l, STR_B, b"Blob"), GuestPtr::narrow(0xFFFF_FFF0), PUL), 0);
        assert_eq!(last_error(&l), PMERR_INVALID_PARM);
    }

    #[test]
    fn null_data_deletes_a_key_and_null_key_an_application() {
        let (l, _tmp) = loader();
        write_string(&l, HINI_USERPROFILE, b"App", b"K1", b"a");
        write_string(&l, HINI_USERPROFILE, b"App", b"K2", b"b");
        assert_eq!(l.prf_write_profile_string(TID, HINI_USERPROFILE, put(&l, STR_A, b"App"),
                                              put(&l, STR_B, b"K1"), 0), 1);
        assert_eq!(query_string(&l, HINI_USERPROFILE, Some(b"App"), Some(b"K1"), None, 64).0, 0);
        assert_eq!(query_string(&l, HINI_USERPROFILE, Some(b"App"), Some(b"K2"), None, 64).0, 2);
        assert_eq!(l.prf_write_profile_data(TID, HINI_USERPROFILE, put(&l, STR_A, b"App"),
                                            0, GuestPtr::narrow(0), 0), 1);
        assert_eq!(query_string(&l, HINI_USERPROFILE, None, None, None, 64), (0, vec![]));
        // Deleting what is not there succeeds.
        assert_eq!(l.prf_write_profile_data(TID, HINI_USERPROFILE, put(&l, STR_A, b"App"),
                                            0, GuestPtr::narrow(0), 0), 1);
        // A NULL application cannot be written.
        assert_eq!(l.prf_write_profile_string(TID, HINI_USERPROFILE, 0, 0, 0), 0);
        assert_eq!(last_error(&l), PMERR_INVALID_PARM);
    }

    #[test]
    fn opened_profiles() {
        let (l, tmp) = loader();
        let h = l.prf_open_profile(TID, MOCK_HAB, put(&l, STR_A, b"C:\\MYAPP.INI"));
        assert!(h >= FIRST_PROFILE_HANDLE);
        assert!(tmp.path().join("MYAPP.INI").exists(), "created when missing");
        // Opening it again (any case) gives the same handle.
        assert_eq!(l.prf_open_profile(TID, MOCK_HAB, put(&l, STR_A, b"c:\\myapp.ini")), h);
        assert_eq!(write_string(&l, h, b"App", b"Key", b"v"), 1);
        assert_eq!(query_string(&l, h, Some(b"App"), Some(b"Key"), None, 64).1, b"v\0");
        // The user profile is a different file.
        assert_eq!(query_string(&l, HINI_PROFILE, Some(b"App"), Some(b"Key"), None, 64).0, 0);
        last_error(&l);
        assert_eq!(l.prf_close_profile(TID, h), 1);
        assert_eq!(l.prf_close_profile(TID, h), 1, "opened twice");
        assert_eq!(l.prf_close_profile(TID, h), 0);
        assert_eq!(last_error(&l), PMERR_INVALID_INI_FILE_HANDLE);
        assert_eq!(write_string(&l, h, b"App", b"Key", b"v"), 0);
        assert_eq!(last_error(&l), PMERR_INVALID_INI_FILE_HANDLE);
        assert_eq!(l.prf_close_profile(TID, HINI_USERPROFILE), 0);
        assert_eq!(last_error(&l), PMERR_INVALID_INI_FILE_HANDLE);
        // Reopened, the data is still there.
        let h2 = l.prf_open_profile(TID, MOCK_HAB, put(&l, STR_A, b"C:\\MYAPP.INI"));
        assert_eq!(query_string(&l, h2, Some(b"App"), Some(b"Key"), None, 64).1, b"v\0");
    }

    #[test]
    fn opening_fails_for_system_files_corrupt_files_and_bad_paths() {
        let (l, tmp) = loader();
        assert_eq!(l.prf_open_profile(TID, MOCK_HAB, put(&l, STR_A, b"C:\\OS2\\os2.ini")), 0);
        assert_eq!(last_error(&l), PMERR_INI_FILE_IS_SYS_OR_USER);
        std::fs::write(tmp.path().join("BINARY.INI"), b"\xFF\xFF\xFF\xFF\x14\0\0\0").unwrap();
        assert_eq!(l.prf_open_profile(TID, MOCK_HAB, put(&l, STR_A, b"C:\\BINARY.INI")), 0);
        assert_eq!(last_error(&l), PMERR_INI_FILE_CORRUPT);
        assert_eq!(l.prf_open_profile(TID, MOCK_HAB, put(&l, STR_A, b"Q:\\X.INI")), 0);
        assert_eq!(last_error(&l), PMERR_OPENING_INI_FILE);
        assert_eq!(l.prf_open_profile(TID, MOCK_HAB, put(&l, STR_A, b"C:\\NODIR\\X.INI")), 0);
        assert_eq!(last_error(&l), PMERR_OPENING_INI_FILE);
        assert_eq!(l.prf_open_profile(TID, MOCK_HAB, 0), 0);
        assert_eq!(last_error(&l), PMERR_INVALID_PARM);
    }

    #[test]
    fn bad_handles_and_unterminated_strings_fail() {
        let (l, _tmp) = loader();
        assert_eq!(query_string(&l, 0x1234, Some(b"A"), Some(b"K"), Some(b"d"), 64).0, 0);
        assert_eq!(last_error(&l), PMERR_INVALID_INI_FILE_HANDLE);
        // A string running to the end of guest memory.
        let end = l.shared.guest_mem.size() as u32 - 4;
        l.guest_write_bytes(end, b"ABCD").unwrap();
        assert_eq!(l.prf_write_profile_string(TID, HINI_USERPROFILE, end, 0, 0), 0);
        assert_eq!(last_error(&l), PMERR_INVALID_PARM);
        assert_eq!(l.prf_query_profile_size(TID, HINI_USERPROFILE, 0, 0, 0), 0);
        assert_eq!(last_error(&l), PMERR_INVALID_PARM);
    }

    #[test]
    fn calls_are_dispatched_through_the_registry() {
        let (l, _tmp) = loader();
        let call = |ordinal: u32, args: &[u32]| {
            let mut a = [0u32; 10];
            a[..args.len()].copy_from_slice(args);
            let entry = crate::loader::api_registry::find(PMSHAPI_BASE + ordinal).unwrap();
            let mut vcpu = MockVcpu::new();
            match (entry.handler)(&l, &mut vcpu, TID, a) {
                ApiResult::Normal(v) => v,
                other => panic!("{other:?}"),
            }
        };
        let (app, key) = (put(&l, STR_A, b"App"), put(&l, STR_B, b"Key"));
        put(&l, STR_C, b"5");
        assert_eq!(call(116, &[HINI_USERPROFILE, app, key, STR_C]), 1);
        assert_eq!(call(114, &[HINI_PROFILE, app, key, 0]), 5);
        assert_eq!(call(115, &[HINI_PROFILE, app, key, 0, BUF, 8]), 2);
        assert_eq!(call(101, &[HINI_PROFILE, app, key, PUL]), 1);
        l.guest_write::<u32>(PUL, 8).unwrap();
        assert_eq!(call(117, &[HINI_PROFILE, app, key, BUF, PUL]), 1);
        assert_eq!(call(118, &[HINI_USERPROFILE, app, key, 0, 0]), 1);
        let h = call(102, &[MOCK_HAB, put(&l, STR_C, b"C:\\T.INI")]);
        assert_ne!(h, 0);
        assert_eq!(call(103, &[h]), 1);
        assert_eq!(l.shared.pm_errors.take(TID), 0, "no call failed");
    }

    /// Round nine follow-ups: the program list's structures at both
    /// widths, the strings after them, a WE program's pointers 8 bytes
    /// wide from offset 12 and raised.
    #[test]
    fn program_list_images_are_at_the_programs_width() {
        use super::{definition_image, titles_image, ListLayout, PD_STARTUP_DIR, PD_TITLE, PROGDETAILS_SIZE, PROGTITLE_SIZE};
        let none = |a: u64| a;
        let high = |a: u64| 0x1_0000_0000 + a;
        let (narrow, wide) = (ListLayout { we: false, raise: &none }, ListLayout { we: true, raise: &high });
        let strings: [&[u8]; 4] = [b"T", b"C:\\X.EXE", b"", b"C:\\"];
        // A buffer in the reservation area: its pointers name it there.
        let far = 0x80_0000_2000u64;
        let own = |a: u64| if a < 1 << 32 { 0x1_0000_0000 + a } else { a };
        let f = definition_image(&ListLayout { we: true, raise: &own }, far, 3, strings);
        let first = u64::from_le_bytes(f[super::FIRST_POINTER as usize..super::FIRST_POINTER as usize + 8].try_into().unwrap());
        assert_eq!(first, far + u64::from(super::PROGDETAILS_SIZE_WE), "the title, after the structure");
        let n = definition_image(&narrow, 0x1000, 3, strings);
        assert_eq!(&n[0..4], &PROGDETAILS_SIZE.to_le_bytes());
        let at = |b: &[u8], o: usize| u32::from_le_bytes(b[o..o + 4].try_into().unwrap());
        assert_eq!(at(&n, PD_TITLE as usize), 0x1000 + PROGDETAILS_SIZE);
        assert_eq!(&n[PROGDETAILS_SIZE as usize..PROGDETAILS_SIZE as usize + 2], b"T\0");
        let w = definition_image(&wide, 0x1000, 3, strings);
        assert_eq!(&w[0..4], &96u32.to_le_bytes());
        assert_eq!(at(&w, 4), 3, "progc");
        let wptr = |o: usize| u64::from_le_bytes(w[o..o + 8].try_into().unwrap());
        assert_eq!(wptr(12), 0x1_0000_0000 + 0x1000 + 96, "the title, raised");
        let dir = 12 + (PD_STARTUP_DIR as usize - 12) * 2;
        let dir_at = (wptr(dir) - 0x1_0000_0000 - 0x1000) as usize;
        assert_eq!(&w[dir_at..dir_at + 4], b"C:\\\0");
        assert_eq!(w.len(), 96 + 2 + 9 + 1 + 4);

        let programs: [(u32, u32, &[u8]); 2] = [(7, 3, b"A"), (9, 4, b"BC")];
        let n = titles_image(&narrow, 0x2000, &programs);
        assert_eq!(at(&n, PROGTITLE_SIZE as usize), 9, "the second's handle");
        assert_eq!(at(&n, 12), 0x2000 + 2 * PROGTITLE_SIZE);
        let w = titles_image(&wide, 0x2000, &programs);
        assert_eq!(at(&w, 20), 9, "20-byte records");
        let second = u64::from_le_bytes(w[32..40].try_into().unwrap());
        assert_eq!(second, 0x1_0000_0000 + 0x2000 + 40 + 2, "after the first title");
        assert_eq!(&w[42..45], b"BC\0");
    }
}
