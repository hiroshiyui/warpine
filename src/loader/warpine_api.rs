// SPDX-License-Identifier: GPL-3.0-or-later
//
//! `WARPINE.DLL`: Warpine's own extensions for programs that can be
//! recompiled (ADR-0039). Not an OS/2 module — a program must check that
//! `DosLoadModule("WARPINE")` succeeds, so it still runs on OS/2.
//!
//! The 64-bit time calls give a signed 64-bit count of seconds since
//! 1970-01-01 00:00 UTC (`LONGLONG`, little-endian) on the session clock
//! (`clock.rs`), which neither ends in 2038 (a signed 32-bit `time_t`) nor
//! in 2106 (`QSV_TIME_LOW`, Open Watcom's unsigned `time_t`). All take
//! pointers, so the `_System` (cdecl) argument list stays 32-bit:
//!
//! | Ordinal | Call | |
//! |---|---|---|
//! | 1 | `WrpTime64(PLONGLONG ptime)` | the current time |
//! | 2 | `WrpGetDateTime64(PDATETIME pdt, PLONGLONG ptime)` | the current time as a local `DATETIME` and as seconds, read once |
//! | 3 | `WrpLocalTime64(const LONGLONG *ptime, PDATETIME pdt)` | seconds → local `DATETIME` |
//! | 4 | `WrpMakeTime64(const DATETIME *pdt, PLONGLONG ptime)` | local `DATETIME` → seconds |
//! | 5 | `WrpBuiltinWindowProc(HWND, ULONG, MPARAM, MPARAM)` | the window procedure of the built-in classes (`pm_window.rs`): programs get its address from `WinSubclassWindow`, `QWP_PFNWP` or `WinQueryClassInfo`, not by name |
//!
//! Errors: `ERROR_INVALID_PARAMETER` for a null or unreadable pointer, or a
//! time whose year is outside 1–9999; `ERROR_TS_DATETIME` for a `DATETIME`
//! field out of range. `pdt->hundredths` is 0 from `WrpLocalTime64` and
//! ignored by `WrpMakeTime64`, as are the weekday and time zone.

use log::debug;
use super::MutexExt;

use super::clock::{self, LocalTime};
use super::guest_ptr::GuestPtr;
use super::constants::*;
use crate::settings::locale_names::{list_text, offered_for, Aspect, Said, MAX_SAID};

/// Warpine's version as `WRPVERSION` has it: major, minor, patch.
const VERSION: [u32; 3] = [number(env!("CARGO_PKG_VERSION_MAJOR")), number(env!("CARGO_PKG_VERSION_MINOR")), number(env!("CARGO_PKG_VERSION_PATCH"))];

/// The number `text` is; no compilation when it is none.
const fn number(text: &str) -> u32 {
    match u32::from_str_radix(text, 10) { Ok(n) => n, Err(_) => panic!("no number") }
}

/// `WRP_LANGUAGES_MAX` (`warpine.h`): the longest list `WrpQueryLanguages`
/// takes or gives, with its NUL.
const WRP_LANGUAGES_MAX: usize = 1024;

/// A program's own notifications' events with `WARPINE_DESKTOP=local`
/// (ADR-0171 addendum): the notifications watched, by the host's id, with
/// the window and value they go to; whether the thread hearing them runs.
#[derive(Default)]
struct LocalNotes {
    watched: crate::hostbus::notifier::Watched<(u32, u64)>,
    hearing: bool,
}

static LOCAL_NOTES: std::sync::LazyLock<std::sync::Mutex<LocalNotes>> = std::sync::LazyLock::new(Default::default);

impl super::Loader {
    /// Hear this process's notifications' events, once: each posted as
    /// `WM_WRPHOSTNOTE` to its window.
    fn hear_local_notes(&self) {
        let mut local = LOCAL_NOTES.lock_or_recover();
        if local.hearing { return; }
        let shared = std::sync::Arc::downgrade(&self.shared);
        let heard = crate::hostbus::notifier::listen(crate::hostbus::HostBus::session, move |ev| {
            let Some(((hwnd, user), kind, value)) = LOCAL_NOTES.lock_or_recover().watched.event(&ev) else { return };
            if let Some(shared) = shared.upgrade() {
                shared.window_mgr.lock_or_recover().post_wide_msg(hwnd, crate::hostbus::notifier::WM_WRPHOSTNOTE, user,
                                                                  crate::hostbus::notifier::host_note_mp2(kind, value).into());
            }
        });
        local.hearing = heard.is_ok();
    }
}

/// `WRPHOSTNOTE`'s size, in a 32-bit and a WE program: cb, fl, pszSummary,
/// pszBody, pszActions, hptrIcon, hwndNotify, ulUser.
const WRPHOSTNOTE_SIZES: [u32; 2] = [32, 48];

/// The longest text `WrpNotifyHost` reads, in bytes, before
/// cutting it to 255 characters.
const MAX_NOTIFICATION_BYTES: usize = 4095;

/// The years the conversions accept.
pub const WRP_MIN_YEAR: i32 = 1;
pub const WRP_MAX_YEAR: i32 = 9999;

const MS_PER_SECOND: i64 = 1000;

impl super::Loader {
    /// `WARPINE.6`, where a program starts when DLLs it imports have
    /// `_DLL_InitTerm` routines: runs them as one call chain, which returns
    /// into the program's entry point (ADR-0059).
    pub(crate) fn start_process(&self, vcpu: u32) -> super::ApiResult {
        let inits = self.shared.dll_mgr.lock_or_recover().begin_inits(vcpu, super::module_table::EXE_MODULE_KEY);
        self.init_chain(vcpu, &inits, Vec::new(), super::pm_hook::ChainThen::StartProcess)
    }

    /// `WrpStartProcess`'s `_DLL_InitTerm` calls returned: into the
    /// program, or, when one returned 0, end it with
    /// `ERROR_INIT_ROUTINE_FAILED` (OS/2 does not start such a program).
    pub(crate) fn start_inits_done(&self, chain: &super::pm_hook::CallChain) -> super::pm_hook::ChainEnd {
        if !self.finish_inits(super::module_table::EXE_MODULE_KEY, chain.inits, chain.inits_ready()) {
            log::warn!("a DLL's _DLL_InitTerm failed: the program does not start");
            let _ = self.write_handle(super::constants::STDERR_HANDLE,
                b"The initialization routine of a DLL the program uses failed; the program does not start.\r\n");
            return super::pm_hook::ChainEnd::Exit(super::constants::ERROR_INIT_ROUTINE_FAILED);
        }
        super::pm_hook::ChainEnd::Return(0)
    }

    /// A loaded module's handle (0: none) into `DosLoadModule`'s place,
    /// at the caller's width (a WE program's wherever it has it, ADR-0213
    /// stage 3b), after its initialization ran. The place was checked
    /// before the load; one the program freed meanwhile is left.
    pub(crate) fn give_module_handle(&self, phmod: super::guest_ptr::GuestPtr, hmod: u32) {
        if phmod.is_null() { return; }
        if self.write_at::<u32>(phmod, hmod).is_none() {
            log::warn!("DosLoadModule: the handle's place {phmod:?} went during the module's initialization");
        }
    }

    /// Write a `LONGLONG` at `p`.
    fn write_longlong(&self, p: u32, v: i64) -> u32 {
        match (p != 0).then(|| self.guest_write_bytes(p, &v.to_le_bytes())).flatten() {
            Some(()) => NO_ERROR,
            None => ERROR_INVALID_PARAMETER,
        }
    }

    /// `secs` as local time within the accepted years.
    fn wrp_local(secs: i64) -> Option<LocalTime> {
        clock::unix_to_local(secs).filter(|lt| (WRP_MIN_YEAR..=WRP_MAX_YEAR).contains(&lt.year))
    }

    /// `WrpRegisterUnwindTables(begin)` (WARPINE.7, ADR-0107): the
    /// `.eh_frame` records starting at `begin` (ending with a zero word)
    /// are the unwind tables of the module whose object holds `begin`.
    /// `ERROR_INVALID_ADDRESS` when no module of the process holds it.
    pub fn wrp_register_unwind_tables(&self, begin: u32) -> u32 {
        if self.shared.dll_mgr.lock_or_recover().register_unwind_tables(begin) { NO_ERROR } else { ERROR_INVALID_ADDRESS }
    }

    /// `WrpDeregisterUnwindTables(begin)` (WARPINE.8): forget them
    /// (a DLL's runtime ends; freeing the DLL forgets them too).
    pub fn wrp_deregister_unwind_tables(&self, begin: u32) -> u32 {
        if self.shared.dll_mgr.lock_or_recover().deregister_unwind_tables(begin) { NO_ERROR } else { ERROR_INVALID_ADDRESS }
    }

    /// `WrpQueryUnwindTables(pc, pBegin)` (WARPINE.9): the unwind tables
    /// of the module whose code holds `pc`, for an unwinder that reached
    /// another module's frame. `ERROR_INVALID_ADDRESS` when that module
    /// registered none (or no module holds `pc`).
    pub fn wrp_query_unwind_tables(&self, pc: u32, p_begin: u32) -> u32 {
        if p_begin == 0 { return ERROR_INVALID_PARAMETER; }
        let Some(begin) = self.shared.dll_mgr.lock_or_recover().unwind_tables_for(pc) else { return ERROR_INVALID_ADDRESS };
        if self.guest_write::<u32>(p_begin, begin).is_none() { return ERROR_INVALID_PARAMETER; }
        NO_ERROR
    }

    /// `WrpQueryRuntimeBlock(ppBlock)` (WARPINE.10, ADR-0107): the address
    /// of the calling thread's runtime block, `RUNTIME_BLOCK_SIZE` bytes
    /// that every module of the process shares on that thread (the same
    /// address on every thread, mapped to each thread's own page).
    pub fn wrp_query_runtime_block(&self, pp_block: u32) -> u32 {
        if pp_block == 0 || self.guest_write::<u32>(pp_block, RUNTIME_BLOCK).is_none() { return ERROR_INVALID_PARAMETER; }
        NO_ERROR
    }

    /// `WrpLoadIcon(PCSZ pszName, ULONG cx)` (WARPINE.11, ADR-0164): a new
    /// pointer (an icon, hot spot in the middle) of Warpine's icon library
    /// icon `pszName` — a Breeze Icons name such as `folder-documents` — at
    /// 16 pels for `cx` up to 24, else 32 (0: the system icon size). The
    /// caller frees it with `WinDestroyPointer`. NULLHANDLE, with
    /// `PMERR_RESOURCE_NOT_FOUND`, for a name the library lacks or a string
    /// that is no name (TODO(unverified): Warpine's own call).
    pub(crate) fn wrp_load_icon(&self, tid: u32, psz: u32, cx: u32) -> super::ApiResult {
        use crate::gui::icon_library::{self, MAX_ICON_NAME};
        let name = self.guest_cstr(psz, MAX_ICON_NAME).and_then(|b| String::from_utf8(b).ok());
        // With its 64-pel render, drawn in its place at a display scale.
        let Some(image) = name.and_then(|n| Some(icon_library::pointer_image(&n, icon_library::icon(&n, cx)?))) else {
            return self.pm_fail(tid, PMERR_RESOURCE_NOT_FOUND);
        };
        let h = self.shared.pointers.lock_or_recover()
            .create(crate::gui::pointer::PointerShape::Image(std::sync::Arc::new(image)), tid);
        match h {
            Some(h) => super::ApiResult::Normal(h),
            None => self.pm_fail(tid, PMERR_HEAP_OUT_OF_MEMORY),
        }
    }

    /// `WrpQueryPackage(PCSZ pszPackage, PWRPPACKAGE pPackage)`
    /// (WARPINE.65, ADR-0165 step 5, ADR-0246): a package's identity from its
    /// manifest, for the Workplace Shell (its program objects, icons and
    /// titles). `pszPackage` is a `.WAP` file on a drive; `pPackage` gets, after
    /// its size, the
    /// fixed-size, NUL-terminated strings of [`PackageInfo`]: the ID, the
    /// name in the process codepage (cut to fit), the version, the icon
    /// library name (empty for an icon file or none) and the program's path
    /// in the package (`\` between parts). `ERROR_FILE_NOT_FOUND` (or the
    /// drive's error) for a missing file, `ERROR_BAD_FORMAT` for one that is
    /// no package or has no valid manifest, `ERROR_NOT_ENOUGH_MEMORY` past
    /// [`MAX_INFO_PACKAGE`], `ERROR_INVALID_PARAMETER` for a NULL or
    /// unwritable pointer or a size too small (TODO(unverified): Warpine's
    /// own call).
    pub(crate) fn wrp_query_package(&self, psz: u32, p_package: u32) -> u32 {
        let p_package = GuestPtr::narrow(p_package);
        let Some(room) = self.sized_room(p_package, WRPPACKAGE_SIZE, WRPPACKAGE_SIZE) else { return ERROR_INVALID_PARAMETER };
        let cp = self.process_codepage();
        let data = match self.read_package(psz) {
            Ok(d) => d,
            Err(e) => return e,
        };
        let Ok(manifest) = super::vfs_package::PackageBackend::new(data).map_err(drop)
            .and_then(|b| b.manifest().map_err(drop)) else { return ERROR_BAD_FORMAT };
        // A program path the field cannot hold whole is refused, not cut:
        // the shell would run another path (code review 2026-12-06).
        if manifest.program.len() >= PackageInfo::PROGRAM { return super::vfs::Os2Error::FILENAME_EXCED_RANGE.0; }
        let info = PackageInfo::of(&manifest, cp);
        if self.fill_sized(p_package, room, &info).is_none() { return ERROR_INVALID_PARAMETER; }
        NO_ERROR
    }

    /// The whole `.WAP` file named by guest string `psz` (a drive path in
    /// the process codepage): `ERROR_INVALID_PARAMETER` for a bad pointer,
    /// the drive's error for a missing or unreadable file,
    /// `ERROR_NOT_ENOUGH_MEMORY` past [`MAX_INFO_PACKAGE`].
    pub(super) fn read_package(&self, psz: u32) -> Result<Vec<u8>, u32> {
        let name = self.guest_cstr(psz, super::pm_filedlg::CCHMAXPATH).ok_or(ERROR_INVALID_PARAMETER)?;
        let path = super::codepage::cp_decode(&name, self.process_codepage());
        crate::loader::vfs::read_whole_file_unlocked(&self.shared.drive_mgr, &path, MAX_INFO_PACKAGE).map_err(|e| e.0)
    }

    /// `WrpLoadPackageIcon(PCSZ pszPackage, ULONG cx)` (WARPINE.13,
    /// ADR-0165 addendum): a new pointer holding package `pszPackage`'s
    /// icon, as its manifest names it: an icon of Warpine's icon library
    /// (`icon`, at 16 pels for `cx` up to 24, else 32, as `WrpLoadIcon`),
    /// or an OS/2 icon file in the package (`icon-file`, the entry a
    /// pointer file gives at the display's pointer size). The caller frees
    /// it with `WinDestroyPointer`. NULLHANDLE with
    /// `PMERR_RESOURCE_NOT_FOUND` for a package that names none, an icon
    /// file that is missing or no icon, or a file that is no package
    /// (TODO(unverified): Warpine's own call).
    pub(crate) fn wrp_load_package_icon(&self, tid: u32, psz: u32, cx: u32) -> super::ApiResult {
        use crate::wap::manifest::Icon;
        let backend = self.read_package(psz).ok()
            .and_then(|d| super::vfs_package::PackageBackend::new(d).ok());
        let image = backend.as_ref().and_then(|b| match b.manifest().ok()?.icon? {
            Icon::Library(name) => {
                let icon = crate::gui::icon_library::icon(&name, cx)?;
                Some(crate::gui::icon_library::pointer_image(&name, icon))
            }
            Icon::File(path) => super::pointer_codec::decode_pointer_resource(&b.file(&path, MAX_ICON_FILE)?),
        });
        let Some(image) = image else { return self.pm_fail(tid, PMERR_RESOURCE_NOT_FOUND) };
        let h = self.shared.pointers.lock_or_recover()
            .create(crate::gui::pointer::PointerShape::Image(std::sync::Arc::new(image)), tid);
        match h {
            Some(h) => super::ApiResult::Normal(h),
            None => self.pm_fail(tid, PMERR_HEAP_OUT_OF_MEMORY),
        }
    }

    /// `WrpQueryPackageSigner(PCSZ pszPackage, PSZ pszFingerprint, ULONG
    /// cb)` (WARPINE.14, ADR-0165 and 0226 addenda): the fingerprint of the
    /// key package `pszPackage` is signed with, as `wap verify` shows it
    /// (an OpenPGP primary key's 40 digits in groups of four, or an old
    /// key's 16 when that is all there is: beside an OpenPGP signature
    /// anybody can have added one), into the `cb`-byte buffer; an empty
    /// string for an unsigned package. `ERROR_BAD_FORMAT` for a file that is no
    /// package or whose signature does not hold, `ERROR_BUFFER_OVERFLOW`
    /// for a buffer the text and its NUL do not fit, the drive's error for
    /// a missing file, `ERROR_INVALID_PARAMETER` for a NULL or unwritable
    /// pointer (TODO(unverified): Warpine's own call).
    pub(crate) fn wrp_query_package_signer(&self, psz: u32, p_out: u32, cb: u32) -> u32 {
        if p_out == 0 { return ERROR_INVALID_PARAMETER; }
        let data = match self.read_package(psz) {
            Ok(d) => d,
            Err(e) => return e,
        };
        use crate::wap::sig::{self, Status};
        let Ok(signed) = super::vfs_package::check_signatures(&data) else { return ERROR_BAD_FORMAT };
        let text = match (&signed.openpgp, &signed.old) {
            (Some(signer), _) => crate::wap::pgp::grouped(&signer.fingerprint),
            (None, Status::Signed(key)) => sig::fingerprint(key),
            (None, Status::Unsigned) => String::new(),
        };
        if text.len() + 1 > cb as usize { return ERROR_BUFFER_OVERFLOW; }
        if self.guest_write_bytes(p_out, format!("{text}\0").as_bytes()).is_none() { return ERROR_INVALID_PARAMETER; }
        NO_ERROR
    }

    /// `WrpSetSessionLocale(PCSZ pszLocale)` (WARPINE.57, ADR-0233
    /// decision 5): what System Setup saved of the locale, for the
    /// session's running programs, all in one: `COUNTRY=`, `LANG=` and
    /// `LC_...=` as in CONFIG.SYS, `;` between two ([`Said::parse`]); Warpine's
    /// settings still come before it. This program takes it at once; through
    /// the desktop server every other program does as its message arrives,
    /// and `org.warpine.Settings` signals `CountryChanged` and
    /// `LocaleChanged`. The code page is not changed: a running program's
    /// strings are in its own. `ERROR_INVALID_PARAMETER` when a part of it is
    /// unknown, and nothing changes; `ERROR_ACCESS_DENIED` in a package's
    /// process, which may not change the session's (TODO(unverified):
    /// Warpine's own call).
    pub(crate) fn wrp_set_session_locale(&self, psz: u32) -> u32 {
        match self.said_at(psz) {
            Some(said) => self.change_session_locale(said),
            None => ERROR_INVALID_PARAMETER,
        }
    }

    fn change_session_locale(&self, said: Said) -> u32 {
        if super::inherit::guest_read_only() { return ERROR_ACCESS_DENIED; }
        let text = said.to_string();
        self.shared.set_session_locale(said);
        if let Some(tx) = &self.shared.window_mgr.lock_or_recover().gui_tx {
            let _ = tx.send(crate::gui::GUIMessage::Locale(text));
        }
        NO_ERROR
    }

    /// What the locale text at `psz` says.
    fn said_at(&self, psz: u32) -> Option<Said> {
        let text = self.guest_cstr(psz, MAX_SAID)?;
        Said::parse(std::str::from_utf8(&text).ok()?)
    }

    /// `WrpQueryLocale(ULONG ulCategory, PSZ pszName, ULONG cb)`
    /// (WARPINE.58, ADR-0233 decision 5): the locale (`zh_TW`) that decides
    /// `WRP_LC_*` category `ulCategory` now; `LANG` and `LC_...` in the
    /// program's environment say what did when it started.
    /// `ERROR_INVALID_PARAMETER` for another category or a bad pointer,
    /// `ERROR_BUFFER_OVERFLOW` for a buffer too small (TODO(unverified):
    /// Warpine's own call).
    pub(crate) fn wrp_query_locale(&self, category: u32, p_name: u32, cb: u32) -> u32 {
        let Some(&aspect) = Aspect::ALL.get(category as usize) else { return ERROR_INVALID_PARAMETER };
        if p_name == 0 { return ERROR_INVALID_PARAMETER; }
        let name = format!("{}\0", self.shared.locale().name(aspect));
        if name.len() > cb as usize { return ERROR_BUFFER_OVERFLOW; }
        if self.guest_write_bytes(p_name, name.as_bytes()).is_none() { return ERROR_INVALID_PARAMETER; }
        NO_ERROR
    }

    /// `WrpQueryLocaleInfo(PCSZ pszLocale, ULONG ulCodePage, PCOUNTRYINFO
    /// pInfo, ULONG cb)` (WARPINE.59): what `DosQueryCtryInfo` would give
    /// once `WrpSetSessionLocale(pszLocale)` were called (NULL: gives now),
    /// the currency in code page `ulCodePage` (0: the process's); nothing
    /// changes. System Setup shows it before the user saves.
    /// `ERROR_INVALID_PARAMETER` for a text `WrpSetSessionLocale` refuses,
    /// a bad pointer or a `cb` that is not the structure's size,
    /// `ERROR_INVALID_CODE_PAGE` for a code page Warpine lacks
    /// (TODO(unverified): Warpine's own call).
    pub(crate) fn wrp_query_locale_info(&self, psz: u32, cp: u32, p_info: u32, cb: u32) -> u32 {
        if p_info == 0 || cb as usize != super::locale::COUNTRYINFO_SIZE { return ERROR_INVALID_PARAMETER; }
        let cp = if cp == 0 { self.shared.active_codepage.load(std::sync::atomic::Ordering::Relaxed) } else { cp };
        if !super::stubs::is_supported_codepage(cp) { return ERROR_INVALID_CODE_PAGE; }
        let mut locale = self.shared.locale();
        if psz != 0 {
            let Some(said) = self.said_at(psz) else { return ERROR_INVALID_PARAMETER };
            locale = locale.with_session(said);
        }
        if self.guest_write_bytes(p_info, &locale.country_info(cp)).is_none() { return ERROR_INVALID_PARAMETER; }
        NO_ERROR
    }

    /// `WrpQueryLanguages(PCSZ pszOffered, PSZ pszLanguages, ULONG cb)`
    /// (WARPINE.60, ADR-0236 decision 6): the program's languages, best
    /// first, `:` between two; with `pszOffered` those of that list the
    /// user reads, as it writes them. `ERROR_INVALID_PARAMETER` for a bad
    /// pointer or a longer list, `ERROR_BUFFER_OVERFLOW` for a buffer too
    /// small (TODO(unverified): Warpine's own call).
    pub(crate) fn wrp_query_languages(&self, psz: u32, p_buf: u32, cb: u32) -> u32 {
        if p_buf == 0 { return ERROR_INVALID_PARAMETER; }
        let locale = self.shared.locale();
        let mut text = if psz == 0 { list_text(locale.program_languages()) } else {
            let offered = self.guest_cstr(psz, WRP_LANGUAGES_MAX - 1).and_then(|t| String::from_utf8(t).ok());
            let Some(offered) = offered else { return ERROR_INVALID_PARAMETER };
            offered_for(locale.program_languages(), &offered).join(":")
        };
        text.push('\0');
        if text.len() > cb as usize { return ERROR_BUFFER_OVERFLOW; }
        if self.guest_write_bytes(p_buf, text.as_bytes()).is_none() { return ERROR_INVALID_PARAMETER; }
        NO_ERROR
    }

    /// `WrpQueryVersion(PWRPVERSION pver)` (WARPINE.61, ADR-0245 decision 8):
    /// Warpine's version, as much of it as the caller's `cb` has room for;
    /// `cb` then counts what is filled. `ERROR_INVALID_PARAMETER` for a bad
    /// pointer, or a `cb` without room for `ulMajor` (TODO(unverified):
    /// Warpine's own call).
    pub(crate) fn wrp_query_version(&self, p: u32) -> u32 {
        const FIRST: u32 = 2 * size_of::<u32>() as u32;
        const ALL: u32 = ((1 + VERSION.len()) * size_of::<u32>()) as u32;
        let p = GuestPtr::narrow(p);
        let members: Vec<u8> = VERSION.iter().flat_map(|v| v.to_le_bytes()).collect();
        let filled = self.sized_room(p, FIRST, ALL).and_then(|room| self.fill_sized(p, room, &members[..room as usize - size_of::<u32>()]));
        if filled.is_some() { NO_ERROR } else { ERROR_INVALID_PARAMETER }
    }

    /// `WrpApplyInputMethods(VOID)` (WARPINE.54, ADR-0215 stage 5): System
    /// Setup has saved the user's input methods in the user profile; the
    /// session uses them from now on, the first at once. A package's process
    /// may not (`ERROR_ACCESS_DENIED`); `ERROR_NOT_SUPPORTED` without a
    /// desktop server, or when `input.engine` names one that is none
    /// (TODO(unverified): Warpine's own call).
    pub(crate) fn wrp_apply_input_methods(&self) -> u32 { self.input_methods(String::new()) }

    /// `WrpClearEngineData(PCSZ pszPackageID)` (WARPINE.55, ADR-0227): what
    /// input method engine `pszPackageID` learned is deleted, whether the
    /// package is still installed or not; one that is running starts again
    /// with nothing. `ERROR_INVALID_PARAMETER` for what is no package ID, the
    /// rest as [`Self::wrp_apply_input_methods`], and `ERROR_NOT_SUPPORTED`
    /// when it could not be deleted too (TODO(unverified): Warpine's own call).
    pub(crate) fn wrp_clear_engine_data(&self, psz: u32) -> u32 {
        let id = self.guest_cstr(psz, crate::input::proto::MAX_ID).and_then(|b| String::from_utf8(b).ok())
            .filter(|id| crate::wap::manifest::check_id(id).is_ok());
        match id {
            Some(id) => self.input_methods(id),
            None => ERROR_INVALID_PARAMETER,
        }
    }

    fn input_methods(&self, clear: String) -> u32 {
        if super::inherit::guest_read_only() { return ERROR_ACCESS_DENIED; }
        let Some(link) = self.shared.desktop_link.get() else { return ERROR_NOT_SUPPORTED };
        link.input_methods(clear).unwrap_or(ERROR_NOT_SUPPORTED)
    }

    /// `WrpQueryEngineLanguages(PCSZ pszPackage, PSZ pszLanguages, ULONG cb)`
    /// (WARPINE.56, ADR-0215 stage 5): the languages the input method engine
    /// in package file `pszPackage` types, as its manifest names them, `, `
    /// between two; an empty string when it names none. `ERROR_NOT_SUPPORTED`
    /// for a package that is no engine, `ERROR_BUFFER_OVERFLOW` for a buffer
    /// too small, the rest as `WrpQueryPackage` (TODO(unverified):
    /// Warpine's own call).
    pub(crate) fn wrp_query_engine_languages(&self, psz: u32, p_buf: u32, cb: u32) -> u32 {
        if p_buf == 0 { return ERROR_INVALID_PARAMETER; }
        let data = match self.read_package(psz) {
            Ok(d) => d,
            Err(e) => return e,
        };
        let Ok((manifest, _)) = super::vfs_package::inspect(data) else { return ERROR_BAD_FORMAT };
        let Some(engine) = manifest.engine else { return ERROR_NOT_SUPPORTED };
        let mut text = engine.languages.join(", ").into_bytes();
        text.push(0);
        if text.len() > cb as usize { return ERROR_BUFFER_OVERFLOW; }
        if self.guest_write_bytes(p_buf, &text).is_none() { return ERROR_INVALID_PARAMETER; }
        NO_ERROR
    }

    /// `WrpNotifyHost(PWRPHOSTNOTE pNote)` (WARPINE.64, ADR-0171, ADR-0246):
    /// show a notification on the host's desktop, from "Warpine", for 8 s:
    /// its summary and body (NULL: none) in the process codepage, each cut
    /// at 255 characters; an icon of this process (`WrpLoadIcon`,
    /// `WrpLoadPackageIcon`, `WinLoadPointer`: one made from an image, at
    /// most 128 pels a side) or NULLHANDLE; and buttons, a list of key and
    /// label pairs, each NUL-terminated, ended by an empty string
    /// (`"ok\0Open\0later\0Later\0\0"`), at most 4 pairs of at most 64 bytes
    /// each, or NULL. Through the desktop server, or from this process with
    /// `WARPINE_DESKTOP=local`.
    ///
    /// When `hwndNotify` is a window of this process, `WM_WRPHOSTNOTE` is
    /// posted to it with `mp1` = `ulUser` and `mp2` = MPFROM2SHORT(kind,
    /// value): `WRPNOTE_ACTION` with the chosen action's number (1 on),
    /// `WRPNOTE_CLOSED` with the reason (1 expired, 2 dismissed, 3 closed, 4
    /// undefined); events are heard for the 64 latest such notifications.
    ///
    /// `ERROR_ACCESS_DENIED` in a package's process (packages notify through
    /// `org.warpine.Notifications`, which names them);
    /// `ERROR_INVALID_PARAMETER` for a record that is none, a flag, a NULL,
    /// empty or unreadable summary, any other handle than such an icon's or
    /// window's, actions without a window or past their bounds; `ERROR_BUSY`
    /// past the session's 20 in 10 s; `ERROR_NOT_SUPPORTED` when the host has
    /// no notification service, it failed, or the program has no desktop: the
    /// caller may show it its own way. With `WARPINE_NOTIFICATIONS=desktop`
    /// the host is not asked (`ERROR_NOT_SUPPORTED`); with `host` a failure
    /// there is `ERROR_GEN_FAILURE`, shown nowhere (ADR-0171 step 3;
    /// TODO(unverified): Warpine's own call).
    pub(crate) fn wrp_notify_host(&self, p_note: GuestPtr) -> u32 {
        self.notify_host_as(super::inherit::guest_read_only(), p_note)
    }

    /// The same, for a package's program (`is_package`) or another one.
    fn notify_host_as(&self, is_package: bool, p_note: GuestPtr) -> u32 {
        use crate::hostbus::notifier;
        if is_package { return ERROR_ACCESS_DENIED; }
        let Some(mut r) = self.sized_record(p_note, WRPHOSTNOTE_SIZES) else { return ERROR_INVALID_PARAMETER };
        let (flags, summary, body, actions) = (r.long(), r.pointer(), r.pointer(), r.pointer());
        let (hptr, hwnd, user) = (r.long(), r.long(), r.word());
        if flags != 0 { return ERROR_INVALID_PARAMETER; }
        let cp = self.process_codepage();
        let text = |p: GuestPtr| self.cstr_at(p, MAX_NOTIFICATION_BYTES)
            .map(|b| notifier::fit(&super::codepage::cp_decode(&b, cp)));
        let Some(summary) = text(summary).filter(|s| !s.is_empty()) else { return ERROR_INVALID_PARAMETER };
        let Some(body) = (if body.is_null() { Some(String::new()) } else { text(body) }) else { return ERROR_INVALID_PARAMETER };
        let Some(actions) = (if actions.is_null() { Some(Vec::new()) } else { self.notification_actions(actions) }) else {
            return ERROR_INVALID_PARAMETER;
        };
        let image = match self.notification_image(hptr) {
            Ok(i) => i,
            Err(rc) => return rc,
        };
        if hwnd != 0 && self.shared.window_mgr.lock_or_recover().get_window(hwnd).is_none() { return ERROR_INVALID_PARAMETER; }
        if !actions.is_empty() && hwnd == 0 { return ERROR_INVALID_PARAMETER; }
        self.show_host_notification(summary, body, image, actions, (hwnd, user))
    }

    /// An icon handle's image for a notification: `None` for NULLHANDLE,
    /// `ERROR_INVALID_PARAMETER` for a handle that is no icon made from an
    /// image of at most 128 pels a side.
    fn notification_image(&self, hptr: u32) -> Result<Option<crate::hostbus::Image>, u32> {
        if hptr == 0 { return Ok(None); }
        let shape = self.shared.pointers.lock_or_recover().shape(hptr);
        match shape {
            Some(crate::gui::pointer::PointerShape::Image(img)) =>
                crate::hostbus::Image::new(img.width, img.height, img.rgba.clone()).map(Some).ok_or(ERROR_INVALID_PARAMETER),
            _ => Err(ERROR_INVALID_PARAMETER),
        }
    }

    /// The (key, label) pairs of a notification's action list at `psz`, in
    /// the process codepage; `None` past its bounds, for an odd count, an
    /// empty key or an unreadable list.
    fn notification_actions(&self, psz: GuestPtr) -> Option<Vec<(String, String)>> {
        use crate::hostbus::notifier::{MAX_ACTIONS, MAX_ACTION_TEXT};
        let cp = self.process_codepage();
        let mut texts = Vec::new();
        let mut at = psz;
        loop {
            let b = self.cstr_at(at, MAX_ACTION_TEXT + 1)?;
            if b.is_empty() { break; }
            if b.len() > MAX_ACTION_TEXT || texts.len() >= MAX_ACTIONS * 2 { return None; }
            at = at.checked_add(b.len() as u64 + 1)?;
            texts.push(super::codepage::cp_decode(&b, cp));
        }
        if texts.len() % 2 != 0 { return None; }
        let pairs: Vec<(String, String)> = texts.chunks(2).map(|p| (p[0].clone(), p[1].clone())).collect();
        if pairs.iter().any(|(k, _)| k.is_empty()) { return None; }
        Some(pairs)
    }

    /// Show a notification on the host's desktop, its events to window
    /// `to.0` (0: none) with the program's `to.1`.
    fn show_host_notification(&self, summary: String, body: String, image: Option<crate::hostbus::Image>,
                              actions: Vec<(String, String)>, to: (u32, u64)) -> u32 {
        use crate::hostbus::notifier;
        let (hwnd, user) = to;
        let target = notifier::Target::from_env();
        if target == notifier::Target::Desktop { return ERROR_NOT_SUPPORTED; }
        let rc = if let Some(link) = self.shared.desktop_link.get() {
            let image = image.map(|i| crate::desktop::proto::NoteImage { width: i.width, height: i.height, rgba: i.rgba });
            let note = crate::desktop::proto::WinCall::HostNotify { summary, body, image, actions, hwnd, user };
            link.host_notify(note).unwrap_or(ERROR_NOT_SUPPORTED)
        } else if crate::desktop::client::server_wanted() {
            ERROR_NOT_SUPPORTED
        } else {
            if hwnd != 0 { self.hear_local_notes(); }
            let keys = actions.iter().map(|(k, _)| k.clone()).collect();
            let (rc, id) = notifier::show_here(&summary, &body, image.as_ref(), &actions);
            if let Some(id) = id.filter(|_| hwnd != 0) {
                // Events the server reported before its id was known here.
                let early = LOCAL_NOTES.lock_or_recover().watched.watch(id, (hwnd, user), keys);
                let wm = self.shared.window_mgr.lock_or_recover();
                for ((hwnd, user), kind, value) in early {
                    wm.post_wide_msg(hwnd, notifier::WM_WRPHOSTNOTE, user, notifier::host_note_mp2(kind, value).into());
                }
            }
            rc
        };
        target.answer(rc)
    }

    /// `WrpTime64` (WARPINE.1).
    pub fn wrp_time64(&self, p_time: u32) -> u32 {
        debug!("  WrpTime64");
        self.write_longlong(p_time, self.shared.clock.now_secs())
    }

    /// `WrpGetDateTime64` (WARPINE.2): both forms of one reading.
    pub fn wrp_get_date_time64(&self, p_dt: u32, p_time: u32) -> u32 {
        debug!("  WrpGetDateTime64");
        if p_dt == 0 || p_time == 0 {
            return ERROR_INVALID_PARAMETER;
        }
        let ms = self.shared.clock.now_ms();
        let secs = ms.div_euclid(MS_PER_SECOND);
        let Some(lt) = Self::wrp_local(secs) else { return ERROR_INVALID_PARAMETER };
        let rc = self.write_datetime(p_dt, &lt, (ms.rem_euclid(MS_PER_SECOND) / 10) as u8);
        if rc != NO_ERROR {
            return rc;
        }
        self.write_longlong(p_time, secs)
    }

    /// `WrpLocalTime64` (WARPINE.3).
    pub fn wrp_local_time64(&self, p_time: u32, p_dt: u32) -> u32 {
        let Some(b) = (p_time != 0).then(|| self.guest_read_bytes(p_time, 8)).flatten() else {
            return ERROR_INVALID_PARAMETER;
        };
        let secs = i64::from_le_bytes(b.try_into().expect("8 bytes"));
        debug!("  WrpLocalTime64({secs})");
        if p_dt == 0 {
            return ERROR_INVALID_PARAMETER;
        }
        match Self::wrp_local(secs) {
            Some(lt) => self.write_datetime(p_dt, &lt, 0),
            None => ERROR_INVALID_PARAMETER,
        }
    }

    /// `WrpMakeTime64` (WARPINE.4).
    pub fn wrp_make_time64(&self, p_dt: u32, p_time: u32) -> u32 {
        let Some((lt, _)) = (p_dt != 0).then(|| self.read_datetime(p_dt)).flatten() else {
            return ERROR_INVALID_PARAMETER;
        };
        debug!("  WrpMakeTime64({lt:?})");
        if !(WRP_MIN_YEAR..=WRP_MAX_YEAR).contains(&lt.year) {
            return ERROR_INVALID_PARAMETER;
        }
        match clock::local_to_unix(&lt) {
            Some(secs) => self.write_longlong(p_time, secs),
            None => ERROR_TS_DATETIME,
        }
    }
}

/// The largest package `WrpQueryPackage` reads (Warpine's own bound,
/// unverified): a package is read whole to reach its manifest.
pub const MAX_INFO_PACKAGE: usize = 256 * 1024 * 1024;

/// The largest icon file `WrpLoadPackageIcon` reads from a package
/// (Warpine's own bound, unverified): far above any OS/2 icon file.
pub const MAX_ICON_FILE: u64 = 1024 * 1024;

/// `WRPPACKAGE` (`os2/warpine.h`): `cb`, [`PackageInfo`]'s strings, and what
/// fills the last word.
const WRPPACKAGE_SIZE: u32 = (size_of::<u32>() + PackageInfo::SIZE).next_multiple_of(size_of::<u32>()) as u32;

/// A `WRPPACKAGE`'s members after its size: NUL-terminated strings of these
/// sizes, one after another.
pub struct PackageInfo;

impl PackageInfo {
    pub const ID: usize = 65;
    pub const NAME: usize = 256;
    pub const VERSION: usize = 32;
    pub const ICON: usize = 256;
    pub const PROGRAM: usize = 260;
    pub const ASSOC_TYPE: usize = 256;
    pub const ASSOC_FILTER: usize = 256;
    pub const SIZE: usize = Self::ID + Self::NAME + Self::VERSION + Self::ICON + Self::PROGRAM
        + Self::ASSOC_TYPE + Self::ASSOC_FILTER;

    /// `items` joined by commas for a `WPProgram`'s `ASSOCTYPE` /
    /// `ASSOCFILTER` (ADR-0165 addendum, unverified): one holding a comma
    /// or a semicolon (the setup string's separators) left out, and only
    /// as many whole ones as fit in `size - 1` bytes.
    fn assoc_list(items: impl Iterator<Item = Vec<u8>>, size: usize) -> Vec<u8> {
        let mut out = Vec::new();
        for item in items.filter(|i| !i.is_empty() && !i.contains(&b',') && !i.contains(&b';')) {
            let extra = item.len() + usize::from(!out.is_empty());
            if out.len() + extra > size - 1 { break; }
            if !out.is_empty() { out.push(b','); }
            out.extend_from_slice(&item);
        }
        out
    }

    /// The structure's bytes for `manifest`, the name in codepage `cp`;
    /// each string cut to its field, its NUL kept.
    pub fn of(manifest: &crate::wap::manifest::Manifest, cp: u32) -> Vec<u8> {
        use crate::wap::manifest::Icon;
        let icon = match &manifest.icon { Some(Icon::Library(name)) => name.as_str(), _ => "" };
        let types = Self::assoc_list(manifest.types.iter().map(|t| super::codepage::cp_encode(t, cp)), Self::ASSOC_TYPE);
        let filters = Self::assoc_list(manifest.extensions.iter().map(|e| format!("*.{e}").into_bytes()), Self::ASSOC_FILTER);
        let fields: [(Vec<u8>, usize); 7] = [
            (manifest.id.as_bytes().to_vec(), Self::ID),
            (super::codepage::cp_encode(&manifest.name, cp), Self::NAME),
            (manifest.version.as_bytes().to_vec(), Self::VERSION),
            (icon.as_bytes().to_vec(), Self::ICON),
            // An input method engine's (ADR-0215) is none to start.
            (if manifest.engine.is_some() { Vec::new() } else { manifest.program.replace('/', "\\").into_bytes() }, Self::PROGRAM),
            (types, Self::ASSOC_TYPE),
            (filters, Self::ASSOC_FILTER),
        ];
        let mut out = Vec::with_capacity(Self::SIZE);
        for (bytes, size) in fields {
            let n = bytes.len().min(size - 1);
            out.extend_from_slice(&bytes[..n]);
            out.resize(out.len() + size - n, 0);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use crate::loader::managers::LoadedDll;

    const OUT: u32 = 0x0010_0000;

    /// A loader whose program has objects at 64 KB and 128 KB, and a DLL
    /// (handle 0x1001) with one at 0x0200_0000.
    fn with_modules() -> Loader {
        let l = Loader::new_mock();
        let mut d = l.shared.dll_mgr.lock_or_recover();
        d.exe_objects = vec![(0x1_0000, 0x1000), (0x2_0000, 0x1000)];
        d.register(LoadedDll { imports: Vec::new(), name: "X".into(), handle: 0x1001, object_bases: vec![0x0200_0000],
                               object_sizes: vec![0x2000], exports_by_ordinal: Default::default(),
                               exports_by_name: Default::default(), ref_count: 1, initterm_addr: None, is_builtin: false });
        drop(d);
        l
    }

    /// A notification is what its record says: a size too short, a flag,
    /// no summary, a handle that is no icon, a window that is none and
    /// buttons nobody hears of are refused. One that is right gets as far
    /// as the desktop, which the mock has none of; so does a later
    /// Warpine's record that uses nothing of what was added.
    #[test]
    fn a_packages_program_notifies_no_host() {
        let l = Loader::new_mock();
        assert_eq!(l.notify_host_as(true, GuestPtr::narrow(0)), ERROR_ACCESS_DENIED);
        assert_eq!(l.notify_host_as(false, GuestPtr::narrow(0)), ERROR_INVALID_PARAMETER);
    }

    #[test]
    fn a_notification_is_taken_from_its_record() {
        const NOTE: u32 = OUT;
        const TEXT: u32 = OUT + 0x100;
        const BUTTONS: u32 = OUT + 0x200;
        let l = Loader::new_mock();
        l.guest_write_bytes(TEXT, b"Summary\0").unwrap();
        l.guest_write_bytes(BUTTONS, b"ok\0Open\0\0").unwrap();
        // cb, fl, summary, body, actions, icon, window, the program's own.
        let right = [32, 0, TEXT, 0, 0, 0, 0, 7, 0];
        let notify = |changes: &[(usize, u32)]| {
            let mut note = right;
            for &(k, v) in changes { note[k] = v; }
            for (k, w) in note.iter().enumerate() { l.guest_write::<u32>(NOTE + k as u32 * 4, *w).unwrap(); }
            l.wrp_notify_host(GuestPtr::narrow(NOTE))
        };
        for changes in [&[(0, 28)][..], &[(0, 36), (8, 1)], &[(1, 1)], &[(2, 0)], &[(2, TEXT + 7)], &[(3, 0xF000_0000)],
                        &[(4, BUTTONS)], &[(5, 0x1234)], &[(6, 0x8000_0123)]] {
            assert_eq!(notify(changes), ERROR_INVALID_PARAMETER, "{changes:?}");
        }
        assert_eq!(l.wrp_notify_host(GuestPtr::narrow(0)), ERROR_INVALID_PARAMETER);
        // Not on the desktop of whoever runs the tests.
        if crate::desktop::client::server_wanted() {
            assert_eq!(notify(&[]), ERROR_NOT_SUPPORTED);
            assert_eq!(notify(&[(0, 36)]), ERROR_NOT_SUPPORTED, "longer, the rest 0");
        }
    }

    /// The mock's user reads American English alone.
    #[test]
    fn a_program_s_languages_are_told() {
        let l = Loader::new_mock();
        let text = || l.guest_cstr(OUT, WRP_LANGUAGES_MAX).map(|t| String::from_utf8(t).unwrap());
        assert_eq!((l.wrp_query_languages(0, OUT, 6), text().as_deref()), (NO_ERROR, Some("en_US")));
        assert_eq!(l.wrp_query_languages(0, OUT, 5), ERROR_BUFFER_OVERFLOW);
        const LIST: u32 = OUT + 0x1000;
        let offer = |t: &str| l.guest_write_bytes(LIST, &[t.as_bytes(), &[0]].concat()).unwrap();
        offer("de:en:ja");
        assert_eq!((l.wrp_query_languages(LIST, OUT, 3), text().as_deref()), (NO_ERROR, Some("en")));
        offer("de");
        assert_eq!((l.wrp_query_languages(LIST, OUT, 1), text().as_deref()), (NO_ERROR, Some("")));
        offer(&"en:".repeat(400));
        assert_eq!(l.wrp_query_languages(LIST, OUT, 64), ERROR_INVALID_PARAMETER, "a list without an end");
        assert_eq!((l.wrp_query_languages(0, 0, 64), l.wrp_query_languages(0xFFFF_0000, OUT, 64)), (ERROR_INVALID_PARAMETER, ERROR_INVALID_PARAMETER));
    }

    #[test]
    fn the_version_is_told_as_far_as_the_caller_knows_it() {
        assert_eq!(VERSION.map(|v| v.to_string()).join("."), env!("CARGO_PKG_VERSION"));
        let l = Loader::new_mock();
        const FULL: u32 = 16;
        for (cb, filled) in [(FULL, FULL), (8, 8), (12, 12), (15, 12), (64, FULL), (u32::MAX, FULL)] {
            l.guest_write_bytes(OUT, &[0xEE; 20]).unwrap();
            l.guest_write::<u32>(OUT, cb).unwrap();
            assert_eq!(l.wrp_query_version(OUT), NO_ERROR, "{cb}");
            assert_eq!(l.guest_read::<u32>(OUT), Some(filled), "{cb}");
            for (i, v) in (1..).zip(VERSION) {
                assert_eq!(l.guest_read::<u32>(OUT + 4 * i), Some(if 4 * i < filled { v } else { 0xEEEE_EEEE }), "{cb}: field {i}");
            }
            assert_eq!(l.guest_read::<u32>(OUT + FULL), Some(0xEEEE_EEEE), "{cb}: nothing past what is known");
        }
        for cb in [0, 4, 7] {
            l.guest_write::<u32>(OUT, cb).unwrap();
            assert_eq!(l.wrp_query_version(OUT), ERROR_INVALID_PARAMETER, "{cb}");
        }
        assert_eq!((l.wrp_query_version(0), l.wrp_query_version(0xFFFF_0000)), (ERROR_INVALID_PARAMETER, ERROR_INVALID_PARAMETER));
    }

    #[test]
    fn unwind_tables_are_found_by_an_address_in_their_module() {
        let l = with_modules();
        assert_eq!(l.wrp_register_unwind_tables(0x2_0100), NO_ERROR, "the program's tables, in its data object");
        assert_eq!(l.wrp_register_unwind_tables(0x0200_0800), NO_ERROR, "the DLL's");
        assert_eq!(l.wrp_register_unwind_tables(0x0300_0000), ERROR_INVALID_ADDRESS, "in no module");
        assert_eq!(l.wrp_query_unwind_tables(0x1_0010, OUT), NO_ERROR, "code of the program");
        assert_eq!(l.guest_read::<u32>(OUT), Some(0x2_0100));
        assert_eq!(l.wrp_query_unwind_tables(0x0200_0010, OUT), NO_ERROR, "code of the DLL");
        assert_eq!(l.guest_read::<u32>(OUT), Some(0x0200_0800));
        assert_eq!(l.wrp_query_unwind_tables(0x0400_0000, OUT), ERROR_INVALID_ADDRESS);
        assert_eq!(l.wrp_query_unwind_tables(0x1_0010, 0), ERROR_INVALID_PARAMETER);
        assert_eq!(l.wrp_deregister_unwind_tables(0x0200_0800), NO_ERROR);
        assert_eq!(l.wrp_deregister_unwind_tables(0x0200_0800), ERROR_INVALID_ADDRESS, "already gone");
        assert_eq!(l.wrp_query_unwind_tables(0x0200_0010, OUT), ERROR_INVALID_ADDRESS);
    }

    #[test]
    fn freeing_a_dll_forgets_its_unwind_tables() {
        let l = with_modules();
        assert_eq!(l.wrp_register_unwind_tables(0x0200_0800), NO_ERROR);
        assert!(l.shared.dll_mgr.lock_or_recover().release(0x1001).len() == 1);
        assert_eq!(l.wrp_query_unwind_tables(0x0200_0010, OUT), ERROR_INVALID_ADDRESS);
    }

    #[test]
    fn the_runtime_block_lies_in_the_thread_local_page_past_its_words() {
        let l = Loader::new_mock();
        assert_eq!(l.wrp_query_runtime_block(OUT), NO_ERROR);
        assert_eq!(l.guest_read::<u32>(OUT), Some(RUNTIME_BLOCK));
        assert_eq!(l.wrp_query_runtime_block(0), ERROR_INVALID_PARAMETER);
    }

    /// At process start (WrpStartProcess): into the program when every
    /// _DLL_InitTerm said TRUE, else the process ends with
    /// ERROR_INIT_ROUTINE_FAILED through DosExit (ADR-0063).
    #[test]
    fn a_failed_startup_routine_ends_the_program() {
        use super::super::pm_hook::{CallStep, ChainEnd};
        use super::super::ApiResult;
        for (result, end) in [(1, ChainEnd::Return(0)), (0, ChainEnd::Exit(ERROR_INIT_ROUTINE_FAILED))] {
            let l = with_modules();
            l.shared.dll_mgr.lock_or_recover().add_pending_init(0x1001, 0x5000);
            let ApiResult::CallChain(mut c) = l.start_process(0) else { panic!() };
            assert_eq!(c.steps.pop_front(), Some(CallStep::hook(0x5000, vec![0x1001, 0], false)));
            assert!(!l.shared.dll_mgr.lock_or_recover().has_pending_init());
            c.returned(result, false);
            assert_eq!(l.finish_chain(&c), end);
        }
    }

    use super::*;
    use crate::loader::Loader;

    use crate::loader::mutex_ext::MutexExt;

    /// 2200-01-01 00:00 UTC.
    const Y2200: i64 = 7_258_118_400;

    /// A mock loader and guest buffers for a `DATETIME` and a `LONGLONG`.
    fn setup() -> (Loader, u32, u32) {
        let l = Loader::new_mock();
        let buf = l.shared.mem_mgr.lock_or_recover().alloc(64).unwrap();
        (l, buf, buf + 32)
    }

    fn longlong(l: &Loader, p: u32) -> i64 {
        i64::from_le_bytes(l.guest_read_bytes(p, 8).unwrap().try_into().unwrap())
    }

    fn year(l: &Loader, p_dt: u32) -> u16 {
        l.guest_read::<u16>(p_dt.wrapping_add(6)).unwrap()
    }

    #[test]
    fn time64_follows_the_session_clock_past_2106() {
        let (l, p_dt, p_time) = setup();
        l.shared.clock.set_now_ms(Y2200 * MS_PER_SECOND);
        assert_eq!(l.wrp_time64(p_time), NO_ERROR);
        assert!((longlong(&l, p_time) - Y2200).abs() < 5);
        assert_eq!(l.wrp_get_date_time64(p_dt, p_time), NO_ERROR);
        assert!((longlong(&l, p_time) - Y2200).abs() < 5);
        assert!((2199..=2200).contains(&year(&l, p_dt)), "year {}", year(&l, p_dt));
        assert_eq!(l.wrp_time64(0), ERROR_INVALID_PARAMETER);
        assert_eq!(l.wrp_get_date_time64(0, p_time), ERROR_INVALID_PARAMETER);
    }

    #[test]
    fn local_and_make_time64_round_trip() {
        let (l, p_dt, p_time) = setup();
        for secs in [-86_400, 0, (1 << 31), (1 << 32), Y2200] {
            l.guest_write_bytes(p_time, &secs.to_le_bytes()).unwrap();
            assert_eq!(l.wrp_local_time64(p_time, p_dt), NO_ERROR);
            l.guest_write_bytes(p_time, &[0; 8]).unwrap();
            assert_eq!(l.wrp_make_time64(p_dt, p_time), NO_ERROR);
            assert_eq!(longlong(&l, p_time), secs);
        }
    }

    #[test]
    fn conversions_reject_bad_input() {
        let (l, p_dt, p_time) = setup();
        // Far beyond year 9999.
        l.guest_write_bytes(p_time, &(Y2200 * 1000).to_le_bytes()).unwrap();
        assert_eq!(l.wrp_local_time64(p_time, p_dt), ERROR_INVALID_PARAMETER);
        assert_eq!(l.wrp_local_time64(0, p_dt), ERROR_INVALID_PARAMETER);
        // 2039-02-29 does not exist.
        let lt = LocalTime::new(2039, 2, 29, 0, 0, 0);
        assert_eq!(l.write_datetime(p_dt, &lt, 0), NO_ERROR);
        assert_eq!(l.wrp_make_time64(p_dt, p_time), ERROR_TS_DATETIME);
        assert_eq!(l.wrp_make_time64(0, p_time), ERROR_INVALID_PARAMETER);
        let lt = LocalTime::new(2039, 3, 1, 0, 0, 0);
        assert_eq!(l.write_datetime(p_dt, &lt, 0), NO_ERROR);
        assert_eq!(l.wrp_make_time64(p_dt, 0), ERROR_INVALID_PARAMETER);
    }

    /// WrpLoadIcon (ADR-0164): an icon of the library by name, as a new
    /// pointer of its size; NULLHANDLE and PMERR_RESOURCE_NOT_FOUND for a
    /// name it lacks, a name too long and a string not in guest memory.
    #[test]
    fn wrp_load_icon_gives_library_icons_by_name() {
        use crate::gui::pointer::PointerShape;
        use crate::loader::ApiResult;
        let l = Loader::new_mock();
        let (name, tid) = (0x3000, 1);
        let load = |s: &str, cx: u32| {
            l.guest_write_bytes(name, format!("{s}\0").as_bytes()).unwrap();
            match l.wrp_load_icon(tid, name, cx) { ApiResult::Normal(h) => h, _ => panic!("not a plain result") }
        };
        let size = |h: u32| match l.shared.pointers.lock_or_recover().shape(h) {
            Some(PointerShape::Image(img)) => (img.width, img.height, img.hot_x),
            _ => (0, 0, 0),
        };
        assert_eq!(size(load("folder", 0)), (32, 32, 16));
        assert_eq!(size(load("folder", 16)), (16, 16, 8));
        let unknown = load("no-such-icon", 32);
        assert_eq!(unknown, 0);
        assert_eq!(l.shared.pm_errors.take(tid) & 0xFFFF, PMERR_RESOURCE_NOT_FOUND);
        assert_eq!(load(&"x".repeat(crate::gui::icon_library::MAX_ICON_NAME + 1), 32), 0, "a name too long");
        assert_eq!(l.shared.pm_errors.take(tid) & 0xFFFF, PMERR_RESOURCE_NOT_FOUND);
        assert!(matches!(l.wrp_load_icon(tid, 0, 32), ApiResult::Normal(0)), "NULL");
        assert!(matches!(l.wrp_load_icon(tid, u32::MAX - 1, 32), ApiResult::Normal(0)), "outside guest memory");
    }

    /// WrpLoadPackageIcon and WrpQueryPackageSigner (ADR-0165 addendum):
    /// a package's icon from the library or its own icon file, none for a
    /// package without one; its signer's fingerprint, empty when unsigned,
    /// refused when the signature does not hold or the buffer is short.
    #[test]
    fn package_icons_and_signers_are_read_from_the_package() {
        use crate::wap::{sig, zip};
        let l = Loader::new_mock();
        let tid = 1;
        let dir = tempfile::TempDir::new().unwrap();
        l.shared.drive_mgr.lock_or_recover().mount(2, Box::new(crate::loader::HostDirBackend::new(dir.path().to_path_buf()).unwrap()));
        let manifest = |icon: &str| format!("[package]\nid = \"org.example.app\"\nname = \"A\"\nversion = \"1\"\nprogram = \"APP.EXE\"\n{icon}");
        let icon = crate::loader::pm_pointer::tests::mono_pointer(crate::loader::pointer_codec::BFT_ICON, (0, 0));
        let write = |name: &str, files: Vec<(String, Vec<u8>)>| std::fs::write(dir.path().join(name), zip::write(&files).unwrap()).unwrap();
        let base = |icon_line: &str| vec![("WAP.TOML".to_string(), manifest(icon_line).into_bytes()), ("APP.EXE".to_string(), b"MZ".to_vec())];
        write("LIB.WAP", base("icon = \"accessories-calculator\"\n"));
        let mut own = base("icon-file = \"ICONS\\\\APP.ICO\"\n");
        own.push(("ICONS/APP.ICO".into(), icon));
        write("OWN.WAP", own);
        write("NONE.WAP", base(""));
        let mut bad = base("icon-file = \"APP.ICO\"\n");
        bad.push(("APP.ICO".into(), b"no icon".to_vec()));
        write("BAD.WAP", bad);
        // Signed: WAP.SIG over the other entries.
        let seed = [7u8; 32];
        let files = base("");
        let digest = sig::digest(files.iter().map(|(n, d)| (n.as_str(), d.as_slice())));
        let mut signed = files.clone();
        signed.push(("WAP.SIG".into(), sig::encode(&sig::sign(&seed, &digest))));
        write("SIGNED.WAP", signed.clone());
        signed[1].1 = b"MZ changed".to_vec();
        write("FORGED.WAP", signed);
        let name = 0x3000;
        let set = |path: &str| l.guest_write_bytes(name, format!("{path}\0").as_bytes()).unwrap();
        let load = |path: &str| {
            set(path);
            match l.wrp_load_package_icon(tid, name, 0) { crate::loader::ApiResult::Normal(h) => h, _ => panic!("a value") }
        };
        assert_ne!(load("C:\\LIB.WAP"), 0, "a library icon");
        assert_ne!(load("C:\\OWN.WAP"), 0, "its own icon file");
        for none in ["C:\\NONE.WAP", "C:\\BAD.WAP", "C:\\MISSING.WAP"] {
            assert_eq!(load(none), 0, "{none}");
            assert_eq!(l.shared.pm_errors.take(tid) & 0xFFFF, PMERR_RESOURCE_NOT_FOUND);
        }
        let out = 0x4000;
        let signer = |path: &str, cb: u32| { set(path); l.wrp_query_package_signer(name, out, cb) };
        let text = || { let b = l.guest_read_bytes(out, 32).unwrap(); b[..b.iter().position(|&c| c == 0).unwrap()].to_vec() };
        assert_eq!(signer("C:\\NONE.WAP", 20), NO_ERROR);
        assert_eq!(text(), b"", "unsigned");
        assert_eq!(signer("C:\\SIGNED.WAP", 20), NO_ERROR);
        assert_eq!(text(), sig::fingerprint(&sig::public_key(&seed)).as_bytes());
        assert_eq!(signer("C:\\SIGNED.WAP", 19), ERROR_BUFFER_OVERFLOW);
        assert_eq!(signer("C:\\FORGED.WAP", 20), ERROR_BAD_FORMAT, "a signature that does not hold");
        assert_eq!(signer("C:\\MISSING.WAP", 20), ERROR_FILE_NOT_FOUND);
        assert_eq!(l.wrp_query_package_signer(name, 0, 20), ERROR_INVALID_PARAMETER);
    }

    /// WrpQueryPackage (ADR-0165 step 5): a package's identity from
    /// its manifest, the name in the process codepage and cut to fit; a
    /// missing file, a file that is no package and bad pointers refused.
    #[test]
    fn wrp_query_package_reads_the_manifest() {
        use super::PackageInfo;
        let l = Loader::new_mock();
        let dir = tempfile::TempDir::new().unwrap();
        l.shared.drive_mgr.lock_or_recover().mount(2, Box::new(crate::loader::HostDirBackend::new(dir.path().to_path_buf()).unwrap()));
        let manifest = format!("[package]\nid = \"org.example.app\"\nname = \"Caf\u{e9} {}\"\nversion = \"1.2.3\"\nprogram = \"BIN\\\\APP.EXE\"\nicon = \"accessories-calculator\"\n\
                                [file-types]\nextensions = [\"NOTE\", \"MEMO\"]\ntypes = [\"Caf\u{e9} Note\", \"A, B\", \"Memo\"]\n",
                               "x".repeat(300));
        let files: Vec<(String, Vec<u8>)> = vec![("WAP.TOML".into(), manifest.into_bytes()), ("BIN/APP.EXE".into(), b"MZ".to_vec())];
        std::fs::write(dir.path().join("APP.WAP"), crate::wap::zip::write(&files).unwrap()).unwrap();
        std::fs::write(dir.path().join("JUNK.WAP"), b"not a zip").unwrap();
        // A program path of 260 bytes: more than szProgram holds whole.
        let long = format!("{}/{}.EXE", "A".repeat(200), "B".repeat(55));
        let long_manifest = format!("[package]\nid = \"org.example.long\"\nname = \"L\"\nversion = \"1\"\nprogram = \"{}\"\n", long.replace('/', "\\\\"));
        let files: Vec<(String, Vec<u8>)> = vec![("WAP.TOML".into(), long_manifest.into_bytes()), (long.clone(), b"MZ".to_vec())];
        std::fs::write(dir.path().join("LONG.WAP"), crate::wap::zip::write(&files).unwrap()).unwrap();
        let (name, info) = (0x3000, 0x4000);
        const CB: u32 = size_of::<u32>() as u32;
        let sized = |cb: u32| l.guest_write::<u32>(info, cb).unwrap();
        let query = |path: &str| {
            l.guest_write_bytes(name, format!("{path}\0").as_bytes()).unwrap();
            sized(WRPPACKAGE_SIZE + 100);
            l.wrp_query_package(name, info)
        };
        let field = |at: usize, size: usize| {
            let b = l.guest_read_bytes(info + CB + at as u32, size).unwrap();
            b[..b.iter().position(|&c| c == 0).unwrap()].to_vec()
        };
        assert_eq!(query("C:\\APP.WAP"), NO_ERROR);
        assert_eq!(l.guest_read::<u32>(info), Some(WRPPACKAGE_SIZE), "what is filled");
        assert_eq!(field(0, PackageInfo::ID), b"org.example.app");
        let shown = field(PackageInfo::ID, PackageInfo::NAME);
        assert_eq!(shown.len(), PackageInfo::NAME - 1, "cut to fit");
        assert!(shown.starts_with(b"Caf\x82 x"), "in the process codepage (437)");
        assert_eq!(field(PackageInfo::ID + PackageInfo::NAME, PackageInfo::VERSION), b"1.2.3");
        assert_eq!(field(PackageInfo::ID + PackageInfo::NAME + PackageInfo::VERSION, PackageInfo::ICON), b"accessories-calculator");
        let program_at = PackageInfo::ID + PackageInfo::NAME + PackageInfo::VERSION + PackageInfo::ICON;
        assert_eq!(field(program_at, PackageInfo::PROGRAM), b"BIN\\APP.EXE");
        // The file types, for ASSOCTYPE / ASSOCFILTER: one holding a comma
        // left out.
        let types_at = program_at + PackageInfo::PROGRAM;
        assert_eq!(field(types_at, PackageInfo::ASSOC_TYPE), b"Caf\x82 Note,Memo");
        assert_eq!(field(types_at + PackageInfo::ASSOC_TYPE, PackageInfo::ASSOC_FILTER), b"*.NOTE,*.MEMO");
        assert_eq!(types_at + PackageInfo::ASSOC_TYPE + PackageInfo::ASSOC_FILTER, PackageInfo::SIZE);
        assert_eq!(query("C:\\NONE.WAP"), ERROR_FILE_NOT_FOUND);
        assert_eq!(query("C:\\JUNK.WAP"), ERROR_BAD_FORMAT);
        assert_eq!(query("C:\\LONG.WAP"), crate::loader::vfs::Os2Error::FILENAME_EXCED_RANGE.0, "refused, not cut");
        assert_eq!(l.wrp_query_package(0, info), ERROR_INVALID_PARAMETER);
        l.guest_write_bytes(name, b"C:\\APP.WAP\0").unwrap();
        assert_eq!(l.wrp_query_package(name, 0), ERROR_INVALID_PARAMETER);
        assert_eq!(l.wrp_query_package(name, u32::MAX - 10), ERROR_INVALID_PARAMETER, "outside guest memory");
        sized(WRPPACKAGE_SIZE - 1);
        assert_eq!(l.wrp_query_package(name, info), ERROR_INVALID_PARAMETER, "without room for all of it");
    }

    /// ASSOCTYPE / ASSOCFILTER lists (ADR-0165 addendum): only whole items
    /// that fit with the NUL; empty ones and those holding a separator
    /// left out.
    #[test]
    fn association_lists_keep_whole_items() {
        let list = |items: &[&str], size| super::PackageInfo::assoc_list(items.iter().map(|i| i.as_bytes().to_vec()), size);
        assert_eq!(list(&["A", "", "B;C", "D,E", "F"], 10), b"A,F");
        assert_eq!(list(&["AAAA", "BBBB", "CC"], 10), b"AAAA,BBBB", "9 bytes and the NUL");
        assert_eq!(list(&["AAAAAAAAAA"], 10), b"", "too long alone");
        assert_eq!(list(&[], 10), b"");
    }
}

