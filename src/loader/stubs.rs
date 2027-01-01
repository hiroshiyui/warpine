// SPDX-License-Identifier: GPL-3.0-or-later
//
// OS/2 stub and minimal API implementations for initialization-time APIs.
// These are needed to get text-mode apps like 4OS2 past their init sequence.

use log::{debug, warn};

use super::clock;
use super::constants::*;
use super::guest_ptr::GuestPtr;
use super::mutex_ext::MutexExt;

/// Codepages the guest may select: those `codepage.rs` can convert to and
/// from Unicode. Shared by `DosSetProcessCp` and `WinSetCp`.
pub(crate) const SUPPORTED_CODEPAGES: &[u32] =
    &[437, 850, 852, 866, 932, 936, 942, 943, 949, 950, 1381, 1386, 1250, 1251, 1252, 1253, 1254, 1255, 1256, 1257, 1258];

/// Whether `cp` is a codepage the guest may select.
pub(crate) fn is_supported_codepage(cp: u32) -> bool {
    SUPPORTED_CODEPAGES.contains(&cp)
        // UTF-8 for a program that opted in only (ADR-0184).
        || (cp == super::codepage::CP_UTF8 && super::codepage::utf8_opted_in())
}

/// Make `cp` the process codepage (`DosSetProcessCp`, CMD's `CHCP`); false
/// for one Warpine does not convert.
pub(crate) fn set_process_codepage(shared: &super::SharedState, cp: u32) -> bool {
    if !is_supported_codepage(cp) { return false; }
    shared.active_codepage.store(cp, std::sync::atomic::Ordering::Relaxed);
    // PM text picks its CJK fallback face (JP/KR/TC/SC) from the codepage.
    crate::gui::font::set_active_codepage(cp);
    // The VIO screen follows it too: the text renderer pairs DBCS cells
    // and VioCheckCharType classifies them with `VioManager::codepage`.
    // (Every supported codepage fits in a u16.)
    shared.console_mgr.lock_or_recover().set_codepage(cp as u16);
    true
}

/// Codepages a PM message queue may use (`WinSetCp`, `WinQueryCpList`): the
/// process codepages plus 1004, the PM-only "Windows Extended" codepage, and
/// 1208 (UTF-8) for a program that opted in (ADR-0184 step 5).
pub(crate) fn pm_codepages() -> Vec<u32> {
    let mut cps = SUPPORTED_CODEPAGES.to_vec();
    cps.push(super::codepage::CP1004);
    if super::codepage::utf8_opted_in() { cps.push(super::codepage::CP_UTF8); }
    cps.sort_unstable();
    cps
}

/// Whether `cp` is a codepage a PM message queue may use.
pub(crate) fn is_pm_codepage(cp: u32) -> bool {
    is_supported_codepage(cp) || cp == super::codepage::CP1004
}

/// Drive letters, A: to Z:.
const DRIVE_LETTERS: u8 = 26;
/// The folder of the character devices' names.
const DEVICE_DIR: &str = "\\DEV\\";
/// The character devices `DosOpen` opens, in `DosQueryFSAttach`'s order
/// (Warpine's own, unverified).
const ATTACHED_DEVICES: [&str; 4] = ["CON", "KBD$", "SCREEN$", "NUL"];

/// The host's time of a `DosSetDateTime`. The session's clock is every
/// program's: a package's process (and what it started, `confined`) may
/// not move it (code review 2026-12-06; unverified error).
fn time_to_set(lt: &clock::LocalTime, hundredths: u8, confined: bool) -> Result<i64, u32> {
    if hundredths >= 100 || !(clock::MIN_SET_YEAR..=clock::MAX_SET_YEAR).contains(&lt.year) { return Err(ERROR_TS_DATETIME); }
    let secs = clock::local_to_unix(lt).ok_or(ERROR_TS_DATETIME)?;
    if confined { Err(ERROR_ACCESS_DENIED) } else { Ok(secs) }
}

impl super::Loader {
    // ── Step 1: Critical Init Stubs ──

    /// DosSetMaxFH (ordinal 209): set maximum file handles.
    pub fn dos_set_max_fh(&self, count: u32) -> u32 {
        debug!("  DosSetMaxFH({})", count);
        match self.shared.drive_mgr.lock_or_recover().set_max_file_handles(count) {
            Ok(()) => NO_ERROR,
            Err(e) => e.0,
        }
    }

    /// DosBeep (ordinal 286): play a tone through the audio service.
    pub fn dos_beep(&self, freq: u32, dur: u32) -> u32 {
        /// The frequencies there are, in hertz (Control Program Reference).
        const FREQUENCIES: std::ops::RangeInclusive<u32> = 0x25..=0x7FFF;
        debug!("  DosBeep(freq={}, dur={})", freq, dur);
        if !FREQUENCIES.contains(&freq) { return ERROR_INVALID_FREQUENCY; }
        super::mmpm::beep_tone(&self.shared.audio, freq, dur, &|| self.interrupted() || self.shutting_down());
        NO_ERROR
    }

    /// DosSetExceptionHandler (ordinal 354): push a handler record onto the
    /// per-thread exception chain at TIB+0x00 (tib_pexchain).
    ///
    /// Sets `preg_rec->prev_structure = TIB[0x00]`, then `TIB[0x00] = preg_rec`.
    /// The chain is the calling thread's own (its TIB, `exception_chain_addr`).
    /// A record outside guest memory fails with `ERROR_INVALID_PARAMETER`.
    pub fn dos_set_exception_handler(&self, vcpu_id: u32, preg_rec: u32) -> u32 {
        debug!("  DosSetExceptionHandler(pRegRec=0x{:08X})", preg_rec);
        if preg_rec == 0 {
            return ERROR_INVALID_PARAMETER;
        }
        let Some(head) = self.exception_chain_addr(vcpu_id) else { return ERROR_INVALID_PARAMETER };
        let cur_head = self.guest_read::<u32>(head).unwrap_or(XCPT_CHAIN_END);
        // Link new record to the current chain head; it becomes the head.
        if self.guest_write::<u32>(preg_rec.wrapping_add(XERREC_PREV), cur_head).is_none()
            || self.guest_write::<u32>(head, preg_rec).is_none()
        {
            return ERROR_INVALID_PARAMETER;
        }
        NO_ERROR
    }

    /// DosUnsetExceptionHandler (ordinal 355): pop a handler record from the
    /// per-thread exception chain at TIB+0x00 (tib_pexchain).
    ///
    /// Sets `TIB[0x00] = preg_rec->prev_structure`. A record that is not on
    /// the chain is refused and leaves the chain as it is.
    pub fn dos_unset_exception_handler(&self, vcpu_id: u32, preg_rec: u32) -> u32 {
        debug!("  DosUnsetExceptionHandler(pRegRec=0x{:08X})", preg_rec);
        if preg_rec == 0 {
            return ERROR_INVALID_PARAMETER;
        }
        let Some(head) = self.exception_chain_addr(vcpu_id) else { return ERROR_INVALID_PARAMETER };
        if preg_rec == XCPT_CHAIN_END || !self.chain_holds(head, preg_rec) { return ERROR_INVALID_PARAMETER; }
        let Some(prev) = self.guest_read::<u32>(preg_rec.wrapping_add(XERREC_PREV)) else {
            return ERROR_INVALID_PARAMETER;
        };
        if self.guest_write::<u32>(head, prev).is_none() { return ERROR_INVALID_PARAMETER; }
        NO_ERROR
    }

    /// DosQuerySysState (ordinal 368): `(EntityList, EntityLevel, pid, tid,
    /// pDataBuf, cbBuf)`, as Open Watcom's `bsedos.h` declares it (it was
    /// read with 5 arguments, the thread ID taken for the buffer). Stub:
    /// ERROR_INVALID_FUNCTION, as Warpine keeps no such system state record.
    pub fn dos_query_sys_state(&self, entity_list: u32, level: u32, pid: u32, tid: u32, p_buf: u32, cb_buf: u32) -> u32 {
        debug!("  DosQuerySysState(entities=0x{entity_list:X}, level={level}, pid={pid}, tid={tid}, pBuf=0x{p_buf:08X}, cbBuf={cb_buf})");
        ERROR_INVALID_FUNCTION
    }

    /// DosEnterMustComplete (ordinal 380) / DosExitMustComplete (381,
    /// `enter` FALSE): a must-complete section of thread `tid` begins or
    /// ends; `*pulNesting` gets the nesting afterwards. While thread 1 is
    /// in one, signal exceptions and asynchronous process termination wait
    /// (`signals.rs`, `interrupt.rs`).
    pub fn dos_must_complete(&self, vcpu_id: u32, p_nesting: u32, enter: bool) -> u32 {
        let tid = super::threads::tid_of_vcpu(vcpu_id);
        match self.shared.threads.must_complete_step(tid, enter) {
            Ok(n) => {
                if p_nesting != 0 && self.guest_write::<u32>(p_nesting, n).is_none() {
                    return ERROR_INVALID_PARAMETER;
                }
                NO_ERROR
            }
            Err(e) => e,
        }
    }

    // ── Step 2: Shared Memory ──

    /// DosAllocSharedMem (ordinal 300): allocate shared memory. A name must
    /// be `\SHAREMEM\…` and not in use (`ERROR_ALREADY_EXISTS`); the
    /// flags need an access bit (`PAG_READ` / `PAG_WRITE` / `PAG_EXECUTE`).
    /// The block is in the session's shared arena (`shared_arena.rs`), at
    /// the same address in every process; without one (no session) it is
    /// shared by the threads of this process only.
    pub fn dos_alloc_shared_mem(&self, ppb: u32, psz_name: u32, cb: u32, flag: u32) -> u32 {
        let name = if psz_name != 0 {
            let n = self.read_guest_string(psz_name);
            if !n.is_empty() { Some(n) } else { None }
        } else {
            None
        };
        debug!("  DosAllocSharedMem(name={:?}, cb={}, flag=0x{:X})", name, cb, flag);
        const VALID: u32 = PAG_READ | PAG_WRITE | PAG_EXECUTE | PAG_GUARD | PAG_COMMIT
            | OBJ_TILE | OBJ_GETTABLE | OBJ_GIVEABLE | OBJ_ANY;
        // A named block is had by its name, an unnamed one is given or got.
        let asked_for = flag & (OBJ_GIVEABLE | OBJ_GETTABLE) != 0;
        if ppb == 0 || cb == 0 || flag & !VALID != 0 || flag & (PAG_READ | PAG_WRITE | PAG_EXECUTE) == 0
            || flag & PAG_GUARD != 0 && flag & PAG_COMMIT == 0 || name.is_some() == asked_for {
            return ERROR_INVALID_PARAMETER;
        }
        let name = match name {
            Some(n) => match super::shared_arena::canonical_name(&n) {
                Some(c) => Some(c),
                None => return ERROR_INVALID_NAME,
            },
            None => None,
        };
        if let Some(r) = self.arena_alloc(ppb, name.clone(), cb, flag) {
            return r;
        }
        if let Some(upper) = &name
            && self.shared.shmem_mgr.lock_or_recover().find_by_name(upper).is_some() {
            return ERROR_ALREADY_EXISTS;
        }
        self.alloc_mem_with(cb, flag & (PAG_READ | PAG_WRITE | PAG_EXECUTE | PAG_GUARD | PAG_COMMIT), |addr| {
            let placed = self.guest_write::<u32>(ppb, addr).is_some();
            if placed {
                self.shared.shmem_mgr.lock_or_recover().register(super::managers::SharedBlock { addr, size: cb, flags: flag, name });
            }
            placed
        })
    }

    /// DosGetNamedSharedMem (ordinal 301): get existing shared memory by name.
    /// The name must be `\SHAREMEM\…` (`ERROR_INVALID_NAME`) and the flags
    /// need an access bit.
    pub fn dos_get_named_shared_mem(&self, ppb: u32, psz_name: u32, flag: u32) -> u32 {
        let raw = self.read_guest_string(psz_name);
        debug!("  DosGetNamedSharedMem(name='{}', flag=0x{:X})", raw, flag);
        if flag & !SHARED_ACCESS_FLAGS != 0 || flag & (PAG_READ | PAG_WRITE | PAG_EXECUTE) == 0 {
            return ERROR_INVALID_PARAMETER;
        }
        let Some(name) = super::shared_arena::canonical_name(&raw) else {
            return ERROR_INVALID_NAME;
        };
        if !self.guest_output_ok(ppb, 4) { return ERROR_INVALID_PARAMETER; }
        if let Some(r) = self.arena_get_named(ppb, &name, flag) {
            return r;
        }
        if let Some(addr) = self.shared.shmem_mgr.lock_or_recover().find_by_name(&name) {
            self.write_out::<u32>(ppb, addr);
            NO_ERROR
        } else {
            ERROR_FILE_NOT_FOUND
        }
    }

    /// DosGiveSharedMem (ordinal 303): give process `pid` access to a
    /// giveable shared block. `pb` must be the base of a block allocated
    /// with `OBJ_GIVEABLE` (else `ERROR_INVALID_ADDRESS` /
    /// `ERROR_ACCESS_DENIED`); `flag` needs an access bit and may not ask
    /// for more than the block allows. The calling process itself already
    /// has the block (`NO_ERROR`, unverified); an unknown process is
    /// `ERROR_INVALID_PROCID`. Another process of the session (a child
    /// too, even before it has started) gets the block in the shared arena;
    /// without an arena giving to another process fails with
    /// `ERROR_ACCESS_DENIED` (Warpine's limit).
    pub fn dos_give_shared_mem(&self, pb: u32, pid: u32, flag: u32) -> u32 {
        debug!("  DosGiveSharedMem(pb=0x{:08X}, pid={}, flag=0x{:X})", pb, pid, flag);
        const PERM: u32 = PAG_READ | PAG_WRITE | PAG_EXECUTE;
        if flag & !SHARED_ACCESS_FLAGS != 0 || flag & PERM == 0 {
            return ERROR_INVALID_PARAMETER;
        }
        if super::shared_arena::in_arena(pb) && let Some(r) = self.arena_give(pb, pid, flag & PERM) {
            return r;
        }
        let Some(block) = self.shared.shmem_mgr.lock_or_recover().block(pb).cloned() else {
            return ERROR_INVALID_ADDRESS;
        };
        if block.flags & OBJ_GIVEABLE == 0 || flag & PERM & !block.flags != 0 {
            return ERROR_ACCESS_DENIED;
        }
        if pid == self.shared.process_id() {
            return NO_ERROR;
        }
        if self.shared.process_mgr.lock_or_recover().children.contains_key(&pid) {
            warn!("  DosGiveSharedMem: process {} is another Warpine process; its memory is out of reach", pid);
            return ERROR_ACCESS_DENIED;
        }
        ERROR_INVALID_PROCID
    }

    /// DosGetSharedMem (ordinal 302): get access to the gettable shared
    /// block at `pb` (`OBJ_GETTABLE`, else `ERROR_ACCESS_DENIED`; not a
    /// block: `ERROR_INVALID_ADDRESS`, unverified); the flags need an access
    /// bit. A block of this process's own (no arena) is already accessible.
    pub fn dos_get_shared_mem(&self, pb: u32, flag: u32) -> u32 {
        debug!("  DosGetSharedMem(pb=0x{:08X}, flag=0x{:X})", pb, flag);
        if flag & !SHARED_ACCESS_FLAGS != 0 || flag & (PAG_READ | PAG_WRITE | PAG_EXECUTE) == 0 {
            return ERROR_INVALID_PARAMETER;
        }
        if super::shared_arena::in_arena(pb) && let Some(r) = self.arena_get(pb, flag) {
            return r;
        }
        match self.shared.shmem_mgr.lock_or_recover().block(pb) {
            Some(b) if b.flags & OBJ_GETTABLE != 0 => NO_ERROR,
            Some(_) => ERROR_ACCESS_DENIED,
            None => ERROR_INVALID_ADDRESS,
        }
    }

    // ── Step 3: Codepage and Country Info ──

    /// DosQueryCp (ordinal 291): get active codepage.
    pub fn dos_query_cp(&self, cb: u32, p_cp_list: u32, pcb: u32) -> u32 {
        let cp = self.shared.active_codepage.load(std::sync::atomic::Ordering::Relaxed);
        debug!("  DosQueryCp(cp={})", cp);
        // An answer that cannot be written fails the call (ADR-0193 rule 6).
        if pcb != 0 && !self.guest_output_ok(pcb, 4) { return ERROR_INVALID_PARAMETER; }
        // A list with no room for one code page (CP Reference:
        // ERROR_CPLIST_TOO_SMALL); its size is still told.
        if cb < 4 {
            // The bytes it returned, none (the CP Reference's pcb: the
            // length of the list returned; pre-release review of v0.0.37).
            if pcb != 0 { self.write_out::<u32>(pcb, 0); }
            return ERROR_CPLIST_TOO_SMALL;
        }
        if p_cp_list == 0 || self.guest_write::<u32>(p_cp_list, cp).is_none() {
            return ERROR_INVALID_PARAMETER;
        }
        if pcb != 0 { self.write_out::<u32>(pcb, 4); }
        NO_ERROR
    }

    /// DosSetProcessCp (ordinal 289): set the active codepage for this process.
    /// Validates against `SUPPORTED_CODEPAGES`; returns `ERROR_INVALID_CODE_PAGE`
    /// otherwise (also for 1004, which only a PM message queue can use).
    pub fn dos_set_process_cp(&self, cp: u32) -> u32 {
        if !set_process_codepage(&self.shared, cp) {
            debug!("  DosSetProcessCp({}) → ERROR_INVALID_CODE_PAGE", cp);
            return ERROR_INVALID_CODE_PAGE;
        }
        self.retranslate();
        debug!("  DosSetProcessCp({}) → NO_ERROR", cp);
        NO_ERROR
    }

    /// DosQueryCtryInfo (NLS ordinal 5): the formats of the country asked
    /// for, else of the user's region, with the currency in the code page
    /// asked for (`nls_request`); `*pcbActual` is the bytes written. What
    /// does not fit is left out and said, but for the last reserved word,
    /// as 40 bytes are to suffice; what is left of the area is zeroed.
    pub fn dos_query_ctry_info(&self, cb: u32, p_ctry_code: u32, p_ctry_info: u32, pcb_actual: u32) -> u32 {
        debug!("  DosQueryCtryInfo(cb={}, pcc=0x{:08X}, p_ctry_info=0x{:08X}, pcb_actual=0x{:08X})", cb, p_ctry_code, p_ctry_info, pcb_actual);
        const MOST: u32 = super::locale::COUNTRYINFO_SIZE as u32;
        self.zeroed_after(GuestPtr::narrow(p_ctry_info), cb, MOST, || {
            let len = cb.min(MOST) as usize;
            // Both outputs are checked first, and the structure written once
            // (ADR-0193 rule 6).
            if (len > 0 && (p_ctry_info == 0 || !self.guest_output_ok(p_ctry_info, len))) || (pcb_actual != 0 && !self.guest_output_ok(pcb_actual, 4)) {
                return ERROR_INVALID_PARAMETER;
            }
            let (locale, cp) = match self.nls_request(p_ctry_code) { Ok(r) => r, Err(rc) => return rc };
            if len > 0 { self.write_out_bytes(p_ctry_info, &locale.country_info(cp)[..len]); }
            if pcb_actual != 0 { self.write_out::<u32>(pcb_actual, len as u32); }
            if len < super::locale::COUNTRYINFO_ENOUGH { ERROR_NLS_TABLE_TRUNCATED } else { NO_ERROR }
        })
    }

    /// DosMapCase (NLS ordinal 7): in-place uppercase of a guest byte string
    /// in the codepage asked for (`nls_request`), so that accented
    /// characters in CP850/CP852/CP866 (and Windows SBCS codepages) are uppercased
    /// correctly.  For DBCS codepages (CP932/936/949/950) adjacent lead+trail pairs
    /// are decoded, uppercased as a Unicode scalar, and re-encoded as a pair.
    /// Multi-char Unicode results (e.g. ß→SS) are left unchanged, matching OS/2's
    /// fixed-width NLS behaviour. A buffer it cannot write is refused whole
    /// (ADR-0193 rule 6).
    pub(crate) fn dos_map_case(&self, cb: u32, p_ctry_code: u32, p: GuestPtr) -> u32 {
        debug!("  DosMapCase(cb={cb}, pcc=0x{p_ctry_code:08X})");
        let (_, cp) = match self.nls_request(p_ctry_code) { Ok(r) => r, Err(rc) => return rc };
        if cb > 0 && p.is_null() || !self.map_case_at(p, cb, cp) { return ERROR_INVALID_PARAMETER; }
        NO_ERROR
    }

    /// In-place uppercase of a guest byte buffer using the given codepage.
    ///
    /// SBCS codepages: maps each byte individually via `cp_map_case_upper`.
    /// DBCS codepages (CP932/936/949/950): when a lead byte is detected the
    /// following trail byte is consumed as a pair, decoded to Unicode, uppercased
    /// (1:1 only), and re-encoded; the pair index advances by 2.  An orphaned lead
    /// byte at the end of the buffer is left unchanged.
    ///
    /// The whole buffer must be readable and writable, else nothing is
    /// changed and the result is false (ADR-0193 rule 6: a byte-by-byte
    /// pass stopped at the first bad byte, having changed those before).
    pub fn map_case_guest_buf(&self, p_str: u32, cb: u32, cp: u32) -> bool {
        self.map_case_at(GuestPtr::narrow(p_str), cb, cp)
    }

    /// [`Self::map_case_guest_buf`] on a buffer at the program's width.
    pub(crate) fn map_case_at(&self, p: GuestPtr, cb: u32, cp: u32) -> bool {
        let len = cb as usize;
        if len == 0 { return true; }
        if !self.output_ok_at(p, len) { return false; }
        // In pieces of whole characters: the length is the program's.
        const PIECE: usize = 1 << 20;
        let mut done = 0;
        while done < len {
            let want = (len - done).min(PIECE);
            let Some(at) = p.checked_add(done as u64) else { return false };
            let Some(mut buf) = self.read_bytes_at(at, want) else { return false };
            if done + want < len { buf.truncate(super::codepage::whole_characters(&buf, cp)); }
            map_case_bytes(&mut buf, cp);
            if self.write_bytes_at(at, &buf).is_none() { return false; }
            done += buf.len();
        }
        true
    }

    // ── Step 4: Module Loading Stubs ──

    /// DosLoadModule (ordinal 318): load a DLL.
    ///
    /// If the module is already loaded its reference count is incremented and
    /// the existing handle is returned.  Otherwise the DLL (and all of its
    /// imported user-DLL dependencies) is loaded recursively.
    ///
    /// When a loaded DLL has a `_DLL_InitTerm` entry point (LX eip_object != 0)
    /// the call goes on as a chain of `_DLL_InitTerm(hmod, 0)` calls; the
    /// phmod output pointer is written only after they succeeded, and a
    /// load that fails leaves nothing loaded (`module_load.rs`, ADR-0219).
    pub(crate) fn dos_load_module(&self, psz_fail_name: u32, cb_fail_name: u32, psz_mod_name: u32, phmod: u32) -> super::ApiResult {
        use super::ApiResult;
        let name = self.read_guest_string(psz_mod_name);
        debug!("  DosLoadModule('{}')", name);
        // Both outputs are checked before a module is loaded or counted
        // (ADR-0193 rule 6): its handle, written now or after its
        // _DLL_InitTerm, and the failing name's buffer.
        if (phmod != 0 && !self.guest_output_ok(phmod, 4))
            || (psz_fail_name != 0 && cb_fail_name > 0 && !self.guest_output_ok(psz_fail_name, cb_fail_name as usize)) {
            return ApiResult::Normal(ERROR_INVALID_PARAMETER);
        }

        if let Some(h) = self.builtin_module(&name) {
            self.shared.dll_mgr.lock_or_recover().count_load(h);
            if phmod != 0 { self.write_out::<u32>(phmod, h); }
            return ApiResult::Normal(NO_ERROR);
        }

        // `load_dll` handles the "already loaded → increment refcount" case internally.
        let vcpu_id = super::interrupt::current_vcpu().unwrap_or(0);
        let result = self.begin_load(vcpu_id, || self.load_module(&name));

        match result {
            Ok(super::module_load::Begun { hmod: h, inits }) => {
                // Its _DLL_InitTerm and those of the modules loaded with
                // it (a module after the ones it imports) run as one
                // chain, which writes the handle when all succeeded.
                if inits.is_empty() {
                    if phmod != 0 { self.write_out::<u32>(phmod, h); }
                    return ApiResult::Normal(NO_ERROR);
                }
                self.init_chain(vcpu_id, &inits, Vec::new(),
                                super::pm_hook::ChainThen::LoadModule { hmod: h, phmod: super::guest_ptr::GuestPtr::narrow(phmod) })
            }
            Err(super::module_load::Refused { error: e, gone }) => {
                log::warn!("DosLoadModule('{}') failed: {}", name, e.message);
                self.report_failing_name(psz_fail_name, cb_fail_name, e.module.as_deref().unwrap_or(&name));
                if phmod != 0 { self.write_out::<u32>(phmod, 0); }
                self.end_refused(vcpu_id, gone, e.rc)
            }
        }
    }

    /// The handle of the built-in module `name` names (UCONV, VIOCALLS,
    /// ...), by its name or as the file `DosQueryModuleName` says it is
    /// when no file is there. It is always loaded, as OS/2's system DLLs
    /// are, and gets its handle on first use (ADR-0086); it has no file,
    /// and `DosQueryProcAddr` gives its calls' thunks.
    fn builtin_module(&self, name: &str) -> Option<u32> {
        let mut upper = name.to_ascii_uppercase();
        if let Some(file) = upper.strip_prefix(super::modpath::SYSTEM_DLL_DIR)
            && !self.shared.drive_mgr.lock_or_recover().is_file_path(name) {
            upper = file.to_string();
        }
        let stem = upper.strip_suffix(".DLL").unwrap_or(&upper);
        super::constants::module_base(stem)?;
        let mut modules = self.shared.dll_mgr.lock_or_recover();
        if let Some(there) = modules.find_by_name(stem) { return Some(there.handle); }
        let handle = modules.alloc_handle();
        debug!("  built-in module '{stem}' is hmod={handle:#x}");
        Some(modules.register(super::managers::LoadedDll {
            name: stem.to_string(),
            handle,
            object_bases: vec![],
            object_sizes: Vec::new(),
            exports_by_ordinal: Default::default(),
            exports_by_name: Default::default(),
            // Its own use, which no `DosFreeModule` takes.
            ref_count: 1,
            initterm_addr: None,
            is_builtin: true,
            imports: Vec::new(),
        }))
    }

    /// DosFreeModule (ordinal 322): give back one of the program's own
    /// loads of a module (ADR-0247); one it only imports is
    /// `ERROR_INVALID_ACCESS`.
    ///
    /// At its last use it is unloaded, with the modules it imports that
    /// nothing else uses: their `_DLL_InitTerm(hmod, 1)` are called, then
    /// their objects freed (`module_load.rs`, ADR-0219).
    pub(crate) fn dos_free_module(&self, hmod: u32) -> super::ApiResult {
        debug!("  DosFreeModule(hmod={})", hmod);
        // A handle of no loaded module (never one, or already freed).
        let mut modules = self.shared.dll_mgr.lock_or_recover();
        let known = hmod == super::EXE_MODULE_HANDLE || modules.find_by_handle(hmod).is_some();
        let Some(gone) = modules.free_load(hmod) else {
            return super::ApiResult::Normal(if known { ERROR_INVALID_ACCESS } else { ERROR_INVALID_HANDLE });
        };
        drop(modules);
        self.end_refused(super::interrupt::current_vcpu().unwrap_or(0), gone, NO_ERROR)
    }

    /// DosQueryModuleHandle (ordinal 319): query module handle.
    pub fn dos_query_module_handle(&self, psz_mod_name: u32, phmod: u32) -> u32 {
        let name = self.read_guest_string(psz_mod_name);
        debug!("  DosQueryModuleHandle('{}')", name);
        if phmod != 0 && !self.guest_output_ok(phmod, 4) { return ERROR_INVALID_PARAMETER; }
        let handle = self.builtin_module(&name).or_else(|| {
            use super::lx_image::{module_request, ModuleRequest};
            let by_path = match module_request(&name)? {
                ModuleRequest::Plain { module, .. } => return self.shared.dll_mgr.lock_or_recover().find_by_name(&module).map(|d| d.handle),
                ModuleRequest::Path { .. } => self.shared.drive_mgr.lock_or_recover().qualified_name(&name).ok()?,
            };
            self.shared.dll_mgr.lock_or_recover().find_by_file(&by_path, None).map(|d| d.handle)
        });
        if phmod != 0 { self.write_out::<u32>(phmod, handle.unwrap_or(0)); }
        if handle.is_some() { NO_ERROR } else { ERROR_INVALID_NAME }
    }

    /// DosQueryProcAddr (ordinal 321): resolve a function address from a
    /// loaded DLL: by its ordinal, or for 0 by its name.
    pub fn dos_query_proc_addr(&self, hmod: u32, ordinal: u32, psz_name: u32, p_pfn: u32) -> u32 {
        let name = if psz_name != 0 { self.read_guest_string(psz_name) } else { String::new() };
        debug!("  DosQueryProcAddr(hmod={:#x}, ord={}, name='{}')", hmod, ordinal, name);
        if p_pfn != 0 && !self.guest_output_ok(p_pfn, 4) { return ERROR_INVALID_PARAMETER; }

        let (maybe_name, maybe_addr) = {
            let dll_mgr = self.shared.dll_mgr.lock_or_recover();
            let Some(dll) = dll_mgr.find_by_handle(hmod) else {
                if p_pfn != 0 { self.write_out::<u32>(p_pfn, 0); }
                return ERROR_INVALID_HANDLE;
            };
            if dll.is_builtin {
                // Builtin: resolve to warpine thunk stub address below.
                (Some(dll.name.clone()), None)
            } else if ordinal != 0 {
                (None, dll.exports_by_ordinal.get(&ordinal).copied())
            } else {
                (None, dll.export_by_name(&name).filter(|_| !name.is_empty()))
            }
        };

        // For builtin modules, compute the thunk stub address directly.
        let addr = if let Some(mod_name) = maybe_name {
            // What Warpine does not have is not found (ADR-0245), so a
            // program (or its C runtime) asking for an optional call falls
            // back as on a system without it. DOSCALLS' values (the TIB's
            // selector) are no calls.
            use super::missing::Entry;
            let entry = if ordinal != 0 { Some(Entry::Ordinal(ordinal)) } else { (!name.is_empty()).then_some(Entry::Name(name)) };
            entry.filter(|e| !matches!(e, Entry::Ordinal(n) if super::descriptors::is_absolute_import(&mod_name, *n)))
                .and_then(|e| self.find_import(&mod_name, &e).ok())
                // Nor is a call that ended (ADR-0246): only a program built
                // with it still has its place.
                .filter(|&at| super::api_registry::retired(at.wrapping_sub(MAGIC_API_BASE as u32)).is_none())
        } else {
            maybe_addr
        };

        if let Some(guest_addr) = addr {
            if p_pfn != 0 { self.write_out::<u32>(p_pfn, guest_addr); }
            NO_ERROR
        } else {
            if p_pfn != 0 { self.write_out::<u32>(p_pfn, 0); }
            if ordinal != 0 { ERROR_INVALID_ORDINAL } else { ERROR_INVALID_NAME }
        }
    }

    // ── Step 5: File Metadata APIs ──

    /// Whether a file copy of the calling thread is given up: its process
    /// ends, its thread was killed, or a signal waits for it.
    pub(crate) fn copy_stops(&self) -> bool {
        self.shutting_down() || self.interrupted()
    }

    /// DosCopy (ordinal 258): copy a file or a folder (`vfs_copy.rs`), or
    /// write a file to a device.
    pub fn dos_copy(&self, psz_src: u32, psz_dst: u32, option: u32) -> u32 {
        let (src, dst) = match self.read_guest_path(psz_src).and_then(|src| Ok((src, self.read_guest_path(psz_dst)?))) {
            Ok(names) => names,
            Err(e) => return e,
        };
        // The copy runs without the drive manager's lock (ADR-0168).
        self.copy_named(&src, &dst, option).err().map_or(NO_ERROR, |e| e.0)
    }

    fn copy_named(&self, src: &str, dst: &str, option: u32) -> super::vfs::VfsResult<()> {
        use super::vfs::{DriveManager, Os2Error};
        use super::vfs_copy::{copy_to_device, copy_unlocked};
        if option & !(DCPY_EXISTING | DCPY_APPEND | DCPY_FAILEAS) != 0 { return Err(Os2Error::INVALID_PARAMETER); }
        // What a device gives has no end (Warpine's own limit).
        if DriveManager::check_device_name(src).is_some() { return Err(Os2Error::ACCESS_DENIED); }
        let (dm, stop) = (&self.shared.drive_mgr, || self.copy_stops());
        match DriveManager::check_device_name(dst) {
            None => copy_unlocked(dm, src, dst, option, &stop),
            Some("NUL") => copy_to_device(dm, src, &stop, &mut |_| Ok(())),
            Some("CON" | "SCREEN$") => {
                let screen = dm.lock_or_recover().dup_console(STDOUT_HANDLE, None)?;
                let done = copy_to_device(dm, src, &stop, &mut |piece| self.write_handle(screen, piece).map(|_| ()).map_err(Os2Error));
                self.dos_close(screen);
                done
            }
            Some(_) => Err(Os2Error::ACCESS_DENIED),
        }
    }

    /// DosForceDelete (ordinal 110): delete without undelete.
    pub fn dos_force_delete(&self, psz_name: u32) -> u32 {
        self.dos_delete(psz_name) // alias to existing delete
    }

    /// DosEditName (ordinal 261): change a name as an edit string says
    /// (`names::edit_name`). The result and its NUL must fit `cb_target`
    /// (`ERROR_BUFFER_OVERFLOW`). A path is no name (`ERROR_INVALID_NAME`,
    /// unverified).
    pub fn dos_edit_name(&self, meta_level: u32, psz_source: u32, psz_edit: u32, psz_target: u32, cb_target: u32) -> u32 {
        /// "Values greater than 1 are not feasible."
        const METALEVEL: u32 = 1;
        // A name that cannot be read fails the call: it is not an empty
        // one (round nineteen; one refusal rule).
        if self.guest_read::<u8>(psz_source).is_none() || self.guest_read::<u8>(psz_edit).is_none() { return ERROR_INVALID_PARAMETER; }
        if meta_level != METALEVEL || psz_target == 0 { return ERROR_INVALID_PARAMETER; }
        let source = self.read_guest_string(psz_source);
        let edit = self.read_guest_string(psz_edit);
        debug!("  DosEditName('{}', '{}')", source, edit);
        if [&source, &edit].iter().any(|s| s.contains(['\\', '/', ':'])) { return ERROR_INVALID_NAME; }

        let cp = self.shared.active_codepage.load(std::sync::atomic::Ordering::Relaxed);
        let mut out = super::codepage::cp_encode(&super::names::edit_name(&source, &edit), cp);
        out.push(0);
        if out.len() > cb_target as usize { return ERROR_BUFFER_OVERFLOW; }
        if self.guest_write_bytes(psz_target, &out).is_none() { return ERROR_INVALID_PARAMETER; }
        NO_ERROR
    }

    /// DosSetFileInfo (ordinal 218): set an open file's times
    /// (`FIL_STANDARD`, a `FILESTATUS3`): see [`Self::set_file_status`];
    /// at level 2 (`FIL_QUERYEASIZE`) its extended attributes, as
    /// `DosSetPathInfo` sets them ([`Self::set_eas`]), on the file the
    /// handle was opened by, which must be open for writing (Control Program
    /// Reference). Pipes have no times or EAs to set.
    pub fn dos_set_file_info(&self, hf: u32, level: u32, p_info: u32, cb_info: u32) -> u32 {
        debug!("  DosSetFileInfo(hf={}, level={})", hf, level);
        if let Err(e) = self.may_use_info(hf, true) { return e; }
        if level == FIL_QUERYEASIZE || level == FIL_QUERYEASIZEL {
            return match self.ea_handle(hf) {
                Ok(target) => self.set_eas(target, p_info, cb_info),
                Err(e) => e,
            };
        }
        let status = match self.read_set_status(level, p_info, cb_info) {
            Ok(Some(status)) => status,
            Ok(None) => return NO_ERROR,
            Err(rc) => return rc,
        };
        if self.handle_target(hf) == Some(super::doscalls::HandleTarget::Pipe) { return NO_ERROR; }
        match self.shared.drive_mgr.lock_or_recover().set_file_info(hf, FIL_STANDARD, &status) {
            Ok(()) => NO_ERROR,
            Err(e) => e.0,
        }
    }

    /// DosSetFileMode (ordinal 84): set file attributes.
    ///
    /// Sets the attributes only, as `DosSetPathInfo` with times of 0 / 0
    /// would: `FILE_READONLY` is applied (`vfs_hostdir.rs`), hidden, system
    /// and archive have no host counterpart.
    pub fn dos_set_file_mode(&self, psz_name: u32, attr: u32) -> u32 {
        let name = match self.read_guest_path(psz_name) { Ok(name) => name, Err(e) => return e };
        debug!("  DosSetFileMode('{}', 0x{:04X})", name, attr);
        let status = super::vfs::FileStatus {
            creation_date: 0, creation_time: 0, last_access_date: 0, last_access_time: 0,
            last_write_date: 0, last_write_time: 0, file_size: 0, file_alloc: 0,
            attributes: super::vfs::FileAttribute(attr),
        };
        match self.shared.drive_mgr.lock_or_recover().set_path_info(&name, FIL_STANDARD, &status) {
            Ok(()) => NO_ERROR,
            Err(e) => e.0,
        }
    }

    /// DosSetPathInfo (ordinal 219): set a file's or directory's times by
    /// name, as `DosSetFileInfo` does; at level 2 (`FIL_QUERYEASIZE`) its
    /// extended attributes, from the `EAOP2`'s `FEA2LIST`
    /// ([`Self::set_eas`]). `flOptions` (`DSPI_WRTTHRU`) needs nothing on
    /// the host; its other bits are reserved.
    pub fn dos_set_path_info(&self, psz_name: u32, level: u32, p_info: u32, cb_info: u32, options: u32) -> u32 {
        if options & !DSPI_WRTTHRU != 0 { return ERROR_INVALID_PARAMETER; }
        let name = match self.read_guest_path(psz_name) { Ok(name) => name, Err(e) => return e };
        debug!("  DosSetPathInfo('{}', level={})", name, level);
        if level == FIL_QUERYEASIZE || level == FIL_QUERYEASIZEL {
            return match self.ea_path(&name, super::file_sharing::PathUse::Change) {
                Ok(target) => self.set_eas(Some(target), p_info, cb_info),
                Err(e) => e,
            };
        }
        let status = match self.read_set_status(level, p_info, cb_info) {
            Ok(Some(status)) => status,
            Ok(None) => return NO_ERROR,
            Err(rc) => return rc,
        };
        match self.shared.drive_mgr.lock_or_recover().set_path_info(&name, FIL_STANDARD, &status) {
            Ok(()) => NO_ERROR,
            Err(e) => e.0,
        }
    }

    /// The extended attributes of the `EAOP2` at `p_info` set on `target`
    /// (`None`: a pipe, which takes the list and keeps nothing):
    /// each entry of its `FEA2LIST` (an empty value deletes the EA), in
    /// order. A list that is not well formed sets nothing: its bad entry's
    /// offset goes to `oError` and the result is
    /// `ERROR_EA_LIST_INCONSISTENT` (Control Program Reference; the offset's
    /// base, the list's start, is Warpine's reading); a name none can have
    /// is `ERROR_INVALID_EA_NAME`. One that cannot be set is told the same
    /// way, those before it as they were. A new EA keeps its name as given
    /// (unverified: OS/2 may upper-case it).
    fn set_eas(&self, target: Option<(u8, String)>, p_info: u32, cb_info: u32) -> u32 {
        match self.read_set_eas(p_info, cb_info) {
            Ok(eas) => self.apply_eas(target, eas, p_info),
            Err(e) => e,
        }
    }

    /// The entries of the `FEA2LIST` the `EAOP2` at `p_info` names, checked;
    /// one not well formed puts its offset in `oError` and gives
    /// `ERROR_EA_LIST_INCONSISTENT`.
    pub(crate) fn read_set_eas(&self, p_info: u32, cb_info: u32) -> Result<Vec<super::ea_list::Fea2>, u32> {
        if cb_info < EAOP2_SIZE { return Err(ERROR_INSUFFICIENT_BUFFER); }
        // oError is written whatever happens: checked before any EA is set
        // (ADR-0193 rule 6).
        if !self.guest_output_ok(p_info.wrapping_add(EAOP2_ERROR), 4) { return Err(ERROR_INVALID_PARAMETER); }
        let p_fea = self.guest_read::<u32>(p_info.wrapping_add(EAOP2_FEA2LIST)).filter(|&p| p != 0)
            .ok_or(ERROR_INVALID_PARAMETER)?;
        // cbList first, then that many bytes (never from protected memory).
        let head = self.guest_read_buffer(p_fea, 4).ok_or(ERROR_INVALID_PARAMETER)?;
        let cb_list = (u32::from_le_bytes([head[0], head[1], head[2], head[3]]) as usize).min(super::ea_list::MAX_FEA2_LIST);
        let list = self.guest_read_buffer(p_fea, cb_list.max(4)).ok_or(ERROR_INVALID_PARAMETER)?;
        let told = |offset: u32, rc: u32| { self.write_out::<u32>(p_info.wrapping_add(EAOP2_ERROR), offset); rc };
        let eas = super::ea_list::parse_fea2_list(&list).map_err(|offset| told(offset, ERROR_EA_LIST_INCONSISTENT))?;
        match eas.iter().position(|ea| !super::ea_list::valid_name(&ea.name)) {
            Some(bad) => Err(told(super::ea_list::entry_offset(&list, bad), ERROR_INVALID_EA_NAME)),
            None => Ok(eas),
        }
    }

    /// Set `eas` on `target` in order (an empty value deletes; `None`, a
    /// pipe, keeps nothing) and clear the `EAOP2`'s `oError`.
    pub(crate) fn apply_eas(&self, target: Option<(u8, String)>, eas: Vec<super::ea_list::Fea2>, p_info: u32) -> u32 {
        let cp = self.shared.active_codepage.load(std::sync::atomic::Ordering::Relaxed);
        if let Some((drive, rel)) = target {
            // Checked under the drive lock, written after it (round eight R1).
            let plan = match self.shared.drive_mgr.lock_or_recover().ea_plan(drive, &rel) {
                Ok(p) => p,
                Err(e) => return e.0,
            };
            let eas: Vec<_> = eas.into_iter().map(|ea| super::vfs::EaEntry {
                name: super::codepage::cp_decode(&ea.name, cp),
                flags: if ea.value.is_empty() { 0 } else { ea.flags },
                value: ea.value,
            }).collect();
            if let Err((bad, e)) = plan.set_all(&eas) {
                // The list was read and parsed: it is still the program's.
                let list = self.guest_read::<u32>(p_info.wrapping_add(EAOP2_FEA2LIST))
                    .and_then(|at| self.guest_read_buffer(at, (self.guest_read::<u32>(at)? as usize).min(super::ea_list::MAX_FEA2_LIST)));
                self.write_out::<u32>(p_info.wrapping_add(EAOP2_ERROR), list.map_or(0, |list| super::ea_list::entry_offset(&list, bad)));
                return e.0;
            }
        }
        self.write_out::<u32>(p_info.wrapping_add(EAOP2_ERROR), 0);
        NO_ERROR
    }

    /// The `FILESTATUS3` a set call at `level` passes, checked: `Ok(None)`
    /// for level 2 (`FIL_QUERYEASIZE`, EAs — not set here), an error for a
    /// short buffer, another level or a date or time out of range.
    ///
    /// The access and write times are set; a date and time of 0 / 0 leave
    /// that time unchanged (Control Program Reference). Linux cannot set a
    /// creation time. Of the attributes, `FILE_READONLY` is applied to files
    /// (`vfs_hostdir.rs`); hidden, system and archive have no host
    /// counterpart. Unverified: the error OS/2 gives for an invalid date
    /// (Warpine: `ERROR_INVALID_PARAMETER`).
    fn read_set_status(&self, level: u32, p_info: u32, cb_info: u32)
        -> Result<Option<super::vfs::FileStatus>, u32>
    {
        let size = match level {
            FIL_STANDARD => FILESTATUS3_SIZE,
            FIL_STANDARDL => FILESTATUS3L_SIZE,
            FIL_QUERYEASIZE | FIL_QUERYEASIZEL => return Ok(None),
            _ => return Err(ERROR_INVALID_LEVEL),
        };
        if cb_info < size {
            return Err(ERROR_INSUFFICIENT_BUFFER);
        }
        let b = self.guest_read_bytes(p_info, size as usize).ok_or(ERROR_INVALID_PARAMETER)?;
        let word = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
        let dword = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        let qword = |i: usize| u64::from_le_bytes(b[i..i + 8].try_into().unwrap());
        // FILESTATUS3L: the sizes are LONGLONGs, the attributes after them.
        let (file_size, file_alloc, attrs) = if level == FIL_STANDARDL {
            (qword(12), qword(20), dword(28))
        } else {
            (dword(12) as u64, dword(16) as u64, dword(20))
        };
        let status = super::vfs::FileStatus {
            creation_date: word(0),
            creation_time: word(2),
            last_access_date: word(4),
            last_access_time: word(6),
            last_write_date: word(8),
            last_write_time: word(10),
            file_size,
            file_alloc,
            attributes: super::vfs::FileAttribute(attrs),
        };
        let pairs = [(status.creation_date, status.creation_time),
                     (status.last_access_date, status.last_access_time),
                     (status.last_write_date, status.last_write_time)];
        if pairs.iter().any(|&(d, t)| clock::fdate_request(d, t) == clock::FileTimeRequest::Invalid) {
            return Err(ERROR_INVALID_PARAMETER);
        }
        Ok(Some(status))
    }

    /// DosQueryFHState (ordinal 276): the open mode of a handle, with the
    /// flags `DosSetFHState` changed since: access, sharing,
    /// `OPEN_FLAGS_NOINHERIT` and so on.
    pub fn dos_query_fh_state(&self, hf: u32, p_mode: u32) -> u32 {
        debug!("  DosQueryFHState(hf={})", hf);
        let Some(state) = self.fh_state(hf) else { return ERROR_INVALID_HANDLE };
        match self.guest_write::<u32>(p_mode, state) { Some(()) => NO_ERROR, None => ERROR_INVALID_PARAMETER }
    }

    /// The state of open handle `hf`: a pipe's, a file's or the console's.
    pub(crate) fn fh_state(&self, hf: u32) -> Option<u32> {
        let pipe = self.shared.handle_mgr.lock_or_recover().entry(hf).map(|e| e.fh_state);
        pipe.or_else(|| self.shared.drive_mgr.lock_or_recover().fh_state(hf))
    }

    /// DosSetFHState (ordinal 221): set the flags of a handle:
    /// `OPEN_FLAGS_NOINHERIT` (it is not passed to child processes),
    /// `_WRITE_THROUGH` (a write waits for the disk), `_FAIL_ON_ERROR` and
    /// `_NO_CACHE` (kept; nothing in Warpine depends on them). Any other
    /// bit, so also the access and sharing modes `DosQueryFHState` tells,
    /// is `ERROR_INVALID_PARAMETER` (Control Program Reference).
    pub fn dos_set_fh_state(&self, hf: u32, mode: u32) -> u32 {
        debug!("  DosSetFHState(hf={}, mode=0x{:04X})", hf, mode);
        let Some(state) = self.fh_state(hf) else { return ERROR_INVALID_HANDLE };
        if mode & !FH_STATE_SETTABLE != 0 { return ERROR_INVALID_PARAMETER; }
        let state = (state & !FH_STATE_SETTABLE) | mode;
        match self.shared.handle_mgr.lock_or_recover().entry_mut(hf) {
            Some(e) => e.fh_state = state,
            None => self.shared.drive_mgr.lock_or_recover().set_fh_state(hf, state),
        }
        NO_ERROR
    }

    /// DosQueryFSInfo (ordinal 278): query filesystem allocation or volume info.
    ///
    /// drive: 0 = default, 1 = A:, 2 = B:, 3 = C:, …
    /// level 1 → FSALLOCATE (18 bytes); level 2 → FSINFO (volume label, 16+ bytes).
    pub fn dos_query_fs_info(&self, drive: u32, level: u32, p_buf: u32, cb_buf: u32) -> u32 {
        debug!("  DosQueryFSInfo(drive={}, level={})", drive, level);
        // Resolve drive index (0 = current default)
        // 1 = A: … 26 = Z: (code review 2026-12-04: 259 was cut to C:).
        let drive_idx = if drive == 0 {
            self.shared.drive_mgr.lock_or_recover().current_disk()
        } else {
            match u8::try_from(drive - 1) {
                Ok(d) if d < 26 => d,
                _ => return ERROR_INVALID_DRIVE,
            }
        };

        let dm = self.shared.drive_mgr.lock_or_recover();

        match level {
            1 => {
                // FSALLOCATE: idFileSystem(4) + cSectorUnit(4) + cUnit(4) + cUnitAvail(4) + cbSector(2) = 18 bytes
                if cb_buf < 18 { return ERROR_BUFFER_OVERFLOW; }
                let info = match dm.backend(drive_idx) {
                    Ok(b) => match b.query_fs_info_alloc() {
                        Ok(i) => i,
                        Err(e) => return e.0,
                    },
                    Err(e) => return e.0,
                };
                // One write of the whole structure; a query whose buffer
                // cannot take it fails (ADR-0193 rule 6).
                let mut out = Vec::with_capacity(18);
                for v in [info.id_filesystem, info.sectors_per_unit, info.total_units, info.available_units] {
                    out.extend(v.to_le_bytes());
                }
                out.extend(info.bytes_per_sector.to_le_bytes());
                if self.guest_write_bytes(p_buf, &out).is_none() { return ERROR_INVALID_PARAMETER; }
                NO_ERROR
            }
            2 => {
                // FSINFO: ulVSN(4) + vol(1-byte len + up-to-11 chars + NUL) = 17 bytes min
                if cb_buf < 17 { return ERROR_BUFFER_OVERFLOW; }
                let info = match dm.backend(drive_idx) {
                    Ok(b) => match b.query_fs_info_volume() {
                        Ok(i) => i,
                        Err(e) => return e.0,
                    },
                    Err(e) => return e.0,
                };
                // Without the blanks at its end, as the program writes text.
                let label = super::codepage::cp_encode(info.label.trim_end_matches(' '), self.process_codepage());
                let label_len = label.len().min(crate::loader::vfs::MAX_VOLUME_LABEL) as u8;
                // The serial number, the label's length, the label and its
                // NUL, in one write.
                let mut out = info.serial_number.to_le_bytes().to_vec();
                out.push(label_len);
                out.extend_from_slice(&label[..label_len as usize]);
                out.push(0);
                if self.guest_write_bytes(p_buf, &out).is_none() { return ERROR_INVALID_PARAMETER; }
                NO_ERROR
            }
            _ => ERROR_INVALID_LEVEL,
        }
    }

    /// DosSetFSInfo (ordinal 222): level 2 (`FSIL_VOLSER`) sets the drive's
    /// volume label from a `VOLUMELABEL` (a count byte, then the label),
    /// as the Control Program Reference describes; level 1 cannot be set
    /// (`ERROR_INVALID_LEVEL`). The rules are `DriveManager::set_label`'s.
    pub fn dos_set_fs_info(&self, drive: u32, level: u32, p_buf: u32, cb_buf: u32) -> u32 {
        debug!("  DosSetFSInfo(drive={}, level={})", drive, level);
        if level != FSIL_VOLSER { return ERROR_INVALID_LEVEL; }
        if cb_buf == 0 { return ERROR_INSUFFICIENT_BUFFER; }
        if p_buf == 0 { return ERROR_INVALID_PARAMETER; }
        let Some(cch) = self.guest_read::<u8>(p_buf) else { return ERROR_INVALID_PARAMETER };
        if cch as usize > crate::loader::vfs::MAX_VOLUME_LABEL { return ERROR_LABEL_TOO_LONG; }
        if cb_buf < 1 + u32::from(cch) { return ERROR_INSUFFICIENT_BUFFER; }
        let Some(raw) = self.guest_read_bytes(p_buf.wrapping_add(1), cch as usize) else { return ERROR_INVALID_PARAMETER };
        // Up to a NUL, as a C string the count includes.
        let raw = &raw[..raw.iter().position(|&b| b == 0).unwrap_or(raw.len())];
        let label = super::codepage::cp_decode(raw, self.process_codepage());
        let drive_idx = if drive == 0 {
            self.shared.drive_mgr.lock_or_recover().current_disk()
        } else {
            match u8::try_from(drive - 1) {
                Ok(d) if d < 26 => d,
                _ => return ERROR_INVALID_DRIVE,
            }
        };
        match self.shared.drive_mgr.lock_or_recover().set_label(drive_idx, &label) {
            Ok(()) => NO_ERROR,
            Err(e) => e.0,
        }
    }

    /// What `DosQueryFSAttach` is asked about: its `iType`, name and file
    /// system driver. The lists count from 1; a drive's place in its list is
    /// no drive number (the Control Program Reference: the mapping is
    /// volatile), so an unattached letter takes none.
    fn fs_attachment(&self, psz_dev: u32, ordinal: u32, level: u32) -> Result<(u16, String, String), u32> {
        let nth = |ordinal: u32| (ordinal as usize).checked_sub(1).ok_or(ERROR_NO_MORE_ITEMS);
        let device = |name: &str| (FSAT_CHARDEV, format!("{DEVICE_DIR}{name}"), String::new());
        let drive = |d: u8| {
            let dm = self.shared.drive_mgr.lock_or_recover();
            dm.backend(d).ok().map(|b| (FSAT_LOCALDRV, format!("{}:", (b'A' + d) as char), b.fs_name().to_string()))
        };
        match level {
            FSAIL_QUERYNAME => {
                let name = if psz_dev != 0 { self.read_guest_string(psz_dev) } else { String::new() };
                if let Some(dev) = name.get(..DEVICE_DIR.len()).filter(|p| p.eq_ignore_ascii_case(DEVICE_DIR)) {
                    return ATTACHED_DEVICES.iter().find(|d| d.eq_ignore_ascii_case(&name[dev.len()..]))
                        .map(|d| device(d)).ok_or(ERROR_INVALID_DRIVE);
                }
                // A letter, not "1:" (code review 2026-12-04: it underflowed).
                match name.as_bytes() {
                    [letter, b':', ..] if letter.is_ascii_alphabetic() =>
                        drive(letter.to_ascii_uppercase() - b'A').ok_or(ERROR_INVALID_DRIVE),
                    _ => Err(ERROR_INVALID_DRIVE),
                }
            }
            FSAIL_DEVNUMBER => ATTACHED_DEVICES.get(nth(ordinal)?).map(|d| device(d)).ok_or(ERROR_NO_MORE_ITEMS),
            FSAIL_DRVNUMBER => (0..DRIVE_LETTERS).filter_map(drive).nth(nth(ordinal)?).ok_or(ERROR_NO_MORE_ITEMS),
            _ => Err(ERROR_INVALID_LEVEL),
        }
    }

    /// DosQueryFSAttach (ordinal 277): what a drive or character device is
    /// attached to, by name or by its place in the list of drives or devices.
    ///
    /// OS/2 signature: DosQueryFSAttach(pszDevName, ulOrdinal, ulFSAInfoLevel, pfsqb, pcbBuf)
    /// Returns FSQBUFFER2 (`os2/dos.h`): four USHORTs (iType, cbName,
    /// cbFSDName, cbFSAData), then szName, szFSDName and rgFSAData, each
    /// name with its NUL; not the 1.x FSQBUFFER, whose lengths come
    /// before each name.
    pub fn dos_query_fs_attach(&self, psz_dev: u32, ordinal: u32, level: u32, p_buf: u32, pcb_buf: u32) -> u32 {
        debug!("  DosQueryFSAttach({psz_dev:#x}, {ordinal}, level={level})");
        let (kind, dev_name, fsd_name) = match self.fs_attachment(psz_dev, ordinal, level) {
            Ok(a) => a,
            Err(rc) => return rc,
        };
        let dev_name_bytes = dev_name.as_bytes();
        let fsd_name_bytes = fsd_name.as_bytes();

        // FSQBUFFER2 layout: fixed header (8 bytes) + szName + szFSDName
        let total_size = 8 + dev_name_bytes.len() + 1 + fsd_name_bytes.len() + 1;

        // Both outputs are checked before either is written (ADR-0193
        // rule 6).
        if pcb_buf != 0 && !self.guest_output_ok(pcb_buf, 4) { return ERROR_INVALID_PARAMETER; }
        if pcb_buf != 0 {
            let buf_avail = self.guest_read::<u32>(pcb_buf).unwrap_or(0) as usize;
            if buf_avail < total_size {
                self.write_out::<u32>(pcb_buf, total_size as u32);
                return ERROR_BUFFER_OVERFLOW;
            }
        }
        if p_buf != 0 && !self.guest_output_ok(p_buf, total_size) { return ERROR_INVALID_PARAMETER; }
        if pcb_buf != 0 { self.write_out::<u32>(pcb_buf, total_size as u32); }

        if p_buf != 0 {
            // FSQBUFFER2: iType, cbName, cbFSDName,
            // cbFSAData 0, then szName and szFSDName with their NULs.
            let mut out = Vec::with_capacity(total_size);
            for v in [kind, dev_name_bytes.len() as u16, fsd_name_bytes.len() as u16, 0] {
                out.extend(v.to_le_bytes());
            }
            out.extend_from_slice(dev_name_bytes);
            out.push(0);
            out.extend_from_slice(fsd_name_bytes);
            out.push(0);
            self.write_out_bytes(p_buf, &out);
        }

        NO_ERROR
    }

    /// DosQueryVerify: the verify flag `DosSetVerify` (or CMD's `VERIFY`)
    /// set. `ERROR_INVALID_PARAMETER` for a NULL or unwritable pointer.
    pub fn dos_query_verify(&self, p_flag: u32) -> u32 {
        let on = self.shared.verify.load(std::sync::atomic::Ordering::Relaxed);
        if p_flag == 0 || self.guest_write::<u32>(p_flag, on as u32).is_none() {
            return ERROR_INVALID_PARAMETER;
        }
        NO_ERROR
    }

    /// DosSetVerify: set the verify flag (1 on, 0 off; others
    /// `ERROR_INVALID_VERIFY_SWITCH`). Warpine's writes are not read back
    /// either way: the host's file system checks them.
    pub fn dos_set_verify(&self, flag: u32) -> u32 {
        if flag > 1 { return ERROR_INVALID_VERIFY_SWITCH; }
        self.shared.verify.store(flag == 1, std::sync::atomic::Ordering::Relaxed);
        NO_ERROR
    }

    // ── Step 6: Device I/O Stubs ──

    /// DosDevIOCtl (ordinal 284): device I/O control.
    #[allow(clippy::too_many_arguments)]
    pub fn dos_dev_ioctl(&self, hdev: u32, category: u32, function: u32, _p_params: u32, _cb_params: u32,
                         _pcb_params: u32, _p_data: u32, _cb_data: u32, _pcb_data: u32) -> u32 {
        /// No handle: the function is for a drive its parameters name.
        const NO_DEVICE: u32 = 0xFFFF_FFFF;
        debug!("  DosDevIOCtl(hdev={}, cat={}, func={})", hdev, category, function);
        if hdev != NO_DEVICE && self.handle_target(hdev).is_none() { return ERROR_INVALID_HANDLE; }
        ERROR_INVALID_FUNCTION
    }

    /// DosFSCtl (ordinal 285): the request finds its file system as the
    /// Control Program Reference says; of the functions, only
    /// `FSCTL_MAX_EASIZE` is there, whose answer is the lists' own limit
    /// (`ea_list.rs`). The others are `ERROR_INVALID_FUNCTION`.
    #[allow(clippy::too_many_arguments)]
    pub fn dos_fs_ctl(&self, p_data: u32, cb_data: u32, pcb_data: u32, function: u32, psz_route: u32, hf: u32, method: u32) -> u32 {
        /// What the handle has to be when it is not asked for.
        const NO_HANDLE: u32 = 0xFFFF_FFFF;
        debug!("  DosFSCtl(function={function}, hf={hf}, method={method})");
        match method {
            FSCTL_HANDLE if self.handle_target(hf).is_none() => return ERROR_INVALID_HANDLE,
            FSCTL_HANDLE if psz_route != 0 => return ERROR_INVALID_PARAMETER,
            FSCTL_HANDLE => {}
            FSCTL_PATHNAME | FSCTL_FSDNAME if hf != NO_HANDLE => return ERROR_INVALID_PARAMETER,
            FSCTL_PATHNAME | FSCTL_FSDNAME => {
                let route = match self.read_guest_path(psz_route) { Ok(route) => route, Err(e) => return e };
                let dm = self.shared.drive_mgr.lock_or_recover();
                if method == FSCTL_PATHNAME {
                    if let Err(e) = dm.resolve_path(&route) { return e.0; }
                } else if !(0..DRIVE_LETTERS).filter_map(|d| dm.backend(d).ok()).any(|b| b.fs_name().eq_ignore_ascii_case(&route)) {
                    return ERROR_INVALID_FSD_NAME;
                }
            }
            _ => return ERROR_INVALID_LEVEL,
        }
        if function != FSCTL_MAX_EASIZE { return ERROR_INVALID_FUNCTION; }
        // EASIZEBUF: a USHORT, and a ULONG on its own boundary.
        let mut sizes = u32::from(u16::MAX).to_le_bytes().to_vec();
        sizes.extend((super::ea_list::MAX_FEA2_LIST as u32).to_le_bytes());
        let room = cb_data as usize >= sizes.len();
        if pcb_data == 0 || (room && (p_data == 0 || !self.guest_output_ok(p_data, sizes.len())))
            || self.guest_write::<u32>(pcb_data, sizes.len() as u32).is_none() { return ERROR_INVALID_PARAMETER; }
        if !room { return ERROR_BUFFER_OVERFLOW; }
        self.write_out_bytes(p_data, &sizes);
        NO_ERROR
    }

    /// DosShutdown (ordinal 415): Warpine does not shut the host's file
    /// systems down, and says so. Its argument is reserved.
    pub fn dos_shutdown(&self, reserved: u32) -> u32 {
        if reserved != 0 { ERROR_INVALID_PARAMETER } else { ERROR_INVALID_FUNCTION }
    }

    /// DosDevConfig (ordinal 231): get device configuration.
    pub fn dos_dev_config(&self, p_info: u32, item: u32) -> u32 {
        debug!("  DosDevConfig(item={})", item);
        let val: u8 = match item {
            0 => 0, // number of printers
            1 => 0, // number of RS232 ports
            2 => 0, // number of diskette drives
            3 => 1, // math coprocessor present
            4 => 0, // PC submodel type
            5 => 0, // PC model type
            6 => 1, // the primary display is no monochrome one
            _ => return ERROR_INVALID_PARAMETER,
        };
        if p_info == 0 || self.guest_write::<u8>(p_info, val).is_none() { return ERROR_INVALID_PARAMETER; }
        NO_ERROR
    }

    // ── Step 7: Semaphore Extensions ──

    /// DosOpenEventSem (ordinal 325): open an event semaphore by name or handle.
    pub fn dos_open_event_sem(&self, psz_name: u32, phev: u32) -> u32 {
        self.open_sem(super::ipc::SemKind::Event, psz_name, phev)
    }

    /// DosOpenMutexSem (ordinal 332): open a mutex semaphore by name or handle.
    pub fn dos_open_mutex_sem(&self, psz_name: u32, phmtx: u32) -> u32 {
        self.open_sem(super::ipc::SemKind::Mutex, psz_name, phmtx)
    }

    // ── System Information (needed by 4OS2 init, also used by Subsystem 2) ──

    /// DosQuerySysInfo (ordinal 348): query system information.
    /// Returns an array of ULONG values for QSV_* indexes iStart through iLast.
    pub(crate) fn dos_query_sys_info(&self, i_start: u32, i_last: u32, p_buf: super::guest_ptr::GuestPtr, cb_buf: u32) -> u32 {
        debug!("  DosQuerySysInfo(iStart={}, iLast={})", i_start, i_last);
        if i_start == 0 || i_last < i_start {
            return ERROR_INVALID_PARAMETER;
        }
        // Past the last index (code review 2026-12-04: 0xFFFFFFFF looped
        // four billion times).
        if i_last > QSV_MAX {
            return ERROR_INVALID_PARAMETER;
        }
        let count = i_last - i_start + 1;
        if cb_buf < count * 4 {
            return ERROR_BUFFER_OVERFLOW;
        }
        if p_buf.checked_add(u64::from(count) * 4).is_none() {
            return ERROR_INVALID_PARAMETER;
        }
        // One reading for both halves, so they cannot straddle a carry.
        let time = self.shared.clock.now_secs().max(0) as u64;
        let mut out = Vec::with_capacity(count as usize * 4);
        for idx in i_start..=i_last {
            let val: u32 = match idx {
                QSV_MAX_PATH_LENGTH => 260,
                QSV_MAX_TEXT_SESSIONS => 16,
                QSV_MAX_PM_SESSIONS => 16,
                QSV_MAX_VDM_SESSIONS => 0,
                QSV_BOOT_DRIVE => 3,         // C: (1=A, 2=B, 3=C)
                QSV_DYN_PRI_VARIATION => 1,
                QSV_MAX_WAIT => self.shared.config_sys().max_wait(), // seconds, CONFIG.SYS MAXWAIT=
                QSV_MIN_SLICE => 32,         // milliseconds
                QSV_MAX_SLICE => 248,        // milliseconds
                QSV_PAGE_SIZE => 4096,
                QSV_VERSION_MAJOR => OS2_VERSION_MAJOR,     // OS/2 Warp 4.5 (major=20, minor=45 → "4.50")
                QSV_VERSION_MINOR => OS2_VERSION_MINOR,     // SetOSVersion(): minor≥40 → "4.XX" branch
                QSV_VERSION_REVISION => 0,
                QSV_MS_COUNT => ms_count(),
                // The session clock (clock.rs): past 2106 the low half wraps
                // and the high half counts on.
                QSV_TIME_LOW => time as u32,
                QSV_TIME_HIGH => (time >> 32) as u32,
                QSV_TOTPHYSMEM => 128 * 1024 * 1024,
                QSV_TOTRESMEM => 16 * 1024 * 1024,
                QSV_TOTAVAILMEM => 96 * 1024 * 1024,
                QSV_MAXPRMEM => 512 * 1024 * 1024, // max private memory
                QSV_MAXSHMEM => SHARED_ARENA_SIZE, // the shared arena
                // Tenths of a millisecond (Control Program Reference).
                QSV_TIMER_INTERVAL => DOS_TIMER_TICK_MS * 10,
                QSV_MAX_COMP_LENGTH => 255,
                _ => 0, // unknown index
            };
            out.extend(val.to_le_bytes());
        }
        // One write; a buffer that cannot take it fails the query
        // (ADR-0193 rule 6). A WE program's buffer may lie past 4 GB (a
        // native call, ADR-0213).
        if self.write_bytes_at(p_buf, &out).is_none() { return ERROR_INVALID_PARAMETER; }
        NO_ERROR
    }

    /// DosGetDateTime (ordinal 230): the current date and time of the
    /// session clock (`clock.rs`) in local time.
    ///
    /// `DATETIME` (12 bytes): hours, minutes, seconds, hundredths, day,
    /// month (UCHARs), year (USHORT), timezone (SHORT, minutes **west** of
    /// UTC — "positive if it is earlier than GMT", Control Program
    /// Reference), weekday (UCHAR, 0 = Sunday).
    pub fn dos_get_date_time(&self, p_dt: u32) -> u32 {
        debug!("  DosGetDateTime");
        if p_dt == 0 { return ERROR_INVALID_PARAMETER; }
        let ms = self.shared.clock.now_ms();
        let Some(lt) = clock::unix_to_local(ms.div_euclid(1000)) else {
            return ERROR_INVALID_PARAMETER;
        };
        let hundredths = (ms.rem_euclid(1000) / 10) as u8;
        self.write_datetime(p_dt, &lt, hundredths)
    }

    /// Write `lt` as a `DATETIME` at `p_dt`. The year is clamped to the
    /// `USHORT`.
    pub(crate) fn write_datetime(&self, p_dt: u32, lt: &clock::LocalTime, hundredths: u8) -> u32 {
        let mut b = [0u8; DATETIME_SIZE as usize];
        b[0] = lt.hours;
        b[1] = lt.minutes;
        b[2] = lt.seconds;
        b[3] = hundredths;
        b[4] = lt.day;
        b[5] = lt.month;
        b[6..8].copy_from_slice(&(lt.year.clamp(0, u16::MAX as i32) as u16).to_le_bytes());
        b[8..10].copy_from_slice(&lt.os2_timezone().to_le_bytes());
        b[10] = lt.weekday;
        match self.guest_write_bytes(p_dt, &b) {
            Some(()) => NO_ERROR,
            None => ERROR_INVALID_PARAMETER,
        }
    }

    /// Read a `DATETIME` at `p_dt`: the date and time and the hundredths,
    /// `None` when it is not readable.
    pub(crate) fn read_datetime(&self, p_dt: u32) -> Option<(clock::LocalTime, u8)> {
        let b = self.guest_read_bytes(p_dt, DATETIME_SIZE as usize)?;
        let year = i32::from(u16::from_le_bytes([b[6], b[7]]));
        Some((clock::LocalTime::new(year, b[5], b[4], b[0], b[1], b[2]), b[3]))
    }

    /// DosSetDateTime (ordinal 292): set the date and time. Warpine cannot
    /// set the host's clock; it moves the session clock of this process and
    /// the children it starts afterwards (`clock.rs`, ADR-0039).
    ///
    /// A field out of range, or a year outside 1980–9999, is
    /// `ERROR_TS_DATETIME`. The weekday and time zone are not used (the
    /// host's time zone stays in force).
    pub fn dos_set_date_time(&self, p_dt: u32) -> u32 {
        let Some((lt, hundredths)) = (p_dt != 0).then(|| self.read_datetime(p_dt)).flatten() else {
            return ERROR_INVALID_PARAMETER;
        };
        debug!("  DosSetDateTime({lt:?})");
        let secs = match time_to_set(&lt, hundredths, super::inherit::guest_read_only()) { Ok(secs) => secs, Err(e) => return e };
        self.shared.clock.set_now_ms(secs.saturating_mul(1000) + i64::from(hundredths) * 10);
        NO_ERROR
    }

    // ── Step 10: Thread / Environment / LIBPATH ──

    /// DosKillThread (ordinal 111): end another thread of the process.
    ///
    /// OS/2 signature: DosKillThread(TID tid)
    ///
    /// The thread is flagged and ends like `DosExit(EXIT_THREAD)` when it
    /// next leaves the guest: at once if it runs guest code (its vCPU is
    /// kicked), after the call if it is blocked in one. A suspended thread
    /// ends when it is resumed. The calling thread itself and threads that
    /// do not run give `ERROR_INVALID_THREADID`. With thread 1 the process
    /// ends, as by its `DosExit` (exit code 0, unverified).
    pub fn dos_kill_thread(&self, vcpu_id: u32, tid: u32) -> u32 {
        debug!("  DosKillThread(tid={})", tid);
        let caller = super::threads::tid_of_vcpu(vcpu_id);
        let mut table = self.shared.threads.table.lock_or_recover();
        if tid == super::threads::MAIN_TID && caller != tid && table.is_running(tid) {
            drop(table);
            super::signals::request_termination(&self.shared, 0, TC_EXIT);
            return NO_ERROR;
        }
        if table.kill(caller, tid) {
            table.kick(tid);
            drop(table);
            // A thread held by the caller's critical section ends now, and
            // one waiting for a key looks at once (it waits up to a second).
            self.shared.threads.wake_crit_waiters();
            self.shared.kbd_cond.notify_all();
            NO_ERROR
        } else {
            ERROR_INVALID_THREADID
        }
    }

    /// DosSuspendThread (ordinal 238): stop another thread of the process
    /// until `DosResumeThread`. Suspensions count: each needs a resume.
    /// A thread running guest code stops at once (its vCPU is kicked), one
    /// blocked in a call when the call returns. Not the calling thread;
    /// threads that do not run give `ERROR_INVALID_THREADID`.
    pub fn dos_suspend_thread(&self, vcpu_id: u32, tid: u32) -> u32 {
        debug!("  DosSuspendThread(tid={})", tid);
        self.shared.threads.suspend(super::threads::tid_of_vcpu(vcpu_id), tid)
    }

    /// DosResumeThread (ordinal 237): undo one `DosSuspendThread`;
    /// `ERROR_NOT_FROZEN` if the thread is not suspended.
    pub fn dos_resume_thread(&self, tid: u32) -> u32 {
        debug!("  DosResumeThread(tid={})", tid);
        self.shared.threads.resume(tid)
    }

    /// DosScanEnv (ordinal 227): scan the process environment for a variable.
    ///
    /// OS/2 signature: DosScanEnv(PCSZ pszName, PCSZ *ppszValue)
    ///
    /// Reads the environment block pointed to by PIB.pib_pchenv (PIB+0x10),
    /// which is a sequence of `NAME=VALUE\0` strings terminated by an extra
    /// `\0`.  On success, writes the guest pointer to the value substring
    /// into *ppszValue and returns NO_ERROR.
    pub fn dos_scan_env(&self, psz_name: u32, pp_value: u32) -> u32 {
        /// Longest variable name looked for.
        const MAX_ENV_NAME: usize = 1024;
        let Some(name) = self.guest_cstr(psz_name, MAX_ENV_NAME) else { return ERROR_INVALID_PARAMETER };
        debug!("  DosScanEnv('{}')", String::from_utf8_lossy(&name));
        if name.is_empty() { return ERROR_ENVVAR_NOT_FOUND; }
        match self.environment_entry(&name) {
            Some((value_at, _)) if self.guest_write::<u32>(pp_value, value_at).is_some() => NO_ERROR,
            Some(_) => ERROR_INVALID_PARAMETER,
            None => ERROR_ENVVAR_NOT_FOUND,
        }
    }

    /// DosSetExtLIBPATH (ordinal 873): the path searched before
    /// (`BEGIN_LIBPATH`) or after (`END_LIBPATH`) LIBPATH for DLLs, for this
    /// process and the children it starts afterwards (`inherit.rs`). In the
    /// new value `%BeginLIBPATH%` and `%EndLIBPATH%` (any case) stand for
    /// the current settings; NULL or an empty string removes it. At most
    /// 1024 bytes: a longer value is `ERROR_INVALID_PARAMETER`, and one that
    /// grows past that by the expansion `ERROR_NOT_ENOUGH_MEMORY`
    /// (unverified). A character no path has is `ERROR_BAD_PATHNAME`.
    pub fn dos_set_ext_libpath(&self, psz_path: u32, flags: u32) -> u32 {
        use super::inherit::MAX_EXT_LIBPATH;
        if psz_path != 0 && self.guest_read::<u8>(psz_path).is_none() { return ERROR_INVALID_PARAMETER; }
        let path = if psz_path != 0 { self.read_guest_string(psz_path) } else { String::new() };
        debug!("  DosSetExtLIBPATH('{}', flags={})", path, flags);
        let target = match flags {
            BEGIN_LIBPATH => &self.shared.begin_libpath,
            END_LIBPATH => &self.shared.end_libpath,
            _ => return ERROR_INVALID_PARAMETER,
        };
        if path.len() > MAX_EXT_LIBPATH { return ERROR_INVALID_PARAMETER; }
        // No directory has such a name.
        if path.chars().any(|c| c.is_control() || "\"<>|*?".contains(c)) { return ERROR_BAD_PATHNAME; }
        let begin = self.shared.begin_libpath.lock_or_recover().clone();
        let end = self.shared.end_libpath.lock_or_recover().clone();
        let expanded = expand_ext_libpath(&path, &begin, &end);
        if expanded.len() > MAX_EXT_LIBPATH { return ERROR_NOT_ENOUGH_MEMORY; }
        *target.lock_or_recover() = expanded;
        NO_ERROR
    }

    /// DosQueryExtLIBPATH (ordinal 874): query extended LIBPATH prefix or suffix.
    ///
    /// OS/2 signature: DosQueryExtLIBPATH(PSZ pszExtLIBPATH, ULONG flags)
    ///
    /// The caller provides a pre-allocated buffer of at least CCHMAXPATH (260)
    /// bytes at pszExtLIBPATH.  Writes the stored path as a NUL-terminated
    /// string.
    pub(crate) fn dos_query_ext_libpath(&self, psz_path: super::guest_ptr::GuestPtr, flags: u32) -> u32 {
        debug!("  DosQueryExtLIBPATH(flags={})", flags);
        if psz_path.is_null() { return ERROR_INVALID_PARAMETER; }
        let stored = match flags {
            BEGIN_LIBPATH => self.shared.begin_libpath.lock_or_recover().clone(),
            END_LIBPATH   => self.shared.end_libpath.lock_or_recover().clone(),
            _             => return ERROR_INVALID_PARAMETER,
        };
        // In the codepage it was set in, NUL-terminated.
        let cp = self.shared.active_codepage.load(std::sync::atomic::Ordering::Relaxed);
        let mut bytes = super::codepage::cp_encode(&stored, cp);
        bytes.push(0);
        match self.write_bytes_at(psz_path, &bytes) {
            Some(()) => NO_ERROR,
            None => ERROR_INVALID_PARAMETER,
        }
    }

    /// DosSysCtl (ordinal 876): no public document describes it. What is
    /// known is one use, LIBCn's (its os2emx.h): function 2 answers whether a debugger runs
    /// the process, the answer in the return value. Here it is always no
    /// (ADR-0218, unverified): `DosDebug` debugs nothing yet, and Warpine's own
    /// debugger (`--gdb`) sees a fault without the program's help.
    pub(crate) fn dos_sys_ctl(&self, function: u32) -> u32 {
        match function {
            DOSSYSCTL_AM_I_DEBUGGED => 0,
            _ => ERROR_INVALID_FUNCTION,
        }
    }
}

/// `DosSysCtl`'s function asking whether the process is being debugged.
const DOSSYSCTL_AM_I_DEBUGGED: u32 = 2;

/// `QSV_MS_COUNT`: milliseconds since the host booted, truncated to 32 bits
/// so it wraps like the OS/2 counter.
pub(crate) fn ms_count() -> u32 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `ts` is a valid, writable timespec; CLOCK_MONOTONIC always exists.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts); }
    (ts.tv_sec as u64).wrapping_mul(1000).wrapping_add(ts.tv_nsec as u64 / 1_000_000) as u32
}


/// `value` with `%BeginLIBPATH%` and `%EndLIBPATH%` (letters in any case)
/// replaced by `begin` and `end` (`DosSetExtLIBPATH`).
fn expand_ext_libpath(value: &str, begin: &str, end: &str) -> String {
    const BEGIN: &str = "%BEGINLIBPATH%";
    const END: &str = "%ENDLIBPATH%";
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(at) = rest.find('%') {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        let starts = |sym: &str| tail.len() >= sym.len() && tail.is_char_boundary(sym.len())
            && tail[..sym.len()].eq_ignore_ascii_case(sym);
        if starts(BEGIN) {
            out.push_str(begin);
            rest = &tail[BEGIN.len()..];
        } else if starts(END) {
            out.push_str(end);
            rest = &tail[END.len()..];
        } else {
            out.push('%');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    out
}

/// Upper-case `buf` in place in codepage `cp` (`DosMapCase`): SBCS bytes
/// by `cp_map_case_upper`; a DBCS lead and its trail decoded, upper-cased
/// as one Unicode character when that maps to one, and re-encoded as a
/// pair; an orphaned lead at the end left as it is.
pub(super) fn map_case_bytes(buf: &mut [u8], cp: u32) {
    use super::codepage::{cp_map_case_upper, decode_dbcs};
    use super::locale::is_dbcs_lead_byte;
    let mut i = 0;
    while i < buf.len() {
        let b = buf[i];
        if is_dbcs_lead_byte(b, cp) && i + 1 < buf.len() {
            let ch = decode_dbcs(b, buf[i + 1], cp);
            if ch != '\u{FFFD}' {
                let mut upper_it = ch.to_uppercase();
                let upper_ch = upper_it.next().unwrap_or(ch);
                if upper_it.next().is_none() && upper_ch != ch {
                    let encoded = super::codepage::cp_encode(&upper_ch.to_string(), cp);
                    if let [lead, trail] = encoded[..] { (buf[i], buf[i + 1]) = (lead, trail); }
                }
            }
            i += 2;
            continue;
        }
        buf[i] = cp_map_case_upper(b, cp);
        i += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::super::Loader;
    use super::{clock, time_to_set};
    use super::super::mutex_ext::MutexExt;

    use super::super::constants::*;

    /// ADR-0193 rule 6, round five: an output the call cannot write fails
    /// it with ERROR_INVALID_PARAMETER, and nothing changes: no country
    /// information half written, no module counted, no buffer mapped, no
    /// file-system query answered.
    #[test]
    fn unwritable_outputs_fail_nls_module_and_fs_calls() {
        let loader = Loader::new_mock();
        let unwritable = GDT_BASE;
        let buf = loader.alloc_zeroed(0x100).expect("guest memory");
        // DosQueryCtryInfo: neither the structure nor *pcbActual is written.
        loader.guest_write::<u32>(buf, 0xAAAA).unwrap();
        assert_eq!(loader.dos_query_ctry_info(44, 0, unwritable, buf), ERROR_INVALID_PARAMETER);
        assert_eq!(loader.guest_read::<u32>(buf), Some(0xAAAA), "*pcbActual untouched");
        assert_eq!(loader.dos_query_ctry_info(44, 0, buf.wrapping_add(8), unwritable), ERROR_INVALID_PARAMETER);
        assert_eq!(loader.guest_read::<u32>(buf.wrapping_add(8)), Some(0), "the structure untouched");
        // DosLoadModule of a built-in module: not registered.
        loader.guest_write_bytes(buf.wrapping_add(0x40), b"PMWIN\0").unwrap();
        let rc = loader.dos_load_module(0, 0, buf.wrapping_add(0x40), unwritable);
        assert!(matches!(rc, super::super::ApiResult::Normal(ERROR_INVALID_PARAMETER)), "{rc:?}");
        assert!(loader.shared.dll_mgr.lock_or_recover().find_by_name("PMWIN").is_none(), "no module counted");
        // DosMapCase: the buffer is all or nothing.
        assert_eq!(loader.dos_map_case(4, 0, super::super::guest_ptr::GuestPtr::narrow(unwritable)), ERROR_INVALID_PARAMETER);
        // DosQueryFSInfo and DosDevConfig: queries that cannot answer fail.
        let drive = tempfile::tempdir().unwrap();
        let backend = super::super::vfs_hostdir::HostDirBackend::new(drive.path().to_path_buf()).unwrap();
        loader.shared.drive_mgr.lock_or_recover().mount(2, Box::new(backend));
        assert_eq!(loader.dos_query_fs_info(3, 1, unwritable, 64), ERROR_INVALID_PARAMETER);
        assert_eq!(loader.dos_query_fs_info(3, 1, buf, 64), NO_ERROR, "a writable buffer still works");
        assert_eq!(loader.dos_dev_config(unwritable, 3), ERROR_INVALID_PARAMETER);
    }

    fn put(l: &Loader, at: u32, s: &str) -> u32 {
        l.guest_write_bytes(at, s.as_bytes()).unwrap();
        l.guest_write::<u8>(at + s.len() as u32, 0).unwrap();
        at
    }

    /// DosSetPathInfo level 2: an EAOP2's FEA2LIST sets the file's EAs (an
    /// empty value deletes one); a list that is not well formed sets
    /// nothing and names its bad entry in oError.
    #[test]
    fn set_path_info_level_2_sets_extended_attributes() {
        use super::super::vfs::DriveConfig;
        use super::super::vfs_hostdir::HostDirBackend;
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::write(tmp.path().join("note.txt"), b"x").unwrap();
        let l = Loader::new_mock();
        {
            let mut dm = l.shared.drive_mgr.lock_or_recover();
            dm.set_drive_config(2, DriveConfig { host_path: tmp.path().to_path_buf(), label: "T".into(), read_only: false });
            dm.mount(2, Box::new(HostDirBackend::new(tmp.path().to_path_buf()).unwrap()));
        }
        let path = put(&l, 0x0030_0000, "C:\\NOTE.TXT");
        let (eaop, fea) = (0x0031_0000u32, 0x0031_0100u32);
        // One entry: oNext 0, fEA 0, cbName 4, cbValue 3, "MINE\0", "abc".
        let entry = |name: &[u8], value: &[u8]| {
            let mut e = vec![0, 0, 0, 0, 0, name.len() as u8];
            e.extend((value.len() as u16).to_le_bytes());
            e.extend_from_slice(name);
            e.push(0);
            e.extend_from_slice(value);
            let mut list = ((e.len() + 4) as u32).to_le_bytes().to_vec();
            list.extend(e);
            list
        };
        let set = |list: &[u8]| {
            l.guest_write_bytes(fea, list).unwrap();
            l.guest_write::<u32>(eaop, 0).unwrap();
            l.guest_write::<u32>(eaop.wrapping_add(4), fea).unwrap();
            l.guest_write::<u32>(eaop.wrapping_add(8), 0xFFFF).unwrap();
            l.dos_set_path_info(path, FIL_QUERYEASIZE, eaop, 12, 0)
        };
        let get = |name: &str| l.shared.drive_mgr.lock_or_recover().backend(2).unwrap().get_ea("note.txt", name).ok().map(|e| e.value);
        assert_eq!(set(&entry(b"MINE", b"abc")), NO_ERROR);
        assert_eq!(l.guest_read::<u32>(eaop.wrapping_add(8)), Some(0), "oError cleared");
        assert_eq!(get("MINE").as_deref(), Some(&b"abc"[..]));
        assert_eq!(set(&entry(b"MINE", b"")), NO_ERROR);
        assert_eq!(get("MINE").filter(|v| !v.is_empty()), None, "an empty value deletes");
        // Not well formed: no NUL after the name.
        let mut bad = entry(b"MINE", b"abc");
        bad[4 + 8 + 4] = b'x';
        assert_eq!(set(&bad), ERROR_EA_LIST_INCONSISTENT);
        assert_eq!(l.guest_read::<u32>(eaop.wrapping_add(8)), Some(4), "oError names the entry");
        assert_eq!(get("MINE").filter(|v| !v.is_empty()), None, "nothing set");
        assert_eq!(l.dos_set_path_info(path, FIL_QUERYEASIZE, eaop, 8, 0), ERROR_INSUFFICIENT_BUFFER, "a short EAOP2");
        l.guest_write::<u32>(eaop.wrapping_add(4), 0).unwrap();
        assert_eq!(l.dos_set_path_info(path, FIL_QUERYEASIZE, eaop, 12, 0), ERROR_INVALID_PARAMETER, "no FEA2LIST");
        // DosCreateDir sets its EAOP2's EAs on the new directory (code
        // review 2026-12-11: they were dropped).
        let dir = put(&l, 0x0030_0100, "C:\\WITHEA");
        l.guest_write_bytes(fea, &entry(b"DIRS", b"xyz")).unwrap();
        l.guest_write::<u32>(eaop.wrapping_add(4), fea).unwrap();
        assert_eq!(l.dos_create_dir_with_eas(dir, eaop), NO_ERROR);
        let got = l.shared.drive_mgr.lock_or_recover().backend(2).unwrap().get_ea("WITHEA", "DIRS").ok().map(|e| e.value);
        assert_eq!(got.as_deref(), Some(&b"xyz"[..]));
        assert_eq!(l.dos_create_dir_with_eas(put(&l, 0x0030_0200, "C:\\NOEA"), 0), NO_ERROR, "no EAOP2");
    }

    /// EAs by handle and the queries: DosSetFileInfo level 2 sets them on
    /// the file the handle opened; level 3 of DosQueryFileInfo /
    /// DosQueryPathInfo returns the names a GEA2LIST asks for, never past
    /// the FEA2LIST's cbList; level 2 reports the size that takes them all;
    /// DosEnumAttribute numbers its reference types as <bsedos.h> does.
    #[test]
    fn extended_attributes_by_handle_and_bounded_queries() {
        use super::super::vfs::DriveConfig;
        use super::super::vfs_hostdir::HostDirBackend;
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::write(tmp.path().join("note.txt"), b"x").unwrap();
        let l = Loader::new_mock();
        {
            let mut dm = l.shared.drive_mgr.lock_or_recover();
            dm.set_drive_config(2, DriveConfig { host_path: tmp.path().to_path_buf(), label: "T".into(), read_only: false });
            dm.mount(2, Box::new(HostDirBackend::new(tmp.path().to_path_buf()).unwrap()));
        }
        let path = put(&l, 0x0030_0000, "C:\\NOTE.TXT");
        let (phf, pact) = (0x0030_0100u32, 0x0030_0104u32);
        assert_eq!(l.dos_open(path, phf, pact, 0x01 /* OPEN_ACTION_OPEN_IF_EXISTS */, OPEN_ACCESS_READWRITE | 0x40 /* OPEN_SHARE_DENYNONE */), NO_ERROR);
        let hf = l.guest_read::<u32>(phf).unwrap();
        let (eaop, fea, gea) = (0x0031_0000u32, 0x0031_0100u32, 0x0031_0800u32);
        let eas = [super::super::ea_list::Fea2 { flags: 0, name: b"ONE".to_vec(), value: b"first".to_vec() },
                   super::super::ea_list::Fea2 { flags: 0x80, name: b"TWO".to_vec(), value: b"2".to_vec() }];
        let list = super::super::ea_list::build_fea2_list(&eas);
        l.guest_write_bytes(fea, &list).unwrap();
        for (at, v) in [(eaop, 0), (eaop + 4, fea), (eaop + 8, 0xFFFF)] { l.guest_write::<u32>(at, v).unwrap(); }
        assert_eq!(l.dos_set_file_info(hf, FIL_QUERYEASIZE, eaop, 12), NO_ERROR, "set by handle");
        let get = |name: &str| l.shared.drive_mgr.lock_or_recover().backend(2).unwrap().get_ea("note.txt", name).ok().map(|e| e.value);
        assert_eq!(get("TWO").as_deref(), Some(&b"2"[..]));
        assert_eq!(l.dos_set_file_info(9999, FIL_QUERYEASIZE, eaop, 12), ERROR_INVALID_HANDLE);

        // Level 2: cbList is the FEA2LIST holding both.
        let fs = 0x0032_0000u32;
        assert_eq!(l.dos_query_file_info(hf, FIL_QUERYEASIZE, fs, 28), NO_ERROR);
        assert_eq!(l.guest_read::<u32>(fs.wrapping_add(24)), Some(list.len() as u32));
        assert_eq!(l.dos_query_path_info(path, FIL_QUERYEASIZE, fs, 28), NO_ERROR);
        assert_eq!(l.guest_read::<u32>(fs.wrapping_add(24)), Some(list.len() as u32));

        // Level 3: TWO, then one the file lacks.
        let names = [b"two".as_slice(), b"NONE"];
        let mut g = Vec::new();
        for (i, n) in names.iter().enumerate() {
            let mut e = vec![0u8; 4];
            e.push(n.len() as u8);
            e.extend_from_slice(n);
            e.push(0);
            e.resize(e.len().next_multiple_of(4), 0);
            if i == 0 { let len = e.len() as u32; e[..4].copy_from_slice(&len.to_le_bytes()); }
            g.extend(e);
        }
        let mut gl = ((g.len() + 4) as u32).to_le_bytes().to_vec();
        gl.extend(g);
        l.guest_write_bytes(gea, &gl).unwrap();
        l.guest_write::<u32>(eaop, gea).unwrap();
        let want = super::super::ea_list::build_fea2_list(&[eas[1].clone(),
            super::super::ea_list::Fea2 { flags: 0, name: b"NONE".to_vec(), value: Vec::new() }]);
        let guard = 0x0031_0400u32;
        let query = |by_handle: bool, room: u32| {
            l.guest_write_bytes(fea, &[0xAAu8; 0x400]).unwrap();
            l.guest_write::<u32>(fea, room).unwrap();
            if by_handle { l.dos_query_file_info(hf, FIL_QUERYEASFROMLIST, eaop, 12) }
            else { l.dos_query_path_info(path, FIL_QUERYEASFROMLIST, eaop, 12) }
        };
        for by_handle in [true, false] {
            assert_eq!(query(by_handle, want.len() as u32 - 1), ERROR_BUFFER_OVERFLOW, "one byte short");
            assert_eq!(l.guest_read::<u8>(fea.wrapping_add(4)), Some(0xAA), "nothing written");
            assert_eq!(query(by_handle, 0x400), NO_ERROR);
            assert_eq!(l.guest_read_bytes(fea, want.len()).unwrap(), want, "TWO found by any case, NONE empty");
            assert_eq!(l.guest_read::<u8>(guard), Some(0xAA));
        }
        l.guest_write::<u8>(gea.wrapping_add(8), 0).unwrap();
        assert_eq!(query(true, 0x400), ERROR_EA_LIST_INCONSISTENT, "an empty name");
        assert_eq!(l.guest_read::<u32>(eaop.wrapping_add(8)), Some(4), "oError names the entry");
        assert_eq!(l.dos_query_file_info(hf, FIL_QUERYEASFROMLIST, eaop, 8), ERROR_BUFFER_OVERFLOW, "a short EAOP2");

        // DosEnumAttribute: by handle (0) and by path (1); DENA2 entries.
        let (buf, pcount, phandle) = (0x0033_0000u32, 0x0033_0800u32, 0x0033_0804u32);
        l.guest_write::<u32>(phandle, hf).unwrap();
        for (ref_type, file) in [(ENUMEA_REFTYPE_FHANDLE, phandle), (ENUMEA_REFTYPE_PATH, path)] {
            l.guest_write::<u32>(pcount, 10).unwrap();
            assert_eq!(l.dos_enum_attribute(ref_type, file, 1, buf, 0x800, pcount, 1), NO_ERROR);
            assert_eq!(l.guest_read::<u32>(pcount), Some(2), "reference type {ref_type}");
            let (dena, _) = super::super::ea_list::build_dena2(&eas, 0x800);
            let mut got = l.guest_read_bytes(buf, dena.len()).unwrap();
            // The host lists EAs in its own order.
            if got[8..11] == *b"TWO" {
                let first = u32::from_le_bytes(got[..4].try_into().unwrap()) as usize;
                let (a, b) = got.split_at(first);
                let mut swapped = b.to_vec();
                swapped[..4].copy_from_slice(&(b.len() as u32).to_le_bytes());
                swapped.extend(a);
                let end = swapped.len() - a.len();
                swapped[end..end + 4].copy_from_slice(&[0; 4]);
                got = swapped;
            }
            assert_eq!(got, dena);
        }
        l.guest_write::<u32>(pcount, 10).unwrap();
        assert_eq!(l.dos_enum_attribute(ENUMEA_REFTYPE_PATH, path, 2, buf, 0x800, pcount, 1), NO_ERROR);
        assert_eq!(l.guest_read::<u32>(pcount), Some(1), "from the second");
        assert_eq!(l.dos_enum_attribute(7, path, 1, buf, 0x800, pcount, 1), ERROR_INVALID_PARAMETER);
        l.guest_write::<u32>(pcount, 10).unwrap();
        assert_eq!(l.dos_enum_attribute(ENUMEA_REFTYPE_PATH, path, 1, buf, 12, pcount, 1), NO_ERROR);
        assert_eq!(l.guest_read::<u32>(pcount), Some(1), "only what fits");
    }

    /// DosOpen's EAOP2 sets the EAs of a file it creates or replaces, not
    /// of one it opens; a list not well formed opens nothing. DosFindFirst
    /// at level 2 reports each entry's own EA list size.
    #[test]
    fn open_sets_eas_and_find_reports_their_size() {
        use super::super::vfs::DriveConfig;
        use super::super::vfs_hostdir::HostDirBackend;
        use super::super::ea_list::{build_fea2_list, Fea2};
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::create_dir(tmp.path().join("sub")).unwrap();
        let l = Loader::new_mock();
        {
            let mut dm = l.shared.drive_mgr.lock_or_recover();
            dm.set_drive_config(2, DriveConfig { host_path: tmp.path().to_path_buf(), label: "T".into(), read_only: false });
            dm.mount(2, Box::new(HostDirBackend::new(tmp.path().to_path_buf()).unwrap()));
        }
        let path = put(&l, 0x0030_0000, "C:\\SUB\\NEW.TXT");
        let (phf, pact, eaop, fea) = (0x0030_0100u32, 0x0030_0104u32, 0x0031_0000u32, 0x0031_0100u32);
        let set_list = |eas: &[Fea2]| {
            let list = build_fea2_list(eas);
            l.guest_write_bytes(fea, &list).unwrap();
            for (at, v) in [(eaop, 0), (eaop + 4, fea), (eaop + 8, 0xFFFF)] { l.guest_write::<u32>(at, v).unwrap(); }
            list.len() as u32
        };
        let one = Fea2 { flags: 0, name: b"MADE".to_vec(), value: b"at open".to_vec() };
        let size = set_list(std::slice::from_ref(&one));
        let get = |name: &str| l.shared.drive_mgr.lock_or_recover().backend(2).unwrap().get_ea("sub/NEW.TXT", name).ok().map(|e| e.value);
        // OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_FAIL_IF_EXISTS
        assert_eq!(l.dos_open_as(path, phf, pact, Default::default(), 0x10, OPEN_ACCESS_READWRITE | 0x40, eaop), NO_ERROR);
        assert_eq!(l.guest_read::<u32>(pact), Some(FILE_CREATED));
        assert_eq!(get("MADE").as_deref(), Some(&b"at open"[..]));
        assert_eq!(l.guest_read::<u32>(eaop.wrapping_add(8)), Some(0), "oError cleared");
        assert_eq!(l.dos_close(l.guest_read::<u32>(phf).unwrap()), NO_ERROR);
        // Opening it again (OPEN_ACTION_OPEN_IF_EXISTS) sets nothing.
        set_list(&[Fea2 { flags: 0, name: b"MADE".to_vec(), value: b"later".to_vec() }]);
        assert_eq!(l.dos_open_as(path, phf, pact, Default::default(), 0x01, OPEN_ACCESS_READWRITE | 0x40, eaop), NO_ERROR);
        assert_eq!(l.guest_read::<u32>(pact), Some(FILE_EXISTED));
        assert_eq!(get("MADE").as_deref(), Some(&b"at open"[..]), "an existing file keeps its EAs");
        assert_eq!(l.dos_close(l.guest_read::<u32>(phf).unwrap()), NO_ERROR);
        // A read-only file gets them too, and is read-only then.
        let readonly = put(&l, 0x0030_0200, "C:\\SUB\\KEPT.TXT");
        let new = super::super::doscalls::NewFile { size: 5, attributes: 1 };
        assert_eq!(l.dos_open_as(readonly, phf, pact, new, 0x10, OPEN_ACCESS_READWRITE | 0x40, eaop), NO_ERROR);
        assert_eq!(l.dos_close(l.guest_read::<u32>(phf).unwrap()), NO_ERROR);
        let made = l.shared.drive_mgr.lock_or_recover().query_path_info("C:\\SUB\\KEPT.TXT", 1).unwrap();
        assert_eq!((made.file_size, made.attributes.0), (5, 0x21));
        assert_eq!(l.shared.drive_mgr.lock_or_recover().backend(2).unwrap().get_ea("sub/KEPT.TXT", "MADE").unwrap().value, b"later");
        std::fs::remove_file(tmp.path().join("sub/KEPT.TXT")).unwrap();
        // Without room for its size there is no file, read-only or not.
        let new = super::super::doscalls::NewFile { size: 1 << 60, attributes: 1 };
        let none = put(&l, 0x0030_0200, "C:\\SUB\\NONE.TXT");
        assert_eq!(l.dos_open_as(none, phf, pact, new, 0x10, OPEN_ACCESS_READWRITE | 0x40, 0), super::super::vfs::Os2Error::DISK_FULL.0);
        assert!(!tmp.path().join("sub/NONE.TXT").exists());
        // A list not well formed: nothing opened.
        let other = put(&l, 0x0030_0200, "C:\\SUB\\NONE.TXT");
        l.guest_write::<u8>(fea + 4 + 5, 0).unwrap();
        assert_eq!(l.dos_open_as(other, phf, pact, Default::default(), 0x10, OPEN_ACCESS_READWRITE | 0x40, eaop), ERROR_EA_LIST_INCONSISTENT);
        assert!(!tmp.path().join("sub/NONE.TXT").exists() && !tmp.path().join("sub/none.txt").exists());
        // DosFindFirst level 2: this file's list, 4 for none.
        std::fs::write(tmp.path().join("sub/plain.txt"), b"").unwrap();
        let (pdir, pcount, buf) = (0x0030_0400u32, 0x0030_0404u32, 0x0032_0000u32);
        let spec = put(&l, 0x0030_0410, "C:\\SUB\\*.TXT");
        l.guest_write::<u32>(pdir, 0xFFFF_FFFF).unwrap();
        l.guest_write::<u32>(pcount, 10).unwrap();
        assert_eq!(l.dos_find_first(spec, pdir, 0, buf, 0x400, pcount, FIL_QUERYEASIZE), NO_ERROR);
        assert_eq!(l.guest_read::<u32>(pcount), Some(2));
        let mut sizes = std::collections::HashMap::new();
        let mut at = buf;
        loop {
            let name_len = l.guest_read::<u8>(at.wrapping_add(32)).unwrap() as usize;
            let name = String::from_utf8(l.guest_read_bytes(at.wrapping_add(33), name_len).unwrap()).unwrap();
            sizes.insert(name.to_ascii_uppercase(), l.guest_read::<u32>(at.wrapping_add(28)).unwrap());
            let next = l.guest_read::<u32>(at).unwrap();
            if next == 0 { break; }
            at += next;
        }
        assert_eq!(sizes.get("NEW.TXT"), Some(&size), "{sizes:?}");
        assert_eq!(sizes.get("PLAIN.TXT"), Some(&4));
    }

    /// DosFindFirst / DosFindNext at FIL_QUERYEASFROMLIST: the EAOP2 at the
    /// buffer's start names the EAs; each entry is its status, an FEA2LIST
    /// of those EAs (one it lacks empty) and its name, doubleword-aligned;
    /// a first entry whose list does not fit comes alone at level 2 with
    /// ERROR_EAS_DIDNT_FIT and the handle; a bad GEA2 list is refused.
    #[test]
    fn find_first_returns_the_eas_a_list_asks_for() {
        use super::super::vfs::{DriveConfig, EaEntry};
        use super::super::vfs_hostdir::HostDirBackend;
        use super::super::ea_list::{build_fea2_list, Fea2};
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::write(tmp.path().join("a.txt"), b"").unwrap();
        std::fs::write(tmp.path().join("b.txt"), b"").unwrap();
        let l = Loader::new_mock();
        {
            let mut dm = l.shared.drive_mgr.lock_or_recover();
            dm.set_drive_config(2, DriveConfig { host_path: tmp.path().to_path_buf(), label: "T".into(), read_only: false });
            dm.mount(2, Box::new(HostDirBackend::new(tmp.path().to_path_buf()).unwrap()));
            dm.backend(2).unwrap().set_ea("a.txt", &EaEntry { name: "WANT".into(), value: b"yes".to_vec(), flags: 0 }).unwrap();
        }
        let (pdir, pcount, buf, gea) = (0x0030_0400u32, 0x0030_0404u32, 0x0032_0000u32, 0x0031_0000u32);
        let spec = put(&l, 0x0030_0410, "C:\\*.TXT");
        // A GEA2LIST of one name, WANT.
        let mut g = vec![0u8; 4];
        g.extend_from_slice(&[4]);
        g.extend_from_slice(b"WANT\0");
        g.resize(g.len().next_multiple_of(4), 0);
        let mut gl = ((g.len() + 4) as u32).to_le_bytes().to_vec();
        gl.extend(g);
        l.guest_write_bytes(gea, &gl).unwrap();
        let find = |room: u32| {
            l.guest_write::<u32>(buf, gea).unwrap();
            l.guest_write::<u32>(buf + 4, 0).unwrap();
            l.guest_write::<u32>(buf + 8, 0xFFFF).unwrap();
            l.guest_write::<u32>(pdir, 0xFFFF_FFFF).unwrap();
            l.guest_write::<u32>(pcount, 10).unwrap();
            l.dos_find_first(spec, pdir, 0, buf, room, pcount, FIL_QUERYEASFROMLIST)
        };
        assert_eq!(find(0x400), NO_ERROR);
        assert_eq!(l.guest_read::<u32>(pcount), Some(2));
        assert_eq!(l.guest_read::<u32>(buf + 8), Some(0), "oError cleared");
        let mut got = std::collections::HashMap::new();
        let mut at = buf + 12;
        loop {
            let cb = l.guest_read::<u32>(at + 28).unwrap();
            let list = l.guest_read_bytes(at + 28, cb as usize).unwrap();
            let name_at = at + 28 + cb;
            let n = l.guest_read::<u8>(name_at).unwrap() as usize;
            let name = String::from_utf8(l.guest_read_bytes(name_at + 1, n).unwrap()).unwrap().to_ascii_uppercase();
            assert_eq!(l.guest_read::<u8>(name_at + 1 + n as u32), Some(0), "the name's NUL");
            got.insert(name, list);
            let next = l.guest_read::<u32>(at).unwrap();
            if next == 0 { break; }
            assert_eq!(next % 4, 0, "doubleword-aligned");
            at += next;
        }
        assert_eq!(got.get("A.TXT"), Some(&build_fea2_list(&[Fea2 { flags: 0, name: b"WANT".to_vec(), value: b"yes".to_vec() }])));
        assert_eq!(got.get("B.TXT"), Some(&build_fea2_list(&[Fea2 { flags: 0, name: b"WANT".to_vec(), value: Vec::new() }])), "empty for a lack");
        // Room for one entry at level 2 but not its list: that entry alone.
        let level2 = 12 + 4 + 24 + 4 + 1 + 6;
        assert_eq!(find(level2), ERROR_EAS_DIDNT_FIT);
        assert_eq!(l.guest_read::<u32>(pcount), Some(1));
        let hdir = l.guest_read::<u32>(pdir).unwrap();
        assert_ne!(hdir, 0xFFFF_FFFF, "the handle is kept");
        l.guest_write::<u32>(pcount, 1).unwrap();
        assert_eq!(l.dos_find_next(hdir, buf, 0x400, pcount), NO_ERROR, "the next entry with its list");
        assert_eq!(l.dos_find_close(hdir), NO_ERROR);
        // A GEA2 entry with an empty name: refused, oError naming it.
        l.guest_write::<u8>(gea + 8, 0).unwrap();
        assert_eq!(find(0x400), ERROR_EA_LIST_INCONSISTENT);
        assert_eq!(l.guest_read::<u32>(buf + 8), Some(4));
    }

    /// The large-file calls: a sparse file past 4 GB sized, sought and
    /// locked with 64-bit values; levels 11 / 12 report 64-bit sizes while
    /// the 32-bit levels saturate; DosFindFirst's FIL_STANDARDL entries.
    #[test]
    fn large_files_use_64_bit_sizes_offsets_and_locks() {
        use super::super::vfs::DriveConfig;
        use super::super::vfs_hostdir::HostDirBackend;
        const BIG: u64 = 5 << 30;
        let tmp = tempfile::TempDir::new().unwrap();
        let l = Loader::new_mock();
        {
            let mut dm = l.shared.drive_mgr.lock_or_recover();
            dm.set_drive_config(2, DriveConfig { host_path: tmp.path().to_path_buf(), label: "T".into(), read_only: false });
            dm.mount(2, Box::new(HostDirBackend::new(tmp.path().to_path_buf()).unwrap()));
        }
        let path = put(&l, 0x0030_0000, "C:\\BIG.DAT");
        let (phf, pact, pos, buf) = (0x0030_0100u32, 0x0030_0104u32, 0x0030_0108u32, 0x0030_0200u32);
        // OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_OPEN_IF_EXISTS, read-write, deny none.
        assert_eq!(l.dos_open(path, phf, pact, 0x11, OPEN_ACCESS_READWRITE | 0x40), NO_ERROR);
        let hf = l.guest_read::<u32>(phf).unwrap();
        assert_eq!(l.dos_set_file_size_l(hf, BIG as i64), NO_ERROR);
        assert_eq!(l.dos_set_file_size_l(hf, -1), ERROR_INVALID_PARAMETER);
        assert_eq!(l.dos_set_file_ptr_l(hf, -16, 2, pos), NO_ERROR, "from the end");
        assert_eq!(l.guest_read::<u64>(pos), Some(BIG - 16));
        assert_eq!(l.dos_set_file_ptr_l(hf, 0, 1, pos), NO_ERROR);
        assert_eq!(l.guest_read::<u64>(pos), Some(BIG - 16), "where it is");
        assert_eq!(l.dos_set_file_ptr_l(hf, 0, 7, pos), ERROR_INVALID_FUNCTION, "no such method");
        // Level 11: FILESTATUS3L; level 12 adds cbList; 1 saturates.
        assert_eq!(l.dos_query_file_info(hf, FIL_STANDARDL, buf, 31), ERROR_BUFFER_OVERFLOW);
        assert_eq!(l.dos_query_file_info(hf, FIL_STANDARDL, buf, 32), NO_ERROR);
        assert_eq!(l.guest_read::<u64>(buf.wrapping_add(12)), Some(BIG), "cbFile");
        assert!(l.guest_read::<u64>(buf.wrapping_add(20)).unwrap() >= BIG, "cbFileAlloc");
        assert_eq!(l.dos_query_path_info(path, FIL_QUERYEASIZEL, buf, 36), NO_ERROR);
        assert_eq!(l.guest_read::<u64>(buf.wrapping_add(12)), Some(BIG));
        assert_eq!(l.guest_read::<u32>(buf.wrapping_add(32)), Some(4), "cbList of no EAs");
        assert_eq!(l.dos_query_file_info(hf, FIL_STANDARD, buf, 24), NO_ERROR);
        assert_eq!(l.guest_read::<u32>(buf.wrapping_add(12)), Some(u32::MAX), "saturated in a FILESTATUS3");
        // FILELOCKL ranges past 4 GB.
        let (lk, bad) = (0x0030_0300u32, 0x0030_0320u32);
        l.guest_write::<u64>(lk, BIG - 100).unwrap();
        l.guest_write::<u64>(lk.wrapping_add(8), 50).unwrap();
        assert_eq!(l.dos_set_file_locks_l(hf, 0, lk, 0, 0), NO_ERROR);
        assert_eq!(l.dos_set_file_locks_l(hf, lk, 0, 0, 0), NO_ERROR, "and unlocked");
        l.guest_write::<i64>(bad, -5).unwrap();
        l.guest_write::<u64>(bad.wrapping_add(8), 1).unwrap();
        assert_eq!(l.dos_set_file_locks_l(hf, 0, bad, 0, 0), ERROR_INVALID_PARAMETER);
        assert_eq!(l.read_lock_range(lk, true), Ok(Some(super::super::vfs::FileLockRange { offset: BIG - 100, length: 50 })));
        // DosFindFirst at FIL_STANDARDL: FILEFINDBUF3L.
        let (pdir, pcount, spec) = (0x0030_0400u32, 0x0030_0404u32, put(&l, 0x0030_0410, "C:\\BIG.DAT"));
        l.guest_write::<u32>(pdir, 0xFFFF_FFFF).unwrap();
        l.guest_write::<u32>(pcount, 1).unwrap();
        assert_eq!(l.dos_find_first(spec, pdir, 0, buf, 0x200, pcount, FIL_STANDARDL), NO_ERROR);
        assert_eq!(l.guest_read::<u64>(buf.wrapping_add(16)), Some(BIG), "FILEFINDBUF3L.cbFile");
        assert_eq!(l.guest_read::<u8>(buf.wrapping_add(36)), Some(7), "cchName after attrFile");
        assert_eq!(l.guest_read_bytes(buf.wrapping_add(37), 7).unwrap(), b"BIG.DAT");
        assert_eq!(l.dos_find_first(spec, pdir, 0, buf, 0x200, pcount, 7), ERROR_INVALID_LEVEL);
    }

    /// DosQueryPathInfo level 5 (FIL_QUERYFULLNAME): the name qualified by
    /// the drive and its current directory, whether or not it exists.
    #[test]
    fn query_path_info_level_5_qualifies_names() {
        use super::super::vfs::DriveConfig;
        use super::super::vfs_hostdir::HostDirBackend;
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::create_dir(tmp.path().join("work")).unwrap();
        let l = Loader::new_mock();
        {
            let mut dm = l.shared.drive_mgr.lock_or_recover();
            dm.set_drive_config(2, DriveConfig { host_path: tmp.path().to_path_buf(), label: "T".into(), read_only: false });
            dm.mount(2, Box::new(HostDirBackend::new(tmp.path().to_path_buf()).unwrap()));
            dm.set_current_disk(3).unwrap();
            dm.set_current_dir("WORK").unwrap();
        }
        let buf = 0x0031_0000;
        let full = |name: &str, len: u32| {
            let p = put(&l, 0x0030_0000, name);
            let rc = l.dos_query_path_info(p, FIL_QUERYFULLNAME, buf, len);
            (rc, l.read_guest_string(buf))
        };
        assert_eq!(full("notes.txt", 260), (NO_ERROR, "C:\\WORK\\notes.txt".into()), "relative, not there");
        assert_eq!(full("C:\\work\\..\\a.txt", 260).1, "C:\\a.txt");
        assert_eq!(full("\\x", 260).1, "C:\\x");
        assert_eq!(full("notes.txt", 8).0, ERROR_BUFFER_OVERFLOW);
        assert_eq!(full("Q:\\x", 260).0, ERROR_PATH_NOT_FOUND, "no such drive");
    }

    /// Named shared memory: \SHAREMEM\ names only, one block per name (any
    /// case), the name free again after DosFreeMem; flags need an access bit.
    #[test]
    fn test_alloc_shared_mem_names_and_flags() {
        let l = Loader::new_mock();
        const PPB: u32 = 0x3000;
        let rw = PAG_COMMIT | PAG_READ | PAG_WRITE;
        let name = put(&l, 0x3100, "\\SHAREMEM\\Unit");
        // A named block is had by its name; an unnamed one is given or got.
        for flag in [OBJ_GIVEABLE, OBJ_GETTABLE] { assert_eq!(l.dos_alloc_shared_mem(PPB, name, 4096, rw | flag), ERROR_INVALID_PARAMETER); }
        assert_eq!(l.dos_alloc_shared_mem(PPB, 0, 4096, rw), ERROR_INVALID_PARAMETER);
        assert_eq!(l.dos_alloc_shared_mem(PPB, name, 4096, rw), NO_ERROR);
        let addr = l.guest_read::<u32>(PPB).unwrap();
        let upper = put(&l, 0x3200, "\\sharemem\\UNIT");
        assert_eq!(l.dos_alloc_shared_mem(PPB, upper, 4096, rw), ERROR_ALREADY_EXISTS);
        assert_eq!(l.dos_get_named_shared_mem(PPB, upper, PAG_READ), NO_ERROR);
        assert_eq!(l.guest_read::<u32>(PPB), Some(addr));
        let bad = put(&l, 0x3300, "\\SEM32\\X");
        assert_eq!(l.dos_alloc_shared_mem(PPB, bad, 4096, rw), ERROR_INVALID_NAME);
        assert_eq!(l.dos_alloc_shared_mem(PPB, 0, 4096, PAG_COMMIT), ERROR_INVALID_PARAMETER, "no access bit");
        assert_eq!(l.dos_alloc_shared_mem(PPB, 0, 4096, rw | 0x8000_0000), ERROR_INVALID_PARAMETER);
        assert_eq!(l.dos_alloc_shared_mem(0, 0, 4096, rw), ERROR_INVALID_PARAMETER);
        assert_eq!(l.dos_alloc_shared_mem(PPB, 0, 0, rw), ERROR_INVALID_PARAMETER);
        assert_eq!(l.dos_set_mem(addr, 1, PAG_DECOMMIT), ERROR_ACCESS_DENIED, "shared memory stays committed");
        assert_eq!(l.dos_free_mem(addr), NO_ERROR);
        assert_eq!(l.dos_get_named_shared_mem(PPB, name, PAG_READ), ERROR_FILE_NOT_FOUND);
        assert_eq!(l.dos_alloc_shared_mem(PPB, name, 4096, rw), NO_ERROR, "name free again");
        assert_eq!(l.dos_free_mem(addr + 1), ERROR_INVALID_ADDRESS);
    }

    /// DosGiveSharedMem: giveable blocks only, compatible access, known
    /// processes; a child process is out of reach (separate Warpine).
    #[test]
    fn test_give_shared_mem() {
        let l = Loader::new_mock();
        const PPB: u32 = 0x3000;
        assert_eq!(l.dos_alloc_shared_mem(PPB, 0, 4096, PAG_COMMIT | PAG_READ | PAG_WRITE | OBJ_GIVEABLE), 0);
        let give = l.guest_read::<u32>(PPB).unwrap();
        assert_eq!(l.dos_alloc_shared_mem(PPB, 0, 4096, PAG_COMMIT | PAG_READ | OBJ_GETTABLE), 0);
        let get = l.guest_read::<u32>(PPB).unwrap();
        assert_eq!(l.dos_give_shared_mem(give, PROCESS_ID, PAG_READ | PAG_WRITE), NO_ERROR);
        assert_eq!(l.dos_give_shared_mem(give, PROCESS_ID, PAG_READ | PAG_GUARD), NO_ERROR);
        assert_eq!(l.dos_give_shared_mem(give, PROCESS_ID, PAG_COMMIT), ERROR_INVALID_PARAMETER);
        assert_eq!(l.dos_give_shared_mem(give, PROCESS_ID, 0), ERROR_INVALID_PARAMETER);
        assert_eq!(l.dos_give_shared_mem(give, PROCESS_ID, PAG_EXECUTE), ERROR_ACCESS_DENIED, "more than the block");
        assert_eq!(l.dos_give_shared_mem(get, PROCESS_ID, PAG_READ), ERROR_ACCESS_DENIED, "not giveable");
        assert_eq!(l.dos_give_shared_mem(give + 4096 * 8, PROCESS_ID, PAG_READ), ERROR_INVALID_ADDRESS);
        assert_eq!(l.dos_give_shared_mem(give, 0x7777, PAG_READ), ERROR_INVALID_PROCID);
        let child = std::process::Command::new("true").spawn().unwrap();
        let pid = l.shared.process_mgr.lock_or_recover().add_child(child);
        assert_eq!(l.dos_give_shared_mem(give, pid, PAG_READ), ERROR_ACCESS_DENIED, "another Warpine process");
        if let Some(mut c) = l.shared.process_mgr.lock_or_recover().take_child(pid) { let _ = c.wait(); }
    }

    /// DosMapCase on a buffer at the top of the address space: no overflow.
    #[test]
    fn test_map_case_at_the_top_of_memory() {
        let loader = Loader::new_mock();
        assert!(!loader.map_case_guest_buf(u32::MAX - 1, 16, 932));
        assert!(!loader.map_case_guest_buf(u32::MAX, 1, 437));
    }

    /// Query QSV indexes `first..=last` into a fresh guest buffer.
    fn query_sys_info(loader: &Loader, first: u32, last: u32) -> Vec<u32> {
        let n = last - first + 1;
        let buf = loader.shared.mem_mgr.lock_or_recover().alloc(n * 4).unwrap();
        assert_eq!(loader.dos_query_sys_info(first, last, crate::loader::guest_ptr::GuestPtr::narrow(buf), n * 4),
                   super::super::constants::NO_ERROR);
        (0..n).map(|i| loader.guest_read::<u32>(buf + i * 4).unwrap()).collect()
    }

    /// DosSetFSInfo's FSIL_VOLSER sets the label DosQueryFSInfo reads
    /// back; too long, refused characters, another level, a read-only
    /// drive and a bad drive are refused.
    #[test]
    fn a_volume_label_is_set_and_read_back() {
        use super::super::constants::*;
        use super::super::vfs::{DriveConfig, Os2Error};
        let tmp = tempfile::TempDir::new().unwrap();
        let loader = Loader::new_mock();
        {
            let mut dm = loader.shared.drive_mgr.lock_or_recover();
            dm.set_drive_config(3, DriveConfig { host_path: tmp.path().to_path_buf(), label: "D".into(), read_only: false });
            dm.mount(3, Box::new(super::super::vfs_hostdir::HostDirBackend::new(tmp.path().to_path_buf()).unwrap()));
        }
        let buf = loader.shared.mem_mgr.lock_or_recover().alloc(0x1000).unwrap();
        let set = |label: &[u8]| {
            loader.guest_write::<u8>(buf, label.len() as u8).unwrap();
            loader.guest_write_bytes(buf + 1, label).unwrap();
            loader.dos_set_fs_info(4, FSIL_VOLSER, buf, 1 + label.len() as u32)
        };
        assert_eq!(set(b"WORK DISK"), NO_ERROR);
        assert_eq!(loader.dos_query_fs_info(4, FSIL_VOLSER, buf + 0x100, 64), NO_ERROR);
        assert_eq!(loader.guest_read::<u8>(buf + 0x104), Some(9));
        assert_eq!(loader.guest_read_bytes(buf + 0x105, 9).as_deref(), Some(&b"WORK DISK"[..]));
        assert_eq!(set(b"TWELVE_CHARS"), ERROR_LABEL_TOO_LONG);
        assert_eq!(set(b"A*B"), ERROR_INVALID_NAME);
        assert_eq!(loader.dos_set_fs_info(4, FSIL_ALLOC, buf, 16), ERROR_INVALID_LEVEL);
        assert_eq!(loader.dos_set_fs_info(27, FSIL_VOLSER, buf, 16), ERROR_INVALID_DRIVE);
        assert_eq!(set(b""), NO_ERROR, "no label");
        let dm = loader.shared.drive_mgr.lock_or_recover();
        assert_eq!(dm.backend(3).unwrap().query_fs_info_volume().unwrap().label, "");
        drop(dm);
        let mut dm = loader.shared.drive_mgr.lock_or_recover();
        dm.set_drive_config(3, DriveConfig { host_path: tmp.path().to_path_buf(), label: "D".into(), read_only: true });
        assert_eq!(dm.set_label(3, "X"), Err(Os2Error::WRITE_PROTECT), "a read-only drive");
    }

    /// Code review 2026-12-04: indexes past QSV_MAX are refused at once,
    /// and a drive number past Z: is no drive.
    #[test]
    fn sys_info_and_fs_info_bound_their_arguments() {
        use super::super::constants::*;
        let loader = Loader::new_mock();
        let buf = loader.shared.mem_mgr.lock_or_recover().alloc(0x1000).unwrap();
        assert_eq!(loader.dos_query_sys_info(1, u32::MAX, crate::loader::guest_ptr::GuestPtr::narrow(buf), u32::MAX), ERROR_INVALID_PARAMETER);
        assert_eq!(query_sys_info(&loader, QSV_MAX, QSV_MAX), [0], "the last index");
        assert_eq!(loader.dos_query_fs_info(259, 1, buf, 64), ERROR_INVALID_DRIVE, "not C:");
        assert_eq!(loader.dos_query_fs_info(27, 1, buf, 64), ERROR_INVALID_DRIVE);
        loader.guest_write_bytes(buf.wrapping_add(0x100), b"1:\0").unwrap();
        assert_eq!(loader.dos_query_fs_attach(buf + 0x100, 0, 1, buf, buf + 0x200), ERROR_INVALID_DRIVE);
    }

    /// `DosQueryFSAttach`'s three levels: by name (the ordinal ignored), the
    /// n-th device and the n-th attached drive (the name ignored); past a
    /// list's end `ERROR_NO_MORE_ITEMS`.
    #[test]
    fn query_fs_attach_follows_its_levels() {
        use super::super::constants::*;
        let loader = Loader::new_mock();
        let dir = tempfile::tempdir().unwrap();
        for d in [2, 25] { // C: and Z:
            let backend = crate::loader::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).unwrap();
            loader.shared.drive_mgr.lock_or_recover().mount(d, Box::new(backend));
        }
        let buf = loader.shared.mem_mgr.lock_or_recover().alloc(0x1000).unwrap();
        let ask = |name: &str, ordinal: u32, level: u32| {
            loader.guest_write_bytes(buf, format!("{name}\0").as_bytes()).unwrap();
            loader.guest_write::<u32>(buf + 0x100, 256).unwrap();
            let rc = loader.dos_query_fs_attach(buf, ordinal, level, buf + 0x200, buf + 0x100);
            if rc != NO_ERROR { return Err(rc); }
            let field = |k: u32| loader.guest_read::<u16>(buf + 0x200 + 2 * k).unwrap();
            let name = loader.read_guest_string(buf + 0x208);
            let fsd = loader.read_guest_string(buf + 0x208 + u32::from(field(1)) + 1);
            assert_eq!((usize::from(field(1)), usize::from(field(2)), field(3)), (name.len(), fsd.len(), 0));
            Ok((field(0), name, fsd))
        };
        let (kind, name, fsd) = ask("z:", 99, FSAIL_QUERYNAME).expect("a drive by its name");
        assert_eq!((kind, name.as_str(), fsd.is_empty()), (FSAT_LOCALDRV, "Z:", false));
        assert_eq!(ask("Y:", 1, FSAIL_QUERYNAME), Err(ERROR_INVALID_DRIVE), "not attached");
        assert_eq!(ask("", 1, FSAIL_QUERYNAME), Err(ERROR_INVALID_DRIVE), "no name");
        assert_eq!(ask("\\dev\\nul", 9, FSAIL_QUERYNAME), Ok((FSAT_CHARDEV, "\\DEV\\NUL".into(), String::new())));
        assert_eq!(ask("\\DEV\\NONE", 1, FSAIL_QUERYNAME), Err(ERROR_INVALID_DRIVE));
        // Drives: the attached ones, in letter order; the name is not read.
        assert_eq!(ask("Y:", 1, FSAIL_DRVNUMBER).unwrap().1, "C:");
        assert_eq!(ask("Y:", 2, FSAIL_DRVNUMBER).unwrap().1, "Z:");
        for past in [0, 3, u32::MAX] { assert_eq!(ask("C:", past, FSAIL_DRVNUMBER), Err(ERROR_NO_MORE_ITEMS), "{past}"); }
        // Devices: each is found again by its name.
        let mut n = 0;
        while let Ok(d) = ask("C:", n + 1, FSAIL_DEVNUMBER) {
            assert_eq!(ask(&d.1, 0, FSAIL_QUERYNAME), Ok(d));
            n += 1;
        }
        assert_eq!(n as usize, super::ATTACHED_DEVICES.len());
        assert_eq!(ask("C:", n + 1, FSAIL_DEVNUMBER), Err(ERROR_NO_MORE_ITEMS));
        for level in [0, 4] { assert_eq!(ask("C:", 1, level), Err(ERROR_INVALID_LEVEL)); }
    }

    #[test]
    fn test_qsv_ms_count_advances_in_milliseconds() {
        use super::super::constants::QSV_MS_COUNT;
        let loader = Loader::new_mock();
        let before = query_sys_info(&loader, QSV_MS_COUNT, QSV_MS_COUNT)[0];
        std::thread::sleep(std::time::Duration::from_millis(50));
        let after = query_sys_info(&loader, QSV_MS_COUNT, QSV_MS_COUNT)[0];
        let elapsed = after.wrapping_sub(before);
        assert!((50..5000).contains(&elapsed), "elapsed {elapsed} ms");
    }

    #[test]
    fn test_qsv_time_low_high_is_the_unix_time() {
        use super::super::constants::{QSV_TIME_HIGH, QSV_TIME_LOW};
        let loader = Loader::new_mock();
        let v = query_sys_info(&loader, QSV_TIME_LOW, QSV_TIME_HIGH);
        let guest = (v[1] as u64) << 32 | v[0] as u64;
        let host = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        assert!(host.abs_diff(guest) <= 2, "guest {guest}, host {host}");
        // Well after 2020-01-01, so a wrong index (0) cannot pass.
        assert!(guest > 1_577_836_800);
    }

    /// The result and its NUL must fit the target buffer; a length of 0
    /// is an overflow, never a wrapped subtraction.
    #[test]
    fn test_dos_edit_name_checks_the_target_size() {
        let loader = Loader::new_mock();
        let (src, edit, target) = (0x3000u32, 0x3100u32, 0x3200u32);
        loader.guest_write_bytes(src, b"readme.txt\0").unwrap();
        loader.guest_write_bytes(edit, b"*.bak\0").unwrap();
        loader.guest_write_bytes(target, &[0xAA; 16]).unwrap();
        assert_eq!(loader.dos_edit_name(1, src, edit, target, 0), ERROR_BUFFER_OVERFLOW);
        assert_eq!(loader.dos_edit_name(1, src, edit, target, 10), ERROR_BUFFER_OVERFLOW, "10 bytes and a NUL");
        assert_eq!(loader.guest_read::<u8>(target), Some(0xAA), "nothing written");
        assert_eq!(loader.dos_edit_name(1, src, edit, target, 11), NO_ERROR);
        assert_eq!(loader.read_guest_string(target), "readme.bak");
        assert_eq!(loader.dos_edit_name(1, src, edit, 0, 11), ERROR_INVALID_PARAMETER);
        assert_eq!(loader.dos_edit_name(2, src, edit, target, 11), ERROR_INVALID_PARAMETER, "one level only");
        loader.guest_write_bytes(edit, b"A\\*\0").unwrap();
        assert_eq!(loader.dos_edit_name(1, src, edit, target, 11), ERROR_INVALID_NAME, "a path is no name");
    }

    #[test]
    fn test_qsv_constants_valid_ranges() {
        use super::super::constants::*;
        // QSV indexes are 1-based and sequential ranges should work
        assert_eq!(QSV_MAX_PATH_LENGTH, 1);
        assert_eq!(QSV_BOOT_DRIVE, 5);
        assert_eq!(QSV_PAGE_SIZE, 10);
        assert_eq!(QSV_VERSION_MAJOR, 11);
        assert_eq!(QSV_VERSION_MINOR, 12);
        assert_eq!(QSV_VERSION_REVISION, 13);
        assert_eq!(QSV_MS_COUNT, 14);
        assert_eq!(QSV_TIME_LOW, 15);
        assert_eq!(QSV_TIME_HIGH, 16);
        assert_eq!(QSV_TOTPHYSMEM, 17);
        assert_eq!(QSV_MAX_COMP_LENGTH, 23);
        // Ensure range queries would work: iStart <= iLast
        const { assert!(QSV_VERSION_MAJOR < QSV_VERSION_REVISION) };
        const { assert!(QSV_MAX_PATH_LENGTH < QSV_MAX_COMP_LENGTH) };
    }

    /// ADR-0218: the one function known, answered no; the rest refused.
    #[test]
    fn dos_sys_ctl_answers_that_nothing_debugs_the_process() {
        let loader = Loader::new_mock();
        assert_eq!(loader.dos_sys_ctl(super::DOSSYSCTL_AM_I_DEBUGGED), 0);
        for function in [0, 1, 3, u32::MAX] {
            assert_eq!(loader.dos_sys_ctl(function), super::super::constants::ERROR_INVALID_FUNCTION);
        }
    }

    #[test]
    fn a_confined_process_does_not_set_the_clock() {
        let lt = clock::LocalTime { year: 2026, month: 12, day: 29, ..Default::default() };
        assert!(time_to_set(&lt, 0, false).is_ok());
        assert_eq!(time_to_set(&lt, 0, true), Err(ERROR_ACCESS_DENIED));
        assert_eq!(time_to_set(&clock::LocalTime { month: 13, ..lt }, 0, true), Err(ERROR_TS_DATETIME));
    }

    /// Thread 1 killed by another thread: the process ends, by thread 1.
    #[test]
    fn killing_thread_1_ends_the_process() {
        let loader = Loader::new_mock();
        loader.shared.threads.table.lock_or_recover().start(2, super::super::threads::ThreadMemory { stack: 0x1000, tib: 0x2000, paging: 0 });
        assert_eq!(loader.dos_kill_thread(super::super::threads::MAIN_VCPU_ID, super::super::threads::MAIN_TID), ERROR_INVALID_THREADID, "itself");
        assert!(!loader.shared.threads.signals.lock_or_recover().termination_pending());
        assert_eq!(loader.dos_kill_thread(2, super::super::threads::MAIN_TID), NO_ERROR);
        assert_eq!(loader.shared.threads.signals.lock_or_recover().take_termination(), Some((0, TC_EXIT)));
    }

    #[test]
    fn test_dos_kill_thread_invalid_tid() {
        let loader = Loader::new_mock();
        // No such thread: ERROR_INVALID_THREADID.
        assert_eq!(loader.dos_kill_thread(0, 99),
                   super::super::constants::ERROR_INVALID_THREADID);
    }

    #[test]
    fn test_dos_ext_libpath_roundtrip() {
        use super::super::constants::{BEGIN_LIBPATH, END_LIBPATH, NO_ERROR};

        let loader = Loader::new_mock();

        // Reserve a guest buffer at a known address
        let buf = loader.shared.mem_mgr.lock_or_recover().alloc(512).unwrap();

        // Set and query BEGINLIBPATH
        let path = b"C:\\MYLIB\0";
        loader.guest_write_bytes(buf, path).unwrap();
        assert_eq!(loader.dos_set_ext_libpath(buf, BEGIN_LIBPATH), NO_ERROR);

        let out_buf = loader.shared.mem_mgr.lock_or_recover().alloc(512).unwrap();
        assert_eq!(loader.dos_query_ext_libpath(crate::loader::guest_ptr::GuestPtr::narrow(out_buf), BEGIN_LIBPATH), NO_ERROR);
        assert_eq!(loader.read_guest_string(out_buf), "C:\\MYLIB");

        // Set and query ENDLIBPATH
        let path2 = b"D:\\EXTRA\0";
        loader.guest_write_bytes(buf, path2).unwrap();
        assert_eq!(loader.dos_set_ext_libpath(buf, END_LIBPATH), NO_ERROR);

        let out_buf2 = loader.shared.mem_mgr.lock_or_recover().alloc(512).unwrap();
        assert_eq!(loader.dos_query_ext_libpath(crate::loader::guest_ptr::GuestPtr::narrow(out_buf2), END_LIBPATH), NO_ERROR);
        assert_eq!(loader.read_guest_string(out_buf2), "D:\\EXTRA");

        // BEGINLIBPATH is still independent
        let out_begin = loader.shared.mem_mgr.lock_or_recover().alloc(512).unwrap();
        assert_eq!(loader.dos_query_ext_libpath(crate::loader::guest_ptr::GuestPtr::narrow(out_begin), BEGIN_LIBPATH), NO_ERROR);
        assert_eq!(loader.read_guest_string(out_begin), "C:\\MYLIB");

        // Invalid flag
        assert_ne!(loader.dos_query_ext_libpath(crate::loader::guest_ptr::GuestPtr::narrow(out_buf), 99), NO_ERROR);

        // A name outside ASCII comes back in the guest's codepage (437:
        // é is 0x82), as it was set, not as UTF-8.
        loader.shared.active_codepage.store(437, std::sync::atomic::Ordering::Relaxed);
        loader.guest_write_bytes(buf, b"C:\\CAF\x82\0").unwrap();
        assert_eq!(loader.dos_set_ext_libpath(buf, BEGIN_LIBPATH), NO_ERROR);
        assert_eq!(loader.dos_query_ext_libpath(crate::loader::guest_ptr::GuestPtr::narrow(out_begin), BEGIN_LIBPATH), NO_ERROR);
        assert_eq!(loader.guest_read_bytes(out_begin, 8).as_deref(), Some(&b"C:\\CAF\x82\0"[..]));
    }

    /// `%BeginLIBPATH%` / `%EndLIBPATH%` stand for the current settings, in
    /// any case and in either flag; a lone `%` stays; a value over 1024
    /// bytes is refused, before or after the expansion.
    #[test]
    fn ext_libpath_expands_the_current_settings_and_is_bounded() {
        use super::super::constants::{BEGIN_LIBPATH, END_LIBPATH, ERROR_INVALID_PARAMETER,
                                      ERROR_NOT_ENOUGH_MEMORY, NO_ERROR};
        assert_eq!(super::expand_ext_libpath("A;%BeginLIBPATH%;B", "X", "Y"), "A;X;B");
        assert_eq!(super::expand_ext_libpath("%endlibpath%%BEGINLIBPATH%", "X", "Y"), "YX");
        assert_eq!(super::expand_ext_libpath("50%;%BEGIN%;é%", "X", "Y"), "50%;%BEGIN%;é%");
        let loader = Loader::new_mock();
        let buf = 0x0020_0000u32;
        let set = |s: &[u8], flag: u32| {
            loader.guest_write_bytes(buf, s).unwrap();
            loader.guest_write::<u8>(buf + s.len() as u32, 0).unwrap();
            loader.dos_set_ext_libpath(buf, flag)
        };
        assert_eq!(set(b"D:\\MYDLLS;", BEGIN_LIBPATH), NO_ERROR);
        assert_eq!(set(b"D:\\TOMS;%BeginLIBPATH%;D:\\JOES;", BEGIN_LIBPATH), NO_ERROR);
        assert_eq!(*loader.shared.begin_libpath.lock().unwrap(), "D:\\TOMS;D:\\MYDLLS;;D:\\JOES;");
        assert_eq!(set(b"%BEGINLIBPATH%", END_LIBPATH), NO_ERROR);
        assert_eq!(*loader.shared.end_libpath.lock().unwrap(), *loader.shared.begin_libpath.lock().unwrap());
        assert_eq!(set(&[b'A'; 1025], BEGIN_LIBPATH), ERROR_INVALID_PARAMETER);
        assert_eq!(set(&[b'A'; 600], BEGIN_LIBPATH), NO_ERROR);
        assert_eq!(set(b"%BeginLIBPATH%%BeginLIBPATH%", BEGIN_LIBPATH), ERROR_NOT_ENOUGH_MEMORY);
        assert_eq!(loader.shared.begin_libpath.lock().unwrap().len(), 600, "unchanged");
    }

    #[test]
    fn test_dos_scan_env_found_and_not_found() {
        use super::super::constants::{NO_ERROR, ERROR_ENVVAR_NOT_FOUND, PIB_BASE};

        let loader = Loader::new_mock();

        // Build a tiny environment block: "FOO=bar\0PATH=C:\\\0\0"
        let env = b"FOO=bar\0PATH=C:\\\0\0";
        let env_addr = loader.shared.mem_mgr.lock_or_recover().alloc(64).unwrap();
        loader.guest_write_bytes(env_addr, env).unwrap();

        // Write env_addr into PIB.pib_pchenv
        loader.guest_write::<u32>(PIB_BASE + 0x10, env_addr).unwrap();

        // Write the variable name into guest memory
        let name_buf = loader.shared.mem_mgr.lock_or_recover().alloc(16).unwrap();
        loader.guest_write_bytes(name_buf, b"FOO\0").unwrap();

        // Pointer for *ppszValue
        let ptr_buf = loader.shared.mem_mgr.lock_or_recover().alloc(4).unwrap();

        // Should find FOO and point at "bar"
        assert_eq!(loader.dos_scan_env(name_buf, ptr_buf), NO_ERROR);
        let value_ptr = loader.guest_read::<u32>(ptr_buf).unwrap();
        assert_eq!(loader.read_guest_string(value_ptr), "bar");

        // Case-insensitive lookup: "foo" should also find "FOO=bar"
        loader.guest_write_bytes(name_buf, b"foo\0").unwrap();
        assert_eq!(loader.dos_scan_env(name_buf, ptr_buf), NO_ERROR);

        // Non-existent variable
        loader.guest_write_bytes(name_buf, b"MISSING\0").unwrap();
        assert_eq!(loader.dos_scan_env(name_buf, ptr_buf), ERROR_ENVVAR_NOT_FOUND);
    }

    #[test]
    fn test_dos_set_process_cp_valid() {
        use super::super::constants::NO_ERROR;
        use std::sync::atomic::Ordering;

        let loader = Loader::new_mock();
        assert_eq!(loader.dos_set_process_cp(850), NO_ERROR);
        assert_eq!(loader.shared.active_codepage.load(Ordering::Relaxed), 850);
        // The VIO screen's codepage follows (DBCS pairing, VioCheckCharType).
        assert_eq!(loader.dos_set_process_cp(932), NO_ERROR);
        assert_eq!(loader.shared.console_mgr.lock_or_recover().codepage, 932);
    }

    #[test]
    fn test_dos_set_process_cp_invalid() {
        use super::super::constants::ERROR_INVALID_CODE_PAGE;
        use std::sync::atomic::Ordering;

        let loader = Loader::new_mock();
        let result = loader.dos_set_process_cp(9999);
        assert_eq!(result, ERROR_INVALID_CODE_PAGE);
        // Active codepage must remain unchanged (still the default 437)
        assert_eq!(loader.shared.active_codepage.load(Ordering::Relaxed), 437);
    }

    #[test]
    fn test_dos_query_cp_reflects_set_process_cp() {
        use super::super::constants::NO_ERROR;
        use super::super::mutex_ext::MutexExt;

        let loader = Loader::new_mock();
        let buf = loader.shared.mem_mgr.lock_or_recover().alloc(8).unwrap();
        let pcb = loader.shared.mem_mgr.lock_or_recover().alloc(4).unwrap();

        // Default should be 437
        assert_eq!(loader.dos_query_cp(4, buf, pcb), NO_ERROR);
        assert_eq!(loader.guest_read::<u32>(buf).unwrap(), 437);

        // After DosSetProcessCp(850), DosQueryCp must return 850
        assert_eq!(loader.dos_set_process_cp(850), NO_ERROR);
        assert_eq!(loader.dos_query_cp(4, buf, pcb), NO_ERROR);
        assert_eq!(loader.guest_read::<u32>(buf).unwrap(), 850);
    }

    #[test]
    fn test_dos_set_process_cp_all_supported() {
        use super::super::constants::NO_ERROR;

        let loader = Loader::new_mock();
        for &cp in &[437u32, 850, 852, 932, 949, 950, 1250, 1251, 1252, 1253, 1254, 1255, 1256, 1257, 1258] {
            assert_eq!(loader.dos_set_process_cp(cp), NO_ERROR, "cp={cp} should be supported");
        }
    }

    // ── DosFreeModule ─────────────────────────────────────────────────────────

    /// Helper: register a fake DLL in the dll_mgr and return its handle.
    fn register_fake_dll(loader: &Loader, name: &str, bases: Vec<u32>, initterm_addr: Option<u32>) -> u32 {
        use super::super::managers::LoadedDll;
        use std::collections::HashMap;
        use super::super::mutex_ext::MutexExt;

        let mut dll_mgr = loader.shared.dll_mgr.lock_or_recover();
        let h = dll_mgr.alloc_handle();
        dll_mgr.register(LoadedDll { imports: Vec::new(),
            name: name.to_ascii_uppercase(),
            handle: h,
            object_bases: bases,
            object_sizes: Vec::new(),
            exports_by_ordinal: HashMap::new(),
            exports_by_name: HashMap::new(),
            ref_count: 1,
            initterm_addr,
            is_builtin: false,
        });
        dll_mgr.count_load(h);
        h
    }

    /// The program loads module `h` once more.
    fn load_again(loader: &Loader, h: u32) {
        use super::super::mutex_ext::MutexExt;
        let mut modules = loader.shared.dll_mgr.lock_or_recover();
        modules.increment_refcount(h);
        modules.count_load(h);
    }

    /// DosLoadModule on a builtin module name must return NO_ERROR and a valid handle.
    #[test]
    fn test_dos_load_module_builtin_returns_ok() {
        use super::super::{ApiResult, mutex_ext::MutexExt};
        use super::super::constants::NO_ERROR;
        let loader = Loader::new_mock();

        // Write "UCONV\0" to guest memory so read_guest_string works.
        let name_addr = loader.shared.mem_mgr.lock_or_recover().alloc(8).unwrap();
        loader.guest_write_bytes(name_addr, b"UCONV\0").unwrap();
        let hmod_addr = loader.shared.mem_mgr.lock_or_recover().alloc(4).unwrap();

        let result = loader.dos_load_module(0, 0, name_addr, hmod_addr);
        assert!(matches!(result, ApiResult::Normal(NO_ERROR)));

        let h = loader.guest_read::<u32>(hmod_addr).unwrap();
        assert_ne!(h, 0, "handle must be non-zero");

        let dll_mgr = loader.shared.dll_mgr.lock_or_recover();
        let dll = dll_mgr.find_by_handle(h).expect("builtin handle must be registered");
        assert_eq!(dll.name, "UCONV");
        assert!(dll.is_builtin, "must be marked as builtin");
    }

    /// Second DosLoadModule call on the same builtin must reuse the existing handle.
    #[test]
    fn test_dos_load_module_builtin_reuse_handle() {
        use super::super::mutex_ext::MutexExt;
        let loader = Loader::new_mock();

        let name_addr = loader.shared.mem_mgr.lock_or_recover().alloc(8).unwrap();
        loader.guest_write_bytes(name_addr, b"MDM\0").unwrap();
        let hmod1 = loader.shared.mem_mgr.lock_or_recover().alloc(4).unwrap();
        let hmod2 = loader.shared.mem_mgr.lock_or_recover().alloc(4).unwrap();

        let _ = loader.dos_load_module(0, 0, name_addr, hmod1);
        let _ = loader.dos_load_module(0, 0, name_addr, hmod2);

        let h1 = loader.guest_read::<u32>(hmod1).unwrap();
        let h2 = loader.guest_read::<u32>(hmod2).unwrap();
        assert_eq!(h1, h2, "same builtin must return the same handle");
    }

    /// DosQueryProcAddr on a builtin handle resolves to the expected thunk address.
    #[test]
    fn test_dos_query_proc_addr_builtin_ordinal() {
        use super::super::mutex_ext::MutexExt;
        use super::super::constants::{NO_ERROR, MAGIC_API_BASE, UCONV_BASE, MDM_BASE};
        let loader = Loader::new_mock();

        // Load UCONV builtin
        let name_addr = loader.shared.mem_mgr.lock_or_recover().alloc(8).unwrap();
        loader.guest_write_bytes(name_addr, b"UCONV\0").unwrap();
        let hmod_addr = loader.shared.mem_mgr.lock_or_recover().alloc(4).unwrap();
        let pfn_addr = loader.shared.mem_mgr.lock_or_recover().alloc(4).unwrap();

        let _ = loader.dos_load_module(0, 0, name_addr, hmod_addr);
        let h = loader.guest_read::<u32>(hmod_addr).unwrap();

        // Ordinal 1 = UniCreateUconvObject → thunk at MAGIC_API_BASE + UCONV_BASE + 1
        let rc = loader.dos_query_proc_addr(h, 1, 0, pfn_addr);
        assert_eq!(rc, NO_ERROR, "DosQueryProcAddr for builtin ordinal 1 must succeed");
        let got = loader.guest_read::<u32>(pfn_addr).unwrap();
        let expected = (MAGIC_API_BASE as u32) + UCONV_BASE + 1;
        assert_eq!(got, expected, "thunk address mismatch for UCONV ordinal 1");

        // Load MDM builtin; ordinal 2 = mciSendString → MAGIC_API_BASE + MDM_BASE + 2
        loader.guest_write_bytes(name_addr, b"MDM\0").unwrap();
        let hmod2 = loader.shared.mem_mgr.lock_or_recover().alloc(4).unwrap();
        let _ = loader.dos_load_module(0, 0, name_addr, hmod2);
        let h2 = loader.guest_read::<u32>(hmod2).unwrap();

        let rc2 = loader.dos_query_proc_addr(h2, 2, 0, pfn_addr);
        assert_eq!(rc2, NO_ERROR);
        let got2 = loader.guest_read::<u32>(pfn_addr).unwrap();
        assert_eq!(got2, (MAGIC_API_BASE as u32) + MDM_BASE + 2);
    }

    /// DosQueryProcAddr by name on a builtin handle: the registry gives the
    /// module's own ordinal, added to the module base once (it used to be
    /// the flat ordinal, so the base was added twice).
    #[test]
    fn test_dos_query_proc_addr_builtin_name() {
        use super::super::mutex_ext::MutexExt;
        use super::super::constants::{NO_ERROR, MAGIC_API_BASE, WARPINE_BASE, PMSHAPI_BASE};
        let loader = Loader::new_mock();
        let name_addr = loader.shared.mem_mgr.lock_or_recover().alloc(32).unwrap();
        let hmod_addr = loader.shared.mem_mgr.lock_or_recover().alloc(4).unwrap();
        let pfn_addr = loader.shared.mem_mgr.lock_or_recover().alloc(4).unwrap();
        let by_name = |module: &[u8], proc_name: &[u8]| {
            loader.guest_write_bytes(name_addr, module).unwrap();
            let _ = loader.dos_load_module(0, 0, name_addr, hmod_addr);
            let h = loader.guest_read::<u32>(hmod_addr).unwrap();
            loader.guest_write_bytes(name_addr, proc_name).unwrap();
            let rc = loader.dos_query_proc_addr(h, 0, name_addr, pfn_addr);
            (rc, loader.guest_read::<u32>(pfn_addr).unwrap())
        };
        assert_eq!(by_name(b"WARPINE\0", b"WrpTime64\0"),
                   (NO_ERROR, MAGIC_API_BASE as u32 + WARPINE_BASE + 1));
        assert_eq!(by_name(b"WARPINE.DLL\0", b"WrpMakeTime64\0"),
                   (NO_ERROR, MAGIC_API_BASE as u32 + WARPINE_BASE + 4));
        assert_eq!(by_name(b"PMSHAPI\0", b"WinStartApp\0"),
                   (NO_ERROR, MAGIC_API_BASE as u32 + PMSHAPI_BASE + 119));
        assert_eq!(by_name(b"WARPINE\0", b"WrpNoSuchCall\0"), (ERROR_INVALID_NAME, 0));
    }

    /// A handle of no loaded module, or one already freed:
    /// ERROR_INVALID_HANDLE (it was NO_ERROR).
    #[test]
    fn test_dos_free_module_of_no_module_is_an_invalid_handle() {
        use super::super::{ApiResult, constants::{ERROR_INVALID_HANDLE, NO_ERROR}};
        let loader = Loader::new_mock();
        assert!(matches!(loader.dos_free_module(0x7777), ApiResult::Normal(ERROR_INVALID_HANDLE)));
        let h = register_fake_dll(&loader, "ONCE", vec![], None);
        assert!(matches!(loader.dos_free_module(h), ApiResult::Normal(NO_ERROR)));
        assert!(matches!(loader.dos_free_module(h), ApiResult::Normal(ERROR_INVALID_HANDLE)), "freed already");
    }

    #[test]
    fn test_dos_free_module_still_referenced_returns_normal() {
        use super::super::{ApiResult, mutex_ext::MutexExt};
        use super::super::constants::NO_ERROR;

        let loader = Loader::new_mock();
        let h = register_fake_dll(&loader, "TESTDLL", vec![0x1000], None);
        // Bump refcount to 2 first
        load_again(&loader, h);

        let result = loader.dos_free_module(h);
        assert!(matches!(result, ApiResult::Normal(c) if c == NO_ERROR));
        // DLL still loaded with refcount 1
        assert!(loader.shared.dll_mgr.lock_or_recover().find_by_handle(h).is_some());
    }

    #[test]
    fn test_dos_free_module_no_initterm_returns_normal_and_frees_pages() {
        use super::super::{ApiResult, mutex_ext::MutexExt};
        use super::super::constants::NO_ERROR;

        let loader = Loader::new_mock();
        let base = loader.shared.mem_mgr.lock_or_recover().alloc(64).unwrap();
        let h = register_fake_dll(&loader, "NODLL", vec![base], None);

        let result = loader.dos_free_module(h);
        assert!(matches!(result, ApiResult::Normal(c) if c == NO_ERROR));
        // DLL removed from manager
        assert!(loader.shared.dll_mgr.lock_or_recover().find_by_handle(h).is_none());
        // Page returned to allocator — re-alloc should succeed at the same address
        let new_base = loader.shared.mem_mgr.lock_or_recover().alloc(64).unwrap();
        assert_eq!(new_base, base, "freed page should be reusable");
    }

    /// DosGetResource / DosQueryResourceSize look in the module named by
    /// hmod (0 = the executable); a DLL's resources go with its last
    /// DosFreeModule.
    #[test]
    fn test_resources_are_found_by_module_and_dropped_on_unload() {
        use super::super::mutex_ext::MutexExt;
        use super::super::constants::NO_ERROR;
        use super::super::managers::EXE_RESOURCE_MODULE;

        let loader = Loader::new_mock();
        let base = loader.shared.mem_mgr.lock_or_recover().alloc(64).unwrap();
        let h = register_fake_dll(&loader, "RESDLL", vec![base], None);
        load_again(&loader, h);
        {
            let mut res = loader.shared.resource_mgr.lock_or_recover();
            res.add(EXE_RESOURCE_MODULE, 5, 1, 0x7000, 11);
            res.add(h, 5, 1, base, 22);
        }
        let out = loader.shared.mem_mgr.lock_or_recover().alloc(4).unwrap();
        let size_of = |hmod: u32| {
            let rc = loader.dos_query_resource_size(hmod, 5, 1, out);
            (rc == NO_ERROR).then(|| loader.guest_read::<u32>(out).unwrap())
        };
        assert_eq!(size_of(0), Some(11), "NULLHANDLE: the executable's");
        assert_eq!(size_of(h), Some(22), "the DLL's own");
        assert_eq!(loader.dos_get_resource(h, 5, 1, out), NO_ERROR);
        assert_eq!(loader.guest_read::<u32>(out).unwrap(), base);
        assert_ne!(loader.dos_get_resource(h, 5, 2, out), NO_ERROR, "no such id in the DLL");

        let _ = loader.dos_free_module(h);
        assert_eq!(size_of(h), Some(22), "still referenced once: still there");
        let _ = loader.dos_free_module(h);
        assert_eq!(size_of(h), None, "unloaded: gone");
        assert_eq!(size_of(0), Some(11), "the executable's stay");
    }

    #[test]
    fn test_dos_free_module_with_initterm_terminates_it_first() {
        use super::super::ApiResult;
        use super::super::pm_hook::{CallStep, ChainEnd, ChainThen};

        let loader = Loader::new_mock();
        let base = loader.shared.mem_mgr.lock_or_recover().alloc(64).unwrap();
        let initterm = 0x5000u32;
        let h = register_fake_dll(&loader, "INITTDLL", vec![base], Some(initterm));

        let ApiResult::CallChain(mut chain) = loader.dos_free_module(h) else { panic!("a call") };
        assert_eq!(chain.steps.pop_front(), Some(CallStep::hook(initterm, vec![h, 1], false)));
        assert!(chain.steps.is_empty() && chain.then == ChainThen::FreeModule { hmod: h, rc: NO_ERROR });
        // The module is gone at once, its objects after the call.
        assert!(loader.shared.dll_mgr.lock_or_recover().find_by_handle(h).is_none());
        assert!(loader.shared.mem_mgr.lock_or_recover().block_size(base).is_some());
        chain.returned(0, false);
        assert_eq!(loader.finish_chain(&chain), ChainEnd::Return(NO_ERROR), "a DLL cannot refuse");
        assert!(loader.shared.mem_mgr.lock_or_recover().block_size(base).is_none());
    }

    // ── dos_map_case / map_case_guest_buf ─────────────────────────────────────

    /// Allocate a small guest buffer, write `data`, call `dos_map_case`, read back.
    fn run_map_case(loader: &Loader, cp: u32, data: &[u8]) -> Vec<u8> {
        use std::sync::atomic::Ordering;
        loader.shared.active_codepage.store(cp, Ordering::Relaxed);
        let buf = loader.shared.mem_mgr.lock_or_recover().alloc(data.len() as u32 + 4).unwrap();
        loader.guest_write_bytes(buf, data).unwrap();
        assert_eq!(loader.dos_map_case(data.len() as u32, 0, super::GuestPtr::narrow(buf)), super::super::constants::NO_ERROR);
        (0..data.len()).map(|i| loader.guest_read::<u8>(buf + i as u32).unwrap()).collect()
    }

    // ASCII lowercase → uppercase in CP437.
    #[test]
    fn test_dos_map_case_ascii_cp437() {
        let loader = Loader::new_mock();
        let result = run_map_case(&loader, 437, b"hello");
        assert_eq!(result, b"HELLO");
    }

    // CP850: é (0x82) → É (0x90)
    #[test]
    fn test_dos_map_case_cp850_e_acute() {
        let loader = Loader::new_mock();
        let result = run_map_case(&loader, 850, &[0x82]);
        assert_eq!(result, &[0x90]);
    }

    // CP866: Cyrillic а (0xA0) → А (0x80)
    #[test]
    fn test_dos_map_case_cp866_cyrillic() {
        let loader = Loader::new_mock();
        // "аб" in CP866: 0xA0 0xA1 → "АБ": 0x80 0x81
        let result = run_map_case(&loader, 866, &[0xA0, 0xA1]);
        assert_eq!(result, &[0x80, 0x81],
            "CP866 аб should uppercase to АБ");
    }

    // CP932 (Shift-JIS): DBCS pair あ (0x82 0xA0, U+3042) — no case variant →
    // bytes unchanged.
    #[test]
    fn test_dos_map_case_cp932_hiragana_unchanged() {
        let loader = Loader::new_mock();
        // あ has no uppercase variant in Unicode; bytes must be unchanged.
        let result = run_map_case(&loader, 932, &[0x82, 0xA0]);
        assert_eq!(result, &[0x82, 0xA0],
            "CP932 あ (no case) must be unchanged");
    }

    // CP932 mixed: ASCII before DBCS pair.
    #[test]
    fn test_dos_map_case_cp932_mixed_ascii_and_dbcs() {
        let loader = Loader::new_mock();
        // 'a' (0x61) followed by DBCS あ (0x82 0xA0)
        let result = run_map_case(&loader, 932, &[0x61, 0x82, 0xA0]);
        assert_eq!(result[0], b'A', "ASCII 'a' must uppercase to 'A'");
        assert_eq!(result[1], 0x82, "DBCS lead byte must be unchanged");
        assert_eq!(result[2], 0xA0, "DBCS trail byte must be unchanged");
    }

    /// Code review 2026-12-04: DosMapCase ignored `COUNTRYCODE.codepage`;
    /// DosQueryCtryInfo reported the host locale's codepage and 44 bytes
    /// written even into a shorter buffer.
    #[test]
    fn nls_calls_use_the_requested_or_process_codepage() {
        use std::sync::atomic::Ordering;
        use super::super::constants::NO_ERROR;
        let loader = Loader::new_mock();
        loader.shared.active_codepage.store(437, Ordering::Relaxed);
        let buf = loader.shared.mem_mgr.lock_or_recover().alloc(128).unwrap();
        let (pcc, text, info, pcb) = (buf, buf + 16, buf + 32, buf + 96);
        // COUNTRYCODE { country 0, codepage 866 }: CP866's а (0xA0) → А (0x80);
        // in CP437 0xA0 is á, which would become 0xA0 unchanged.
        loader.guest_write::<u32>(pcc, 0).unwrap();
        loader.guest_write::<u32>(pcc.wrapping_add(4), 866).unwrap();
        loader.guest_write_bytes(text, &[0xA0]).unwrap();
        assert_eq!(loader.dos_map_case(1, pcc, super::GuestPtr::narrow(text)), NO_ERROR);
        assert_eq!(loader.guest_read::<u8>(text), Some(0x80));
        assert_eq!(loader.dos_query_ctry_info(44, pcc, info, pcb), NO_ERROR);
        assert_eq!(loader.guest_read::<u32>(info.wrapping_add(4)), Some(866), "the codepage asked for");
        assert_eq!(loader.guest_read::<u32>(pcb), Some(44));
        assert_eq!(loader.dos_query_ctry_info(44, 0, info, pcb), NO_ERROR);
        assert_eq!(loader.guest_read::<u32>(info.wrapping_add(4)), Some(437), "the process codepage");
        loader.guest_write::<u32>(info.wrapping_add(8), 0xDEAD_BEEF).unwrap();
        assert_eq!(loader.dos_query_ctry_info(8, 0, info, pcb), super::super::constants::ERROR_NLS_TABLE_TRUNCATED);
        assert_eq!(loader.guest_read::<u32>(pcb), Some(8), "only the bytes written");
        assert_eq!(loader.guest_read::<u32>(info.wrapping_add(8)), Some(0xDEAD_BEEF), "nothing past cb");
    }

    #[test]
    fn a_string_that_is_nowhere_is_not_mapped() {
        use super::super::constants::{ERROR_INVALID_PARAMETER, NO_ERROR};
        let loader = Loader::new_mock();
        assert_eq!(loader.dos_map_case(4, 0, super::GuestPtr::narrow(0)), ERROR_INVALID_PARAMETER);
        assert_eq!(loader.dos_map_case(0, 0, super::GuestPtr::narrow(0)), NO_ERROR, "nothing to map");
    }

    /// ADR-0247: the country asked for, not only the user's, and 40 bytes
    /// are enough; the area past the answer is zeroed.
    #[test]
    fn a_country_asked_for_gives_its_formats() {
        use super::super::constants::*;
        let loader = Loader::new_mock();
        let buf = loader.alloc_zeroed(256).unwrap();
        let (pcc, info, pcb) = (buf, buf + 16, buf + 200);
        let ask = |country: u32, codepage: u32, cb| {
            loader.guest_write::<u32>(pcc, country).unwrap();
            loader.guest_write::<u32>(pcc.wrapping_add(4), codepage).unwrap();
            loader.guest_write_bytes(info, &[0xEE; 100]).unwrap();
            let rc = loader.dos_query_ctry_info(cb, pcc, info, pcb);
            (rc, loader.guest_read_bytes(info, 100).unwrap())
        };
        let (rc, germany) = ask(49, 850, 100);
        assert_eq!((rc, &germany[..12], &germany[12..16]), (NO_ERROR, &[49, 0, 0, 0, 0x52, 3, 0, 0, 1, 0, 0, 0][..], &b"EUR\0"[..]));
        assert_eq!((&germany[17..18], &germany[44..]), (&b"."[..], &[0u8; 56][..]), "nothing stays of what was there");
        assert_eq!((ask(0, 0, 44).1[0], loader.guest_read::<u32>(pcb)), (1, Some(44)), "the user's own");
        let (rc, short) = ask(49, 850, 40);
        assert_eq!((rc, &short[..40], short[40]), (NO_ERROR, &germany[..40], 0xEE));
        assert_eq!(ask(49, 850, 39).0, ERROR_NLS_TABLE_TRUNCATED);
        assert_eq!((ask(999, 0, 44).0, ask(0, 999, 44).0), (ERROR_NLS_NO_CTRY_CODE, ERROR_CODE_PAGE_NOT_FOUND));
        assert_eq!((ask(999, 0, 100).1[0], loader.guest_read::<u32>(pcb)), (0xEE, Some(39)), "a refusal writes nothing");
        assert_eq!(loader.dos_query_ctry_info(44, u32::MAX - 5, info, pcb), ERROR_INVALID_PARAMETER);
    }
}
