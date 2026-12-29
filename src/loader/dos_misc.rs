// SPDX-License-Identifier: GPL-3.0-or-later
//
// Smaller DOSCALLS and QUECALLS calls (ADR-0086): the high-resolution
// timer, the module an address lies in, error classification, a
// procedure's type, thread and process checks, file-handle protection
// (the DosProtect* calls on top of the plain file calls) and DosPeekQueue.
// Signatures from Open Watcom's `bsedos.h` and the Toolkit's.

use std::time::Instant;

use super::constants::*;
use super::guest_ptr::GuestPtr;
use super::mutex_ext::MutexExt;

/// The rate DosTmrQueryTime counts at: the PC timer's 1.193182 MHz
/// (unverified for OS/2).
pub const TIMER_FREQUENCY: u64 = 1_193_182;
/// `<bsedos.h>`: DosQueryProcType's answers.
const PT_32BIT: u32 = 1;
/// `<bseerr.h>`: error classes, actions and loci (DosErrClass).
const ERRCLASS_OUTRES: u32 = 1;
const ERRCLASS_TEMPSIT: u32 = 2;
const ERRCLASS_AUTH: u32 = 3;
const ERRCLASS_INTRN: u32 = 4;
const ERRCLASS_APPERR: u32 = 7;
const ERRCLASS_NOTFND: u32 = 8;
const ERRCLASS_BADFMT: u32 = 9;
const ERRCLASS_LOCKED: u32 = 10;
const ERRCLASS_ALREADY: u32 = 12;
const ERRCLASS_UNK: u32 = 13;
const ERRACT_RETRY: u32 = 1;
const ERRACT_DLYRET: u32 = 2;
const ERRACT_USER: u32 = 3;
const ERRACT_ABORT: u32 = 4;
const ERRLOC_UNK: u32 = 1;
const ERRLOC_DISK: u32 = 2;
const ERRLOC_MEM: u32 = 5;
/// `<bseerr.h>`: errors these calls return.
const ERROR_INVALID_THREADID: u32 = 309;
const ERROR_INVALID_ADDRESS: u32 = 487;
/// `DCWW_WAIT` (0) / `DCWW_NOWAIT` (1).
pub const DCWW_WAIT: u32 = 0;
/// The multiplier that makes a handle's FHLOCK (a handle-protection
/// lock id); any value a program does not guess works (unverified).
const FHLOCK_SALT: u32 = 0x9E37_79B1;

/// The FHLOCK of handle `hf`.
pub fn fh_lock(hf: u32) -> u32 { hf.wrapping_mul(FHLOCK_SALT) | 1 }

/// DosErrClass's classification of OS/2 error `code`: (class, action,
/// locus). From the classes' meanings in `<bseerr.h>`; the per-error
/// table OS/2 uses is not public (unverified).
pub fn error_class(code: u32) -> (u32, u32, u32) {
    match code {
        2 | 3 | 15 | 18 | 110 | 123 => (ERRCLASS_NOTFND, ERRACT_USER, ERRLOC_DISK),
        4 | 8 | 112 => (ERRCLASS_OUTRES, ERRACT_ABORT, if code == 8 { ERRLOC_MEM } else { ERRLOC_DISK }),
        5 | 19 | 65 => (ERRCLASS_AUTH, ERRACT_USER, ERRLOC_DISK),
        32 | 33 => (ERRCLASS_LOCKED, ERRACT_DLYRET, ERRLOC_DISK),
        80 | 183 => (ERRCLASS_ALREADY, ERRACT_USER, ERRLOC_DISK),
        6 | 87 | 111 | 124 | 487 => (ERRCLASS_APPERR, ERRACT_ABORT, ERRLOC_UNK),
        11 | 13 | 193 => (ERRCLASS_BADFMT, ERRACT_ABORT, ERRLOC_UNK),
        95 | 170 => (ERRCLASS_TEMPSIT, ERRACT_RETRY, ERRLOC_UNK),
        1 => (ERRCLASS_INTRN, ERRACT_ABORT, ERRLOC_UNK),
        _ => (ERRCLASS_UNK, ERRACT_ABORT, ERRLOC_UNK),
    }
}

/// When the timer started (the process's first DosTmrQueryTime).
fn timer_start() -> Instant {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *START.get_or_init(Instant::now)
}

impl super::Loader {
    /// DosTmrQueryFreq(PULONG pulTmrFreq).
    pub fn dos_tmr_query_freq(&self, p: u32) -> u32 {
        match self.guest_write::<u32>(p, TIMER_FREQUENCY as u32) { Some(()) => NO_ERROR, None => ERROR_INVALID_PARAMETER }
    }

    /// DosTmrQueryTime(PQWORD pqwTmrTime): the counter, at
    /// `TIMER_FREQUENCY`, low ULONG first.
    pub fn dos_tmr_query_time(&self, p: u32) -> u32 {
        let ticks = (timer_start().elapsed().as_nanos() * TIMER_FREQUENCY as u128 / 1_000_000_000) as u64;
        match self.guest_write_bytes(p, &ticks.to_le_bytes()) { Some(()) => NO_ERROR, None => ERROR_INVALID_PARAMETER }
    }

    /// DosQueryModFromEIP(PHMODULE phMod, PULONG pObjNum, ULONG cbBuf, PCHAR pBuf,
    /// PULONG pOffset, ULONG address): the module, object (from 0,
    /// unverified) and offset `address` lies in, and the module's name.
    pub fn dos_query_mod_from_eip(&self, phmod: u32, pobj: u32, cb: u32, pbuf: u32, poff: u32, address: u32) -> u32 {
        let found = {
            let dlls = self.shared.dll_mgr.lock_or_recover();
            let exe = dlls.exe_objects.iter().enumerate()
                .find(|&(_, &(base, size))| address >= base && address - base < size)
                .map(|(i, &(base, _))| (self.guest_read::<u32>(PIB_BASE + 8).unwrap_or(0), i as u32, address - base, dlls.exe_name.clone()));
            exe.or_else(|| dlls.find_object(address))
        };
        let Some((hmod, obj, off, name)) = found else { return ERROR_INVALID_ADDRESS };
        let mut name = super::codepage::cp_encode(&name, self.shared.active_codepage.load(std::sync::atomic::Ordering::Relaxed));
        name.push(0);
        if name.len() as u64 > u64::from(cb) { return ERROR_BUFFER_OVERFLOW; }
        // All places before the first is written (ADR-0193).
        let places = [(phmod, 4), (pobj, 4), (poff, 4), (pbuf, name.len())];
        if !places.iter().all(|&(at, n)| self.guest_output_ok(at, n)) { return ERROR_INVALID_PARAMETER; }
        self.write_out::<u32>(phmod, hmod);
        self.write_out::<u32>(pobj, obj);
        self.write_out::<u32>(poff, off);
        self.write_out_bytes(pbuf, &name);
        NO_ERROR
    }

    /// DosErrClass(ULONG code, PULONG pClass, PULONG pAction, PULONG pLocus).
    pub fn dos_err_class(&self, code: u32, pclass: u32, paction: u32, plocus: u32) -> u32 {
        let (class, action, locus) = error_class(code);
        let places = [pclass, paction, plocus];
        if !places.iter().all(|&at| self.guest_output_ok(at, 4)) { return ERROR_INVALID_PARAMETER; }
        for (at, value) in places.into_iter().zip([class, action, locus]) { self.write_out::<u32>(at, value); }
        NO_ERROR
    }

    /// DosQueryProcType(HMODULE hmod, ULONG ordinal, PCSZ pszName, PULONG pulProcType):
    /// every procedure Warpine finds is 32-bit (its 16-bit entry points
    /// are reached through thunks).
    pub fn dos_query_proc_type(&self, hmod: u32, ordinal: u32, psz: u32, ptype: u32) -> u32 {
        let Some(scratch) = self.alloc_zeroed(4) else { return ERROR_NOT_ENOUGH_MEMORY };
        let rc = self.dos_query_proc_addr(hmod, ordinal, psz, scratch);
        self.shared.mem_mgr.lock_or_recover().free(scratch);
        if rc != NO_ERROR { return rc; }
        match self.guest_write::<u32>(ptype, PT_32BIT) { Some(()) => NO_ERROR, None => ERROR_INVALID_PARAMETER }
    }

    /// DosVerifyPidTid(PID pid, TID tid): whether thread `tid` of process
    /// `pid` runs. Of another process of the session only the number of its
    /// threads is known: one numbered up to that is taken to run
    /// (Warpine's, unverified). A package's program hears only of its own
    /// package's.
    pub fn dos_verify_pid_tid(&self, pid: u32, tid: u32) -> u32 {
        if pid != self.shared.process_id() {
            if self.handle_of_process(pid).is_none() { return ERROR_INVALID_PROCID; }
            let threads = self.shared.thread_slots.lock_or_recover().session()
                .and_then(|s| s.tables().ok()?.threads_of(pid).ok()?);
            return match threads {
                None => ERROR_INVALID_PROCID,
                Some(n) if (1..=n).contains(&tid) => NO_ERROR,
                Some(_) => ERROR_INVALID_THREADID,
            };
        }
        if self.shared.threads.table.lock_or_recover().is_running(tid) { NO_ERROR } else { ERROR_INVALID_THREADID }
    }

    /// DosCancelLockRequest(HFILE hf, PFILELOCK pflLock) / the L form (a
    /// `FILELOCKL`, `large`): every thread that waits in `DosSetFileLocks`
    /// for this range on this handle stops waiting; none does:
    /// `ERROR_CANCEL_VIOLATION`.
    pub fn dos_cancel_lock_request(&self, hf: u32, plock: u32, large: bool) -> u32 {
        if plock == 0 { return ERROR_INVALID_PARAMETER; }
        let range = match self.read_lock_range(plock, large) { Ok(r) => r, Err(e) => return e };
        // An empty range is never waited for.
        let range = range.unwrap_or(super::vfs::FileLockRange { offset: 0, length: 0 });
        self.shared.drive_mgr.lock_or_recover().cancel_lock_waits(hf, range).map_or_else(|e| e.0, |()| NO_ERROR)
    }

    // ── List I/O (DosListIO, DosListIOL) ─────────────────────────────────

    /// DosListIO (ordinal 996) / DosListIOL (990, `large`): `count`
    /// `LISTIO` (52 bytes) or `LISTIOL` (56: a `LONGLONG` offset) entries
    /// at `plist`, each a seek of its handle (`CmdFlag`'s low bits:
    /// `FILE_BEGIN` / `FILE_CURRENT` / `FILE_END`) to `Offset` and then a
    /// read (`LISTIO_READ`) or write (`LISTIO_WRITE`) of `NumBytes` at
    /// `pBuffer`; each entry gets its `Actual` and `RetCode`.
    /// Both modes run the entries in order; `LISTIO_ORDERED` leaves those
    /// after a failed one unissued, `LISTIO_UNORDERED` issues all (Control
    /// Program Reference). The result is the first entry's error, or
    /// `NO_ERROR`. Warpine's choices (unverified): an entry with neither or
    /// both of `LISTIO_READ` / `LISTIO_WRITE` fails with
    /// `ERROR_INVALID_PARAMETER`; more than `MAX_LISTIO_ENTRIES` is
    /// `ERROR_INVALID_PARAMETER`.
    pub fn dos_list_io(&self, mode: u32, count: u32, plist: u32, large: bool) -> u32 {
        self.dos_list_io_at(mode, count, GuestPtr::narrow(plist), large)
    }

    /// [`Self::dos_list_io`] with a list at the program's width: a WE
    /// program's entries hold an 8-byte buffer pointer (56 and 60 bytes).
    /// Entries and buffers are read and written where they lie, one entry
    /// after the other, so that of two reads into one place the last wins
    /// and an entry may read what one before it read.
    pub(crate) fn dos_list_io_at(&self, mode: u32, count: u32, plist: GuestPtr, large: bool) -> u32 {
        const SEEK_METHOD: u32 = 3;
        if mode != LISTIO_ORDERED && mode != LISTIO_UNORDERED { return ERROR_INVALID_PARAMETER; }
        if count > MAX_LISTIO_ENTRIES { return ERROR_INVALID_PARAMETER; }
        // Member offsets; the LONGLONG offset moves the rest by 4, an
        // 8-byte pointer what follows it by 4 more.
        let wide = matches!(plist, GuestPtr::Wide(_));
        let (size, buffer_at) = if large { (LISTIOL_SIZE, 16) } else { (LISTIO_SIZE, 12) };
        let (size, len_at) = if wide { (size + 4, buffer_at + 8) } else { (size, buffer_at + 4) };
        let (actual_at, rc_at) = (len_at + 4, len_at + 8);
        let entry = |i: u32| plist.checked_add(u64::from(i) * u64::from(size)).filter(|e| e.checked_add(u64::from(size)).is_some());
        // Every entry's Actual and RetCode are checked before any I/O, so
        // a list with an unwritable output does nothing (ADR-0193 rule 6).
        for i in 0..count {
            let Some(outputs) = entry(i).and_then(|e| e.checked_add(actual_at)) else { return ERROR_INVALID_PARAMETER };
            if !self.output_ok_at(outputs, 8) { return ERROR_INVALID_PARAMETER; }
        }
        let mut first_error = NO_ERROR;
        for i in 0..count {
            let Some(e) = entry(i) else { return ERROR_INVALID_PARAMETER };
            let offset = if large {
                e.checked_add(8).and_then(|p| self.read_at::<u64>(p)).map(|v| v as i64)
            } else {
                self.i32_at(e, 8).map(i64::from)
            };
            let (Some(hf), Some(cmd), Some(offset), Some(buf), Some(len), Some(actual), Some(result)) =
                (self.u32_at(e, 0), self.u32_at(e, 4), offset, self.ptr_at(e, buffer_at), self.u32_at(e, len_at),
                 e.checked_add(actual_at), e.checked_add(rc_at)) else {
                return ERROR_INVALID_PARAMETER;
            };
            self.write_out_at::<u32>(actual, 0);
            let rc = match cmd & (LISTIO_READ | LISTIO_WRITE) {
                LISTIO_READ | LISTIO_WRITE => self.plain(hf, || match self.dos_set_file_ptr_l(hf, offset, cmd & SEEK_METHOD, 0) {
                    NO_ERROR if cmd & LISTIO_READ != 0 => self.dos_read_at(hf, buf, len, actual),
                    NO_ERROR => self.dos_write_at(hf, buf, len, actual),
                    e => e,
                }),
                _ => ERROR_INVALID_PARAMETER,
            };
            self.write_out_at::<u32>(result, rc);
            if first_error == NO_ERROR { first_error = rc; }
            if rc != NO_ERROR && mode == LISTIO_ORDERED { break; }
        }
        first_error
    }

    // ── File-handle protection (DosProtect*) ────────────────────────────

    /// Whether a call with FHLOCK `lock` (0: a plain call) may use handle
    /// `hf`: a protected handle (`OPEN_FLAGS_PROTECTED_HANDLE`) only with its
    /// own, any other only with 0; else `ERROR_ACCESS_DENIED` (Control
    /// Program Reference, `DosProtectOpen`; for a plain call on a protected
    /// handle unverified). A handle that is not open is left to the call.
    fn protected(&self, hf: u32, lock: u32) -> Result<(), u32> {
        let Some(state) = self.fh_state(hf) else { return Ok(()) };
        let own = if state & OPEN_FLAGS_PROTECTED_HANDLE != 0 { fh_lock(hf) } else { 0 };
        if lock == own { Ok(()) } else { Err(ERROR_ACCESS_DENIED) }
    }

    /// DosProtectOpen(…, pfhFileHandleLockID) and DosProtectOpenL: DosOpen,
    /// and the handle's FHLOCK, 0 for a handle that is not protected.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn dos_protect_open(&self, name: u32, phf: u32, paction: u32, new: super::doscalls::NewFile, flags: u32, mode: u32,
                                   peaop2: u32, plock: u32) -> u32 {
        // Before anything is opened: a file whose lock the program cannot
        // be told of stayed open (ADR-0193 rule 6).
        if !self.guest_output_ok(plock, 4) { return ERROR_INVALID_PARAMETER; }
        let rc = self.dos_open_as(name, phf, paction, new, flags, mode, peaop2);
        if rc == NO_ERROR {
            let hf = self.guest_read::<u32>(phf).unwrap_or(0);
            self.write_out::<u32>(plock, if mode & OPEN_FLAGS_PROTECTED_HANDLE != 0 { fh_lock(hf) } else { 0 });
        }
        rc
    }

    /// DosOpen and DosOpenL, whose handles are never protected.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn dos_open_plain(&self, name: u32, phf: u32, paction: u32, new: super::doscalls::NewFile, flags: u32, mode: u32,
                                 peaop2: u32) -> u32 {
        if mode & OPEN_FLAGS_PROTECTED_HANDLE != 0 { return ERROR_INVALID_PARAMETER; }
        self.dos_open_as(name, phf, paction, new, flags, mode, peaop2)
    }

    /// The other DosProtect* calls: the plain call, once the FHLOCK is
    /// the handle's.
    pub fn dos_protect(&self, hf: u32, lock: u32, call: impl FnOnce() -> u32) -> u32 {
        match self.protected(hf, lock) { Ok(()) => call(), Err(rc) => rc }
    }

    /// A call that has no FHLOCK to give.
    pub fn plain(&self, hf: u32, call: impl FnOnce() -> u32) -> u32 { self.dos_protect(hf, 0, call) }

    // ── DosPeekQueue ────────────────────────────────────────────────────

    /// DosPeekQueue(HQUEUE hq, PREQUESTDATA pRequest, PULONG pcbData, PPVOID ppbuf,
    /// PULONG pElement, BOOL32 fWait, PBYTE pbPriority, HEV hsem): a copy of
    /// an element, left in the queue: the first (`*pElement` 0), or the one
    /// after the element code given; its code goes to `*pElement`.
    #[allow(clippy::too_many_arguments)]
    pub fn dos_peek_queue(&self, hq: u32, preq: u32, pcb: u32, ppbuf: u32, pelem: u32, wait: u32, pprio: u32) -> u32 {
        let after = self.guest_read::<u32>(pelem).unwrap_or(0);
        // The writer's address, as DosReadQueue gives it.
        self.peek_queue(hq, after, wait, &|entry| {
            self.give_queue_element(entry, preq, pcb, ppbuf, pprio) && self.guest_write::<u32>(pelem, entry.id).is_some()
        })
    }

    /// DosPeekQueue's work: the element after the one of code `after` (0:
    /// the first), written out by `give` at the caller's width with its
    /// code (whether every write went).
    pub(crate) fn peek_queue(&self, hq: u32, after: u32, wait: u32, give: &dyn Fn(&super::ipc::QueueEntry) -> bool) -> u32 {
        let Some(q_arc) = self.shared.queue_mgr.lock_or_recover().get(hq) else {
            // Only the owner peeks at its queue (ADR-0172).
            return if self.shared.queue_mgr.lock_or_recover().get_remote(hq).is_some() { ERROR_QUE_PROC_NOT_OWNED }
                   else { ERROR_QUE_INVALID_HANDLE };
        };
        let (cond, cond_lock) = {
            let q = q_arc.lock_or_recover();
            (std::sync::Arc::clone(&q.cond), std::sync::Arc::clone(&q.cond_lock))
        };
        loop {
            if self.stop_or_restart() { return ERROR_INTERRUPT; }
            // Closed while this thread waited (ADR-0193 rule 1).
            if !self.shared.queue_mgr.lock_or_recover().get(hq).is_some_and(|q| std::sync::Arc::ptr_eq(&q, &q_arc)) {
                return ERROR_QUE_INVALID_HANDLE;
            }
            let found = {
                let q = q_arc.lock_or_recover();
                let start = match after {
                    0 => Some(0),
                    code => q.items.iter().position(|e| e.id == code).map(|p| p + 1),
                };
                match start {
                    None => return ERROR_QUE_ELEMENT_NOT_EXIST,
                    Some(i) => q.items.get(i).cloned(),
                }
            };
            if let Some(entry) = found {
                return if give(&entry) { NO_ERROR } else { ERROR_INVALID_PARAMETER };
            }
            if wait != DCWW_WAIT { return ERROR_QUE_EMPTY; }
            let guard = cond_lock.lock_or_recover();
            let _ = cond.wait_timeout(guard, std::time::Duration::from_millis(100));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_are_classified() {
        assert_eq!(error_class(2), (ERRCLASS_NOTFND, ERRACT_USER, ERRLOC_DISK));
        assert_eq!(error_class(8), (ERRCLASS_OUTRES, ERRACT_ABORT, ERRLOC_MEM));
        assert_eq!(error_class(32).0, ERRCLASS_LOCKED);
        assert_eq!(error_class(9999), (ERRCLASS_UNK, ERRACT_ABORT, ERRLOC_UNK));
    }

    #[test]
    fn built_in_modules_are_loaded_and_only_find_what_they_implement() {
        let l = super::super::Loader::new_mock();
        let buf = l.alloc_zeroed(64).unwrap();
        l.guest_write_bytes(buf, b"DOSCALLS\0").unwrap();
        assert_eq!(l.dos_query_module_handle(buf, buf + 16), NO_ERROR, "DOSCALLS is always loaded");
        let hmod = l.guest_read::<u32>(buf.wrapping_add(16)).unwrap();
        assert_eq!(l.dos_query_proc_addr(hmod, 234, 0, buf + 20), NO_ERROR, "DosExit");
        assert_ne!(l.guest_read::<u32>(buf.wrapping_add(20)), Some(0));
        assert_eq!(l.dos_query_proc_addr(hmod, 991, 0, buf + 20), ERROR_INVALID_ORDINAL, "DOS16FSRAMSEMREQUEST2 is not implemented");
    }

    /// DosListIO checks its mode and bound before any entry; an entry with
    /// a bad command or handle gets its RetCode, and the call the first
    /// entry's error.
    #[test]
    fn list_io_checks_mode_count_and_entries() {
        let l = super::super::Loader::new_mock();
        let p = l.alloc_zeroed(2 * LISTIOL_SIZE).unwrap();
        assert_eq!(l.dos_list_io(0, 1, p, false), ERROR_INVALID_PARAMETER, "no mode");
        assert_eq!(l.dos_list_io(LISTIO_ORDERED, MAX_LISTIO_ENTRIES + 1, p, true), ERROR_INVALID_PARAMETER);
        assert_eq!(l.dos_list_io(LISTIO_ORDERED, 0, p, false), NO_ERROR, "nothing to do");
        // Entry 0: no command; entry 1 (LISTIOL): a read of a handle that is no file.
        l.guest_write::<u32>(p.wrapping_add(LISTIOL_SIZE), 9999).unwrap();
        l.guest_write::<u32>(p + LISTIOL_SIZE + 4, LISTIO_READ).unwrap();
        assert_eq!(l.dos_list_io(LISTIO_UNORDERED, 2, p, true), ERROR_INVALID_PARAMETER, "the first entry's error");
        assert_eq!(l.guest_read::<u32>(p.wrapping_add(28)), Some(ERROR_INVALID_PARAMETER), "entry 0's RetCode");
        assert_ne!(l.guest_read::<u32>(p + LISTIOL_SIZE + 28), Some(NO_ERROR), "entry 1 still ran and failed");
    }

    #[test]
    fn locks_belong_to_their_handle() {
        assert_ne!(fh_lock(3), fh_lock(4));
        assert_eq!(fh_lock(3), fh_lock(3));
        assert_ne!(fh_lock(0), 0);
    }

    /// ADR-0244: a file whose lock has no place to go stayed open, with
    /// nobody told its handle.
    #[test]
    fn a_protected_open_without_a_place_for_the_lock_opens_nothing() {
        let l = super::super::Loader::new_mock();
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("A.DAT"), b"x").unwrap();
        let c = super::super::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).unwrap();
        l.shared.drive_mgr.lock_or_recover().mount(2, Box::new(c));
        let (name, phf, plock) = (0x3000u32, 0x3100u32, 0x3200u32);
        l.guest_write_bytes(name, b"C:\\A.DAT\0").unwrap();
        let before = l.shared.drive_mgr.lock_or_recover().table_size();
        let open = |plock| l.dos_protect_open(name, phf, 0, Default::default(), 0x01, OPEN_FLAGS_PROTECTED_HANDLE | 0x40, 0, plock);
        for wrong in [0, 0xFFFF_FFF0, GDT_BASE] {
            assert_eq!(open(wrong), ERROR_INVALID_PARAMETER, "{wrong:#x}");
            assert_eq!(l.shared.drive_mgr.lock_or_recover().table_size(), before, "{wrong:#x}");
        }
        assert_eq!(open(plock), NO_ERROR);
        let hf = l.guest_read::<u32>(phf).unwrap();
        assert_eq!(l.guest_read::<u32>(plock), Some(fh_lock(hf)));
        // Only its lock opens it; a handle that is none is the call's to refuse.
        assert_eq!(l.plain(hf, || NO_ERROR), ERROR_ACCESS_DENIED);
        assert_eq!(l.dos_protect(hf, fh_lock(hf) + 1, || NO_ERROR), ERROR_ACCESS_DENIED);
        // Nor is it closed by a duplicate in its place.
        assert_eq!(l.dos_open_plain(name, phf, 0, Default::default(), 0x01, 0x40, 0), NO_ERROR);
        let other = l.guest_read::<u32>(phf).unwrap();
        l.guest_write::<u32>(phf, hf).unwrap();
        assert_eq!(l.dos_dup_handle(other, phf), ERROR_ACCESS_DENIED);
        assert_eq!(l.dos_close(other), NO_ERROR);
        assert_eq!(l.dos_protect(hf, fh_lock(hf), || l.dos_close(hf)), NO_ERROR);
        assert_eq!(l.plain(hf, || 99), 99);
    }
}
