// SPDX-License-Identifier: GPL-3.0-or-later
//
// OS/2 DOSCALLS and QUECALLS API handler methods.
//
// Handle routing (no fallback), resolved per handle by `handle_target`:
// - Pipe handles (HandleManager): PIPE_HANDLE_BASE+, and any handle a pipe
//   was duplicated into (`DosDupHandle(hPipe, &1)`)
// - VFS file handles (DriveManager): 3.., and standard handles redirected
//   to a file (`DosDupHandle(hFile, &1)`)
// - Console: unredirected standard handles 0/1/2 and duplicates of them
//
// A handle number is in at most one of these tables; VFS file operations
// never fall back to HandleManager and vice versa.

use super::guest_ptr::{GuestPtr, NO_MEMORY};
use std::fs::File;
use std::io::Read;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::thread;
use super::vm_backend::VcpuBackend;
use log::debug;

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::managers::PIPE_HANDLE_BASE;
use super::ipc::*;
use super::file_sharing::PathUse;
use super::vfs::*;

/// The most one `DosRead` takes: far larger than any realistic single
/// read, and a bound on what a program's length makes Warpine allocate.
const MAX_READ_BYTES: u32 = 64 * 1024 * 1024;

/// How often a semaphore wait looks at the process end.
const SEM_POLL: Duration = Duration::from_millis(100);

/// `SEM_IMMEDIATE_RETURN`: a wait that only looks.
const SEM_IMMEDIATE_RETURN: u32 = 0;

/// When a semaphore wait of `msec` ms (`SEM_INDEFINITE_WAIT`: forever) ends.
fn sem_deadline(msec: u32) -> std::time::Instant {
    // "Forever": far enough not to matter, near enough not to overflow.
    const FOREVER: Duration = Duration::from_secs(100 * 365 * 24 * 3600);
    let wait = if msec == u32::MAX { FOREVER } else { Duration::from_millis(msec as u64) };
    std::time::Instant::now() + wait
}

/// The entries `DosFindFirst` / `DosFindNext` write at a level:
/// `FIL_STANDARD` / `FIL_QUERYEASIZE` (`FILEFINDBUF3` / `4`) and their 64-bit
/// forms `FIL_STANDARDL` / `FIL_QUERYEASIZEL` (`FILEFINDBUF3L` / `4L`);
/// `FIL_QUERYEASFROMLIST` (`…L`): an `EAOP2` heads the buffer, each entry
/// a `FILEFINDBUF4` with the whole `FEA2LIST` in place of its `cbList`.
#[derive(Clone, Copy)]
struct FindLayout {
    ea_size: bool,
    large: bool,
    ea_list: bool,
}

impl FindLayout {
    fn of(level: u32) -> Option<FindLayout> {
        match level {
            FIL_STANDARD => Some(FindLayout { ea_size: false, large: false, ea_list: false }),
            FIL_QUERYEASIZE => Some(FindLayout { ea_size: true, large: false, ea_list: false }),
            FIL_STANDARDL => Some(FindLayout { ea_size: false, large: true, ea_list: false }),
            FIL_QUERYEASIZEL => Some(FindLayout { ea_size: true, large: true, ea_list: false }),
            FIL_QUERYEASFROMLIST => Some(FindLayout { ea_size: false, large: false, ea_list: true }),
            FIL_QUERYEASFROMLISTL => Some(FindLayout { ea_size: false, large: true, ea_list: true }),
            _ => None,
        }
    }
}

/// Whether `cb` bytes take the status of query level `level`:
/// `ERROR_BUFFER_OVERFLOW` when not, `ERROR_INVALID_LEVEL` for another level.
fn status_room(level: u32, cb: u32) -> Result<(), u32> {
    let need = match level {
        FIL_STANDARD => FILESTATUS3_SIZE,
        FIL_QUERYEASIZE => FILESTATUS3_SIZE + 4,
        FIL_STANDARDL => FILESTATUS3L_SIZE,
        FIL_QUERYEASIZEL => FILESTATUS3L_SIZE + 4,
        _ => return Err(ERROR_INVALID_LEVEL),
    };
    if cb < need { Err(ERROR_BUFFER_OVERFLOW) } else { Ok(()) }
}

/// Write `chunk` to host descriptor `fd` without waiting for room
/// (`pwritev2` with `RWF_NOWAIT` at the descriptor's position): `EAGAIN`
/// when the pipe is full, `EOPNOTSUPP` where the host has no such write
/// (terminals). The descriptor's other users see no change to its flags,
/// as they would with `O_NONBLOCK`. As `write(2)`: bytes written or -1.
pub(crate) fn write_nowait(fd: std::os::fd::RawFd, chunk: &[u8]) -> isize {
    let iov = libc::iovec { iov_base: chunk.as_ptr() as *mut libc::c_void, iov_len: chunk.len() };
    // SAFETY: one iovec naming `chunk`, a buffer owned here that the call
    // only reads; offset -1 is the descriptor's own position; no guest
    // memory is involved.
    unsafe { libc::pwritev2(fd, &iov, 1, -1, libc::RWF_NOWAIT) }
}

/// Whether host descriptor `fd` is written without waiting
/// ([`write_nowait`]): a pipe or a socket. A regular file is not (code
/// review 2026-12-08, round 2): XFS and btrfs can answer `RWF_NOWAIT` with
/// `EAGAIN`, and `poll` on a file is always ready, so the write would spin.
/// Terminals, files and what cannot be told take plain writes.
pub(crate) fn nowait_suits(fd: std::os::fd::RawFd) -> bool {
    // SAFETY: `st` is a plain struct owned here that fstat fills in; the
    // descriptor is only looked at.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: as above; fstat writes at most one `stat` into `st`.
    if unsafe { libc::fstat(fd, &mut st) } != 0 { return false; }
    matches!(st.st_mode & libc::S_IFMT, libc::S_IFIFO | libc::S_IFSOCK)
}

/// Write `chunk` to host descriptor `fd`, as `write(2)`.
fn write_plain(fd: std::os::fd::RawFd, chunk: &[u8]) -> isize {
    // SAFETY: writes at most `chunk.len()` bytes from a buffer of that size
    // owned here; no guest memory is involved.
    unsafe { libc::write(fd, chunk.as_ptr() as *const libc::c_void, chunk.len()) }
}

/// The status of a pipe handle: dated 1980-01-01 00:00, its host size,
/// a directory or nothing for attributes.
fn pipe_status(meta: &std::fs::Metadata) -> FileStatus {
    const DOS_EPOCH_DATE: u16 = 0x21;
    FileStatus {
        creation_date: DOS_EPOCH_DATE, creation_time: 0,
        last_access_date: DOS_EPOCH_DATE, last_access_time: 0,
        last_write_date: DOS_EPOCH_DATE, last_write_time: 0,
        file_size: meta.len(), file_alloc: meta.len(),
        attributes: if meta.is_dir() { FileAttribute::DIRECTORY } else { FileAttribute(0) },
    }
}

/// What `DosOpen` gives a file it makes or replaces.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct NewFile {
    /// Its size at once.
    pub size: i64,
    /// Its `FILE_*` attributes.
    pub attributes: u32,
}

/// What a file handle leads to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HandleTarget {
    /// A pipe (HandleManager).
    Pipe,
    /// A file (DriveManager).
    File,
    /// The console: standard stream 0 (keyboard), 1 (screen) or 2 (error).
    Console(u32),
}

/// The names a `GEA2LIST` asks for, or its bad entry and the error: a list
/// not well formed, or a name none can have.
fn names_asked(list: &[u8]) -> Result<Vec<Vec<u8>>, (u32, u32)> {
    let names = super::ea_list::parse_gea2_list(list).map_err(|offset| (offset, ERROR_EA_LIST_INCONSISTENT))?;
    match names.iter().position(|name| !super::ea_list::valid_name(name)) {
        Some(bad) => Err((super::ea_list::entry_offset(list, bad), ERROR_INVALID_EA_NAME)),
        None => Ok(names),
    }
}

impl super::Loader {
    /// Put `entry` in the pipe table under a new number. Files and pipes
    /// share one handle space (as in OS/2), the lowest free number from 3,
    /// and one limit (`ERROR_TOO_MANY_OPEN_FILES`).
    pub(crate) fn add_pipe_handle(&self, entry: super::managers::PipeHandle) -> Result<u32, u32> {
        let mut hm = self.shared.handle_mgr.lock_or_recover();
        let h = self.shared.drive_mgr.lock_or_recover().reserve_pipe_handle().map_err(|e| e.0)?;
        hm.replace(h, entry);
        Ok(h)
    }

    /// Put `entry` in the pipe table at number `h`, closing what `h` was.
    pub(crate) fn put_pipe_handle_at(&self, h: u32, entry: super::managers::PipeHandle) {
        let mut hm = self.shared.handle_mgr.lock_or_recover();
        let mut dm = self.shared.drive_mgr.lock_or_recover();
        dm.release_for_dup(h);
        dm.reserve_pipe_handle_at(h);
        hm.replace(h, entry);
    }

    /// Remove `h` from the pipe table; false when it was not there. A
    /// server's end without another handle lets its client go at once: the
    /// thread that accepted the client may hold the end a moment longer.
    pub(crate) fn close_pipe_handle(&self, h: u32) -> bool {
        use super::managers::{PipeHandle, PipeObject};
        let mut hm = self.shared.handle_mgr.lock_or_recover();
        let served = match hm.iter().find(|&(n, _)| n == h) {
            Some((_, PipeHandle { obj: PipeObject::Server(inst), .. })) => Some(inst.clone()),
            _ => None,
        };
        if !hm.close(h) { return false; }
        self.shared.drive_mgr.lock_or_recover().release_pipe_handle(h);
        let last = served.filter(|inst| !hm.holds(&PipeObject::Server(inst.clone())));
        drop(hm);
        if let Some(inst) = last { inst.close(); }
        true
    }

    /// Where handle `hf` leads, or `None` for a handle that is not open.
    pub(crate) fn handle_target(&self, hf: u32) -> Option<HandleTarget> {
        if self.shared.handle_mgr.lock_or_recover().contains(hf) {
            return Some(HandleTarget::Pipe);
        }
        let dm = self.shared.drive_mgr.lock_or_recover();
        if dm.is_file(hf) {
            Some(HandleTarget::File)
        } else {
            dm.console_stream(hf).map(HandleTarget::Console)
        }
    }

    // ── File I/O (via DriveManager → VfsBackend) ──

    #[cfg(test)]
    pub fn dos_open(&self, name: u32, phf: u32, paction: u32, flags: u32, mode: u32) -> u32 {
        self.dos_open_as(name, phf, paction, NewFile::default(), flags, mode, 0)
    }

    /// DosOpen (ordinal 273) and DosOpenL (981), whose size is a `LONGLONG`.
    ///
    /// The size and the attributes are those of a file made or replaced; a
    /// size with read-only access is `ERROR_INVALID_PARAMETER` then
    /// (Control Program Reference), and one the disk has no room for leaves
    /// the file empty ("a recommended size ... the open request may still
    /// succeed"). A reserved bit set, an action or a sharing mode that is
    /// not defined is `ERROR_INVALID_PARAMETER`, an access mode
    /// `ERROR_INVALID_ACCESS`. A drive cannot be opened itself
    /// (`OPEN_FLAGS_DASD`: `ERROR_ACCESS_DENIED`, unverified).
    ///
    /// The `EAOP2` at `peaop2` (0 for none): its
    /// `FEA2LIST` is checked before anything is opened (a list not well
    /// formed: `ERROR_EA_LIST_INCONSISTENT`, `oError` naming the entry) and
    /// set on the file when the open created, replaced or truncated it, not
    /// when it opened one that existed (Warpine's reading of the Reference,
    /// unverified). A named pipe keeps none.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn dos_open_as(&self, psz_name_ptr: u32, phf_ptr: u32, pul_action_ptr: u32, new: NewFile,
                              fs_open_flags: u32, fs_open_mode: u32, peaop2: u32) -> u32 {
        // `DosProtectOpen`'s own bit, checked and answered there.
        let checked = fs_open_mode & !OPEN_FLAGS_PROTECTED_HANDLE;
        if checked & OPEN_MODE_RESERVED != 0 || new.attributes & OPEN_ATTRIBUTES_RESERVED != 0 || new.size < 0 {
            return ERROR_INVALID_PARAMETER;
        }
        // Where the handle and the action go, checked before anything is
        // opened: a handle the program cannot be told of stayed open
        // (ADR-0193 rule 6).
        if !self.guest_output_ok(phf_ptr, 4) || (pul_action_ptr != 0 && !self.guest_output_ok(pul_action_ptr, 4)) {
            return ERROR_INVALID_PARAMETER;
        }
        let eas = match peaop2 {
            0 => None,
            p => match self.read_set_eas(p, EAOP2_SIZE) { Ok(eas) => Some(eas), Err(e) => return e },
        };
        let (mode, sharing, flags) = match (OpenMode::from_raw(fs_open_mode), SharingMode::from_raw(fs_open_mode),
                                            OpenFlags::checked(fs_open_flags)) {
            (Ok(m), Ok(s), Ok(f)) => (m, s, f),
            (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => return e.0,
        };
        let name = match self.read_guest_path(psz_name_ptr) { Ok(name) => name, Err(e) => return e };
        if super::npipe::is_pipe_name(&name) {
            // The client end of a named pipe (`npipe_api.rs`).
            return self.np_open_client(&name, phf_ptr, pul_action_ptr, fs_open_mode);
        }
        if fs_open_mode & OPEN_FLAGS_DASD != 0 { return ERROR_ACCESS_DENIED; }
        // A file inside a `.WAP`: the package read with the lock let go.
        super::vfs::ready_package(&self.shared.drive_mgr, &name);
        if let Some(device) = super::vfs::DriveManager::check_device_name(&name) {
            return self.open_device(device, mode, fs_open_mode, phf_ptr, pul_action_ptr);
        }
        // A file with a size, made by a handle that cannot write it: only an
        // existing one can be opened so.
        let sized_unwritable = new.size > 0 && mode == OpenMode::ReadOnly;
        if sized_unwritable && flags.exist_action != ExistAction::Open { return ERROR_INVALID_PARAMETER; }
        // A file that is replaced loses its content: asked first.
        if new.size > 0 && flags.exist_action == ExistAction::Replace && !self.shared.drive_mgr.lock_or_recover().may_hold(&name, new.size as u64) {
            return Os2Error::DISK_FULL.0;
        }
        let creates = flags.new_action == NewAction::Create;
        let flags = if sized_unwritable { OpenFlags { new_action: NewAction::Fail, ..flags } } else { flags };

        // A FIFO opened for writing waits for a reader in steps a signal
        // or the thread's end can stop (ADR-0035 addendum); the drive
        // manager's lock is not held while it waits.
        const FIFO_OPEN_RETRY: std::time::Duration = std::time::Duration::from_millis(100);
        // Read-only comes last: before, it would keep the EAs out, and the
        // file from being removed again.
        let readonly_after = new.attributes & FileAttribute::READONLY.0 != 0 && (new.size > 0 || eas.is_some());
        let at_once = FileAttribute(if readonly_after { new.attributes & !FileAttribute::READONLY.0 } else { new.attributes });
        let (handle, action) = loop {
            match super::vfs::open_file(&self.shared.drive_mgr, &name, mode, sharing, flags, at_once) {
                Ok(r) => break r,
                Err(e) if e == Os2Error::FILE_NOT_FOUND && sized_unwritable && creates => return ERROR_INVALID_PARAMETER,
                Err(e) if e == Os2Error::PIPE_NOT_CONNECTED => {
                    if self.stop_or_restart() { return ERROR_INTERRUPT; }
                    std::thread::sleep(FIFO_OPEN_RETRY);
                }
                Err(e) => return e.0,
            }
        };
        let made = self.shared.drive_mgr.lock_or_recover().file_path(handle).ok().filter(|_| action == OpenAction::Created);
        let target = {
            let mut dm = self.shared.drive_mgr.lock_or_recover();
            dm.set_fh_state(handle, fs_open_mode);
            let sized = if new.size > 0 && action != OpenAction::Existed { dm.set_file_size(handle, new.size as u64) } else { Ok(()) };
            sized.map(|()| dm.file_path(handle).ok())
        };
        let rc = match (target, eas) {
            (Err(e), _) => e.0,
            (Ok(target), Some(eas)) if action as u32 != FILE_EXISTED => self.apply_eas(target, eas, peaop2),
            _ => NO_ERROR,
        };
        // No room for the size, or EAs that could not be set: the program
        // gets no handle, and no file.
        if rc != NO_ERROR {
            // Before its handle closes: then the name may be another's.
            if let Some(made) = made { self.shared.drive_mgr.lock_or_recover().remove_made(&made, false); }
            self.dos_close(handle);
            return rc;
        }
        if readonly_after && action != OpenAction::Existed {
            let attributes = FileAttribute(new.attributes | FileAttribute::ARCHIVE.0);
            let _ = self.shared.drive_mgr.lock_or_recover().set_file_info(handle, FIL_STANDARD, &super::vfs::FileStatus { attributes, ..Default::default() });
        }
        self.write_out::<u32>(phf_ptr, handle);
        if pul_action_ptr != 0 {
            self.write_out::<u32>(pul_action_ptr, action as u32);
        }
        NO_ERROR
    }

    /// `DosOpen` of a device name (code review 2026-12-04: they all failed
    /// with `ERROR_INVALID_PARAMETER`): NUL discards what is written and
    /// reads as the end of data; CON, KBD$ and SCREEN$ are the console
    /// (CON read-only is the keyboard, else the screen; reads of a console
    /// handle read the keyboard either way). CLOCK$ is not provided.
    fn open_device(&self, device: &str, mode: OpenMode, fs_open_mode: u32, phf_ptr: u32, pul_action_ptr: u32) -> u32 {
        use super::managers::{PipeHandle, PipeObject};
        if self.guest_slice_mut(phf_ptr, 4).is_none() { return ERROR_INVALID_PARAMETER; }
        let made = match device {
            "NUL" => {
                let Ok(null) = std::fs::OpenOptions::new().read(true).write(true).open("/dev/null") else {
                    return ERROR_OPEN_FAILED;
                };
                self.add_pipe_handle(PipeHandle { obj: PipeObject::Host(std::sync::Arc::new(null)), fh_state: fs_open_mode })
            }
            "CON" | "KBD$" | "SCREEN$" => {
                let stream = match (device, mode) {
                    ("KBD$", _) | ("CON", OpenMode::ReadOnly) => 0,
                    _ => STDOUT_HANDLE,
                };
                let mut dm = self.shared.drive_mgr.lock_or_recover();
                dm.dup_console(stream, None).map_err(|e| e.0).inspect(|&h| dm.set_fh_state(h, fs_open_mode))
            }
            _ => return ERROR_ACCESS_DENIED,
        };
        let handle = match made { Ok(h) => h, Err(e) => return e };
        self.write_out::<u32>(phf_ptr, handle);
        if pul_action_ptr != 0 { self.write_out::<u32>(pul_action_ptr, FILE_EXISTED); }
        NO_ERROR
    }

    /// The access (`OPEN_ACCESS_*`) pipe-table handle `hf` was made with.
    fn pipe_access(&self, hf: u32) -> Option<u32> {
        self.shared.handle_mgr.lock_or_recover().entry(hf).map(|e| e.fh_state & OPEN_ACCESS_MASK)
    }

    /// Whether pipe-table handle `hf` is the NUL device (`/dev/null`).
    fn is_nul_handle(&self, hf: u32) -> bool {
        use std::os::unix::fs::FileTypeExt;
        self.shared.handle_mgr.lock_or_recover().host_file(hf)
            .and_then(|f| f.metadata().ok())
            .is_some_and(|m| m.file_type().is_char_device())
    }

    pub fn dos_close(&self, hf: u32) -> u32 {
        // A standard handle stays closed afterwards — also one that was
        // redirected — until something is duplicated into it.
        match self.handle_target(hf) {
            Some(HandleTarget::Pipe) => {
                self.close_pipe_handle(hf);
                self.shared.drive_mgr.lock_or_recover().mark_std_closed(hf);
                NO_ERROR
            }
            Some(_) => {
                let mut dm = self.shared.drive_mgr.lock_or_recover();
                // The console itself (an unredirected standard handle) has
                // nothing to close but its mark.
                let rc = if dm.console_stream(hf) == Some(hf) {
                    NO_ERROR
                } else {
                    match dm.close_file(hf) {
                        Ok(()) => NO_ERROR,
                        Err(e) => e.0,
                    }
                };
                dm.mark_std_closed(hf);
                rc
            }
            None => ERROR_INVALID_HANDLE,
        }
    }

    /// DosRead (ordinal 281) at the program's width (ADR-0213): a buffer
    /// in a WE program's reservation area read into in chunks
    /// (`ext_read`), else [`Self::dos_read`] on the buffer's address below
    /// 4 GB, the count's place copied below for it when it lies past. A
    /// buffer that is not the program's memory to write (checked as far
    /// as a read goes, without backing its pages) is `NO_MEMORY` to the
    /// handler, which fails it after the checks it makes first, as for a
    /// 32-bit program (ADR-0213 addendum, one refusal rule). A named
    /// pipe's end reads into the buffer itself: the first part of a longer
    /// message comes with `ERROR_MORE_DATA`, and must reach the program.
    pub(crate) fn dos_read_at(&self, hf: u32, buf: GuestPtr, len: u32, actual: GuestPtr) -> u32 {
        if let Some((end, fh_state)) = self.np_end(hf) { return self.np_read(&end, fh_state, buf, len, actual); }
        let low = match self.ext_of(buf) {
            // One length for the check and the read: what a read takes,
            // as for a 32-bit program (review of round seventeen).
            Some(off) if self.ext_reachable(off, len.min(MAX_READ_BYTES), true) => {
                return self.ext_read(hf, off, len.min(MAX_READ_BYTES), actual);
            }
            Some(_) => NO_MEMORY,
            None => self.low_of(buf).unwrap_or(NO_MEMORY),
        };
        self.through_low(actual, 4, true, |actual| self.dos_read(hf, low, len, actual))
    }

    /// DosWrite (ordinal 282) at the program's width (see
    /// [`Self::dos_read_at`]).
    /// The whole buffer is checked for reading before any of it is
    /// written, as the 32-bit call reads it whole first.
    pub(crate) fn dos_write_at(&self, hf: u32, buf: GuestPtr, len: u32, actual: GuestPtr) -> u32 {
        let low = match self.ext_of(buf) {
            Some(off) if self.ext_reachable(off, len, false) => return self.ext_write(hf, off, len, actual),
            Some(_) => NO_MEMORY,
            None => self.low_of(buf).unwrap_or(NO_MEMORY),
        };
        self.through_low(actual, 4, true, |actual| self.dos_write(hf, low, len, actual))
    }

    pub fn dos_read(&self, hf: u32, buf_ptr: u32, len: u32, actual_ptr: u32) -> u32 {
        // Its outputs, checked before it takes or makes anything (ADR-0193 rule 6).
        if actual_ptr != 0 && !self.guest_output_ok(actual_ptr, 4) { return ERROR_INVALID_PARAMETER; }
        debug!("  DosRead(hf={}, buf=0x{:08X}, len={}, actual=0x{:08X})", hf, buf_ptr, len, actual_ptr);
        let target = self.handle_target(hf);
        if let Some(HandleTarget::Console(_)) = target {
            // The console reads the keyboard whichever standard stream the
            // handle came from.
            return self.dos_read_stdin(buf_ptr, len, actual_ptr);
        }

        // Cap read length to prevent OOM from untrusted guest-supplied sizes.
        let len = len.min(MAX_READ_BYTES);

        if target == Some(HandleTarget::Pipe) || hf >= PIPE_HANDLE_BASE {
            // A pipe: the read may block, so it runs without the table's
            // lock (another thread may write the other end meanwhile).
            if let Some((end, fh_state)) = self.np_end(hf) {
                return self.np_read(&end, fh_state, GuestPtr::narrow(buf_ptr), len, GuestPtr::narrow(actual_ptr));
            }
            let Some(file) = self.shared.handle_mgr.lock_or_recover().host_file(hf) else {
                return ERROR_INVALID_HANDLE;
            };
            if self.pipe_access(hf) == Some(OPEN_ACCESS_WRITEONLY) { return ERROR_ACCESS_DENIED; }
            // Wait for data (or the writer's end) in steps, so that a
            // signal or the end of the process can interrupt the read; an
            // interrupted read has taken nothing and is made again.
            let obj = super::managers::PipeObject::Host(file.clone());
            // The buffer is checked first: the length is the program's, and
            // a read into a buffer it may not write must not take the data
            // (security audit 2026-11-25).
            if self.guest_slice_mut(buf_ptr, len as usize).is_none() { return ERROR_INVALID_PARAMETER; }
            let mut data = vec![0u8; len as usize];
            // Another reader may take the data that was waited for.
            use std::os::fd::AsRawFd;
            match super::wrp_io::read_steps(file.as_raw_fd(), &mut data, &|| self.pipe_closed(&obj) || self.stop_or_restart()) {
                Ok(n) => {
                    if self.guest_write_bytes(buf_ptr, &data[..n]).is_none() {
                        return ERROR_INVALID_PARAMETER;
                    }
                    if actual_ptr != 0 { self.write_out::<u32>(actual_ptr, n as u32); }
                    NO_ERROR
                },
                Err(ERROR_INTERRUPT) if self.pipe_closed(&obj) => ERROR_INVALID_HANDLE,
                Err(ERROR_INTERRUPT) => ERROR_INTERRUPT,
                Err(_) => ERROR_ACCESS_DENIED,
            }
        } else {
            // VFS file handle: read without the drive manager's lock, so
            // the process's other threads go on with their files (ADR-0168).
            if self.guest_slice_mut(buf_ptr, len as usize).is_none() { return ERROR_INVALID_PARAMETER; }
            let target = match self.shared.drive_mgr.lock_or_recover().io_target(hf) {
                Ok(t) => t,
                Err(e) => return e.0,
            };
            let mut data = vec![0u8; len as usize];
            // A FIFO or a device waits for data in steps a signal can end
            // (ADR-0035 addendum).
            let read = match target.stream_file() {
                Some(file) if len > 0 => match self.read_stream(&file, &mut data) {
                    Ok(n) => Ok(n),
                    Err(None) => return ERROR_INTERRUPT,
                    Err(Some(e)) => Err(Os2Error(e)),
                },
                _ => target.read(&mut data),
            };
            match read {
                Ok(n) => {
                    // A buffer the program may not write (read-only, not
                    // its own) fails the call, as for a pipe.
                    if self.guest_write_bytes(buf_ptr, &data[..n]).is_none() {
                        return ERROR_INVALID_PARAMETER;
                    }
                    if actual_ptr != 0 { self.write_out::<u32>(actual_ptr, n as u32); }
                    0
                }
                Err(e) => e.0,
            }
        }
    }

    /// `DosRead` of standard input carrying a parent window's key records
    /// (round five: a pipeline's first program read them as raw bytes):
    /// one character a call, Enter as CR then LF, Backspace erasing what
    /// this line typed, extended keys skipped; echoed to the output unless
    /// the output feeds another program (`KBD_RELAY_NOECHO_ENV`). The
    /// records' end is the input's end (0 bytes).
    fn dos_read_relayed_keys(&self, buf_ptr: u32, actual_ptr: u32) -> u32 {
        use super::console::KeyInput;
        let echo = std::env::var_os(super::key_relay::KBD_RELAY_NOECHO_ENV).is_none();
        let cp = self.shared.active_codepage.load(Ordering::Relaxed);
        loop {
            if self.stop_or_restart() { return ERROR_INTERRUPT; }
            let ch = match super::key_relay::read_record(super::console::KEY_RELAY_WAIT_MS) {
                KeyInput::Key(k) if !k.is_ext() => k.ch,
                KeyInput::Key(_) | KeyInput::Empty => continue,
                KeyInput::End => {
                    if actual_ptr != 0 { self.write_out::<u32>(actual_ptr, 0); }
                    return 0;
                }
            };
            let mut console = self.shared.console_mgr.lock_or_recover();
            match ch {
                0x0D => {
                    console.stdin_pending_lf = true;
                    console.stdin_cooked_chars = 0;
                    if echo { console.write_tty(b"\r\n", cp); }
                }
                0x08 => {
                    // Nothing typed on this line to erase: wait for more.
                    if console.stdin_cooked_chars == 0 { continue; }
                    console.stdin_cooked_chars -= 1;
                    if echo { console.write_tty(b"\x08 \x08", cp); }
                }
                c => {
                    if c >= 0x20 {
                        console.stdin_cooked_chars += 1;
                        if echo { console.write_tty(&[c], cp); }
                    }
                }
            }
            drop(console);
            self.write_out::<u8>(buf_ptr, ch);
            if actual_ptr != 0 { self.write_out::<u32>(actual_ptr, 1); }
            return 0;
        }
    }

    /// Read from stdin (handle 0).
    ///
    /// In SDL text mode, reads from `kbd_queue` (populated by the SDL renderer)
    /// and echoes typed characters into the VioManager buffer.
    /// Translates CR → CR+LF (OS/2 console convention) with a pending-LF
    /// mechanism. Without a window, standard input is read as data
    /// (`dos_read_redirected_stdin`).
    fn dos_read_stdin(&self, buf_ptr: u32, len: u32, actual_ptr: u32) -> u32 {
        // Its outputs, checked before it takes or makes anything (ADR-0193 rule 6).
        if (actual_ptr != 0 && !self.guest_output_ok(actual_ptr, 4)) || (len > 0 && !self.guest_output_ok(buf_ptr, 1)) { return ERROR_INVALID_PARAMETER; }
        if len == 0 {
            if actual_ptr != 0 { self.write_out::<u32>(actual_ptr, 0); }
            return 0;
        }

        let _read = super::kbd_reading::reads_line(&self.shared, self.line_reading());
        // Pending LF from a previous CR→CRLF translation (both modes).
        {
            let mut console = self.shared.console_mgr.lock_or_recover();
            // A cursor position report (`ESC[6n`) waits in the keyboard
            // input of a console: it comes first, unechoed.
            let console_input = self.shared.use_sdl_text.load(Ordering::Relaxed);
            if console_input && !console.ansi_reply.is_empty() {
                let n = (len as usize).min(console.ansi_reply.len());
                // Taken only when the buffer can hold it.
                if self.guest_slice_mut(buf_ptr, n).is_none() { return ERROR_INVALID_PARAMETER; }
                let bytes: Vec<u8> = console.ansi_reply.drain(..n).collect();
                drop(console);
                self.write_out_bytes(buf_ptr, &bytes);
                if actual_ptr != 0 { self.write_out::<u32>(actual_ptr, n as u32); }
                return 0;
            }
            if console.stdin_pending_lf {
                console.stdin_pending_lf = false;
                self.write_out::<u8>(buf_ptr, 0x0A);
                if actual_ptr != 0 { self.write_out::<u32>(actual_ptr, 1); }
                return 0;
            }
        }

        // A window's program started with a file or a pipe as its host
        // standard input (`warpine more.exe < file` on a terminal): handle
        // 0 is that data, the window's keys are read by the KBD calls
        // (round eight C3).
        if self.shared.use_sdl_text.load(Ordering::Relaxed) && super::console::host_stdin_is_data() {
            return self.dos_read_redirected_stdin(buf_ptr, len, actual_ptr);
        }

        if self.shared.use_sdl_text.load(Ordering::Relaxed) {
            // SDL path: block on kbd_queue, delivering one character per call.
            // Loops for characters that must be silently discarded (e.g. backspace
            // at start of line) so we never return 0 bytes to the caller.
            loop {
                let ki = {
                    let mut queue = self.shared.kbd_queue.lock().unwrap();
                    loop {
                        if self.stop_or_restart() { return ERROR_INTERRUPT; }
                        if let Some(ki) = super::key_relay::take_key(&self.shared, &mut queue) { break ki; }
                        let (new_q, _) = self.shared.kbd_cond
                            .wait_timeout(queue, super::kbdcalls::KEY_WAIT_SAFETY)
                            .unwrap();
                        queue = new_q;
                    }
                };
                let ch = ki.ch;
                if ch == 0x0D {
                    // Enter: deliver CR, queue LF for next call, echo newline.
                    let mut console = self.shared.console_mgr.lock_or_recover();
                    console.stdin_pending_lf = true;
                    console.stdin_cooked_chars = 0; // reset for next line
                    console.write_tty(b"\r\n", 437);
                    drop(console);
                    self.write_out::<u8>(buf_ptr, 0x0D);
                } else if ch == 0x08 {
                    // Backspace: only echo destructive sequence if something has
                    // been typed on this input line; otherwise discard and wait
                    // for the next character (never return 0 bytes to caller).
                    let mut console = self.shared.console_mgr.lock_or_recover();
                    if console.stdin_cooked_chars > 0 {
                        console.stdin_cooked_chars -= 1;
                        console.write_tty(b"\x08 \x08", 437);
                        drop(console);
                        self.write_out::<u8>(buf_ptr, ch);
                    } else {
                        // Nothing to erase — silently discard; loop for next char.
                        continue;
                    }
                } else {
                    // Printable or extended — echo and deliver.
                    let cp = self.shared.active_codepage.load(std::sync::atomic::Ordering::Relaxed);
                    let mut console = self.shared.console_mgr.lock_or_recover();
                    if ch >= 0x20 {
                        console.stdin_cooked_chars += 1;
                        console.write_tty(&[ch], cp);
                    }
                    drop(console);
                    self.write_out::<u8>(buf_ptr, ch);
                }
                if actual_ptr != 0 { self.write_out::<u32>(actual_ptr, 1); }
                return 0;
            }
        }

        // A parent's window's keys, as key records on standard input
        // (ADR-0014 addendum): typed at the console, so cooked as there.
        if self.shared.console_mgr.lock_or_recover().key_relay && super::key_relay::on_stdin() {
            return self.dos_read_relayed_keys(buf_ptr, actual_ptr);
        }

        // Standard input is data: read as much as asked, with no echo and no
        // CR → CR LF (OS/2 echoes and edits only what is typed at the
        // console). At a terminal the host edits and echoes (ADR-0221).
        self.dos_read_redirected_stdin(buf_ptr, len, actual_ptr)
    }

    /// `DosRead` of the host's standard input: up to `len` bytes (at most
    /// `MAX_REDIRECTED_READ` at once), 0 at its end. A line typed at a
    /// terminal ends with CR LF, as at OS/2's console.
    fn dos_read_redirected_stdin(&self, buf_ptr: u32, len: u32, actual_ptr: u32) -> u32 {
        const MAX_REDIRECTED_READ: usize = 64 * 1024;
        let room = (len as usize).min(MAX_REDIRECTED_READ);
        if self.guest_slice_mut(buf_ptr, room).is_none() { return ERROR_INVALID_PARAMETER; }
        let typed = std::io::IsTerminal::is_terminal(&std::io::stdin());
        // Of a typed line one byte less, as its LF takes two.
        let mut buf = vec![0u8; if typed { room.saturating_sub(1).max(1) } else { room }];
        if nowait_suits(libc::STDIN_FILENO) {
            // A pipe that another program may read as well: never waited
            // for in the read itself.
            return match super::wrp_io::read_steps(libc::STDIN_FILENO, &mut buf, &|| self.stop_or_restart()) {
                Ok(n) => {
                    self.write_out_bytes(buf_ptr, &buf[..n]);
                    if actual_ptr != 0 { self.write_out::<u32>(actual_ptr, n as u32); }
                    NO_ERROR
                }
                Err(rc) => rc,
            };
        }
        loop {
            if self.stop_or_restart() { return ERROR_INTERRUPT; }
            // Wait in steps, so the end of the process (SIGTERM, a kill)
            // interrupts a read nobody feeds: a blocking read() would keep
            // the process alive past its end.
            if !self.wait_fd_readable(libc::STDIN_FILENO) { return ERROR_INTERRUPT; }
            // SAFETY: reads at most `buf.len()` bytes into a buffer of that
            // size owned here; no guest memory is involved.
            let n = unsafe { libc::read(libc::STDIN_FILENO, buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
            if n >= 0 {
                let mut data = buf[..n as usize].to_vec();
                if typed {
                    data = typed_lines(&data);
                    // One byte asked for: the LF comes with the next read.
                    if data.len() > room {
                        data.truncate(room);
                        self.shared.console_mgr.lock_or_recover().stdin_pending_lf = true;
                    }
                }
                self.write_out_bytes(buf_ptr, &data);
                if actual_ptr != 0 { self.write_out::<u32>(actual_ptr, data.len() as u32); }
                return NO_ERROR;
            }
            let err = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
            if err == libc::EINTR { continue; }
            if err == libc::EAGAIN {
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }
            if actual_ptr != 0 { self.write_out::<u32>(actual_ptr, 0); }
            return ERROR_ACCESS_DENIED;
        }
    }

    pub fn dos_write(&self, fd: u32, buf_ptr: u32, len: u32, actual_ptr: u32) -> u32 {
        // Its outputs, checked before it takes or makes anything (ADR-0193 rule 6).
        if actual_ptr != 0 && !self.guest_output_ok(actual_ptr, 4) { return ERROR_INVALID_PARAMETER; }
        let Some(data) = self.guest_read_buffer(buf_ptr, len as usize) else { return ERROR_INVALID_PARAMETER };
        match self.write_handle(fd, &data) {
            Ok(n) => {
                if actual_ptr != 0 { self.write_out::<u32>(actual_ptr, n); }
                NO_ERROR
            }
            Err(rc) => rc,
        }
    }

    /// Write `data` to handle `fd` wherever it leads (shared by the 32-bit
    /// and 16-bit `DosWrite`); returns the bytes written or an OS/2 error.
    ///
    /// The console goes through `VioManager::write_tty`, as OS/2's
    /// `DosWrite` to the screen goes through `VioWrtTTY` — so ANSI escape
    /// sequences are carried out — in a window. Without one (ADR-0221) it
    /// goes to the host's stream as it is, while the VIO screen buffer still
    /// follows it (`VioManager::track_tty`).
    pub(crate) fn write_handle(&self, fd: u32, data: &[u8]) -> Result<u32, u32> {
        match self.handle_target(fd) {
            Some(HandleTarget::Console(stream)) => {
                // Writing to the keyboard handle writes to the screen (CON).
                let stream = if stream == 0 { STDOUT_HANDLE } else { stream };
                let cp = self.shared.active_codepage.load(Ordering::Relaxed);
                if self.shared.use_sdl_text.load(Ordering::Relaxed) {
                    self.shared.console_mgr.lock_or_recover().write_tty(data, cp);
                    return Ok(data.len() as u32);
                }
                // The bytes go to the host's stream as they are, as UTF-8
                // unless OS/2 programs read it; the VIO screen still
                // follows them. Written in steps
                // a signal or the process end can stop (a full pipe whose
                // reader stopped reading would hold the thread for ever).
                if stream != 1 && stream != 2 { return Err(ERROR_INVALID_HANDLE); }
                let out = self.shared.console_mgr.lock_or_recover().host_text(stream, data, cp);
                // What std's buffered stdout holds goes first.
                use std::io::Write;
                let _ = std::io::stdout().flush();
                match self.write_fd_steps(stream as std::os::fd::RawFd, &out, false) {
                    Ok(_) => {
                        self.shared.console_mgr.lock_or_recover().track_tty(data, cp);
                        Ok(data.len() as u32)
                    }
                    Err(None) => Err(ERROR_INTERRUPT),
                    Err(Some(libc::EPIPE)) => Err(ERROR_BROKEN_PIPE),
                    Err(Some(_)) => Err(ERROR_ACCESS_DENIED),
                }
            }
            Some(HandleTarget::Pipe) => {
                if let Some((end, fh_state)) = self.np_end(fd) {
                    return self.np_write(&end, fh_state, data);
                }
                // Written without the table's lock: a full pipe waits
                // until its reader (maybe another thread) takes data, in
                // steps a signal or the process end can stop; after some
                // bytes a signal ends the write short (DosWrite's
                // cbActual says how much went).
                let file = self.shared.handle_mgr.lock_or_recover().host_file(fd).ok_or(ERROR_INVALID_HANDLE)?;
                if self.pipe_access(fd) == Some(OPEN_ACCESS_READONLY) { return Err(ERROR_ACCESS_DENIED); }
                use std::os::fd::AsRawFd;
                let obj = super::managers::PipeObject::Host(file.clone());
                match self.write_fd_steps_until(file.as_raw_fd(), data, true, &|| self.pipe_closed(&obj)) {
                    Ok(n) => Ok(n as u32),
                    Err(None) if self.pipe_closed(&obj) => Err(ERROR_INVALID_HANDLE),
                    Err(None) => Err(ERROR_INTERRUPT),
                    Err(Some(libc::EPIPE)) => Err(ERROR_BROKEN_PIPE),
                    Err(Some(_)) => Err(ERROR_ACCESS_DENIED),
                }
            }
            Some(HandleTarget::File) => {
                // Without the drive manager's lock (ADR-0168).
                let target = self.shared.drive_mgr.lock_or_recover().io_target(fd).map_err(|e| e.0)?;
                // A FIFO or a device: as a pipe, in steps a signal can end
                // (ADR-0035 addendum).
                if let Some(file) = target.stream_file() {
                    use std::os::fd::AsRawFd;
                    return match self.write_fd_steps(file.as_raw_fd(), data, true) {
                        Ok(n) => Ok(n as u32),
                        Err(None) => Err(ERROR_INTERRUPT),
                        Err(Some(libc::EPIPE)) => Err(ERROR_BROKEN_PIPE),
                        Err(Some(_)) => Err(ERROR_ACCESS_DENIED),
                    };
                }
                target.write(data).map(|n| n as u32).map_err(|e| e.0)
            }
            None => Err(ERROR_INVALID_HANDLE),
        }
    }

    /// Move `hf`'s file pointer (`FILE_BEGIN` / `FILE_CURRENT` /
    /// `FILE_END`); the new position. Another method is
    /// `ERROR_INVALID_FUNCTION` (unverified), a device or a pipe
    /// `ERROR_SEEK_ON_DEVICE`, and a position before the file's start, or
    /// past `max`, `ERROR_NEGATIVE_SEEK` with the pointer where it was.
    fn seek(&self, hf: u32, offset: i64, method: u32, max: u64) -> Result<u64, u32> {
        let mode = SeekMode::from_raw(method).map_err(|_| ERROR_INVALID_FUNCTION)?;
        match self.handle_target(hf) {
            None => return Err(ERROR_INVALID_HANDLE),
            Some(HandleTarget::Pipe | HandleTarget::Console(_)) => return Err(ERROR_SEEK_ON_DEVICE),
            Some(HandleTarget::File) => {}
        }
        let target = self.shared.drive_mgr.lock_or_recover().io_target(hf).map_err(|e| e.0)?;
        let before = target.seek(0, SeekMode::Current).map_err(|e| e.0)?;
        let new = target.seek(offset, mode).map_err(|e| e.0)?;
        if new > max {
            let _ = target.seek(before as i64, SeekMode::Begin);
            return Err(ERROR_NEGATIVE_SEEK);
        }
        Ok(new)
    }

    /// DosSetFilePtr (ordinal 256): the new position to `*actual_ptr`.
    pub fn dos_set_file_ptr(&self, hf: u32, offset: i32, method: u32, actual_ptr: u32) -> u32 {
        // Its outputs, checked before it takes or makes anything (ADR-0193 rule 6).
        if actual_ptr != 0 && !self.guest_output_ok(actual_ptr, 4) { return ERROR_INVALID_PARAMETER; }
        // A position past 4 GB can only be told by DosSetFilePtrL.
        match self.seek(hf, offset as i64, method, if actual_ptr == 0 { u64::MAX } else { u64::from(u32::MAX) }) {
            Ok(new_pos) => {
                if actual_ptr != 0 { self.write_out::<u32>(actual_ptr, new_pos as u32); }
                NO_ERROR
            }
            Err(e) => e,
        }
    }

    /// DosSetFilePtrL (ordinal 988): DosSetFilePtr with a 64-bit offset;
    /// the new position as a `LONGLONG` to `*actual_ptr`.
    pub fn dos_set_file_ptr_l(&self, hf: u32, offset: i64, method: u32, actual_ptr: u32) -> u32 {
        if actual_ptr != 0 && !self.guest_output_ok(actual_ptr, 8) { return ERROR_INVALID_PARAMETER; }
        match self.seek(hf, offset, method, u64::MAX) {
            Ok(new_pos) => {
                if actual_ptr != 0 { self.write_out::<u64>(actual_ptr, new_pos); }
                NO_ERROR
            }
            Err(e) => e,
        }
    }

    /// Change `hf`'s file size.
    fn set_size(&self, hf: u32, new_size: u64) -> u32 {
        match self.handle_target(hf) {
            None => return ERROR_INVALID_HANDLE,
            // Neither a pipe nor a device has a size to change.
            Some(HandleTarget::Pipe | HandleTarget::Console(_)) => return ERROR_ACCESS_DENIED,
            Some(HandleTarget::File) => {}
        }
        let target = self.shared.drive_mgr.lock_or_recover().io_target(hf);
        match target.and_then(|t| t.set_size(new_size)) {
            Ok(()) => NO_ERROR,
            Err(e) => e.0,
        }
    }

    /// DosSetFileSize (ordinal 272).
    pub fn dos_set_file_size(&self, hf: u32, new_size: u32) -> u32 {
        debug!("DosSetFileSize(hf={}, size={})", hf, new_size);
        self.set_size(hf, new_size as u64)
    }

    /// DosSetFileSizeL (ordinal 989): a 64-bit size; a negative one is
    /// `ERROR_INVALID_PARAMETER` (unverified).
    pub fn dos_set_file_size_l(&self, hf: u32, new_size: i64) -> u32 {
        debug!("DosSetFileSizeL(hf={}, size={})", hf, new_size);
        match u64::try_from(new_size) {
            Ok(size) => self.set_size(hf, size),
            Err(_) => ERROR_INVALID_PARAMETER,
        }
    }

    /// DosSetFileLocks (ordinal 428): lock/unlock byte ranges.
    ///
    /// OS/2 signature: DosSetFileLocks(hFile, pUnlock, pLock, timeout, flags)
    /// - pUnlock/pLock: pointer to FILELOCK struct { offset(4), range(4) }, or 0 if none
    /// - flags: bit 0 = shared lock, bit 1 = atomic (the range unlocked is
    ///   the one locked, and changes its kind without being free in between)
    pub fn dos_set_file_locks(&self, hf: u32, p_unlock: u32, p_lock: u32, timeout: u32, flags: u32) -> u32 {
        debug!("  DosSetFileLocks(hf={}, timeout={})", hf, timeout);
        let read = |p: u32| self.read_lock_range(p, false);
        match (read(p_unlock), read(p_lock)) {
            (Ok(unlock), Ok(lock)) => self.set_lock_ranges(hf, unlock, lock, timeout, flags),
            (Err(e), _) | (_, Err(e)) => e,
        }
    }

    /// DosSetFileLocksL (ordinal 986): DosSetFileLocks with `FILELOCKL`
    /// ranges (64-bit offset and length; a negative one is
    /// `ERROR_INVALID_PARAMETER`, unverified).
    pub fn dos_set_file_locks_l(&self, hf: u32, p_unlock: u32, p_lock: u32, timeout: u32, flags: u32) -> u32 {
        debug!("  DosSetFileLocksL(hf={}, timeout={})", hf, timeout);
        let read = |p: u32| self.read_lock_range(p, true);
        match (read(p_unlock), read(p_lock)) {
            (Ok(unlock), Ok(lock)) => self.set_lock_ranges(hf, unlock, lock, timeout, flags),
            (Err(e), _) | (_, Err(e)) => e,
        }
    }

    /// The `FILELOCK` (or, `large`, `FILELOCKL`) at `p`: none for a NULL
    /// pointer or an empty range.
    pub(crate) fn read_lock_range(&self, p: u32, large: bool) -> Result<Option<FileLockRange>, u32> {
        if p == 0 { return Ok(None); }
        let (offset, length) = if large {
            let read = |at: u32| self.guest_read::<i64>(at).ok_or(ERROR_INVALID_PARAMETER)
                .and_then(|v| u64::try_from(v).map_err(|_| ERROR_INVALID_PARAMETER));
            (read(p)?, read(p.wrapping_add(8))?)
        } else {
            let read = |at: u32| self.guest_read::<u32>(at).map(u64::from).ok_or(ERROR_INVALID_PARAMETER);
            (read(p)?, read(p.wrapping_add(4))?)
        };
        Ok((length > 0).then_some(FileLockRange { offset, length }))
    }

    /// Apply the ranges; a range another handle holds is retried until
    /// `timeout` ms have passed (OS/2's wait; code review 2026-12-03: it
    /// was ignored), with the drive manager's lock released between tries.
    /// A signal and `DosCancelLockRequest` end the wait with
    /// `ERROR_INTERRUPT` (the second unverified). What was unlocked stays so
    /// when the lock fails, but for an atomic request, which changes nothing.
    fn set_lock_ranges(&self, hf: u32, unlock: Option<FileLockRange>, lock: Option<FileLockRange>, timeout: u32, flags: u32) -> u32 {
        /// `DosSetFileLocks`' flags: others may lock the range so too.
        const LOCK_SHARED: u32 = 0x0001;
        /// The range unlocked becomes the range locked.
        const LOCK_ATOMIC: u32 = 0x0002;
        /// How often a held range is tried again.
        const LOCK_RETRY: std::time::Duration = std::time::Duration::from_millis(10);
        if self.handle_target(hf) != Some(HandleTarget::File) { return ERROR_INVALID_HANDLE; }
        if flags & !(LOCK_SHARED | LOCK_ATOMIC) != 0 { return ERROR_INVALID_PARAMETER; }
        let (shared, atomic) = (flags & LOCK_SHARED != 0, flags & LOCK_ATOMIC != 0);
        if unlock.is_none() && lock.is_none() { return ERROR_LOCK_VIOLATION; }
        if atomic && lock.is_some() && unlock.is_some() && unlock != lock { return ERROR_INVALID_PARAMETER; }
        let atomic = atomic && unlock == lock;
        if !atomic && let Some(range) = unlock
            && let Err(e) = self.shared.drive_mgr.lock_or_recover().set_file_locks(hf, &[range], &[], shared) {
            return e.0;
        }
        let Some(range) = lock else { return NO_ERROR };
        let file = match self.shared.drive_mgr.lock_or_recover().io_target(hf) { Ok(file) => file, Err(e) => return e.0 };
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(u64::from(timeout));
        let mut waiting = None;
        let rc = loop {
            // Tried and, when it is to wait, said to wait in one step: a
            // cancel comes before or after both.
            let mut dm = self.shared.drive_mgr.lock_or_recover();
            match file.lock_range(range, shared, atomic) {
                Ok(()) => break NO_ERROR,
                Err(e) if e == Os2Error::LOCK_VIOLATION && std::time::Instant::now() < deadline => {
                    let cancelled = waiting.get_or_insert_with(|| dm.lock_wait_begins(hf, range));
                    if cancelled.load(Ordering::Relaxed) { break ERROR_INTERRUPT; }
                    drop(dm);
                    if self.interrupted() { break ERROR_INTERRUPT; }
                    if self.shutting_down() { break ERROR_LOCK_VIOLATION; }
                    std::thread::sleep(LOCK_RETRY);
                }
                Err(e) => break e.0,
            }
        };
        if let Some(cancelled) = waiting { self.shared.drive_mgr.lock_or_recover().lock_wait_ends(&cancelled); }
        rc
    }

    /// DosProtectSetFileLocks (ordinal 639): DosSetFileLocks on a protected
    /// handle, its file lock ID checked as every DosProtect* call checks it
    /// (code review 2026-12-03: it was ignored).
    pub fn dos_protect_set_file_locks(&self, hf: u32, p_unlock: u32, p_lock: u32, timeout: u32, flags: u32, lock_id: u32) -> u32 {
        debug!("  DosProtectSetFileLocks(hf={})", hf);
        self.dos_protect(hf, lock_id, || self.dos_set_file_locks(hf, p_unlock, p_lock, timeout, flags))
    }

    /// DosProtectSetFileLocksL (ordinal 983): DosSetFileLocksL on a protected
    /// handle, its lock ID checked.
    pub fn dos_protect_set_file_locks_l(&self, hf: u32, p_unlock: u32, p_lock: u32, timeout: u32, flags: u32, lock_id: u32) -> u32 {
        self.dos_protect(hf, lock_id, || self.dos_set_file_locks_l(hf, p_unlock, p_lock, timeout, flags))
    }

    // ── Path operations (via DriveManager) ──

    pub fn dos_delete(&self, psz_name_ptr: u32) -> u32 {
        let name = match self.read_guest_path(psz_name_ptr) { Ok(name) => name, Err(e) => return e };
        let dm = self.shared.drive_mgr.lock_or_recover();
        match dm.delete_file(&name) {
            Ok(()) => 0,
            Err(e) => e.0,
        }
    }

    pub fn dos_move(&self, psz_old_ptr: u32, psz_new_ptr: u32) -> u32 {
        match self.read_guest_path(psz_old_ptr).and_then(|old| Ok((old, self.read_guest_path(psz_new_ptr)?))) {
            Ok((old, new)) => self.move_named(&old, &new),
            Err(e) => e,
        }
    }

    /// `DosMove` of these names: 0 or the error.
    pub(crate) fn move_named(&self, old_name: &str, new_name: &str) -> u32 {
        let names = {
            let dm = self.shared.drive_mgr.lock_or_recover();
            // The fully qualified names, taken before the move (the
            // current directory is the same either way).
            let names = dm.qualified_name(old_name).ok().zip(dm.qualified_name(new_name).ok());
            if let Err(e) = dm.rename_file(old_name, new_name) { return e.0; }
            names
        };
        // The Workplace file handles of what moved follow it (ADR-0130
        // addendum); the drive manager is unlocked first (profiles before
        // drives).
        if let Some((old, new)) = names {
            self.wps_files_moved(&old, &new);
        }
        NO_ERROR
    }

    pub fn dos_create_dir(&self, psz_name_ptr: u32) -> u32 {
        self.dos_create_dir_with_eas(psz_name_ptr, 0)
    }

    /// DosCreateDir(pszDirName, peaop2): the directory with the EAs of the
    /// `EAOP2` at `peaop2` (0: none). When they cannot be set, there is no
    /// directory either.
    pub fn dos_create_dir_with_eas(&self, psz_name_ptr: u32, peaop2: u32) -> u32 {
        let name = match self.read_guest_path(psz_name_ptr) { Ok(name) => name, Err(e) => return e };
        let eas = match peaop2 {
            0 => Vec::new(),
            p => match self.read_set_eas(p, EAOP2_SIZE) { Ok(eas) => eas, Err(e) => return e },
        };
        let target = {
            let dm = self.shared.drive_mgr.lock_or_recover();
            if let Err(e) = dm.create_dir(&name) { return e.0; }
            dm.resolve_path(&name).ok()
        };
        if peaop2 == 0 { return NO_ERROR; }
        let rc = self.apply_eas(target.clone(), eas, peaop2);
        if rc != NO_ERROR && let Some(made) = target { self.shared.drive_mgr.lock_or_recover().remove_made(&made, true); }
        rc
    }

    pub fn dos_delete_dir(&self, psz_name_ptr: u32) -> u32 {
        let name = match self.read_guest_path(psz_name_ptr) { Ok(name) => name, Err(e) => return e };
        let dm = self.shared.drive_mgr.lock_or_recover();
        match dm.delete_dir(&name) {
            Ok(()) => 0,
            Err(e) => e.0,
        }
    }

    pub fn dos_query_path_info(&self, psz_path_ptr: u32, level: u32, buf_ptr: u32, buf_len: u32) -> u32 {
        let name = match self.read_guest_path(psz_path_ptr) { Ok(name) => name, Err(e) => return e };
        // A path inside a `.WAP`: the package read with the lock let go.
        super::vfs::ready_package(&self.shared.drive_mgr, &name);
        if level == FIL_QUERYEASFROMLIST || level == FIL_QUERYEASFROMLISTL {
            return match self.ea_path(&name, PathUse::Query) {
                Ok(target) => self.query_eas(Some(target), buf_ptr, buf_len),
                Err(e) => e,
            };
        }
        let dm = self.shared.drive_mgr.lock_or_recover();
        match level {
            FIL_STANDARD | FIL_QUERYEASIZE | FIL_STANDARDL | FIL_QUERYEASIZEL => {
                if let Err(e) = status_room(level, buf_len) { return e; }
                match dm.query_path_info(&name, FIL_STANDARD) {
                    Ok(status) => {
                        let target = dm.resolve_path(&name).ok();
                        if let Some((drive, rel)) = &target && let Err(e) = dm.need(*drive, rel, PathUse::Query) { return e.0; }
                        if self.write_status_at_level(&dm, &status, target.as_ref(), level, buf_ptr) { NO_ERROR }
                        else { ERROR_INVALID_PARAMETER }
                    }
                    Err(e) => e.0,
                }
            }
            // Level 5: FIL_QUERYFULLNAME — the fully qualified name, as the
            // drive's current directory makes it (the file need not exist;
            // the case is the caller's, unverified).
            FIL_QUERYFULLNAME => {
                // `.` and `..` resolved; above the root is no path.
                let full = match dm.qualified_name(&name) {
                    Ok(f) => f,
                    Err(e) => return e.0,
                };
                let cp = self.shared.active_codepage.load(std::sync::atomic::Ordering::Relaxed);
                let mut bytes = super::codepage::cp_encode(&full, cp);
                bytes.push(0);
                if (buf_len as usize) < bytes.len() { return ERROR_BUFFER_OVERFLOW; }
                match self.guest_write_bytes(buf_ptr, &bytes) {
                    Some(()) => NO_ERROR,
                    None => ERROR_INVALID_PARAMETER,
                }
            }
            _ => ERROR_INVALID_LEVEL,
        }
    }

    /// DosQueryFileInfo (ordinal 279): the file must be open for reading
    /// (Control Program Reference).
    pub fn dos_query_file_info(&self, hf: u32, level: u32, buf_ptr: u32, buf_len: u32) -> u32 {
        if let Err(e) = self.may_use_info(hf, false) { return e; }
        match level {
            FIL_QUERYEASFROMLIST | FIL_QUERYEASFROMLISTL => {
                return match self.ea_handle(hf) {
                    Ok(target) => self.query_eas(target, buf_ptr, buf_len),
                    Err(e) => e,
                };
            }
            _ => if let Err(e) = status_room(level, buf_len) { return e },
        }
        if self.handle_target(hf) == Some(HandleTarget::Pipe) || hf >= PIPE_HANDLE_BASE {
            let file = self.shared.handle_mgr.lock_or_recover().host_file(hf);
            let Some(meta) = file.and_then(|f| f.metadata().ok()) else { return ERROR_INVALID_HANDLE };
            let dm = self.shared.drive_mgr.lock_or_recover();
            return if self.write_status_at_level(&dm, &pipe_status(&meta), None, level, buf_ptr) { NO_ERROR }
                   else { ERROR_INVALID_PARAMETER };
        }
        let dm = self.shared.drive_mgr.lock_or_recover();
        match dm.query_file_info(hf, FIL_STANDARD) {
            Ok(status) => {
                let target = dm.file_path(hf).ok();
                if self.write_status_at_level(&dm, &status, target.as_ref(), level, buf_ptr) { NO_ERROR }
                else { ERROR_INVALID_PARAMETER }
            }
            Err(e) => e.0,
        }
    }

    /// Whether file `hf` was opened to read (`write`: to write), as the
    /// calls on its information need it; nothing is asked of a pipe.
    pub(crate) fn may_use_info(&self, hf: u32, write: bool) -> Result<(), u32> {
        match self.handle_target(hf) {
            None | Some(HandleTarget::Console(_)) => Err(ERROR_INVALID_HANDLE),
            Some(HandleTarget::Pipe) => Ok(()),
            Some(HandleTarget::File) => {
                let target = self.shared.drive_mgr.lock_or_recover().io_target(hf);
                target.and_then(|t| t.may(write)).map_err(|e| e.0)
            }
        }
    }

    /// Write `status` as level `level` wants it (`status_room` checked
    /// first): a FILESTATUS3 (1), FILESTATUS4 (2: and the EA list's size),
    /// FILESTATUS3L (11) or FILESTATUS4L (12).
    /// FALSE, nothing written, when the buffer cannot take it (ADR-0193
    /// rule 6: the call said NO_ERROR with nothing written).
    #[must_use]
    fn write_status_at_level(&self, dm: &super::vfs::DriveManager, status: &FileStatus,
                             target: Option<&(u8, String)>, level: u32, buf: u32) -> bool {
        let large = level == FIL_STANDARDL || level == FIL_QUERYEASIZEL;
        let total = if large { FILESTATUS3L_SIZE } else { FILESTATUS3_SIZE }
            + if level == FIL_QUERYEASIZE || level == FIL_QUERYEASIZEL { 4 } else { 0 };
        if !self.guest_output_ok(buf, total as usize) { return false; }
        let size = if large { self.write_filestatus3l_from_vfs(status, buf); FILESTATUS3L_SIZE }
                   else { self.write_filestatus3_from_vfs(status, buf); FILESTATUS3_SIZE };
        if level == FIL_QUERYEASIZE || level == FIL_QUERYEASIZEL {
            self.write_out::<u32>(buf.wrapping_add(size), self.ea_list_size(dm, target));
        }
        true
    }

    /// DosResetBuffer (ordinal 254): what was written to `hf` (0xFFFFFFFF:
    /// to every open file) is on the disk when the call returns; what was
    /// written to a named pipe, read by its other end.
    pub fn dos_reset_buffer(&self, hf: u32) -> u32 {
        const ALL_HANDLES: u32 = 0xFFFF_FFFF;
        debug!("DosResetBuffer(hf={})", hf);
        // The disk is waited for without the drive manager's lock.
        let targets = if hf == ALL_HANDLES {
            self.shared.drive_mgr.lock_or_recover().io_targets()
        } else {
            match self.handle_target(hf) {
                None => return ERROR_INVALID_HANDLE,
                Some(HandleTarget::Pipe) => return self.np_end(hf).map_or(NO_ERROR, |(end, _)| self.np_reset(&end)),
                // Warpine buffers nothing of the console.
                Some(HandleTarget::Console(_)) => return NO_ERROR,
                Some(HandleTarget::File) => match self.shared.drive_mgr.lock_or_recover().io_target(hf) {
                    Ok(t) => vec![t],
                    Err(e) => return e.0,
                },
            }
        };
        targets.iter().map(|t| t.flush()).fold(NO_ERROR, |rc, done| if rc != NO_ERROR { rc } else { done.err().map_or(NO_ERROR, |e| e.0) })
    }

    // ── Extended Attributes ──

    /// DosEnumAttribute (ordinal 372): enumerate extended attributes.
    ///
    /// OS/2 signature: DosEnumAttribute(ulRefType, pvFile, ulEntry, pvBuf, cbBuf, pulCount, ulInfoLevel)
    /// - ulRefType: `ENUMEA_REFTYPE_FHANDLE` (0, pvFile points at an HFILE)
    ///   or `ENUMEA_REFTYPE_PATH` (1, pvFile is a path), as `<bsedos.h>`
    ///   numbers them; anything else is `ERROR_INVALID_PARAMETER`
    /// - ulEntry: 1-based index of first EA to return
    /// - pvBuf: output buffer for `DENA2` entries (`FEA2`s without values,
    ///   linked by `oNextEntryOffset`; unverified: the toolkit's `DENA2`
    ///   typedef, no reference text Warpine has)
    /// - cbBuf: buffer size; the entries that fit
    /// - pulCount: in/out count of entries
    /// - ulInfoLevel: must be 1 (ENUMEA_LEVEL_NO_VALUE)
    #[allow(clippy::too_many_arguments)]
    pub fn dos_enum_attribute(&self, ref_type: u32, pv_file: u32, ul_entry: u32,
                              pv_buf: u32, cb_buf: u32, pul_count: u32, info_level: u32) -> u32 {
        debug!("  DosEnumAttribute(refType={}, entry={}, level={})", ref_type, ul_entry, info_level);
        if info_level != 1 { return ERROR_INVALID_LEVEL; }
        // "The value 0 is reserved."
        let Some(start) = ul_entry.checked_sub(1) else { return ERROR_INVALID_PARAMETER };

        let target = match ref_type {
            ENUMEA_REFTYPE_FHANDLE => {
                let Some(hf) = self.guest_read::<u32>(pv_file) else { return ERROR_INVALID_PARAMETER };
                self.ea_handle(hf)
            }
            ENUMEA_REFTYPE_PATH => self.read_guest_path(pv_file).and_then(|name| self.ea_path(&name, PathUse::Query)).map(Some),
            _ => Err(ERROR_INVALID_PARAMETER),
        };
        let target = match target { Ok(t) => t, Err(e) => return e };
        let eas = match self.eas_of(target.as_ref()) { Ok(eas) => eas, Err(e) => return e };
        let wanted = if pul_count != 0 {
            match self.guest_read::<u32>(pul_count) { Some(n) => n as usize, None => return ERROR_INVALID_PARAMETER }
        } else { 1 };
        let chosen: Vec<_> = eas.into_iter().skip(start as usize).take(wanted).collect();
        let (bytes, count) = super::ea_list::build_dena2(&chosen, cb_buf as usize);
        if count == 0 && !chosen.is_empty() { return ERROR_BUFFER_OVERFLOW; }
        if !bytes.is_empty() && self.guest_write_bytes(pv_buf, &bytes).is_none() { return ERROR_INVALID_PARAMETER; }
        if pul_count != 0 && self.guest_write::<u32>(pul_count, count as u32).is_none() {
            return ERROR_INVALID_PARAMETER;
        }
        NO_ERROR
    }

    // ── Directory enumeration (via DriveManager) ──

    #[allow(clippy::too_many_arguments)]
    pub fn dos_find_first(&self, psz_spec_ptr: u32, phdir_ptr: u32, attr: u32, buf_ptr: u32, buf_len: u32, pc_found_ptr: u32, level: u32) -> u32 {
        if FindLayout::of(level).is_none() { return ERROR_INVALID_LEVEL; }
        if attr & !(FIND_MAY_HAVE | FIND_MAY_HAVE << MUST_HAVE_SHIFT) != 0 { return ERROR_INVALID_PARAMETER; }
        let mut spec = match self.read_guest_path(psz_spec_ptr) { Ok(spec) => spec, Err(e) => return e };
        debug!("  DosFindFirst('{}', attr=0x{:04X}, level={}, buf_len={})", spec, attr, level, buf_len);

        // If the spec is a bare directory (ends with \ or is just a drive letter),
        // append *.* to list its contents. OS/2 apps may pass "C:\" expecting to
        // enumerate the root directory contents (e.g., 4OS2 `dir` command).
        let spec_trimmed = spec.trim_end_matches(&['\\', '/'][..]);
        let is_bare_dir = spec.ends_with('\\') || spec.ends_with('/')
            || (spec_trimmed.len() == 2 && spec_trimmed.as_bytes()[1] == b':');
        if is_bare_dir {
            if !spec.ends_with('\\') && !spec.ends_with('/') {
                spec.push('\\');
            }
            spec.push_str("*.*");
            debug!("  DosFindFirst: bare directory, expanded to '{}'", spec);
        }

        let requested = if pc_found_ptr != 0 {
            self.guest_read::<u32>(pc_found_ptr).unwrap_or(1).max(1)
        } else { 1 };

        let Some(hdir_in) = self.guest_read::<u32>(phdir_ptr) else { return ERROR_INVALID_PARAMETER };
        // A search inside a `.WAP`: the package read with the lock let go.
        super::vfs::ready_package(&self.shared.drive_mgr, &spec);
        let mut dm = self.shared.drive_mgr.lock_or_recover();
        match dm.find_first_at(&spec, FileAttribute(attr), level, hdir_in) {
            Ok((hdir, first_entry)) => {
                let mut entries = vec![first_entry];
                for _ in 1..requested {
                    match dm.find_next(hdir) {
                        Ok(entry) => entries.push(entry),
                        Err(_) => break,
                    }
                }
                debug!("  DosFindFirst -> {} entries, first='{}'", entries.len(),
                       entries.first().map(|e| e.name.as_str()).unwrap_or("?"));
                let (rc, written) = self.write_filefindbuf3_multi(&dm, hdir, &entries, buf_ptr, buf_len, pc_found_ptr, level);
                // A search that returns nothing is not left open (code
                // review 2026-12-04: each one leaked a search handle);
                // ERROR_EAS_DIDNT_FIT returns its first entry and the handle.
                let kept = rc == NO_ERROR || rc == ERROR_EAS_DIDNT_FIT;
                if !kept || self.guest_write::<u32>(phdir_ptr, hdir).is_none() {
                    let _ = dm.find_close(hdir);
                    return if rc != NO_ERROR { rc } else { ERROR_INVALID_PARAMETER };
                }
                let _ = dm.find_unread(hdir, entries.len() - written);
                rc
            }
            Err(e) => { debug!("  DosFindFirst -> error {}", e.0); e.0 },
        }
    }

    pub fn dos_find_next(&self, hdir: u32, buf_ptr: u32, buf_len: u32, pc_found_ptr: u32) -> u32 {
        let requested = if pc_found_ptr != 0 {
            self.guest_read::<u32>(pc_found_ptr).unwrap_or(1).max(1)
        } else { 1 };

        let dm = self.shared.drive_mgr.lock_or_recover();
        let mut entries = Vec::new();
        for _ in 0..requested {
            match dm.find_next(hdir) {
                Ok(entry) => entries.push(entry),
                Err(e) if e == Os2Error::INVALID_HANDLE => return e.0,
                Err(_) => break,
            }
        }
        if entries.is_empty() {
            return ERROR_NO_MORE_FILES;
        }
        let (rc, written) = self.write_filefindbuf3_multi(&dm, hdir, &entries, buf_ptr, buf_len, pc_found_ptr, dm.find_level(hdir));
        // What did not fit comes with the next call (code review
        // 2026-12-04: it was lost).
        let _ = dm.find_unread(hdir, entries.len() - written);
        rc
    }

    pub fn dos_find_close(&self, hdir: u32) -> u32 {
        let mut dm = self.shared.drive_mgr.lock_or_recover();
        match dm.find_close(hdir) {
            Ok(()) => 0,
            Err(e) => e.0,
        }
    }

    // ── Directory / drive state (via DriveManager) ──

    pub fn dos_set_current_dir(&self, psz_dir_name: u32) -> u32 {
        let name = match self.read_guest_path(psz_dir_name) { Ok(name) => name, Err(e) => return e };
        debug!("  DosSetCurrentDir('{}')", name);
        let mut dm = self.shared.drive_mgr.lock_or_recover();
        match dm.set_current_dir(&name) {
            Ok(()) => NO_ERROR,
            Err(e) => e.0,
        }
    }

    pub fn dos_query_current_dir(&self, disk_num: u32, p_buf: u32, pcb_buf: u32) -> u32 {
        debug!("  DosQueryCurrentDir(disk={})", disk_num);
        let dm = self.shared.drive_mgr.lock_or_recover();
        // 0 is the current drive, 1 is A:, … 26 is Z:.
        let drive = match disk_num {
            0 => dm.current_disk(),
            1..=26 if dm.logical_drive_map() & (1 << (disk_num - 1)) != 0 => (disk_num - 1) as u8,
            _ => return ERROR_INVALID_DRIVE,
        };
        // As OS/2 shows it: backslashes, no drive and no leading backslash.
        let dir = dm.current_dir_os2(drive);
        let cp = self.shared.active_codepage.load(std::sync::atomic::Ordering::Relaxed);
        let dir_bytes = super::codepage::cp_encode(&dir, cp);

        let (Some(buf_len), true) = (self.guest_read::<u32>(pcb_buf).filter(|_| pcb_buf != 0), self.guest_output_ok(pcb_buf, 4))
            else { return ERROR_INVALID_PARAMETER };
        // The length needed has the NUL, the one returned has not.
        let len = dir_bytes.len() as u32;
        if buf_len <= len {
            self.write_out::<u32>(pcb_buf, len + 1);
            return ERROR_BUFFER_OVERFLOW;
        }
        let mut out = dir_bytes;
        out.push(0);
        if p_buf == 0 || self.guest_write_bytes(p_buf, &out).is_none() { return ERROR_INVALID_PARAMETER; }
        self.write_out::<u32>(pcb_buf, len);
        NO_ERROR
    }

    pub fn dos_query_current_disk(&self, p_disk_num: u32, p_logical: u32) -> u32 {
        debug!("  DosQueryCurrentDisk");
        let dm = self.shared.drive_mgr.lock_or_recover();
        // Each output written, or the call fails (ADR-0193 rule 6).
        if p_disk_num != 0 && self.guest_write::<u32>(p_disk_num, dm.current_disk_os2() as u32).is_none() {
            return ERROR_INVALID_PARAMETER;
        }
        if p_logical != 0 && self.guest_write::<u32>(p_logical, dm.logical_drive_map()).is_none() {
            return ERROR_INVALID_PARAMETER;
        }
        NO_ERROR
    }

    pub fn dos_set_default_disk(&self, disk_num: u32) -> u32 {
        debug!("  DosSetDefaultDisk({})", disk_num);
        // Not truncated (0x103 was C:), and the drive manager released
        // before the process manager is taken (code review 2026-12-03).
        let Ok(disk) = u8::try_from(disk_num) else { return ERROR_INVALID_DRIVE };
        let r = self.shared.drive_mgr.lock_or_recover().set_current_disk(disk);
        match r {
            Ok(()) => {
                self.shared.process_mgr.lock_or_recover().current_disk = disk;
                NO_ERROR
            }
            Err(e) => e.0,
        }
    }

    // ── Helpers ──

    /// The drive and drive-relative path of `name`, whose EAs a call reads
    /// or sets, if the programs that have it open let the call (`wanted`).
    pub(crate) fn ea_path(&self, name: &str, wanted: PathUse) -> Result<(u8, String), u32> {
        let dm = self.shared.drive_mgr.lock_or_recover();
        let (drive, rel) = dm.resolve_path(name).map_err(|e| e.0)?;
        dm.need(drive, &rel, wanted).map_err(|e| e.0)?;
        Ok((drive, rel))
    }

    /// The drive and path open file `hf` was opened by; `None` for a pipe,
    /// which has no extended attributes.
    pub(crate) fn ea_handle(&self, hf: u32) -> Result<Option<(u8, String)>, u32> {
        if self.handle_target(hf) == Some(HandleTarget::Pipe) || hf >= PIPE_HANDLE_BASE {
            return if self.shared.handle_mgr.lock_or_recover().entry(hf).is_some() { Ok(None) }
                   else { Err(ERROR_INVALID_HANDLE) };
        }
        self.shared.drive_mgr.lock_or_recover().file_path(hf).map(Some).map_err(|e| e.0)
    }

    /// Every extended attribute of `target`, names in the process codepage;
    /// a pipe has none.
    fn eas_of_locked(&self, dm: &super::vfs::DriveManager, target: Option<&(u8, String)>) -> Result<Vec<super::ea_list::Fea2>, u32> {
        let Some((drive, rel)) = target else { return Ok(Vec::new()) };
        let cp = self.shared.active_codepage.load(std::sync::atomic::Ordering::Relaxed);
        let eas = dm.backend(*drive).and_then(|b| b.enum_ea(rel)).map_err(|e| e.0)?;
        Ok(eas.into_iter()
            .map(|ea| super::ea_list::Fea2 { flags: ea.flags, name: super::codepage::cp_encode(&ea.name, cp), value: ea.value })
            .collect())
    }

    fn eas_of(&self, target: Option<&(u8, String)>) -> Result<Vec<super::ea_list::Fea2>, u32> {
        self.eas_of_locked(&self.shared.drive_mgr.lock_or_recover(), target)
    }

    /// The `cbList` levels 2 (`FIL_QUERYEASIZE`) report: the size of the
    /// `FEA2LIST` that holds every EA of `target` (4 for none), so a buffer
    /// of that size takes them all.
    fn ea_list_size(&self, dm: &super::vfs::DriveManager, target: Option<&(u8, String)>) -> u32 {
        super::ea_list::build_fea2_list(&self.eas_of_locked(dm, target).unwrap_or_default()).len() as u32
    }

    /// Level 3 (`FIL_QUERYEASFROMLIST`) of `DosQueryPathInfo` /
    /// `DosQueryFileInfo`: the `EAOP2` at `p_eaop` names a `GEA2LIST` of
    /// the EAs wanted and an `FEA2LIST` buffer whose `cbList` is its size.
    /// The buffer gets every EA asked for, in order (one the file lacks
    /// with no value). A `GEA2LIST` not well formed is
    /// `ERROR_EA_LIST_INCONSISTENT` with `oError` naming the entry; a list
    /// that does not fit is `ERROR_BUFFER_OVERFLOW`, `cbList` then the size
    /// of all the file's EAs, as level 2 tells it.
    fn query_eas(&self, target: Option<(u8, String)>, p_eaop: u32, cb_info: u32) -> u32 {
        const EAOP2_SIZE: u32 = 12;
        const EAOP2_FEA2LIST: u32 = 4;
        const EAOP2_ERROR: u32 = 8;
        if cb_info < EAOP2_SIZE { return ERROR_BUFFER_OVERFLOW; }
        let (Some(p_gea), Some(p_fea)) = (self.guest_read::<u32>(p_eaop), self.guest_read::<u32>(p_eaop.wrapping_add(EAOP2_FEA2LIST)))
            else { return ERROR_INVALID_PARAMETER };
        if p_gea == 0 || p_fea == 0 { return ERROR_INVALID_PARAMETER; }
        // cbList first, then that many bytes (never from protected memory).
        let Some(cb_gea) = self.guest_read::<u32>(p_gea) else { return ERROR_INVALID_PARAMETER };
        let cb_gea = (cb_gea as usize).clamp(4, super::ea_list::MAX_FEA2_LIST);
        let Some(gea) = self.guest_read_buffer(p_gea, cb_gea) else { return ERROR_INVALID_PARAMETER };
        let names = match names_asked(&gea) {
            Ok(n) => n,
            Err((offset, rc)) => {
                self.write_out::<u32>(p_eaop.wrapping_add(EAOP2_ERROR), offset);
                return rc;
            }
        };
        let Some(room) = self.guest_read::<u32>(p_fea) else { return ERROR_INVALID_PARAMETER };
        let have = match self.eas_of(target.as_ref()) { Ok(eas) => eas, Err(e) => return e };
        let wanted: Vec<_> = names.into_iter().map(|name| {
            have.iter().find(|ea| ea.name.eq_ignore_ascii_case(&name)).cloned()
                .unwrap_or(super::ea_list::Fea2 { flags: 0, name, value: Vec::new() })
        }).collect();
        let list = super::ea_list::build_fea2_list(&wanted);
        if list.len() > room as usize {
            if room >= 4 { self.write_out::<u32>(p_fea, super::ea_list::build_fea2_list(&have).len() as u32); }
            return ERROR_BUFFER_OVERFLOW;
        }
        if self.guest_write_bytes(p_fea, &list).is_none() { return ERROR_INVALID_PARAMETER; }
        self.write_out::<u32>(p_eaop.wrapping_add(EAOP2_ERROR), 0);
        NO_ERROR
    }

    /// Write a VFS FileStatus to guest memory as FILESTATUS3 (24 bytes).
    fn write_filestatus3_from_vfs(&self, status: &FileStatus, offset: u32) {
        self.write_out::<u16>(offset, status.creation_date);
        self.write_out::<u16>(offset.wrapping_add(2), status.creation_time);
        self.write_out::<u16>(offset.wrapping_add(4), status.last_access_date);
        self.write_out::<u16>(offset.wrapping_add(6), status.last_access_time);
        self.write_out::<u16>(offset.wrapping_add(8), status.last_write_date);
        self.write_out::<u16>(offset.wrapping_add(10), status.last_write_time);
        let (size, alloc) = status.size32();
        self.write_out::<u32>(offset.wrapping_add(12), size);
        self.write_out::<u32>(offset.wrapping_add(16), alloc);
        self.write_out::<u32>(offset.wrapping_add(20), status.attributes.0);
    }

    /// Write a VFS FileStatus as FILESTATUS3L (32 bytes: the dates and
    /// times, `cbFile` and `cbFileAlloc` as `LONGLONG`s, `attrFile`).
    fn write_filestatus3l_from_vfs(&self, status: &FileStatus, offset: u32) {
        for (i, v) in [status.creation_date, status.creation_time, status.last_access_date,
                       status.last_access_time, status.last_write_date, status.last_write_time].into_iter().enumerate() {
            self.write_out::<u16>(offset.wrapping_add((i as u32).wrapping_mul(2)), v);
        }
        self.write_out::<u64>(offset.wrapping_add(12), status.file_size);
        self.write_out::<u64>(offset.wrapping_add(20), status.file_alloc);
        self.write_out::<u32>(offset.wrapping_add(28), status.attributes.0);
    }

    /// Write multiple VFS DirEntry items to guest memory as packed FILEFINDBUF3 structs.
    /// Each entry's oNextEntryOffset points to the next (4-byte aligned); last entry has 0.
    ///
    /// The layout follows the level (`FindLayout`): `FIL_QUERYEASIZE` /
    /// `FIL_QUERYEASIZEL` add a cbList (4 bytes) after the status, and the
    /// `L` levels have a FILESTATUS3L (32 bytes) in place of a FILESTATUS3
    /// (24):
    /// oNextEntryOffset(4) + status [+ cbList(4)] + cchName(1) + achName(var+1)
    ///
    /// `cbList` is the size of the entry's EA list (`ea_list_size`), found
    /// through search `hdir`'s directory.
    ///
    /// Returns 0 on success, or an OS/2 error code, and how many of
    /// `entries` were written (the rest did not fit).
    #[allow(clippy::too_many_arguments)]
    fn write_filefindbuf3_multi(&self, dm: &super::vfs::DriveManager, hdir: u32, entries: &[DirEntry],
                                buf_ptr: u32, buf_len: u32, pc_found_ptr: u32, level: u32) -> (u32, usize) {
        let Some(layout) = FindLayout::of(level) else { return (ERROR_INVALID_LEVEL, 0) };
        // Every entry lies inside the buffer, so its fields' addresses
        // cannot wrap (code review 2026-12-04).
        if buf_ptr.checked_add(buf_len).is_none() { return (ERROR_INVALID_PARAMETER, 0); }
        // The buffer and the count checked before an entry is written
        // (ADR-0193 rule 6): the entries not written are unread again.
        if (buf_len > 0 && !self.guest_output_ok(buf_ptr, buf_len as usize))
            || (pc_found_ptr != 0 && !self.guest_output_ok(pc_found_ptr, 4)) {
            return (ERROR_INVALID_PARAMETER, 0);
        }
        if layout.ea_list {
            return self.write_find_ea_entries(dm, hdir, entries, buf_ptr, buf_len, pc_found_ptr, layout.large);
        }
        let mut offset = 0u32;
        let mut count = 0u32;
        let mut prev_offset_field: Option<u32> = None;
        let cp = self.shared.active_codepage.load(Ordering::Relaxed);

        let ea_field_size: u32 = if layout.ea_size { 4 } else { 0 };
        let status_size: u32 = if layout.large { FILESTATUS3L_SIZE } else { FILESTATUS3_SIZE };

        for entry in entries.iter() {
            let name_bytes = super::codepage::cp_encode(&entry.name, cp);
            let name_len = name_bytes.len().min(255);
            let entry_size = 4 + status_size + ea_field_size + 1 + name_len as u32 + 1;
            let aligned_size = (entry_size + 3) & !3;

            if offset + entry_size > buf_len { break; }

            let entry_ptr = buf_ptr + offset;
            let name_offset = 4 + status_size + ea_field_size; // cchName offset

            self.write_out::<u32>(entry_ptr, 0); // oNextEntryOffset
            if layout.large {
                self.write_filestatus3l_from_vfs(&entry.status, entry_ptr + 4);
            } else {
                self.write_filestatus3_from_vfs(&entry.status, entry_ptr + 4);
            }
            if layout.ea_size {
                let target = dm.find_entry_path(hdir, &entry.name);
                self.write_out::<u32>(entry_ptr.wrapping_add(4).wrapping_add(status_size), self.ea_list_size(dm, target.as_ref()));
            }
            self.write_out::<u8>(entry_ptr.wrapping_add(name_offset), name_len as u8);
            self.write_out_bytes(entry_ptr.wrapping_add(name_offset).wrapping_add(1), &name_bytes[..name_len]);
            self.write_out::<u8>(entry_ptr.wrapping_add(name_offset).wrapping_add(1).wrapping_add(name_len as u32), 0);

            if let Some(prev_entry_ptr) = prev_offset_field {
                self.write_out::<u32>(prev_entry_ptr, entry_ptr - prev_entry_ptr);
            }

            prev_offset_field = Some(entry_ptr);
            offset += aligned_size;
            count += 1;
        }

        if pc_found_ptr != 0 {
            self.write_out::<u32>(pc_found_ptr, count);
        }
        (if count == 0 { ERROR_BUFFER_OVERFLOW } else { NO_ERROR }, count as usize)
    }

    /// `DosFindFirst` / `DosFindNext` at `FIL_QUERYEASFROMLIST` (`…L` with
    /// `large`), as the Control Program Reference lays it out: the buffer
    /// starts with an `EAOP2` naming a `GEA2LIST` of the EAs wanted (24
    /// bytes, 8-byte pointers, for a WE program); after it each entry is
    /// `oNextEntryOffset`, the status, the entry's `FEA2LIST` (every EA
    /// asked for, in order, one the entry lacks with no value), `cchName`
    /// and the name with its NUL, doubleword-aligned. A first entry whose
    /// list does not fit comes as at level 2 (its `cbList` the whole EA
    /// set's size) with `ERROR_EAS_DIDNT_FIT`, alone; a `GEA2LIST` not well
    /// formed is `ERROR_EA_LIST_INCONSISTENT`, `oError` naming the entry.
    #[allow(clippy::too_many_arguments)]
    fn write_find_ea_entries(&self, dm: &super::vfs::DriveManager, hdir: u32, entries: &[DirEntry],
                             buf_ptr: u32, buf_len: u32, pc_found_ptr: u32, large: bool) -> (u32, usize) {
        let we = self.is_we();
        let (eaop_size, error_at) = if we { (24u32, 16u32) } else { (12, 8) };
        if buf_len < eaop_size { return (ERROR_BUFFER_OVERFLOW, 0); }
        let p_gea = if we {
            // The list is read where the program has it, in the pool's
            // window or the reservation area too (review of round
            // thirty-eight: it was refused in the area).
            self.guest_read::<u64>(buf_ptr).map(GuestPtr::wide)
        } else {
            self.guest_read::<u32>(buf_ptr).map(GuestPtr::narrow)
        };
        let Some(p_gea) = p_gea.filter(|p| !p.is_null()) else { return (ERROR_INVALID_PARAMETER, 0) };
        let Some(cb_gea) = self.read_at::<u32>(p_gea) else { return (ERROR_INVALID_PARAMETER, 0) };
        let cb_gea = (cb_gea as usize).clamp(4, super::ea_list::MAX_FEA2_LIST);
        let Some(gea) = self.read_bytes_at(p_gea, cb_gea) else { return (ERROR_INVALID_PARAMETER, 0) };
        let names = match names_asked(&gea) {
            Ok(n) => n,
            Err((offset, rc)) => {
                self.write_out::<u32>(buf_ptr.wrapping_add(error_at), offset);
                return (rc, 0);
            }
        };
        let cp = self.shared.active_codepage.load(Ordering::Relaxed);
        let status_size: u32 = if large { FILESTATUS3L_SIZE } else { FILESTATUS3_SIZE };
        let mut offset = eaop_size;
        let mut prev: Option<u32> = None;
        let mut count = 0u32;
        for entry in entries {
            let target = dm.find_entry_path(hdir, &entry.name);
            let have = self.eas_of_locked(dm, target.as_ref()).unwrap_or_default();
            let wanted: Vec<_> = names.iter().map(|name| {
                have.iter().find(|ea| ea.name.eq_ignore_ascii_case(name)).cloned()
                    .unwrap_or(super::ea_list::Fea2 { flags: 0, name: name.clone(), value: Vec::new() })
            }).collect();
            let list = super::ea_list::build_fea2_list(&wanted);
            let name_bytes = super::codepage::cp_encode(&entry.name, cp);
            let name_len = name_bytes.len().min(255);
            let base = 4 + status_size;
            let size = base + list.len() as u32 + 1 + name_len as u32 + 1;
            let entry_ptr = buf_ptr + offset;
            let write_name = |at: u32| {
                self.write_out::<u8>(at, name_len as u8);
                self.write_out_bytes(at.wrapping_add(1), &name_bytes[..name_len]);
                self.write_out::<u8>(at.wrapping_add(1).wrapping_add(name_len as u32), 0);
            };
            let write_status = |at: u32| if large {
                self.write_filestatus3l_from_vfs(&entry.status, at)
            } else {
                self.write_filestatus3_from_vfs(&entry.status, at)
            };
            if offset + size > buf_len {
                // The first entry's EAs do not fit: it alone, as at level 2.
                let level2 = base + 4 + 1 + name_len as u32 + 1;
                if count == 0 && offset + level2 <= buf_len {
                    self.write_out::<u32>(entry_ptr, 0);
                    write_status(entry_ptr + 4);
                    self.write_out::<u32>(entry_ptr + base, self.ea_list_size(dm, target.as_ref()));
                    write_name(entry_ptr + base + 4);
                    if pc_found_ptr != 0 { self.write_out::<u32>(pc_found_ptr, 1); }
                    return (ERROR_EAS_DIDNT_FIT, 1);
                }
                break;
            }
            self.write_out::<u32>(entry_ptr, 0);
            write_status(entry_ptr + 4);
            self.write_out_bytes(entry_ptr + base, &list);
            write_name(entry_ptr + base + list.len() as u32);
            if let Some(p) = prev { self.write_out::<u32>(p, entry_ptr - p); }
            prev = Some(entry_ptr);
            offset += (size + 3) & !3;
            count += 1;
        }
        if pc_found_ptr != 0 { self.write_out::<u32>(pc_found_ptr, count); }
        if count > 0 { self.write_out::<u32>(buf_ptr.wrapping_add(error_at), 0); }
        (if count == 0 { ERROR_BUFFER_OVERFLOW } else { NO_ERROR }, count as usize)
    }

    // ── Non-filesystem APIs (unchanged) ──

    /// Wait until host file `file` (a pipe) has data or its writer is gone;
    /// false when the wait gave up (the process ends, or `interrupt_restart`).
    /// It gives up too once `closed` says that another thread closed the
    /// handle.
    pub(crate) fn wait_host_readable(&self, file: &std::fs::File, closed: &dyn Fn() -> bool) -> bool {
        use std::os::fd::AsRawFd;
        self.wait_fd_readable_until(file.as_raw_fd(), closed)
    }

    /// A read of a FIFO or a device on a drive (ADR-0035 addendum): wait for
    /// data in steps, then read, waiting again when another reader took
    /// it first (the FIFO is non-blocking). `Err(None)` when the wait gave
    /// up (a signal, the thread's or the process's end), `Err(Some(rc))` for
    /// a failed read.
    fn read_stream(&self, file: &std::fs::File, buf: &mut [u8]) -> Result<usize, Option<u32>> {
        loop {
            if !self.wait_host_readable(file, &|| false) { return Err(None); }
            match (&*file).read(buf) {
                Ok(n) => return Ok(n),
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted) => continue,
                Err(_) => return Err(Some(ERROR_ACCESS_DENIED)),
            }
        }
    }

    /// [`Self::wait_host_readable`] for descriptor `fd` (standard input).
    pub(crate) fn wait_fd_readable(&self, fd: std::os::fd::RawFd) -> bool {
        self.wait_fd_readable_until(fd, &|| false)
    }

    fn wait_fd_readable_until(&self, fd: std::os::fd::RawFd, closed: &dyn Fn() -> bool) -> bool {
        const READ_POLL_MS: i32 = 100;
        loop {
            let mut p = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
            // SAFETY: `p` is one valid pollfd for the duration of the call.
            let n = unsafe { libc::poll(&mut p, 1, READ_POLL_MS) };
            let interrupted = n < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted;
            if n != 0 && !interrupted {
                // Ready, closed, or an error the read itself reports.
                return true;
            }
            if closed() || self.stop_or_restart() {
                return false;
            }
        }
    }

    /// Write `data` to host descriptor `fd` (a pipe, a FIFO, a terminal) in
    /// steps a signal or the process end can stop: each chunk of at most
    /// `PIPE_BUF` bytes waits for room with `poll` in steps of 100 ms
    /// (a blocking `write` to a full pipe would hold the thread until its
    /// reader takes data, for ever if it never does). Interrupted before a
    /// byte is written, the call gives up to be made again
    /// (`stop_or_restart`, `Err(None)`); after some bytes, it returns how
    /// many when `short` allows a short write, else it goes on unless its
    /// thread is killed or the process ends (code review 2026-12-08: a
    /// console write could not be killed after its first chunk).
    /// `Err(Some(errno))` for a write the host refused.
    ///
    /// Each chunk to a pipe or a socket is written without waiting
    /// (`RWF_NOWAIT`, [`nowait_suits`]): room `poll` saw can be taken by
    /// another writer of the same pipe first, and a blocking write would
    /// then hold the thread again. Where the host has no such write, and to
    /// terminals and files, a plain write.
    pub(crate) fn write_fd_steps(&self, fd: std::os::fd::RawFd, data: &[u8], short: bool)
        -> Result<usize, Option<i32>> {
        self.write_fd_steps_until(fd, data, short, &|| false)
    }

    /// [`Self::write_fd_steps`], which stops too, as for a signal, once
    /// `closed` says that another thread closed the handle.
    fn write_fd_steps_until(&self, fd: std::os::fd::RawFd, data: &[u8], short: bool, closed: &dyn Fn() -> bool)
        -> Result<usize, Option<i32>> {
        const WRITE_POLL_MS: i32 = 100;
        let mut done = 0;
        let mut nowait = nowait_suits(fd);
        while done < data.len() {
            let mut p = libc::pollfd { fd, events: libc::POLLOUT, revents: 0 };
            // SAFETY: `p` is one valid pollfd for the duration of the call.
            let n = unsafe { libc::poll(&mut p, 1, WRITE_POLL_MS) };
            let eintr = n < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted;
            if n == 0 || eintr {
                if done == 0 {
                    if closed() || self.stop_or_restart() { return Err(None); }
                } else if closed() || self.killed_or_ending() || (short && self.interrupted()) {
                    return Ok(done);
                }
                continue;
            }
            let chunk = &data[done..(done + libc::PIPE_BUF).min(data.len())];
            let r = if nowait { write_nowait(fd, chunk) } else { write_plain(fd, chunk) };
            if r > 0 {
                done += r as usize;
                continue;
            }
            let err = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
            if nowait && err == libc::EOPNOTSUPP {
                nowait = false;
                continue;
            }
            // EAGAIN: another writer took the room first; wait for more.
            if err == libc::EINTR || err == libc::EAGAIN { continue; }
            // Some bytes went before the reader went away: those count.
            return if done > 0 { Ok(done) } else { Err(Some(err)) };
        }
        Ok(done)
    }

    /// DosSleep (ordinal 229): `ERROR_TS_WAKEUP` when a signal, or the
    /// thread's own end, wakes it before its time.
    pub fn dos_sleep(&self, msec: u32) -> u32 {
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(msec as u64);
        while std::time::Instant::now() < deadline {
            if self.interrupted() { return ERROR_TS_WAKEUP; }
            if self.shutting_down() { return 0; }
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            thread::sleep(remaining.min(std::time::Duration::from_millis(100)));
        }
        0
    }

    /// DosExit (ordinal 234): `EXIT_THREAD` ends the calling thread (the
    /// vCPU loop ends it, `run_vcpu` decides whether the process ends with
    /// it); `EXIT_PROCESS` (and any other action) ends the process, after
    /// its exit list (the vCPU loop runs it). In an exit-list routine
    /// DosExit ends the routine.
    pub(crate) fn dos_exit(&self, vcpu_id: u32, action: u32, result: u32) -> super::ApiResult {
        if self.runs_exit_list(vcpu_id) {
            return super::ApiResult::ExitListNext;
        }
        if action == super::threads::EXIT_THREAD {
            return super::ApiResult::ExitThread(result);
        }
        super::ApiResult::ExitProcess(result)
    }

    /// End the process with `result` unless it is already ending (the first
    /// result code wins).
    pub fn request_process_exit(&self, result: u32) {
        super::signals::request_exit(&self.shared, result);
    }

    /// DosCreateThread (ordinal 311): a new thread runs `pfn(param)` on its
    /// own stack and vCPU (an idle vCPU of an ended thread if there is one);
    /// returning from `pfn` lands on `EXIT_TRAP_ADDR` and ends the thread.
    /// `CREATE_SUSPENDED` starts it suspended (`DosResumeThread` lets it
    /// run). A thread's stack is sparse (`STACK_SPARSE`, ADR-0114):
    /// committed as it grows, `XCPT_UNABLE_TO_GROW_STACK` near its bottom;
    /// `STACK_COMMITTED` commits it whole. Other flag bits are ignored.
    pub fn dos_create_thread(&self, vcpu_id: u32, ptid_ptr: u32, pfn: u32, param: u32, flags: u32, cb_stack: u32) -> u32 {
        self.create_thread(vcpu_id, GuestPtr::narrow(ptid_ptr), pfn, u64::from(param), flags, cb_stack)
    }

    /// [`dos_create_thread`](Self::dos_create_thread) with a parameter of
    /// 64 bits: a WE program's (in its thread's RDI, whole; ADR-0180
    /// addendum, robustness part 4), a 32-bit program's widened. The
    /// TID's place is the program's, wherever it has it.
    pub(crate) fn create_thread(&self, vcpu_id: u32, ptid: GuestPtr, pfn: u32, param: u64, flags: u32, cb_stack: u32) -> u32 {
        // Its outputs, checked before it takes or makes anything (ADR-0193 rule 6).
        if !ptid.is_null() && !self.output_ok_at(ptid, 4) { return ERROR_PROTECTION_VIOLATION; }
        use super::threads::ThreadMemory;
        // "The size is rounded up to the nearest page boundary."
        let Some(stack_size) = (if cb_stack == 0 { DEFAULT_THREAD_STACK } else { cb_stack }).checked_next_multiple_of(PAGE_SIZE) else {
            return ERROR_NOT_ENOUGH_MEMORY;
        };
        // A WE program's thread runs in long mode (ADR-0180 addendum).
        let we = self.is_we();
        // Return address + parameter, below the top of the stack; a WE
        // thread's: the 8-byte return address below a 16-byte aligned top.
        const INITIAL_FRAME: u32 = 12;
        // EFLAGS bit 1 is reserved and always set.
        const INITIAL_RFLAGS: u64 = 2;
        let (stack_base, tib_addr) = {
            let mut mem_mgr = self.shared.mem_mgr.lock_or_recover();
            let Some(stack_base) = mem_mgr.alloc(stack_size) else { return ERROR_NOT_ENOUGH_MEMORY };
            let Some(tib_addr) = mem_mgr.alloc(THREAD_TIB_SIZE) else {
                mem_mgr.free(stack_base);
                return ERROR_NOT_ENOUGH_MEMORY;
            };
            mem_mgr.keep_from_program(stack_base);
            mem_mgr.keep_from_program(tib_addr);
            // Its pages are the program's to change (a runtime arming its
            // own guard pages, code review 2026-12-12), not to free.
            mem_mgr.let_program_change(stack_base);
            (stack_base, tib_addr)
        };
        // The thread's page tables, thread-local page and TSS (paging.rs):
        // every thread runs paged at ring 3 (ADR-0113). The arena's blocks
        // are the process's thread limit (ADR-0115).
        // A WE thread's block lies in WE's slots (ADR-0180 addendum).
        let paging = if we { self.alloc_paging_block_we(tib_addr) } else { self.alloc_paging_block(tib_addr) };
        let Some(paging) = paging else {
            let mut mem_mgr = self.shared.mem_mgr.lock_or_recover();
            mem_mgr.free(stack_base);
            mem_mgr.free(tib_addr);
            return ERROR_MAX_THRDS_REACHED;
        };
        // The same order as at a thread's end (a sparse stack's region may
        // be set by then).
        let free_memory = || self.release_thread_memory(stack_base, tib_addr, paging);
        let Some(stack_top) = stack_base.checked_add(stack_size) else {
            free_memory();
            return ERROR_NOT_ENOUGH_MEMORY;
        };
        // The vCPU is made outside the thread table's lock (ADR-0193 rule 5).
        let (tid, vcpu) = match self.shared.threads.reserve_thread(|kvm_id| self.vm.create_vcpu(kvm_id)) {
            Ok(reserved) => reserved,
            Err(e) => {
                if let super::threads::ReserveError::NoVcpu(e) = &e {
                    log::warn!("  [VCPU {}] DosCreateThread: no vCPU: {}", vcpu_id, e);
                }
                free_memory();
                return ERROR_MAX_THRDS_REACHED;
            }
        };
        debug!("  [VCPU {}] Creating thread {} (ptid={:x?}, pfn=0x{:08X}, param=0x{:08X})", vcpu_id, tid, ptid, pfn, param);

        // TIB + TIB2 (the memory may have belonged to an ended thread).
        let tib2_addr = tib_addr + TIB2_FROM_TIB;
        let tib_ok = self.guest_write_bytes(tib_addr, &[0u8; THREAD_TIB_SIZE as usize]).is_some()
            && self.guest_write::<u32>(tib_addr.wrapping_add(TIB_EXCHAIN_OFFSET), XCPT_CHAIN_END).is_some()
            && self.guest_write::<u32>(tib_addr.wrapping_add(TIB_PSTACK_OFFSET), stack_base).is_some()
            && self.guest_write::<u32>(tib_addr.wrapping_add(TIB_PSTACKLIMIT_OFFSET), stack_top).is_some()
            && self.guest_write::<u32>(tib_addr.wrapping_add(TIB_PTIB2_OFFSET), tib2_addr).is_some()
            && self.guest_write::<u32>(tib_addr.wrapping_add(TIB_ORDINAL_OFFSET), tid).is_some()
            && self.guest_write::<u32>(tib_addr.wrapping_add(TIB_SELF_OFFSET), tib_addr).is_some()
            && self.guest_write::<u32>(tib_addr.wrapping_add(TIB_PIB_OFFSET), PIB_BASE).is_some()
            && self.guest_write::<u32>(tib2_addr.wrapping_add(TIB2_TID_OFFSET), tid).is_some();
        // A WE thread: RSP 8 below a 16-byte boundary at entry, as after a
        // call (the psABI), the exit trap its return address, the
        // parameter in RDI; its 64-bit TIB beside the 32-bit one.
        let sp_addr = if we { (stack_top & !0xF) - 8 } else { stack_top - INITIAL_FRAME };
        let stack_ok = if we {
            self.guest_write::<u64>(sp_addr, u64::from(EXIT_TRAP_ADDR)).is_some()
                && self.start_we_info_blocks(tib_addr)
        } else {
            self.guest_write::<u32>(sp_addr, EXIT_TRAP_ADDR).is_some()
                && self.guest_write::<u32>(sp_addr.wrapping_add(4), param as u32).is_some()
        };
        if !tib_ok || !stack_ok {
            self.shared.threads.table.lock_or_recover().put_vcpu(vcpu);
            free_memory();
            return ERROR_NOT_ENOUGH_MEMORY;
        }

        // A WE thread's FS: its thread-local variables (we_tls.rs).
        let fs_base = if we { self.start_thread_locals(tib_addr) } else { Some(0) };
        let Some(fs_base) = fs_base else {
            self.shared.threads.table.lock_or_recover().put_vcpu(vcpu);
            free_memory();
            return ERROR_NOT_ENOUGH_MEMORY;
        };
        let mut new_vcpu = vcpu;
        // A sparse stack (ADR-0114), unless asked for committed whole: it
        // grows through faults the processor delivers on the ring-0 stack.
        if flags & STACK_COMMITTED == 0 {
            self.sparse_thread_stack(stack_base, stack_size);
        }
        if we {
            self.setup_vcpu_segments_64bit(&mut *new_vcpu, fs_base, paging);
        } else {
            self.setup_vcpu_segments_32bit(&mut *new_vcpu, tib_addr as u64, paging);
        }
        // Fresh registers: a reused vCPU must not carry the old thread's.
        let new_regs = super::vm_backend::GuestRegs {
            rip: pfn as u64, rsp: sp_addr as u64, rax: if we { param } else { u64::from(param as u32) },
            rdi: if we { param } else { 0 },
            rflags: INITIAL_RFLAGS, ..Default::default()
        };
        if new_vcpu.set_regs(&new_regs).is_err() {
            // The vCPU goes back too: KVM does not give its id again.
            self.shared.threads.table.lock_or_recover().put_vcpu(new_vcpu);
            free_memory();
            return ERROR_MAX_THRDS_REACHED;
        }
        // A slot of the session's THREADS= limit (session_threads.rs).
        if self.shared.thread_slots.lock_or_recover().acquire_thread().is_err() {
            log::warn!("  [VCPU {}] DosCreateThread: THREADS= limit reached", vcpu_id);
            self.shared.threads.table.lock_or_recover().put_vcpu(new_vcpu);
            free_memory();
            return ERROR_MAX_THRDS_REACHED;
        }
        // The host thread, before the table records the thread: the host
        // may refuse one.
        let launch = match self.spawn_guest_thread(tid, tib_addr) {
            Ok(launch) => launch,
            Err(e) => {
                log::warn!("  [VCPU {}] DosCreateThread: the host refused a thread: {}", vcpu_id, e);
                self.shared.threads.table.lock_or_recover().put_vcpu(new_vcpu);
                self.shared.thread_slots.lock_or_recover().release_thread();
                free_memory();
                return ERROR_MAX_THRDS_REACHED;
            }
        };

        {
            let mut table = self.shared.threads.table.lock_or_recover();
            table.start(tid, ThreadMemory { stack: stack_base, tib: tib_addr, paging });
            // Under the table's lock, as every change of a priority is shown.
            let priority = self.shared.threads.priorities.lock_or_recover().thread_made(super::threads::tid_of_vcpu(vcpu_id), tid);
            self.write_out::<u32>(tib2_addr + TIB2_PRI_OFFSET, priority.word());
            if flags & CREATE_SUSPENDED != 0 {
                table.suspend(super::threads::tid_of_vcpu(vcpu_id), tid);
            }
        }
        if !ptid.is_null() && self.write_at::<u32>(ptid, tid).is_none() {
            // Checked above: the program took the memory away meanwhile.
            log::warn!("  [VCPU {vcpu_id}] DosCreateThread: thread {tid} runs, its number could not be written");
        }
        launch.run(new_vcpu);
        NO_ERROR
    }

    pub fn dos_query_h_type(&self, hfile: u32, ptype: u32, pattr: u32) -> u32 {
        // For the console (unredirected standard handles and duplicates of
        // them) report a character device with the console device attribute
        // word: bit 0 = stdin device, bit 1 = stdout device. Both bits are set
        // because the console (CON:) is simultaneously the input and output
        // device. Without these bits, QueryIsConsole(STDIN) returns false and
        // 4OS2 falls back to getchar() (DosRead), bypassing KbdCharIn. That
        // creates double backspace/echo processing: dos_read_stdin does it
        // once and egets does it again, producing garbled command-line input.
        let Some((htype, attr)) = self.handle_type(hfile) else { return ERROR_INVALID_HANDLE };
        // An answer that cannot be written fails the call (ADR-0193 rule 6).
        if ptype != 0 && self.guest_write::<u32>(ptype, htype).is_none() { return ERROR_INVALID_PARAMETER; }
        if pattr != 0 && self.guest_write::<u32>(pattr, attr).is_none() { return ERROR_INVALID_PARAMETER; }
        0
    }

    /// A handle's type and device attribute word (`DosQueryHType`, the
    /// 16-bit `DosQHandType`); `None` for a handle that is not open.
    pub fn handle_type(&self, hfile: u32) -> Option<(u32, u32)> {
        Some(match self.handle_target(hfile)? {
            HandleTarget::Console(_) => (HANDTYPE_DEVICE, CONSOLE_DEVICE_ATTR),
            // The NUL device is a host character device in the pipe table.
            HandleTarget::Pipe if self.is_nul_handle(hfile) => (HANDTYPE_DEVICE, NUL_DEVICE_ATTR),
            HandleTarget::Pipe => (HANDTYPE_PIPE, 0),
            HandleTarget::File => (HANDTYPE_FILE, 0),
        })
    }

    /// DosCreatePipe (ordinal 239): an anonymous pipe, a host pipe whose
    /// descriptors are close-on-exec — a child process gets an end only as
    /// an inheritable handle (`inherit.rs`), so a reader sees the end of
    /// data once every write handle is closed.
    pub fn dos_create_pipe(&self, phf_read_ptr: u32, phf_write_ptr: u32, _size: u32) -> u32 {
        use super::managers::{PipeHandle, PipeObject};
        if phf_read_ptr == 0 || phf_write_ptr == 0 {
            return ERROR_INVALID_PARAMETER;
        }
        let Ok((r, w)) = std::io::pipe() else { return ERROR_NOT_ENOUGH_MEMORY };
        let f_read = File::from(std::os::fd::OwnedFd::from(r));
        let f_write = File::from(std::os::fd::OwnedFd::from(w));
        let h_read = match self.add_pipe_handle(PipeHandle { obj: PipeObject::Host(Arc::new(f_read)), fh_state: OPEN_ACCESS_READONLY }) {
            Ok(h) => h,
            Err(e) => return e,
        };
        let h_write = match self.add_pipe_handle(PipeHandle { obj: PipeObject::Host(Arc::new(f_write)), fh_state: OPEN_ACCESS_WRITEONLY }) {
            Ok(h) => h,
            Err(e) => { self.close_pipe_handle(h_read); return e; }
        };
        if self.guest_write::<u32>(phf_read_ptr, h_read).is_none()
            || self.guest_write::<u32>(phf_write_ptr, h_write).is_none() {
            self.close_pipe_handle(h_read);
            self.close_pipe_handle(h_write);
            return ERROR_INVALID_PARAMETER;
        }
        NO_ERROR
    }

    pub fn dos_get_info_blocks(&self, vcpu: &dyn VcpuBackend, ptib: u32, ppib: u32) -> u32 {
        // Its outputs, checked before it takes or makes anything (ADR-0193 rule 6).
        if (ptib != 0 && !self.guest_output_ok(ptib, 4)) || (ppib != 0 && !self.guest_output_ok(ppib, 4)) { return ERROR_INVALID_PARAMETER; }
        // The thread's TIB itself, not the FS window FS shows it through
        // (ADR-0110).
        let tib = match super::guest_mem::thread_tib() {
            0 => vcpu.get_sregs().unwrap().fs.base as u32,
            tib => tib,
        };
        if ptib != 0 { self.write_out::<u32>(ptib, tib); }
        if ppib != 0 { self.write_out::<u32>(ppib, PIB_BASE); }
        0
    }

    /// DosFreeMem (ordinal 304).
    pub fn dos_free_mem(&self, pb: u32) -> u32 {
        // A block of the shared arena is let go; it is gone once no
        // process of the session holds it (`shared_arena.rs`).
        if super::shared_arena::in_arena(pb) && let Some(r) = self.arena_free(pb) {
            if r == NO_ERROR { self.clip_block_freed(pb); }
            return r;
        }
        // A block of a WE process's high-memory pool (ADR-0187).
        if (WE_POOL_BASE..WE_POOL_ALLOC_END).contains(&pb) && self.shared.we_pool.load(Ordering::Acquire) {
            // Checked and marked as being freed in one hold, as below.
            if !self.shared.pool_mgr.lock_or_recover().begin_program_free(pb) { return ERROR_INVALID_ADDRESS; }
            self.free_page_states(pb);
            let mut pool = self.shared.pool_mgr.lock_or_recover();
            let freed = pool.free_block(pb);
            pool.take_pending();
            return if freed.is_some() { NO_ERROR } else { ERROR_INVALID_ADDRESS };
        }
        // Not an allocation of the program's, nor one of Warpine's own blocks
        // in its memory (a TIB, a stack, an exception record: ADR-0193 rule
        // 3), which a later allocation would otherwise share.
        // Checked and marked as being freed in one hold (ADR-0193 rule 1):
        // two frees of one block raced past the check, and the second freed
        // what the address was given next (a thread's TIB; code review
        // 2026-12-12).
        if !self.shared.mem_mgr.lock_or_recover().begin_program_free(pb) { return ERROR_INVALID_ADDRESS; }
        // A getaddrinfo chain the program frees itself is no chain any more:
        // a later freeaddrinfo of the address must not free what Warpine
        // is given there next (code review 2026-12-10).
        self.shared.socket_mgr.lock_or_recover().addrinfo_chains.remove(&pb);
        // Its page states go first, while the block is still allocated: once
        // freed, another thread may be given the same address, and writing
        // these pages "not present" then would unmap its new block.
        self.free_page_states(pb);
        let freed = self.shared.mem_mgr.lock_or_recover().free_block(pb);
        let Some(size) = freed else { return ERROR_INVALID_ADDRESS };
        // A shared block's name is free again.
        self.shared.shmem_mgr.lock_or_recover().remove(pb);
        // So are suballocation pools in it that were never unset.
        self.shared.suballoc.lock_or_recover().forget_range(pb, size);
        NO_ERROR
    }

    // ── Semaphores (`ipc.rs` holds the model) ──

    /// The semaphore name at `psz` (none for a NULL pointer).
    fn sem_name(&self, psz: u32) -> Option<String> {
        (psz != 0).then(|| self.read_guest_string(psz))
    }

    /// Write a new semaphore's handle to `ph`, or return the error.
    ///
    /// A handle that cannot be written there is closed again, so that the
    /// failed call leaves no semaphore (or use of one) behind that nothing
    /// can name (code review 2026-12-08): the last use deletes it.
    fn store_sem_handle(&self, kind: SemKind, created: Result<u32, u32>, ph: u32) -> u32 {
        match created {
            Ok(h) => {
                if self.guest_write::<u32>(ph, h).is_some() { return NO_ERROR; }
                let rc = self.close_sem_handle(kind, h);
                if rc != NO_ERROR {
                    log::warn!("  semaphore {h:#x}, whose handle could not be written, stays open ({rc})");
                }
                ERROR_INVALID_PARAMETER
            }
            Err(e) => e,
        }
    }

    /// `DosClose*Sem` of `h`, shared or private.
    fn close_sem_handle(&self, kind: SemKind, h: u32) -> u32 {
        if let Some(sems) = self.shared_handle(h) { return sems.close(kind, h); }
        self.shared.sem_mgr.lock_or_recover().close(kind, h)
    }

    /// Wait on `cvar` / `guard` until `ready` or `msec` ms
    /// (`SEM_INDEFINITE_WAIT`: forever) pass; polls the process end. While
    /// it blocks the thread counts among the semaphore's waiters
    /// (`ERROR_SEM_BUSY` on close); `SemaphoreManager::wake_all` wakes it.
    pub(super) fn wait_sem<'a, T: Waiters>(&self, cvar: &std::sync::Condvar, mut guard: std::sync::MutexGuard<'a, T>,
                       msec: u32, mut ready: impl FnMut(&mut T) -> bool) -> Result<std::sync::MutexGuard<'a, T>, u32> {
        if ready(&mut guard) { return Ok(guard); }
        let deadline = sem_deadline(msec);
        *guard.waiters_mut() += 1;
        let result = loop {
            if self.interrupted() { break Err(ERROR_INTERRUPT); }
            if self.shutting_down() { break Err(ERROR_TIMEOUT); }
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() { break Err(ERROR_TIMEOUT); }
            guard = cvar.wait_timeout(guard, remaining.min(SEM_POLL))
                .unwrap_or_else(|e| e.into_inner()).0;
            if ready(&mut guard) { break Ok(()); }
        };
        let w = guard.waiters_mut();
        *w = w.saturating_sub(1);
        guard.left();
        result.map(|()| guard)
    }

    /// The session's shared semaphores, when a semaphore with these flags
    /// and name belongs there (`DC_SEM_SHARED` or named; `shared_sem.rs`).
    fn shared_sems_for(&self, attr: u32, named: bool) -> Option<&super::shared_sem::SharedSems> {
        (attr & DC_SEM_SHARED != 0 || named).then(|| self.shared.shared_sems.get().map(|s| &**s)).flatten()
    }

    /// Create a shared semaphore: the name checked (also against this
    /// process's muxwait names), the handle stored at `ph`.
    fn create_shared_sem(&self, sems: &super::shared_sem::SharedSems, kind: SemKind, name: Option<String>, attr: u32,
                         state: super::shared_sem::State, ph: u32) -> u32 {
        self.create_shared_with(kind, name, ph, |name| sems.create_sem(name, attr, state))
    }

    /// `create_shared_sem` with `create` making the semaphore.
    fn create_shared_with(&self, kind: SemKind, name: Option<String>, ph: u32,
                          create: impl FnOnce(Option<String>) -> Result<u32, u32>) -> u32 {
        let name = match name.map(|n| canonical_sem_name(&n)).transpose() {
            Ok(n) => n,
            Err(e) => return e,
        };
        if name.as_ref().is_some_and(|n| self.shared.sem_mgr.lock_or_recover().local_name_exists(n)) {
            return ERROR_DUPLICATE_NAME;
        }
        if !self.guest_output_ok(ph, 4) { return ERROR_INVALID_PARAMETER; }
        self.store_sem_handle(kind, create(name), ph)
    }

    /// A shared muxwait list takes shared semaphores only: a private one of
    /// this process is `ERROR_WRONG_TYPE` (unverified), any other handle
    /// without the shared bit `ERROR_INVALID_HANDLE`.
    fn private_record_error(&self, records: &[MuxWaitRecord]) -> Option<u32> {
        let sm = self.shared.sem_mgr.lock_or_recover();
        records.iter().find(|r| !super::shared_sem::is_shared(r.hsem))
            .map(|r| if sm.kind_of(r.hsem).is_some() { ERROR_WRONG_TYPE } else { ERROR_INVALID_HANDLE })
    }

    /// Wait for shared semaphore `h` until `attempt` succeeds or `msec` ms
    /// pass, as `wait_sem` does: the thread counts among the semaphore's
    /// waiters (`ERROR_SEM_BUSY`), sleeps on the session's generation word
    /// and looks at the process end every `SEM_POLL`.
    fn wait_shared_sem<R>(&self, sems: &super::shared_sem::SharedSems, h: u32, msec: u32,
                          mut attempt: impl FnMut() -> Result<Option<R>, u32>) -> Result<R, u32> {
        let deadline = sem_deadline(msec);
        let mut waiting = None;
        loop {
            let seen = sems.generation();
            if let Some(r) = attempt()? { return Ok(r); }
            if self.interrupted() { return Err(ERROR_INTERRUPT); }
            if self.shutting_down() { return Err(ERROR_TIMEOUT); }
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() { return Err(ERROR_TIMEOUT); }
            waiting.get_or_insert_with(|| sems.waiting(h));
            sems.wait_change(seen, remaining.min(SEM_POLL));
        }
    }

    /// What wakes the threads waiting for semaphore `h` to look at their
    /// stop conditions again (`pm_send.rs`): called with the window
    /// manager's lock held, so it takes only the semaphores' own.
    pub(super) fn sem_waker(&self, h: u32) -> impl Fn() + Send + Sync + 'static {
        let (event, mutex, signal) = {
            let sm = self.shared.sem_mgr.lock_or_recover();
            (sm.get_event(h), sm.get_mutex(h), sm.signal.clone())
        };
        let shared = self.shared.shared_sems.get().cloned();
        move || {
            if let Some(e) = &event { let _g = e.0.lock_or_recover(); e.1.notify_all(); }
            if let Some(m) = &mutex { let _g = m.0.lock_or_recover(); m.1.notify_all(); }
            signal.bump();
            if let Some(s) = &shared { s.wake_waiters(); }
        }
    }

    /// DosCreateEventSem (ordinal 324).
    pub fn dos_create_event_sem(&self, psz_name_ptr: u32, phev_ptr: u32, fl_attr: u32, f_state: u32) -> u32 {
        let name = self.sem_name(psz_name_ptr);
        if let Some(sems) = self.shared_sems_for(fl_attr, name.is_some()) {
            if fl_attr & !(DC_SEM_SHARED | DCE_POSTONE | DCE_AUTORESET) != 0 { return ERROR_INVALID_PARAMETER; }
            let state = super::shared_sem::State::event(f_state != 0);
            return self.create_shared_sem(sems, SemKind::Event, name, fl_attr, state, phev_ptr);
        }
        let created = self.shared.sem_mgr.lock_or_recover().create_event(name.as_deref(), fl_attr, f_state != 0);
        self.store_sem_handle(SemKind::Event, created, phev_ptr)
    }

    /// DosCloseEventSem (ordinal 326).
    pub fn dos_close_event_sem(&self, hev: u32) -> u32 {
        if let Some(sems) = self.shared_handle(hev) { return sems.close(SemKind::Event, hev); }
        self.shared.sem_mgr.lock_or_recover().close(SemKind::Event, hev)
    }

    /// DosResetEventSem (ordinal 327): the post count goes to `*pulPostCount`
    /// and back to 0.
    pub fn dos_reset_event_sem(&self, hev: u32, pul_post_count: u32) -> u32 {
        // The output checked before the reset: a failing call changes
        // nothing (ADR-0193 rule 6; an unwritable pointer lost the posts).
        if !self.guest_output_ok(pul_post_count, 4) { return ERROR_INVALID_PARAMETER; }
        if let Some(sems) = self.shared_handle(hev) {
            let (rc, count) = match sems.reset(hev) {
                Err(e) => return e,
                Ok(Ok(count)) => (NO_ERROR, count),
                Ok(Err(e)) => (e, 0),
            };
            if self.guest_write::<u32>(pul_post_count, count).is_none() { return ERROR_INVALID_PARAMETER; }
            return rc;
        }
        let Some(sem_arc) = self.shared.sem_mgr.lock_or_recover().get_event(hev) else { return ERROR_INVALID_HANDLE };
        let mut sem = sem_arc.0.lock_or_recover();
        let (rc, count) = match sem.reset() {
            Ok(count) => (NO_ERROR, count),
            Err(e) => (e, 0),
        };
        if self.guest_write::<u32>(pul_post_count, count).is_none() { return ERROR_INVALID_PARAMETER; }
        rc
    }

    /// DosPostEventSem (ordinal 328).
    pub fn dos_post_event_sem(&self, hev: u32) -> u32 {
        super::ipc::post_any(&self.shared, hev)
    }

    /// DosWaitEventSem (ordinal 329); what `DCE_POSTONE` and
    /// `DCE_AUTORESET` mean: `EventSemaphore::post`.
    pub fn dos_wait_event_sem(&self, hev: u32, msec: u32) -> u32 {
        if let Some(sems) = self.shared_handle(hev) {
            return self.wait_shared_event(sems, hev, msec);
        }
        // The semaphore's own lock is taken before the table's is let go
        // (the order DosCloseEventSem takes them in), so a close sees this
        // thread among the waiters and refuses with ERROR_SEM_BUSY instead
        // of leaving it on a deleted semaphore (ADR-0193 rule 1).
        let mgr = self.shared.sem_mgr.lock_or_recover();
        let Some(sem_arc) = mgr.get_event(hev) else { return ERROR_INVALID_HANDLE };
        let (lock, cvar) = &*sem_arc;
        let guard = lock.lock_or_recover();
        drop(mgr);
        let mut since = None;
        let look = |s: &mut super::ipc::EventSemaphore| match since {
            Some(epoch) => s.released(epoch),
            None => { since = Some(s.epoch); s.take() }
        };
        match self.wait_sem(cvar, guard, msec, look) {
            Ok(_) => NO_ERROR,
            Err(e) => e,
        }
    }

    /// `DosWaitEventSem` of a shared event: its waiters are counted in the
    /// segment while they wait, so that a post of any process knows them.
    fn wait_shared_event(&self, sems: &super::shared_sem::SharedSems, hev: u32, msec: u32) -> u32 {
        if msec == SEM_IMMEDIATE_RETURN {
            return match sems.try_event(hev) { Ok(true) => NO_ERROR, Ok(false) => ERROR_TIMEOUT, Err(e) => e };
        }
        let epoch = match sems.event_begin(hev) {
            Ok(Some(epoch)) => epoch,
            Ok(None) => return NO_ERROR,
            Err(e) => return e,
        };
        let waited = self.wait_shared_sem(sems, hev, msec, || sems.event_released(hev, epoch).map(|p| p.then_some(())));
        // A post since the last look released this thread too, unless it
        // ends and has no use for it.
        let gave_up = waited.is_err() && !self.killed_or_ending();
        if sems.event_left(hev, gave_up.then_some(epoch)) { return NO_ERROR; }
        waited.err().unwrap_or(NO_ERROR)
    }

    /// DosQueryEventSem (ordinal 330): the post count.
    pub fn dos_query_event_sem(&self, hev: u32, pul_post_count: u32) -> u32 {
        if let Some(sems) = self.shared_handle(hev) {
            let count = match sems.post_count(hev) { Ok(c) => c, Err(e) => return e };
            if pul_post_count == 0 { return ERROR_INVALID_PARAMETER; }
            return if self.guest_write::<u32>(pul_post_count, count).is_some() { NO_ERROR } else { ERROR_INVALID_PARAMETER };
        }
        let Some(sem_arc) = self.shared.sem_mgr.lock_or_recover().get_event(hev) else { return ERROR_INVALID_HANDLE };
        if pul_post_count == 0 { return ERROR_INVALID_PARAMETER; }
        let count = sem_arc.0.lock_or_recover().post_count;
        if self.guest_write::<u32>(pul_post_count, count).is_some() { NO_ERROR } else { ERROR_INVALID_PARAMETER }
    }

    /// DosCreateMutexSem (ordinal 331); created owned, it belongs to the caller.
    pub fn dos_create_mutex_sem(&self, vcpu_id: u32, psz_name_ptr: u32, phmtx_ptr: u32, fl_attr: u32, f_state: u32) -> u32 {
        let name = self.sem_name(psz_name_ptr);
        if let Some(sems) = self.shared_sems_for(fl_attr, name.is_some()) {
            if fl_attr & !DC_SEM_SHARED != 0 { return ERROR_INVALID_PARAMETER; }
            let owner = (f_state != 0).then(|| super::shared_sem::Owner {
                proc: sems.me(), tid: super::threads::tid_of_vcpu(vcpu_id),
            });
            let state = super::shared_sem::State::Mutex { owner, count: owner.is_some() as u32, died: None };
            return self.create_shared_sem(sems, SemKind::Mutex, name, fl_attr, state, phmtx_ptr);
        }
        let owner = (f_state != 0).then_some(vcpu_id);
        let created = self.shared.sem_mgr.lock_or_recover().create_mutex(name.as_deref(), fl_attr, owner);
        self.store_sem_handle(SemKind::Mutex, created, phmtx_ptr)
    }

    /// DosCloseMutexSem (ordinal 333).
    pub fn dos_close_mutex_sem(&self, hmtx: u32) -> u32 {
        if let Some(sems) = self.shared_handle(hmtx) { return sems.close(SemKind::Mutex, hmtx); }
        self.shared.sem_mgr.lock_or_recover().close(SemKind::Mutex, hmtx)
    }

    /// DosRequestMutexSem (ordinal 334): `ERROR_SEM_OWNER_DIED` (with the
    /// mutex) when its last owner ended without releasing it.
    pub fn dos_request_mutex_sem(&self, vcpu_id: u32, hmtx: u32, msec: u32) -> u32 {
        if let Some(sems) = self.shared_handle(hmtx) {
            let tid = super::threads::tid_of_vcpu(vcpu_id);
            return match self.wait_shared_sem(sems, hmtx, msec, || sems.try_mutex(hmtx, tid)) {
                Ok(true) => ERROR_SEM_OWNER_DIED,
                Ok(false) => NO_ERROR,
                Err(e) => e,
            };
        }
        // As DosWaitEventSem: the semaphore locked before the table is let
        // go, so a close sees the waiter (ADR-0193 rule 1).
        let mgr = self.shared.sem_mgr.lock_or_recover();
        let Some(sem_arc) = mgr.get_mutex(hmtx) else { return ERROR_INVALID_HANDLE };
        let (lock, cvar) = &*sem_arc;
        let guard = lock.lock_or_recover();
        drop(mgr);
        match self.wait_sem(cvar, guard, msec, |s| s.available_to(vcpu_id)) {
            Ok(mut sem) => match sem.acquire(vcpu_id) {
                Ok(true) => ERROR_SEM_OWNER_DIED,
                Ok(false) => NO_ERROR,
                Err(e) => e,
            },
            Err(e) => e,
        }
    }

    /// DosReleaseMutexSem (ordinal 335).
    pub fn dos_release_mutex_sem(&self, vcpu_id: u32, hmtx: u32) -> u32 {
        if let Some(sems) = self.shared_handle(hmtx) {
            return sems.release(hmtx, super::threads::tid_of_vcpu(vcpu_id));
        }
        self.shared.sem_mgr.lock_or_recover().release_mutex(hmtx, vcpu_id)
    }

    /// DosQueryMutexSem (ordinal 336): owner process and thread and the
    /// request count (all 0 when unowned). An owner that ended without
    /// releasing it: its process, thread and requests, and
    /// `ERROR_SEM_OWNER_DIED`.
    pub fn dos_query_mutex_sem(&self, hmtx: u32, ppid: u32, ptid: u32, pul_count: u32) -> u32 {
        if let Some(sems) = self.shared_handle(hmtx) {
            let (pid, tid, count, rc) = match sems.query_mutex(hmtx) { Ok(q) => q, Err(e) => return e };
            if ppid == 0 || ptid == 0 || pul_count == 0 { return ERROR_INVALID_PARAMETER; }
            let written = self.guest_write::<u32>(ppid, pid).is_some()
                && self.guest_write::<u32>(ptid, tid).is_some()
                && self.guest_write::<u32>(pul_count, count).is_some();
            return if written { rc } else { ERROR_INVALID_PARAMETER };
        }
        let Some(sem_arc) = self.shared.sem_mgr.lock_or_recover().get_mutex(hmtx) else { return ERROR_INVALID_HANDLE };
        if ppid == 0 || ptid == 0 || pul_count == 0 { return ERROR_INVALID_PARAMETER; }
        let own_pid = self.shared.process_id();
        let (pid, tid, count, rc) = {
            let sem = sem_arc.0.lock_or_recover();
            match (sem.died_tid, sem.owner_vcpu) {
                (Some(tid), _) => (own_pid, tid, sem.request_count, ERROR_SEM_OWNER_DIED),
                (None, Some(v)) => (own_pid, super::threads::tid_of_vcpu(v), sem.request_count, NO_ERROR),
                (None, None) => (0, 0, 0, NO_ERROR),
            }
        };
        let written = self.guest_write::<u32>(ppid, pid).is_some()
            && self.guest_write::<u32>(ptid, tid).is_some()
            && self.guest_write::<u32>(pul_count, count).is_some();
        if written { rc } else { ERROR_INVALID_PARAMETER }
    }

    /// Read `count` SEMRECORDs at `ptr`.
    fn read_sem_records(&self, ptr: u32, count: u32) -> Option<Vec<MuxWaitRecord>> {
        if count > 0 && !self.guest_pages_there(ptr, count.checked_mul(SEMRECORD_SIZE)? as usize) { return None; }
        (0..count).map(|i| {
            let at = ptr.checked_add(i.checked_mul(SEMRECORD_SIZE)?)?;
            Some(MuxWaitRecord {
                hsem: self.guest_read::<u32>(at)?,
                user: self.guest_read::<u32>(at.checked_add(4)?)?,
            })
        }).collect()
    }

    /// DosCreateMuxWaitSem (ordinal 337).
    pub fn dos_create_mux_wait_sem(&self, psz_name_ptr: u32, phmux_ptr: u32, count: u32, records_ptr: u32, fl_attr: u32) -> u32 {
        if count as usize > MAX_MUXWAIT_SEMS { return ERROR_TOO_MANY_SEMAPHORES; }
        let Some(records) = self.read_sem_records(records_ptr, count) else { return ERROR_INVALID_PARAMETER };
        let name = self.sem_name(psz_name_ptr);
        if let Some(sems) = self.shared_sems_for(fl_attr, name.is_some()) {
            if let Err(e) = check_mux_attr(fl_attr) { return e; }
            if let Some(e) = self.private_record_error(&records) { return e; }
            return self.create_shared_with(SemKind::MuxWait, name, phmux_ptr, |name| sems.create_mux(name, fl_attr, &records));
        }
        let created = self.shared.sem_mgr.lock_or_recover().create_mux(name.as_deref(), fl_attr, &records);
        self.store_sem_handle(SemKind::MuxWait, created, phmux_ptr)
    }

    /// DosOpenMuxWaitSem (ordinal 338): by name, else the handle at `phmux`.
    pub fn dos_open_mux_wait_sem(&self, psz_name_ptr: u32, phmux_ptr: u32) -> u32 {
        self.open_sem(SemKind::MuxWait, psz_name_ptr, phmux_ptr)
    }

    /// DosOpenEventSem / DosOpenMutexSem / DosOpenMuxWaitSem: open by the
    /// name at `psz_name` or else by the handle at `ph`; the handle goes to `ph`.
    pub fn open_sem(&self, kind: SemKind, psz_name: u32, ph: u32) -> u32 {
        let name = self.sem_name(psz_name);
        let Some(h) = self.guest_read::<u32>(ph) else { return ERROR_INVALID_PARAMETER };
        // A semaphore is opened by its name or by its handle, not by both.
        let opened = |r: Result<u32, u32>| match r {
            Ok(found) if name.is_some() && h != 0 => {
                // Also while a thread waits on it, which a close refuses.
                match self.shared_handle(found) {
                    Some(sems) => sems.one_use_less(kind, found),
                    None => self.shared.sem_mgr.lock_or_recover().one_use_less(kind, found),
                };
                ERROR_INVALID_PARAMETER
            }
            r => self.store_sem_handle(kind, r, ph),
        };
        debug!("  open {:?} semaphore name={:?} handle={}", kind, name, h);
        if let Some(sems) = self.shared.shared_sems.get() {
            let canonical = match name.as_deref().map(canonical_sem_name).transpose() {
                Ok(n) => n,
                Err(e) => return e,
            };
            if super::shared_sem::is_shared(h) || canonical.is_some() {
                return opened(sems.open(kind, canonical.as_deref(), h));
            }
        }
        let found = self.shared.sem_mgr.lock_or_recover().open(kind, name.as_deref(), h);
        opened(found)
    }

    /// The session's shared semaphores when `h` is one of their handles.
    fn shared_handle(&self, h: u32) -> Option<&super::shared_sem::SharedSems> {
        if !super::shared_sem::is_shared(h) { return None; }
        self.shared.shared_sems.get().map(|s| &**s)
    }

    /// DosCloseMuxWaitSem (ordinal 339).
    pub fn dos_close_mux_wait_sem(&self, hmux: u32) -> u32 {
        if let Some(sems) = self.shared_handle(hmux) { return sems.close(SemKind::MuxWait, hmux); }
        self.shared.sem_mgr.lock_or_recover().close(SemKind::MuxWait, hmux)
    }

    /// DosWaitMuxWaitSem (ordinal 340): wait for any or all of the list's
    /// semaphores; `*pulUser` gets the user value of the record that ended
    /// the wait; `ERROR_SEM_OWNER_DIED` when a mutex it took had lost its
    /// owner. Blocks on the manager's `SemSignal` (ipc.rs), woken by every
    /// post, release, ended owner, close and list change, and by
    /// `SemaphoreManager::wake_all`; the process end is looked at every
    /// `SEM_POLL` as in `wait_sem`.
    pub fn dos_wait_mux_wait_sem(&self, vcpu_id: u32, hmux: u32, msec: u32, pul_user_ptr: u32) -> u32 {
        // The output checked before the wait takes anything (ADR-0193 rule
        // 6): a wait that took a mutex or reset an event and then failed
        // left the program holding what it was not told of.
        if pul_user_ptr != 0 && !self.guest_output_ok(pul_user_ptr, 4) { return ERROR_INVALID_PARAMETER; }
        if let Some(sems) = self.shared_handle(hmux) {
            let tid = super::threads::tid_of_vcpu(vcpu_id);
            let mut events = super::ipc::MuxSeen::new();
            return match self.wait_shared_sem(sems, hmux, msec, || sems.try_mux(hmux, tid, &mut events)) {
                Ok((user, died)) => {
                    if pul_user_ptr != 0 { self.write_out::<u32>(pul_user_ptr, user); }
                    if died { ERROR_SEM_OWNER_DIED } else { NO_ERROR }
                }
                Err(e) => e,
            };
        }
        let deadline = sem_deadline(msec);
        let (mux, signal) = {
            let sm = self.shared.sem_mgr.lock_or_recover();
            (sm.get_mux(hmux), sm.signal.clone())
        };
        let Some(mux) = mux else { return ERROR_INVALID_HANDLE };
        let mut waiting = None;
        let mut events = super::ipc::MuxSeen::new();
        loop {
            // The generation first: a change after this look wakes the wait.
            let seen = signal.generation();
            let shared_seen = self.shared.shared_sems.get()
                .filter(|_| mux.lock_or_recover().records.iter().any(|r| super::shared_sem::is_shared(r.hsem)))
                .map(|s| (s.clone(), s.generation()));
            // A list with shared semaphores is taken out of the manager
            // first: the session's lock is waited for without `sem_mgr`
            // (ADR-0193 rule 5).
            let mixed = self.shared.sem_mgr.lock_or_recover().mixed_mux(hmux);
            let ready = match mixed {
                Ok(Some(list)) => list.try_take(vcpu_id, &mut events),
                Ok(None) => self.shared.sem_mgr.lock_or_recover().try_mux(hmux, vcpu_id, &mut events),
                Err(e) => Err(e),
            };
            match ready {
                Err(e) => return e,
                Ok(Some((user, died))) => {
                    if pul_user_ptr != 0 {
                        self.write_out::<u32>(pul_user_ptr, user);
                    }
                    return if died { ERROR_SEM_OWNER_DIED } else { NO_ERROR };
                }
                Ok(None) => {}
            }
            if self.interrupted() { return ERROR_INTERRUPT; }
            if self.shutting_down() { return ERROR_TIMEOUT; }
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() { return ERROR_TIMEOUT; }
            // Counted among the list's waiters while blocked (ERROR_SEM_BUSY).
            waiting.get_or_insert_with(|| MuxWaiting::new(mux.clone()));
            // A list with shared semaphores sleeps on the session's word
            // (local changes wake it too); others on the process's signal.
            match &shared_seen {
                Some((sems, seen)) => sems.wait_change(*seen, remaining.min(SEM_POLL)),
                None => signal.wait_change(seen, remaining.min(SEM_POLL)),
            }
        }
    }

    /// DosAddMuxWaitSem (ordinal 341).
    pub fn dos_add_mux_wait_sem(&self, hmux: u32, psem_record: u32) -> u32 {
        let Some(rec) = self.read_sem_records(psem_record, 1) else { return ERROR_INVALID_PARAMETER };
        if let Some(sems) = self.shared_handle(hmux) {
            // The list first: a wrong record of no list is no wrong type.
            if let Err(e) = sems.query_mux(hmux) { return e; }
            if let Some(e) = self.private_record_error(&rec) { return e; }
            return sems.add_mux_record(hmux, rec[0]);
        }
        self.shared.sem_mgr.lock_or_recover().add_mux_record(hmux, rec[0])
    }

    /// DosDeleteMuxWaitSem (ordinal 342).
    pub fn dos_delete_mux_wait_sem(&self, hmux: u32, hsem: u32) -> u32 {
        if let Some(sems) = self.shared_handle(hmux) { return sems.delete_mux_record(hmux, hsem); }
        self.shared.sem_mgr.lock_or_recover().delete_mux_record(hmux, hsem)
    }

    /// DosQueryMuxWaitSem (ordinal 343): `*pcSemRec` records fit at
    /// `pSemRec`; too few → `ERROR_PARAM_TOO_SMALL` with the number needed.
    /// `ERROR_SEM_OWNER_DIED`, with the records, when one of them is a
    /// mutex whose owner ended without releasing it.
    pub fn dos_query_mux_wait_sem(&self, hmux: u32, pc_sem_rec: u32, p_sem_rec: u32, pfl_attr: u32) -> u32 {
        let queried = match self.shared_handle(hmux) {
            Some(sems) => sems.query_mux(hmux),
            None => self.shared.sem_mgr.lock_or_recover().query_mux(hmux),
        };
        let (records, attr) = match queried {
            Ok(q) => q,
            Err(e) => return e,
        };
        let Some(room) = self.guest_read::<u32>(pc_sem_rec) else { return ERROR_INVALID_PARAMETER };
        let needed = records.len() as u32;
        if room < needed {
            if self.guest_write::<u32>(pc_sem_rec, needed).is_none() { return ERROR_INVALID_PARAMETER; }
            return ERROR_PARAM_TOO_SMALL;
        }
        for (i, rec) in (0u32..).zip(&records) {
            let written = p_sem_rec.checked_add(i * SEMRECORD_SIZE).is_some_and(|at| {
                self.guest_write::<u32>(at, rec.hsem).is_some()
                    && at.checked_add(4).and_then(|u| self.guest_write::<u32>(u, rec.user)).is_some()
            });
            if !written { return ERROR_INVALID_PARAMETER; }
        }
        if self.guest_write::<u32>(pc_sem_rec, needed).is_none()
            || self.guest_write::<u32>(pfl_attr, attr).is_none() {
            return ERROR_INVALID_PARAMETER;
        }
        if records.iter().any(|r| self.mutex_lost_its_owner(r.hsem)) { ERROR_SEM_OWNER_DIED } else { NO_ERROR }
    }

    /// Whether `h` is a mutex whose owner ended without releasing it.
    fn mutex_lost_its_owner(&self, h: u32) -> bool {
        if let Some(sems) = self.shared_handle(h) { return sems.mutex_lost_its_owner(h).unwrap_or(false); }
        let mutex = self.shared.sem_mgr.lock_or_recover().get_mutex(h);
        mutex.is_some_and(|m| m.0.lock_or_recover().died_tid.is_some())
    }

    /// DosCreateQueue: a queue of this process, read in the order `attr`
    /// asks (QUE_FIFO / QUE_LIFO / QUE_PRIORITY), its name recorded for
    /// the session's other processes, which open it and write to it
    /// through this process (ADR-0172, `queue_remote.rs`).
    pub fn dos_create_queue(&self, phq_ptr: u32, attr: u32, psz_name_ptr: u32) -> u32 {
        if !self.guest_output_ok(phq_ptr, 4) { return ERROR_INVALID_PARAMETER; }
        let name = self.read_guest_string(psz_name_ptr);
        let h = match self.shared.queue_mgr.lock_or_recover().create_named(&name, attr) {
            Ok(h) => h,
            Err(e) => return e,
        };
        let serial = self.shared.queue_mgr.lock_or_recover().get(h).map_or(0, |q| q.lock_or_recover().serial);
        if let Err(e) = self.register_queue(&name.to_ascii_uppercase(), serial) {
            self.shared.queue_mgr.lock_or_recover().close(h);
            return e;
        }
        self.write_out::<u32>(phq_ptr, h);
        NO_ERROR
    }

    /// DosOpenQueue: the queue of that name — this process's, or another
    /// process's of the session (ADR-0172) — and its owner's process id at
    /// `ppid`.
    pub fn dos_open_queue(&self, ppid_ptr: u32, phq_ptr: u32, psz_name_ptr: u32) -> u32 {
        // Its outputs, checked before anything is opened (ADR-0193 rule 6):
        // closing what was found instead closed the program's own queue,
        // which has one handle however often it is opened (ADR-0244).
        if !self.guest_output_ok(phq_ptr, 4) || (ppid_ptr != 0 && !self.guest_output_ok(ppid_ptr, 4)) {
            return ERROR_INVALID_PARAMETER;
        }
        let name = self.read_guest_string(psz_name_ptr);
        let found = self.shared.queue_mgr.lock_or_recover().find_by_name(&name);
        let (h, owner) = match found {
            Some(h) => (h, self.shared.process_id()),
            None => {
                let Some(remote) = self.find_remote_queue(&name) else { return ERROR_QUE_NAME_NOT_EXIST };
                let owner = remote.named.os2pid;
                (self.shared.queue_mgr.lock_or_recover().open_remote(remote), owner)
            }
        };
        self.write_out::<u32>(phq_ptr, h);
        if ppid_ptr != 0 { self.write_out::<u32>(ppid_ptr, owner); }
        NO_ERROR
    }

    pub fn dos_write_queue(&self, hq: u32, event: u32, len: u32, buf_ptr: u32, priority: u32) -> u32 {
        self.write_queue(hq, event, len, u64::from(buf_ptr), priority)
    }

    /// DosWriteQueue with the data's address at either width (a WE
    /// program's past 4 GB as it is, ADR-0213 stage 3b). The address is
    /// not read: the reader gets it back.
    pub(crate) fn write_queue(&self, hq: u32, event: u32, len: u32, buf_ptr: u64, priority: u32) -> u32 {
        // Another process's queue: its owner takes the element (ADR-0172).
        // An address past 4 GB names nothing two processes share.
        let remote = self.shared.queue_mgr.lock_or_recover().get_remote(hq);
        if let Some(q) = remote {
            let Ok(buf_ptr) = u32::try_from(buf_ptr) else { return ERROR_INVALID_PARAMETER };
            return super::queue_remote::write_remote(&q, event, len, buf_ptr, priority, &|| self.killed_or_ending());
        }
        let queue = self.shared.queue_mgr.lock_or_recover().get(hq);
        let Some(queue) = queue else { return ERROR_QUE_INVALID_HANDLE };
        let entry = QueueEntry { addr: buf_ptr, len, event, priority, id: 0, pid: self.shared.process_id() };
        super::ipc::add_to_queue(&self.shared, &queue, entry)
    }

    /// The queue DosReadQueue or DosPeekQueue may ask: this process's own.
    /// Not another's, no `wait` but the two there are, and a call that does
    /// not wait gives the semaphore new elements post, always the same
    /// one (Control Program Reference).
    pub(crate) fn queue_to_read(&self, hq: u32, wait: u32, hev: u32) -> Result<Arc<std::sync::Mutex<super::ipc::OS2Queue>>, u32> {
        use super::threads::{DCWW_NOWAIT, DCWW_WAIT};
        let queue = {
            let mgr = self.shared.queue_mgr.lock_or_recover();
            if mgr.get_remote(hq).is_some() { return Err(ERROR_QUE_PROC_NOT_OWNED); }
            mgr.get(hq).ok_or(ERROR_QUE_INVALID_HANDLE)?
        };
        match wait {
            DCWW_WAIT => {}
            DCWW_NOWAIT => {
                let given = queue.lock_or_recover().hev;
                let (kind, gone) = {
                    let sems = self.shared.sem_mgr.lock_or_recover();
                    (sems.kind_of(hev), given.filter(|&h| h != hev && sems.kind_of(h).is_none()))
                };
                // One that was closed can be given by nobody any more.
                if gone.is_some() {
                    let mut q = queue.lock_or_recover();
                    if q.hev == gone { q.hev = None; }
                }
                if kind != Some(super::ipc::SemKind::Event) || !queue.lock_or_recover().takes_semaphore(hev) {
                    return Err(ERROR_INVALID_PARAMETER);
                }
            }
            _ => return Err(ERROR_QUE_INVALID_WAIT),
        }
        Ok(queue)
    }

    /// Ask `queue`, whose handle is `hq`, until `look` has an answer: what
    /// it finds (`None`: nothing there), looked for once with DCWW_NOWAIT.
    /// `look` and the semaphore `hev` becoming the queue's are one step, so
    /// that no element comes between them unnoticed.
    pub(crate) fn ask_queue(&self, hq: u32, queue: &Arc<std::sync::Mutex<super::ipc::OS2Queue>>, wait: u32, hev: u32,
                            mut look: impl FnMut(&mut super::ipc::OS2Queue) -> Option<u32>) -> u32 {
        let waits = wait == super::dos_misc::DCWW_WAIT;
        let (cond, cond_lock) = {
            let q = queue.lock_or_recover();
            (Arc::clone(&q.cond), Arc::clone(&q.cond_lock))
        };
        loop {
            if self.stop_or_restart() { return ERROR_INTERRUPT; }
            // Closed while this thread waited (ADR-0193 rule 1): the handle
            // no longer names this queue.
            if !self.shared.queue_mgr.lock_or_recover().get(hq).is_some_and(|q| Arc::ptr_eq(&q, queue)) {
                return ERROR_QUE_INVALID_HANDLE;
            }
            {
                let mut q = queue.lock_or_recover();
                // Another thread's call may have given one meanwhile.
                if !waits && !q.takes_semaphore(hev) { return ERROR_INVALID_PARAMETER; }
                let answer = look(&mut q);
                // A refused call changes nothing (ADR-0193 rule 6).
                if !waits && answer.is_none_or(|rc| rc == NO_ERROR) { q.hev = Some(hev); }
                if let Some(rc) = answer { return rc; }
            }
            if !waits { return ERROR_QUE_EMPTY; }
            let guard = cond_lock.lock_or_recover();
            let _ = cond.wait_timeout(guard, std::time::Duration::from_millis(100));
        }
    }

    /// Write queue element `entry` out as DosReadQueue and DosPeekQueue
    /// return it: the writer's address and count, `REQUESTDATA` (the
    /// writer's process id, the event code) and the priority.
    /// Whether every write went (an output pointer the program cannot
    /// write fails the call: ADR-0193 rule 6).
    pub(crate) fn give_queue_element(&self, entry: &QueueEntry, preq: u32, pcb: u32, ppbuf: u32, pprio: u32) -> bool {
        u32::try_from(entry.addr).ok().and_then(|addr| self.guest_write::<u32>(ppbuf, addr)).is_some()
            && self.guest_write::<u32>(pcb, entry.len).is_some()
            && (preq == 0 || (self.guest_write::<u32>(preq, entry.pid).is_some()
                              && self.guest_write::<u32>(preq.wrapping_add(4), entry.event).is_some()))
            && (pprio == 0 || self.guest_write::<u8>(pprio, entry.priority as u8).is_some())
    }

    #[allow(clippy::too_many_arguments)]
    /// DosReadQueue: take the first element, or (`elem` not 0) the one
    /// whose element code DosPeekQueue gave; with DCWW_WAIT wait for one,
    /// with DCWW_NOWAIT return ERROR_QUE_EMPTY at once and have the next
    /// element post `hev`.
    pub fn dos_read_queue(&self, hq: u32, preq_ptr: u32, pcb_ptr: u32, ppbuf_ptr: u32, elem: u32, wait: u32, pprio_ptr: u32, hev: u32) -> u32 {
        self.read_queue(hq, elem, wait, hev, &|entry| self.give_queue_element(entry, preq_ptr, pcb_ptr, ppbuf_ptr, pprio_ptr))
    }

    /// DosReadQueue's work, the element written out by `give` at the
    /// caller's width (whether every write went).
    pub(crate) fn read_queue(&self, hq: u32, elem: u32, wait: u32, hev: u32, give: &dyn Fn(&QueueEntry) -> bool) -> u32 {
        let queue = match self.queue_to_read(hq, wait, hev) { Ok(q) => q, Err(rc) => return rc };
        self.ask_queue(hq, &queue, wait, hev, |q| {
            let at = match elem {
                0 => 0,
                code => match q.items.iter().position(|e| e.id == code) {
                    Some(p) => p,
                    None => return Some(ERROR_QUE_ELEMENT_NOT_EXIST),
                },
            };
            // Written out first: an element is not taken off for a program
            // that cannot receive it (ADR-0193 rule 6).
            if !give(q.items.get(at)?) { return Some(ERROR_INVALID_PARAMETER); }
            q.items.remove(at);
            Some(NO_ERROR)
        })
    }

    pub fn dos_close_queue(&self, hq: u32) -> u32 {
        // Its readers are woken: they find the handle gone (ADR-0193 rule 1).
        let woken = self.shared.queue_mgr.lock_or_recover().get(hq).map(|q| {
            let q = q.lock_or_recover();
            (Arc::clone(&q.cond), Arc::clone(&q.cond_lock))
        });
        let closed = self.shared.queue_mgr.lock_or_recover().close(hq);
        if let Some((cond, cond_lock)) = woken {
            let _held = cond_lock.lock_or_recover();
            cond.notify_all();
        }
        match closed {
            // This process's own queue leaves the session's table.
            Some(ClosedQueue::Own { name, serial }) => { self.unregister_queue(&name, serial); NO_ERROR }
            Some(ClosedQueue::Remote) => NO_ERROR,
            None => ERROR_QUE_INVALID_HANDLE,
        }
    }

    /// DosPurgeQueue: only the owner (`ERROR_QUE_PROC_NOT_OWNED` for
    /// another process's queue).
    pub fn dos_purge_queue(&self, hq: u32) -> u32 {
        let queue_mgr = self.shared.queue_mgr.lock_or_recover();
        if let Some(q_arc) = queue_mgr.get(hq) {
            let mut q = q_arc.lock_or_recover();
            q.items.clear();
            return NO_ERROR;
        }
        if queue_mgr.get_remote(hq).is_some() { ERROR_QUE_PROC_NOT_OWNED } else { ERROR_QUE_INVALID_HANDLE }
    }

    pub fn dos_query_queue(&self, hq: u32, pcb_ptr: u32) -> u32 {
        let remote = self.shared.queue_mgr.lock_or_recover().get_remote(hq);
        if let Some(q) = remote {
            return match super::queue_remote::query_remote(&q, &|| self.killed_or_ending()) {
                Ok(n) => if self.guest_write::<u32>(pcb_ptr, n).is_some() { NO_ERROR } else { ERROR_INVALID_PARAMETER },
                Err(rc) => rc,
            };
        }
        let queue_mgr = self.shared.queue_mgr.lock_or_recover();
        if let Some(q_arc) = queue_mgr.get(hq) {
            let q = q_arc.lock_or_recover();
            return if self.guest_write::<u32>(pcb_ptr, q.items.len() as u32).is_some() { NO_ERROR } else { ERROR_INVALID_PARAMETER };
        }
        ERROR_QUE_INVALID_HANDLE
    }

    /// DosGetResource: the resource of module `hmod` (0 = the executable).
    pub fn dos_get_resource(&self, hmod: u32, id_type: u32, id_name: u32, ppb: u32) -> u32 {
        self.resource_word(hmod, id_type, id_name, ppb, |(address, _)| address)
    }

    /// DosFreeResource: a resource stays with its module, so there is
    /// nothing to free. An address where none begins is refused.
    pub fn dos_free_resource(&self, pb: u32) -> u32 {
        if self.shared.resource_mgr.lock_or_recover().begins_at(pb) { NO_ERROR } else { ERROR_ACCESS_DENIED }
    }

    /// DosQueryResourceSize: of module `hmod` (0 = the executable).
    pub fn dos_query_resource_size(&self, hmod: u32, id_type: u32, id_name: u32, p_size: u32) -> u32 {
        self.resource_word(hmod, id_type, id_name, p_size, |(_, size)| size)
    }

    /// The address or the size of a resource to `*out`. Identifiers are
    /// 16 bits; a resource the module does not have is
    /// `ERROR_INVALID_HANDLE`, as a module that is not loaded.
    fn resource_word(&self, hmod: u32, id_type: u32, id_name: u32, out: u32, word: impl Fn((u32, u32)) -> u32) -> u32 {
        let (Ok(id_type), Ok(id_name)) = (u16::try_from(id_type), u16::try_from(id_name)) else { return ERROR_INVALID_PARAMETER };
        let Some(found) = self.shared.resource_mgr.lock_or_recover().find(hmod, id_type, id_name) else { return ERROR_INVALID_HANDLE };
        if self.guest_write::<u32>(out, word(found)).is_some() { NO_ERROR } else { ERROR_INVALID_PARAMETER }
    }

    /// DosWaitThread (ordinal 349): wait for thread `*ptid` (0 = the next
    /// thread to end) to end. A thread that has already ended is reported
    /// at once, once; `DCWW_NOWAIT` does not wait. Waiting for the current
    /// thread or for thread 1 fails with `ERROR_INVALID_THREADID`.
    pub fn dos_wait_thread(&self, vcpu_id: u32, ptid_ptr: u32, option: u32) -> u32 {
        use super::threads::{tid_of_vcpu, WaitOutcome, DCWW_NOWAIT, DCWW_WAIT};
        let Some(tid) = self.guest_read::<u32>(ptid_ptr) else { return ERROR_INVALID_PARAMETER };
        // Writable as well: the ended thread is taken by the wait, and its
        // id must reach the program (ADR-0193 rule 6).
        if !self.guest_output_ok(ptid_ptr, 4) { return ERROR_INVALID_PARAMETER; }
        if option != DCWW_WAIT && option != DCWW_NOWAIT { return ERROR_INVALID_PARAMETER; }
        let caller = tid_of_vcpu(vcpu_id);
        debug!("  [VCPU {}] DosWaitThread(tid={}, option={})", vcpu_id, tid, option);
        match self.shared.threads.wait_for(caller, tid, option == DCWW_NOWAIT,
                                           || self.shutting_down() || self.interrupted()) {
            Some(WaitOutcome::Ended(ended)) => {
                self.write_out::<u32>(ptid_ptr, ended);
                NO_ERROR
            }
            Some(WaitOutcome::Running) => ERROR_THREAD_NOT_TERMINATED,
            Some(WaitOutcome::Invalid) => ERROR_INVALID_THREADID,
            // A signal for thread 1, or this thread was killed.
            None if self.interrupted() => ERROR_INTERRUPT,
            // The process is ending; this thread will not run on.
            None => ERROR_INVALID_THREADID,
        }
    }

    pub fn dos_set_rel_max_fh(&self, p_req_count: u32, p_cur_max_fh: u32) -> u32 {
        // A count that cannot be read fails the call: it is not a count
        // of 0 (round nineteen; one refusal rule).
        let Some(req_count) = self.guest_read::<i32>(p_req_count) else { return ERROR_INVALID_PARAMETER };
        debug!("DosSetRelMaxFH(reqCount={}, pCurMaxFH=0x{:08X})", req_count, p_cur_max_fh);
        // Checked before the limit changes (ADR-0193 rule 6).
        if p_cur_max_fh != 0 && !self.guest_output_ok(p_cur_max_fh, 4) { return ERROR_INVALID_PARAMETER; }
        let cur_max = self.shared.drive_mgr.lock_or_recover().add_max_file_handles(req_count);
        if p_cur_max_fh != 0 {
            self.write_out::<u32>(p_cur_max_fh, cur_max);
        }
        NO_ERROR
    }

    /// DosDupHandle (ordinal 260): duplicate `old_hf` into the handle at
    /// `*p_new_hf` — closing what that handle was — or, when it is
    /// `NEW_HANDLE_REQUEST` (0xFFFFFFFF), into a new handle written back.
    /// A number that is neither a standard handle's nor an open handle's is
    /// `ERROR_INVALID_TARGET_HANDLE`.
    /// Works for files, pipes and the console alike, so a shell can redirect
    /// standard output to a file (`DosDupHandle(hFile, &1)`) and back to a
    /// saved duplicate of the console.
    pub fn dos_dup_handle(&self, old_hf: u32, p_new_hf: u32) -> u32 {
        debug!("DosDupHandle(old={}, pNew=0x{:08X})", old_hf, p_new_hf);
        // Written back before a handle is made (ADR-0193 rule 6): a new
        // handle the program cannot be told of would stay open for good.
        if !self.guest_output_ok(p_new_hf, 4) { return ERROR_INVALID_PARAMETER; }
        let Some(new_hf_val) = self.guest_read::<u32>(p_new_hf) else { return ERROR_INVALID_PARAMETER };
        let requested = (new_hf_val != NEW_HANDLE_REQUEST).then_some(new_hf_val);
        let Some(target) = self.handle_target(old_hf) else { return ERROR_INVALID_HANDLE };
        if requested == Some(old_hf) {
            return NO_ERROR;
        }
        // The handle asked for is closed by this: a protected one is not,
        // without its lock.
        if let Some(n) = requested && self.plain(n, || NO_ERROR) != NO_ERROR { return ERROR_ACCESS_DENIED; }
        let new_h = match target {
            HandleTarget::Pipe => {
                // The duplicate shares the pipe end and copies the handle
                // state ("ties all handle-specific information", CP
                // Reference); the end closes with its last handle.
                let Some(dup) = self.shared.handle_mgr.lock_or_recover().entry(old_hf).cloned() else {
                    return ERROR_INVALID_HANDLE;
                };
                match requested {
                    Some(n) if !self.shared.drive_mgr.lock_or_recover().may_dup_into(n) => return ERROR_INVALID_TARGET_HANDLE,
                    Some(n) => {
                        self.put_pipe_handle_at(n, dup);
                        n
                    }
                    None => match self.add_pipe_handle(dup) { Ok(h) => h, Err(e) => return e },
                }
            }
            HandleTarget::File | HandleTarget::Console(_) => {
                // Both tables' locks through the change, as in
                // `put_pipe_handle_at`: a pipe made by another thread could
                // get the number in between (review of round forty-eight).
                let mut hm = self.shared.handle_mgr.lock_or_recover();
                let mut dm = self.shared.drive_mgr.lock_or_recover();
                if target == HandleTarget::File && !dm.is_file(old_hf) { return ERROR_INVALID_HANDLE; }
                if let Some(n) = requested {
                    if !dm.may_dup_into(n) { return ERROR_INVALID_TARGET_HANDLE; }
                    if hm.close(n) { dm.release_pipe_handle(n); }
                }
                let made = match target {
                    HandleTarget::Console(stream) => dm.dup_console(stream, requested),
                    _ => dm.dup_file(old_hf, requested),
                };
                match made { Ok(h) => h, Err(e) => return e.0 }
            }
        };
        if requested.is_none() {
            self.write_out::<u32>(p_new_hf, new_h);
        }
        NO_ERROR
    }

    /// DosFlatToSel (ordinal 425): convert 32-bit flat address to 16:16 tiled selector:offset.
    ///
    /// Returns a packed 16:16 pointer: high 16 bits = the tile's LDT
    /// selector, `((flat >> 16) << 3) | 7` (OS/2's tiling, ADR-0134), low
    /// 16 bits = offset.
    pub fn dos_flat_to_sel(&self, flat_addr: u32) -> u32 {
        let offset = flat_addr & 0xFFFF;
        let selector = u32::from(ldt_selector(flat_addr));
        debug!("DosFlatToSel(0x{:08X}) -> sel=0x{:04X} off=0x{:04X}", flat_addr, selector, offset);
        (selector << 16) | offset
    }

    /// DosSelToFlat (ordinal 426): convert 16:16 tiled selector:offset to 32-bit flat address.
    ///
    /// The input is a packed 16:16 pointer: high 16 bits = selector, low 16 bits = offset.
    pub fn dos_sel_to_flat(&self, sel_off: u32) -> u32 {
        let selector = (sel_off >> 16) as u16;
        let offset = sel_off & 0xFFFF;
        let gdt_index = (selector / 8) as u32;
        let flat = if let Some(flat) = ldt_flat(selector, offset as u16) {
            // An LDT tile (ADR-0134).
            flat
        } else if (TILED_CODE_START_INDEX..TILED_CODE_START_INDEX + NUM_CODE_TILES).contains(&gdt_index) {
            // A GDT code tile → tile_index = gdt_index - TILED_CODE_START_INDEX
            (gdt_index - TILED_CODE_START_INDEX) * TILE_SIZE + offset
        } else {
            // Not a tile selector (e.g., null or standard descriptor) — return offset as-is
            offset
        };
        debug!("DosSelToFlat(sel=0x{:04X} off=0x{:04X}) -> 0x{:08X}", selector, offset, flat);
        flat
    }

    /// The locale and the code page the `COUNTRYCODE` at `pcc` asks an NLS
    /// call for: the user's for no structure or a country of 0, the
    /// process's for a code page of 0 (Control Program Reference). A
    /// country without formats and a code page Warpine does not have are
    /// errors; the two need not go together, as a region and a language do
    /// not (ADR-0233).
    pub(crate) fn nls_request(&self, pcc: u32) -> Result<(super::locale::Os2Locale, u32), u32> {
        let (country, codepage) = if pcc == 0 { (0, 0) } else {
            let word = |at: u32| pcc.checked_add(at).and_then(|p| self.guest_read::<u32>(p)).ok_or(ERROR_INVALID_PARAMETER);
            (word(0)?, word(4)?)
        };
        let locale = self.shared.locale().in_country(country).ok_or(ERROR_NLS_NO_CTRY_CODE)?;
        match codepage {
            0 => Ok((locale, self.shared.active_codepage.load(Ordering::Relaxed))),
            // UTF-8 whether or not the program may have it as its own.
            cp if super::stubs::is_pm_codepage(cp) || cp == super::codepage::CP_UTF8 => Ok((locale, cp)),
            _ => Err(ERROR_CODE_PAGE_NOT_FOUND),
        }
    }

    /// `call`, whose answer fills at most the first `most` bytes of the
    /// caller's `cb` at `p`, with the rest of them zeroed once it succeeded
    /// ("the memory that is unaltered by the available data is zeroed
    /// out"). An area it cannot write whole is refused first.
    pub(crate) fn zeroed_after(&self, p: GuestPtr, cb: u32, most: u32, call: impl FnOnce() -> u32) -> u32 {
        if cb <= most { return call(); }
        if !self.output_ok_at(p, cb as usize) { return ERROR_INVALID_PARAMETER; }
        let rc = call();
        const PIECE: u32 = 1 << 16;
        let mut at = most;
        while rc == NO_ERROR && at < cb {
            let n = (cb - at).min(PIECE);
            if p.checked_add(u64::from(at)).and_then(|p| self.write_bytes_at(p, &vec![0; n as usize])).is_none() { return ERROR_INVALID_PARAMETER; }
            at += n;
        }
        rc
    }

    /// DosQueryDBCSEnv (NLS ordinal 6): the DBCS environmental vector.
    ///
    /// The vector is a series of `(first, last)` byte pairs representing the
    /// lead-byte ranges of the codepage (`nls_request`), terminated by
    /// `(0x00, 0x00)`; for SBCS codepages only the terminator.
    ///
    /// A buffer that is too small gets "as much information as possible ...
    /// in the order in which the data would appear" (CP Reference); the call
    /// then returns `ERROR_NLS_TABLE_TRUNCATED` — Warpine's choice: the
    /// reference lists the code but does not say when it is returned.
    pub fn dos_query_dbcs_env(&self, cb: u32, pcc: u32, pbuf: u32) -> u32 {
        if pbuf == 0 {
            return ERROR_INVALID_PARAMETER;
        }
        match self.nls_request(pcc) { Ok((_, cp)) => self.dbcs_env_for(cb, cp, pbuf), Err(rc) => rc }
    }

    /// The DBCS environmental vector of `codepage` into the caller's
    /// `cb`-byte buffer (DosQueryDBCSEnv, the 16-bit DosGetDBCSEv).
    pub fn dbcs_env_for(&self, cb: u32, codepage: u32, pbuf: u32) -> u32 {
        use crate::loader::locale::dbcs_lead_ranges;
        let mut vec: Vec<u8> = dbcs_lead_ranges(codepage)
            .iter()
            .flat_map(|&(first, last)| [first, last])
            .collect();
        vec.extend_from_slice(&[0, 0]);
        self.write_nls_table(cb, pbuf, &vec)
    }

    /// DosQueryCollate (NLS ordinal 8): the collating sequence table of the
    /// codepage (`nls_request`) — one sort weight for each byte 0x00..0xFF,
    /// 256 bytes ("A length value of 256 bytes is sufficient"). `*pcch` gets
    /// the number of bytes returned. The weights are Warpine's own
    /// (`codepage::collate_table`); an area past them is zeroed, a short one handled as in
    /// [`dos_query_dbcs_env`](Self::dos_query_dbcs_env).
    pub fn dos_query_collate(&self, cb: u32, pcc: u32, pch: u32, pcch: u32) -> u32 {
        if pch == 0 || (pcch != 0 && !self.guest_output_ok(pcch, 4)) { return ERROR_INVALID_PARAMETER; }
        const WEIGHTS: u32 = 256;
        self.zeroed_after(GuestPtr::narrow(pch), cb, WEIGHTS, || {
            let table = match self.nls_request(pcc) { Ok((_, cp)) => super::codepage::collate_table(cp), Err(rc) => return rc };
            let rc = self.write_nls_table(cb, pch, &table);
            if rc != ERROR_INVALID_PARAMETER && pcch != 0 { self.write_out::<u32>(pcch, cb.min(WEIGHTS)); }
            rc
        })
    }

    /// Write `data` into a caller's `cb`-byte NLS buffer: all of it, or as
    /// much as fits and `ERROR_NLS_TABLE_TRUNCATED`. A null or unwritable
    /// buffer fails with `ERROR_INVALID_PARAMETER` (not in the reference's
    /// list of codes: Warpine's choice).
    fn write_nls_table(&self, cb: u32, pbuf: u32, data: &[u8]) -> u32 {
        let n = (cb as usize).min(data.len());
        if self.guest_write_bytes(pbuf, &data[..n]).is_none() {
            return ERROR_INVALID_PARAMETER;
        }
        if n < data.len() { ERROR_NLS_TABLE_TRUNCATED } else { NO_ERROR }
    }

    pub fn dos_query_file_mode_16(&self, p_filename: u32, p_attr: u32) -> u32 {
        let filename = self.read_guest_string(p_filename);
        debug!("DosQFileMode('{}', pAttr=0x{:08X})", filename, p_attr);
        let dm = self.shared.drive_mgr.lock_or_recover();
        match dm.query_path_info(&filename, 1) {
            Ok(status) => {
                let mut attr: u16 = 0;
                if status.attributes.contains(FileAttribute::DIRECTORY) { attr |= 0x10; }
                if status.attributes.contains(FileAttribute::READONLY) { attr |= 0x01; }
                if p_attr != 0 && self.guest_write::<u16>(p_attr, attr).is_none() {
                    return ERROR_INVALID_PARAMETER;
                }
                0
            }
            Err(_) => ERROR_FILE_NOT_FOUND,
        }
    }
}

/// What was typed at a terminal, its line ends (LF from the host) as
/// OS/2's console gives them, CR LF.
fn typed_lines(data: &[u8]) -> Vec<u8> {
    data.iter().flat_map(|&b| if b == b'\n' { vec![b'\r', b'\n'] } else { vec![b] }).collect()
}

#[cfg(test)]
mod tests {
    use super::super::Loader;
    use super::super::mutex_ext::MutexExt;
    use super::super::constants::*;
    use super::super::managers::PIPE_HANDLE_BASE;
    use std::sync::atomic::Ordering;

    /// A guest pointer near the top of the address space (code review of
    /// 2026-12-06): the fields' addresses wrap, as in a release build,
    /// where an unchecked `offset + 2 * i` panicked in a debug build.
    #[test]
    fn a_pointer_at_the_top_of_memory_wraps_instead_of_panicking() {
        let l = Loader::new_mock();
        let status = super::super::vfs::FileStatus::default();
        for at in [u32::MAX, u32::MAX - 1, u32::MAX - 11] {
            l.write_filestatus3_from_vfs(&status, at);
            l.write_filestatus3l_from_vfs(&status, at);
        }
    }

    /// DosQueryCurrentDir gives the directory as OS/2 writes it, with
    /// backslashes, and refuses a drive that is not mounted.
    #[test]
    fn query_current_dir_uses_backslashes_and_checks_the_drive() {
        let loader = Loader::new_mock();
        let drive = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(drive.path().join("SUB/DEEP")).unwrap();
        {
            let mut dm = loader.shared.drive_mgr.lock_or_recover();
            dm.mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(drive.path().to_path_buf()).unwrap()));
            dm.set_current_disk(3).unwrap();
            dm.set_current_dir(r"C:\SUB\DEEP").unwrap();
        }
        let (pcb, buf) = (0x3000u32, 0x3100u32);
        let query = |disk: u32| {
            loader.guest_write::<u32>(pcb, 64).unwrap();
            loader.dos_query_current_dir(disk, buf, pcb)
        };
        assert_eq!(query(0), NO_ERROR);
        assert_eq!(loader.read_guest_string(buf), r"SUB\DEEP");
        assert_eq!(query(3), NO_ERROR, "C: by number");
        assert_eq!(query(4), ERROR_INVALID_DRIVE, "D: is not mounted");
        assert_eq!(query(27), ERROR_INVALID_DRIVE);
        assert_eq!(query(300), ERROR_INVALID_DRIVE, "no wrap-around to a drive");
    }

    // ── DosFlatToSel / DosSelToFlat ──────────────────────────────────────────

    #[test]
    fn test_dos_flat_to_sel_tile_zero() {
        let loader = Loader::new_mock();
        // Flat 0x00001234 → tile 0 → the LDT selector 0x0007 (ADR-0134), offset 0x1234
        let result = loader.dos_flat_to_sel(0x00001234);
        let selector = (result >> 16) as u16;
        let offset   = (result & 0xFFFF) as u16;
        assert_eq!(selector, 0x0007, "tile 0 selector mismatch");
        assert_eq!(offset, 0x1234);
    }

    #[test]
    fn test_dos_flat_to_sel_tile_one() {
        let loader = Loader::new_mock();
        // Flat 0x00015678 → tile 1 → OS/2's (1 << 3) | 7 = 0x000F, offset 0x5678
        let result = loader.dos_flat_to_sel(0x00015678);
        let selector = (result >> 16) as u16;
        let offset   = (result & 0xFFFF) as u16;
        assert_eq!(selector, 0x000F);
        assert_eq!(offset, 0x5678);
    }

    #[test]
    fn test_dos_sel_to_flat_roundtrip() {
        let loader = Loader::new_mock();
        // Round-trip: flat → 16:16 → flat must recover the original address.
        for &flat in &[0x00001000u32, 0x00010000, 0x00051372, 0x0000FFFF, 0x00100000] {
            let packed = loader.dos_flat_to_sel(flat);
            let recovered = loader.dos_sel_to_flat(packed);
            assert_eq!(recovered, flat, "round-trip failed for 0x{:08X}", flat);
        }
    }

    #[test]
    fn test_dos_sel_to_flat_non_tile_selector() {
        let loader = Loader::new_mock();
        // Selector 0x00 (null) or 0x10 (standard data) with offset 0x1234
        // → no tile → return offset only
        let packed = (0x0010u32 << 16) | 0x1234u32;
        let flat = loader.dos_sel_to_flat(packed);
        assert_eq!(flat, 0x1234);
    }

    #[test]
    fn test_dos_sel_to_flat_code_tile_selector() {
        let loader = Loader::new_mock();
        // Code tile for tile_index=1 → flat address 0x10000 + offset
        let code_tile_sel = (TILED_CODE_START_INDEX + 1) * 8; // GDT[7]
        let packed = (code_tile_sel << 16) | 0x5678;
        let flat = loader.dos_sel_to_flat(packed);
        assert_eq!(flat, 0x15678, "code tile selector should map to flat 0x15678");
    }

    // ── DosAllocMem / DosFreeMem ─────────────────────────────────────────────

    #[test]
    fn test_dos_alloc_and_free_mem() {
        let loader = Loader::new_mock();
        let ppb = 0x2000u32;
        assert_eq!(loader.dos_alloc_mem(ppb, 4096, PAG_COMMIT | PAG_READ | PAG_WRITE), 0);
        let addr = loader.guest_read::<u32>(ppb).unwrap();
        assert_ne!(addr, 0);
        assert_eq!(loader.dos_free_mem(addr), 0);
    }

    #[test]
    fn test_dos_free_mem_invalid_address() {
        let loader = Loader::new_mock();
        assert_eq!(loader.dos_free_mem(0xDEAD), 487); // ERROR_INVALID_ADDRESS
    }

    /// ADR-0193 rule 6: a call that cannot write its output fails, and one
    /// that would change something (DosOpen) checks first, so no handle is
    /// left open that the program was never told of.
    #[test]
    fn unwritable_outputs_fail_the_call() {
        let loader = Loader::new_mock();
        let unwritable = 0xFFFF_FFF0;
        loader.guest_write_bytes(0x3000, b"C:\\K5OUT.TXT\0").unwrap();
        let open_before = loader.shared.drive_mgr.lock_or_recover().open_handle_count();
        assert_eq!(loader.dos_open(0x3000, unwritable, 0x2004, 0x12, 0x42), ERROR_INVALID_PARAMETER);
        assert_eq!(loader.shared.drive_mgr.lock_or_recover().open_handle_count(), open_before, "nothing opened");
        assert_eq!(loader.dos_query_current_disk(unwritable, 0), ERROR_INVALID_PARAMETER);
        assert_eq!(loader.dos_query_current_disk(0x2000, 0x2004), NO_ERROR);
    }

    /// ADR-0193 rule 3: a block Warpine allocated for itself in the
    /// program's memory (a TIB, a stack, an exception record) is not the
    /// program's to free; once Warpine frees it, its address is an
    /// ordinary allocation again.
    #[test]
    fn dos_free_mem_refuses_warpines_own_blocks() {
        let loader = Loader::new_mock();
        let own = loader.alloc_for_warpine(4096).expect("a block");
        assert_eq!(loader.dos_free_mem(own), ERROR_INVALID_ADDRESS);
        assert!(loader.shared.mem_mgr.lock_or_recover().block_size(own).is_some(), "still allocated");
        assert!(loader.shared.mem_mgr.lock_or_recover().free(own), "Warpine frees it itself");
        let ppb = 0x2000u32;
        assert_eq!(loader.dos_alloc_mem(ppb, 4096, PAG_COMMIT | PAG_READ | PAG_WRITE), 0);
        let again = loader.guest_read::<u32>(ppb).unwrap();
        assert_eq!(loader.dos_free_mem(again), NO_ERROR, "the program's own block is freed");
    }

    /// A thread's TIB and stack are Warpine's (ADR-0193 rule 3).
    #[test]
    fn a_threads_tib_and_stack_are_kept_from_dos_free_mem() {
        let mut mm = crate::loader::managers::MemoryManager::<u32>::new(0x10_0000, 0x20_0000);
        let tib = mm.alloc(4096).unwrap();
        mm.keep_from_program(tib);
        assert!(mm.is_warpine_owned(tib));
        mm.keep_from_program(0x1234);
        assert!(!mm.is_warpine_owned(0x1234), "only an allocated block is marked");
        assert!(mm.free(tib));
        assert!(!mm.is_warpine_owned(tib), "the mark goes with the block");
    }

    /// A wait for a locked range keeps to its file (ADR-0193 rule 1): with
    /// the handle closed meanwhile it ends, and locks no file that was
    /// opened since.
    #[test]
    fn a_wait_for_a_range_keeps_to_its_file() {
        use super::super::vfs::{FileAttribute, OpenFlags, OpenMode, SharingMode};
        let dir = tempfile::tempdir().unwrap();
        for name in ["A.TXT", "B.TXT"] { std::fs::write(dir.path().join(name), b"0123456789").unwrap(); }
        let loader = || {
            let l = Loader::new_mock();
            l.shared.drive_mgr.lock_or_recover().mount(2, Box::new(crate::loader::vfs_hostdir::HostDirBackend::new(dir.path().into()).unwrap()));
            for (i, v) in [0u32, 4].into_iter().enumerate() { l.guest_write::<u32>(0x3000 + 4 * i as u32, v).unwrap(); }
            l
        };
        let open = |l: &Loader, name: &str| l.shared.drive_mgr.lock_or_recover()
            .open_file(name, OpenMode::ReadWrite, SharingMode::DenyNone, OpenFlags::from_raw(0x01), FileAttribute::NORMAL).unwrap().0;
        let (holder, waiter) = (loader(), loader());
        let (held, h) = (open(&holder, "C:\\A.TXT"), open(&waiter, "C:\\A.TXT"));
        assert_eq!(holder.dos_set_file_locks(held, 0, 0x3000, 0, 0), NO_ERROR);
        std::thread::scope(|s| {
            let waits = s.spawn(|| waiter.dos_set_file_locks(h, 0, 0x3000, 20_000, 0));
            while !waiter.shared.drive_mgr.lock_or_recover().waits_for_a_lock(h) { std::thread::yield_now(); }
            assert_eq!(waiter.dos_close(h), NO_ERROR);
            let other = open(&waiter, "C:\\B.TXT");
            assert_eq!(waits.join().unwrap(), ERROR_INVALID_HANDLE);
            assert_eq!(waiter.dos_set_file_locks(other, 0x3000, 0, 0, 0), ERROR_LOCK_VIOLATION, "the other file is not locked");
        });
    }

    /// Code review 2026-12-12: two frees of one block raced past the check;
    /// a free in progress keeps a second one out, and blocks made for
    /// Warpine are marked as they are made, wherever they lie.
    #[test]
    fn a_block_being_freed_is_not_freed_twice() {
        let mut mm = crate::loader::managers::MemoryManager::<u32>::new(0x10_0000, 0x20_0000);
        let b = mm.alloc(4096).unwrap();
        assert!(mm.begin_program_free(b));
        assert!(!mm.begin_program_free(b), "a second free of the block");
        assert!(mm.free(b));
        assert!(!mm.begin_program_free(b), "no block there now");
        let kept = mm.alloc_kept(8192).unwrap();
        assert!(!mm.begin_program_free(kept), "Warpine's own");
        assert!(mm.in_warpine_block(kept + 4100) && !mm.in_warpine_block(kept + 8192));
        let tile = mm.alloc_tile_kept(4096).unwrap();
        assert!(mm.is_warpine_owned(tile) && tile.is_multiple_of(super::super::constants::TILE_SIZE));
    }

    /// Code review 2026-12-12: DosResetEventSem reset the count and then
    /// failed on an output it could not write, losing the posts; and
    /// DosSetMem / DosSubSetMem changed Warpine's own blocks.
    #[test]
    fn calls_on_warpine_blocks_and_bad_outputs_change_nothing() {
        let loader = Loader::new_mock();
        let phev = 0x2000u32;
        assert_eq!(loader.dos_create_event_sem(0, phev, 0, 0), NO_ERROR);
        let hev = loader.guest_read::<u32>(phev).unwrap();
        for _ in 0..3 { loader.dos_post_event_sem(hev); }
        assert_eq!(loader.dos_reset_event_sem(hev, 0xFFFF_FFF0), ERROR_INVALID_PARAMETER);
        assert_eq!(loader.dos_reset_event_sem(hev, 0x2004), NO_ERROR);
        assert_eq!(loader.guest_read::<u32>(0x2004), Some(3), "the posts kept by the failed call");
        // A block whose pages are tracked, as a thread's stack's are, kept
        // as Warpine's.
        assert_eq!(loader.dos_alloc_mem(0x2008, 8192, PAG_COMMIT | PAG_READ | PAG_WRITE), NO_ERROR);
        let own = loader.guest_read::<u32>(0x2008).unwrap();
        loader.shared.mem_mgr.lock_or_recover().keep_from_program(own);
        assert_eq!(loader.dos_set_mem(own, 4096, PAG_DECOMMIT), ERROR_INVALID_ADDRESS);
        assert_eq!(loader.dos_sub_set_mem(own, 1, 4096), ERROR_INVALID_PARAMETER);
        // A module's object is the program's to change, still not to free.
        let obj = loader.alloc_zeroed_kept(4096).unwrap();
        loader.shared.mem_mgr.lock_or_recover().let_program_change(obj);
        assert!(!loader.shared.mem_mgr.lock_or_recover().in_warpine_block(obj));
        assert_eq!(loader.dos_free_mem(obj), ERROR_INVALID_ADDRESS);
    }

    /// ADR-0193 rule 6 (code review 2026-12-12): a call whose output cannot
    /// be written changes nothing: DosWaitMuxWaitSem takes no mutex,
    /// DosDupHandle makes no handle, DosSetRelMaxFH keeps the limit.
    #[test]
    fn unwritable_outputs_leave_semaphores_handles_and_limits_alone() {
        const BAD: u32 = 0xFFFF_FFF0;
        let loader = Loader::new_mock();
        assert_eq!(loader.dos_create_mutex_sem(0, 0, 0x2000, 0, 0), NO_ERROR);
        let hmtx = loader.guest_read::<u32>(0x2000).unwrap();
        loader.guest_write::<u32>(0x2010, hmtx).unwrap();
        loader.guest_write::<u32>(0x2014, 7).unwrap();
        assert_eq!(loader.dos_create_mux_wait_sem(0, 0x2004, 1, 0x2010, DCMW_WAIT_ANY), NO_ERROR);
        let hmux = loader.guest_read::<u32>(0x2004).unwrap();
        assert_eq!(loader.dos_wait_mux_wait_sem(0, hmux, 0, BAD), ERROR_INVALID_PARAMETER);
        assert_eq!(loader.dos_query_mutex_sem(hmtx, 0x2020, 0x2024, 0x2028), NO_ERROR);
        assert_eq!(loader.guest_read::<u32>(0x2028), Some(0), "the mutex was not taken");
        assert_eq!(loader.dos_dup_handle(1, BAD), ERROR_INVALID_PARAMETER);
        loader.guest_write::<i32>(0x2030, 0).unwrap();
        assert_eq!(loader.dos_set_rel_max_fh(0x2030, 0x2034), NO_ERROR);
        let before = loader.guest_read::<u32>(0x2034).unwrap();
        loader.guest_write::<i32>(0x2030, 5).unwrap();
        assert_eq!(loader.dos_set_rel_max_fh(0x2030, BAD), ERROR_INVALID_PARAMETER);
        loader.guest_write::<i32>(0x2030, 0).unwrap();
        assert_eq!(loader.dos_set_rel_max_fh(0x2030, 0x2034), NO_ERROR);
        assert_eq!(loader.guest_read::<u32>(0x2034), Some(before), "the limit kept");
    }

    /// ADR-0193 rule 6, enforced (round three, E1): every DOSCALLS and
    /// QUECALLS registry call with an output parameter (by `os2/dos.h`'s
    /// prototype) that succeeds with writable outputs is called again with
    /// each output aimed at memory it cannot write: it must fail and leave
    /// the memory, semaphore, queue, pipe and file tables as they were.
    /// Inputs are zeroed scratch, integers 0; a call that cannot succeed so
    /// is not judged (it is counted), and one that blocks or panics on the
    /// mock is reported, not judged.
    #[test]
    fn every_dos_call_with_an_unwritable_output_changes_nothing() {
        use std::sync::mpsc;
        use std::time::Duration;
        const HEADER: &str = include_str!("../../sdk/include/os2/dos.h");
        const BAD: u32 = 0xFFFF_FFF0;
        const OUT_BASE: u32 = 0x0030_0000;
        const IN_BASE: u32 = 0x0034_0000;
        // Outputs: pointers to values the call writes back.
        const OUT_TYPES: &[&str] = &["PULONG", "PLONG", "PUSHORT", "PSHORT", "PHFILE", "PHEV", "PHMTX", "PHMUX",
            "PHQUEUE", "PTID", "PPID", "PHMODULE", "PHDIR", "PHPIPE", "PPVOID", "PBOOL32", "PAPIRET"];
        // Calls not made here: they end, start or stop things outside the
        // mock (processes, the host's console, sleeping), or wait for ever.
        const NOT_CALLED: &[&str] = &["DosExit", "DosExecPgm", "DosStartSession", "DosKillProcess", "DosKillThread",
            "DosSleep", "DosBeep", "DosShutdown", "DosWaitChild", "DosWaitThread",
            "DosReadQueue", "DosConnectNPipe", "DosCreateThread", "DosExitList", "DosEnterCritSec", "DosExitCritSec",
            "DosSuspendThread", "DosResumeThread", "DosRaiseException", "DosUnwindException", "DosTmrQueryFreq",
            "DosDebug", "DosSetFileSize", "DosSetPriority"];
        // Answers that are no failure of the rule, with the reason.
        const EXEMPT: &[(&str, &str)] = &[
            ("DosSetRelMaxFH", "its PLONG is an input, the change asked for; its output is the PULONG"),
            ("DosFSCtl", "a stub: it writes nothing and makes nothing"),
        ];
        // What a call needs to succeed on the mock, by parameter: a number, a
        // string for an input, or an output's starting value (an in/out
        // count). The calls that make something come first: they are the
        // ones a failed output must not leave made.
        #[derive(Clone, Copy)]
        enum Arg { Int(u32), Str(&'static str), OutInit(u32), Made(Make) }
        // Something made on the mock first, its handle the argument (round
        // four): the calls on a handle are judged too.
        #[derive(Clone, Copy)]
        enum Make { File, Event, PostedEvent, Mutex, PostedMux, Queue }
        use Arg::*;
        use Make::*;
        const RECIPES: &[(&str, &[(usize, Arg)])] = &[
            ("DosAllocMem", &[(1, Int(4096)), (2, Int(0x13))]),            // PAG_COMMIT | PAG_READ | PAG_WRITE
            ("DosAllocSharedMem", &[(1, Str("\\SHAREMEM\\RULE6")), (2, Int(4096)), (3, Int(0x13))]),
            ("DosCreateQueue", &[(2, Str("\\QUEUES\\RULE6"))]),
            ("DosCreateNPipe", &[(0, Str("\\PIPE\\RULE6")), (2, Int(2)), (3, Int(1)), (4, Int(4096)), (5, Int(4096))]),
            ("DosCreatePipe", &[(2, Int(4096))]),
            ("DosOpen", &[(0, Str("RULE6.TXT")), (5, Int(0x11)), (6, Int(0x42))]),       // create or open; read-write, deny none
            ("DosOpenL", &[(0, Str("RULE6.TXT")), (5, Int(0x11)), (6, Int(0x42))]),
            ("DosFindFirst", &[(0, Str("*")), (2, Int(0x37)), (4, Int(0x1000)), (5, OutInit(1)), (6, Int(1))]),
            ("DosQueryCurrentDir", &[(2, OutInit(256))]),
            ("DosAllocThreadLocalMemory", &[(0, Int(1))]),
            ("DosRead", &[(0, Made(File)), (2, Int(16))]),
            ("DosWrite", &[(0, Made(File)), (2, Int(16))]),
            ("DosSetFilePtr", &[(0, Made(File)), (2, Int(2))]),             // FILE_END
            ("DosQueryFHState", &[(0, Made(File))]),
            ("DosDupHandle", &[(0, Made(File)), (1, OutInit(u32::MAX))]),     // a new handle
            ("DosQueryEventSem", &[(0, Made(Event))]),
            ("DosResetEventSem", &[(0, Made(PostedEvent))]),
            ("DosQueryMutexSem", &[(0, Made(Mutex))]),
            ("DosWaitMuxWaitSem", &[(0, Made(PostedMux))]),
            ("DosQueryQueue", &[(0, Made(Queue))]),
        ];

        fn params(name: &str) -> Option<Vec<String>> {
            let at = HEADER.find(&format!("APIENTRY {name}("))? + "APIENTRY ".len() + name.len() + 1;
            let mut depth = 1;
            let end = HEADER[at..].char_indices().find(|&(_, c)| {
                if c == '(' { depth += 1 } else if c == ')' { depth -= 1 }
                depth == 0
            })?.0;
            let list = HEADER[at..at + end].trim();
            if list.is_empty() || list == "VOID" || list == "void" { return Some(Vec::new()); }
            Some(list.split(',').map(|p| {
                let words: Vec<&str> = p.split_whitespace().collect();
                words[..words.len().saturating_sub(1)].join(" ")
            }).collect())
        }
        // One lock at a time, in no order: guards in one expression would
        // all be held to its end.
        fn snapshot(l: &Loader) -> [usize; 5] {
            let mem = l.shared.mem_mgr.lock_or_recover().table_size();
            let sems = l.shared.sem_mgr.lock_or_recover().table_size();
            let queues = l.shared.queue_mgr.lock_or_recover().table_size();
            let pipes = l.shared.handle_mgr.lock_or_recover().table_size();
            let files = l.shared.drive_mgr.lock_or_recover().table_size();
            [mem, sems, queues, pipes, files]
        }
        // One call on a fresh mock: its answer and whether the tables moved,
        // or None when it blocked or panicked.
        // Makes `what` on `l`: its handle, or None when the mock cannot.
        fn make(l: &Loader, what: Make) -> Option<u32> {
            const AT: u32 = 0x0038_0000;
            let name = |text: &str| l.guest_write_bytes(AT, &[text.as_bytes(), &[0]].concat());
            let made = |rc: u32| (rc == NO_ERROR).then(|| l.guest_read::<u32>(AT + 0x100)).flatten();
            match what {
                File => { name("RULE6M.TXT")?; made(l.dos_open(AT, AT + 0x100, AT + 0x104, 0x11, 0x42)) }
                Event => made(l.dos_create_event_sem(0, AT + 0x100, 0, 0)),
                PostedEvent => made(l.dos_create_event_sem(0, AT + 0x100, 0, 1)),
                Mutex => made(l.dos_create_mutex_sem(0, 0, AT + 0x100, 0, 0)),
                PostedMux => {
                    let hev = made(l.dos_create_event_sem(0, AT + 0x100, 0, 1))?;
                    l.guest_write::<u32>(AT + 0x200, hev)?;
                    l.guest_write::<u32>(AT + 0x204, 7)?;
                    made(l.dos_create_mux_wait_sem(0, AT + 0x100, 1, AT + 0x200, DCMW_WAIT_ANY))
                }
                Queue => { name("\\QUEUES\\RULE6M")?; made(l.dos_create_queue(AT + 0x100, 0, AT)) }
            }
        }
        fn run(entry: &'static crate::loader::api_registry::ApiEntry, mut args: [u32; 10], zero: Vec<(u32, Vec<u8>)>,
               made: Vec<(usize, Make)>) -> Option<(u32, bool)> {
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                let l: &'static Loader = Box::leak(Box::new(Loader::new_mock()));
                // A drive C of its own, for the files the calls open.
                let Ok(drive) = tempfile::tempdir() else { let _ = tx.send(None); return };
                let Ok(backend) = super::super::vfs_hostdir::HostDirBackend::new(drive.path().to_path_buf()) else {
                    let _ = tx.send(None); return;
                };
                l.shared.drive_mgr.lock_or_recover().mount(2, Box::new(backend));
                for (a, bytes) in zero {
                    if l.guest_write_bytes(a, &bytes).is_none() { let _ = tx.send(None); return; }
                }
                for (i, what) in made {
                    match make(l, what) {
                        Some(h) => args[i] = h,
                        None => { let _ = tx.send(None); return; }
                    }
                }
                let before = snapshot(l);
                let mut vcpu = crate::loader::vm_backend::mock::MockVcpu::new();
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (entry.handler)(l, &mut vcpu, 0, args)));
                let _ = tx.send(match r {
                    Ok(crate::loader::ApiResult::Normal(rc)) => Some((rc, snapshot(l) != before)),
                    _ => None,
                });
            });
            rx.recv_timeout(Duration::from_secs(2)).ok().flatten()
        }

        let mut broken = Vec::new();
        let (mut judged, mut unjudged) = (0, Vec::new());
        for entry in crate::loader::api_registry::all() {
            if !matches!(entry.module, "DOSCALLS" | "QUECALLS") || NOT_CALLED.contains(&entry.name) { continue; }
            let Some(types) = params(entry.name) else { continue };
            if types.len() > 10 || !types.iter().any(|t| OUT_TYPES.contains(&t.as_str())) { continue; }
            // Inputs as zeroed scratch, or (a second try) NULL: many calls
            // take NULL for an input they may go without (a name).
            let recipe = RECIPES.iter().find(|&&(n, _)| n == entry.name).map_or(&[][..], |&(_, r)| r);
            let setup = |null_inputs: bool| {
                let mut args = [0u32; 10];
                let mut zero: Vec<(u32, Vec<u8>)> = Vec::new();
                for (i, t) in types.iter().enumerate() {
                    if OUT_TYPES.contains(&t.as_str()) {
                        args[i] = OUT_BASE + i as u32 * 0x100;
                        zero.push((args[i], vec![0; 0x100]));
                    } else if t.starts_with('P') && !null_inputs {
                        args[i] = IN_BASE + i as u32 * 0x1000;
                        zero.push((args[i], vec![0; 0x1000]));
                    }
                }
                for &(i, a) in recipe {
                    match a {
                        Int(v) => args[i] = v,
                        Str(text) => {
                            args[i] = IN_BASE + i as u32 * 0x1000;
                            zero.push((args[i], [text.as_bytes(), &[0]].concat()));
                        }
                        OutInit(v) => zero.push((args[i], v.to_le_bytes().to_vec())),
                        Made(_) => {}
                    }
                }
                (args, zero)
            };
            let made: Vec<(usize, Make)> = recipe.iter().filter_map(|&(i, a)| match a { Made(m) => Some((i, m)), _ => None }).collect();
            let mut found = None;
            for null_inputs in [false, true] {
                let (args, zero) = setup(null_inputs);
                match run(entry, args, zero.clone(), made.clone()) {
                    Some((0, _)) => { found = Some((args, zero)); break; }
                    Some(_) => {}
                    None => { unjudged.push(entry.name); break; }
                }
            }
            let Some((args, zero)) = found else { continue };
            judged += 1;
            // Past guest memory, and Warpine's protected memory (round
            // three's review: a check that ignores protection passed the
            // first alone).
            for (i, t) in types.iter().enumerate() {
                if !OUT_TYPES.contains(&t.as_str()) { continue; }
                for bad_at in [BAD, super::super::constants::GDT_BASE] {
                    let mut bad = args;
                    bad[i] = bad_at;
                    match run(entry, bad, zero.clone(), made.clone()) {
                        Some((rc, moved)) if (rc == 0 || moved) && !EXEMPT.iter().any(|&(n, _)| n == entry.name) => {
                            broken.push(format!("{} (output {i}, {t}, at {bad_at:#x}): rc {rc}{}", entry.name,
                                                if moved { ", tables changed" } else { "" }));
                        }
                        None => unjudged.push(entry.name),
                        _ => {}
                    }
                }
            }
        }
        eprintln!("rule 6 table: {judged} calls judged; not judged (blocked or panicked on the mock): {unjudged:?}");
        assert!(judged >= 26, "too few calls succeed on the mock to judge: {judged}");
        assert!(broken.is_empty(), "calls that write an unwritable output or change a table anyway:\n{}", broken.join("\n"));
    }

    // ── DosQueryHType ────────────────────────────────────────────────────────

    #[test]
    fn test_dos_query_h_type_handles() {
        let loader = Loader::new_mock();
        let p_type = 0x2000u32;
        let p_attr = 0x2004u32;
        // Handles 0–2 (stdin/stdout/stderr) → type 1 (character device),
        // attr 0x0003 (stdin+stdout console device bits — makes QueryIsConsole return true)
        for hf in 0u32..3 {
            assert_eq!(loader.dos_query_h_type(hf, p_type, p_attr), 0);
            assert_eq!(loader.guest_read::<u32>(p_type), Some(1));
            assert_eq!(loader.guest_read::<u32>(p_attr), Some(0x0003));
        }
        // A handle that is not open
        assert_eq!(loader.dos_query_h_type(100, p_type, p_attr), ERROR_INVALID_HANDLE);
    }

    #[test]
    fn test_dos_query_h_type_null_pointers() {
        let loader = Loader::new_mock();
        // Null output pointers must not crash
        assert_eq!(loader.dos_query_h_type(0, 0, 0), 0);
    }

    // ── DosRead len=0 ────────────────────────────────────────────────────────

    #[test]
    fn test_dos_read_stdin_len_zero() {
        let loader = Loader::new_mock();
        let actual_ptr = 0x2000u32;
        let rc = loader.dos_read(0, 0x3000, 0, actual_ptr);
        assert_eq!(rc, 0);
        assert_eq!(loader.guest_read::<u32>(actual_ptr), Some(0));
    }

    // ── DosWrite ─────────────────────────────────────────────────────────────

    #[test]
    fn test_dos_write_to_sdl_console_updates_buffer() {
        let loader = Loader::new_mock();
        loader.shared.use_sdl_text.store(true, Ordering::Relaxed);
        loader.guest_write_bytes(0x3000, b"AB").unwrap();
        let actual_ptr = 0x2000u32;
        let rc = loader.dos_write(1, 0x3000, 2, actual_ptr);
        assert_eq!(rc, 0);
        assert_eq!(loader.guest_read::<u32>(actual_ptr), Some(2));
        // Cursor should have advanced 2 columns
        let console = loader.shared.console_mgr.lock_or_recover();
        assert_eq!(console.cursor_col, 2);
    }

    #[test]
    fn test_dos_write_len_zero() {
        let loader = Loader::new_mock();
        loader.shared.use_sdl_text.store(true, Ordering::Relaxed);
        let actual_ptr = 0x2000u32;
        let rc = loader.dos_write(1, 0x3000, 0, actual_ptr);
        assert_eq!(rc, 0);
        assert_eq!(loader.guest_read::<u32>(actual_ptr), Some(0));
    }

    // ── DosSetRelMaxFH ───────────────────────────────────────────────────────

    #[test]
    fn test_dos_set_rel_max_fh() {
        let loader = Loader::new_mock();
        let p_req = 0x2000u32;
        let p_cur = 0x2004u32;
        loader.guest_write::<i32>(p_req, 0).unwrap(); // no change requested
        assert_eq!(loader.dos_set_rel_max_fh(p_req, p_cur), 0);
        assert_eq!(loader.guest_read::<u32>(p_cur), Some(256));
    }

    // ── Event semaphores ─────────────────────────────────────────────────────

    #[test]
    fn test_dos_event_sem_create_close() {
        let loader = Loader::new_mock();
        let phev = 0x2000u32;
        assert_eq!(loader.dos_create_event_sem(0, phev, 0, 0), 0);
        let hev = loader.guest_read::<u32>(phev).unwrap();
        assert_ne!(hev, 0);
        assert_eq!(loader.dos_close_event_sem(hev), 0);
    }

    #[test]
    fn test_dos_event_sem_wait_presignaled() {
        let loader = Loader::new_mock();
        let phev = 0x2000u32;
        // f_state=1: create already-posted semaphore
        loader.dos_create_event_sem(0, phev, 0, 1);
        let hev = loader.guest_read::<u32>(phev).unwrap();
        // Wait 0 ms — already posted, must return immediately
        assert_eq!(loader.dos_wait_event_sem(hev, 0), 0);
    }

    #[test]
    fn test_dos_event_sem_post_then_wait() {
        let loader = Loader::new_mock();
        let phev = 0x2000u32;
        loader.dos_create_event_sem(0, phev, 0, 0);
        let hev = loader.guest_read::<u32>(phev).unwrap();
        assert_eq!(loader.dos_post_event_sem(hev), 0);
        assert_eq!(loader.dos_wait_event_sem(hev, 0), 0);
    }

    #[test]
    fn test_dos_event_sem_wait_timeout() {
        let loader = Loader::new_mock();
        let phev = 0x2000u32;
        loader.dos_create_event_sem(0, phev, 0, 0); // not posted
        let hev = loader.guest_read::<u32>(phev).unwrap();
        // 0 ms timeout on unposted semaphore → 640 (ERROR_TIMEOUT)
        assert_eq!(loader.dos_wait_event_sem(hev, 0), 640);
    }

    #[test]
    fn test_dos_event_sem_double_post_returns_already_posted() {
        let loader = Loader::new_mock();
        let phev = 0x2000u32;
        loader.dos_create_event_sem(0, phev, 0, 0);
        let hev = loader.guest_read::<u32>(phev).unwrap();
        assert_eq!(loader.dos_post_event_sem(hev), 0);
        assert_eq!(loader.dos_post_event_sem(hev), 299); // ERROR_ALREADY_POSTED
    }

    #[test]
    fn test_dos_event_sem_invalid_handle() {
        let loader = Loader::new_mock();
        assert_eq!(loader.dos_close_event_sem(9999), 6); // ERROR_INVALID_HANDLE
        assert_eq!(loader.dos_post_event_sem(9999), 6);
        assert_eq!(loader.dos_wait_event_sem(9999, 0), 6);
    }

    // ── Mutex semaphores ─────────────────────────────────────────────────────

    #[test]
    fn test_dos_mutex_sem_create_request_release_close() {
        let loader = Loader::new_mock();
        let phmtx = 0x2000u32;
        // Create unowned mutex (f_state=0)
        assert_eq!(loader.dos_create_mutex_sem(0, 0, phmtx, 0, 0), 0);
        let hmtx = loader.guest_read::<u32>(phmtx).unwrap();
        assert_ne!(hmtx, 0);
        // Request from tid=1 with 0 ms timeout — unowned, must succeed
        assert_eq!(loader.dos_request_mutex_sem(1, hmtx, 0), 0);
        // Release
        assert_eq!(loader.dos_release_mutex_sem(1, hmtx), 0);
        // Close
        assert_eq!(loader.dos_close_mutex_sem(hmtx), 0);
    }

    #[test]
    fn test_dos_mutex_sem_invalid_handle() {
        let loader = Loader::new_mock();
        assert_eq!(loader.dos_close_mutex_sem(9999), 6); // ERROR_INVALID_HANDLE
    }

    // ── Post counts, mutex queries, names, muxwait lists ─────────────────────

    const PH: u32 = 0x2000;
    const PUL: u32 = 0x2004;
    const PNAME: u32 = 0x2100;
    const PREC: u32 = 0x3000;

    fn new_event(loader: &Loader, posted: bool) -> u32 {
        assert_eq!(loader.dos_create_event_sem(0, PH, 0, posted as u32), NO_ERROR);
        loader.guest_read::<u32>(PH).unwrap()
    }

    fn new_mutex(loader: &Loader, owner: Option<u32>) -> u32 {
        assert_eq!(loader.dos_create_mutex_sem(owner.unwrap_or(0), 0, PH, 0, owner.is_some() as u32), NO_ERROR);
        loader.guest_read::<u32>(PH).unwrap()
    }

    fn put_name(loader: &Loader, name: &str) -> u32 {
        loader.guest_write_bytes(PNAME, name.as_bytes()).unwrap();
        loader.guest_write::<u8>(PNAME + name.len() as u32, 0).unwrap();
        PNAME
    }

    fn put_records(loader: &Loader, recs: &[(u32, u32)]) -> u32 {
        for (i, &(h, user)) in recs.iter().enumerate() {
            loader.guest_write::<u32>(PREC + 8 * i as u32, h).unwrap();
            loader.guest_write::<u32>(PREC + 8 * i as u32 + 4, user).unwrap();
        }
        PREC
    }

    fn new_mux(loader: &Loader, recs: &[(u32, u32)], attr: u32) -> u32 {
        let p = put_records(loader, recs);
        assert_eq!(loader.dos_create_mux_wait_sem(0, PH, recs.len() as u32, p, attr), NO_ERROR);
        loader.guest_read::<u32>(PH).unwrap()
    }

    #[test]
    fn test_event_post_count_reset_and_query() {
        let loader = Loader::new_mock();
        let hev = new_event(&loader, false);
        assert_eq!(loader.dos_query_event_sem(hev, PUL), NO_ERROR);
        assert_eq!(loader.guest_read::<u32>(PUL), Some(0));
        assert_eq!(loader.dos_reset_event_sem(hev, PUL), ERROR_ALREADY_RESET);
        assert_eq!(loader.dos_post_event_sem(hev), NO_ERROR);
        assert_eq!(loader.dos_post_event_sem(hev), ERROR_ALREADY_POSTED, "still counted");
        assert_eq!(loader.dos_post_event_sem(hev), ERROR_ALREADY_POSTED);
        assert_eq!(loader.dos_query_event_sem(hev, PUL), NO_ERROR);
        assert_eq!(loader.guest_read::<u32>(PUL), Some(3));
        assert_eq!(loader.dos_reset_event_sem(hev, PUL), NO_ERROR);
        assert_eq!(loader.guest_read::<u32>(PUL), Some(3), "the count before the reset");
        assert_eq!(loader.dos_reset_event_sem(hev, PUL), ERROR_ALREADY_RESET);
        assert_eq!(loader.guest_read::<u32>(PUL), Some(0));
        assert_eq!(loader.dos_wait_event_sem(hev, 0), ERROR_TIMEOUT);
        // Created posted: one post.
        let posted = new_event(&loader, true);
        assert_eq!(loader.dos_query_event_sem(posted, PUL), NO_ERROR);
        assert_eq!(loader.guest_read::<u32>(PUL), Some(1));
        // Bad handles and pointers.
        assert_eq!(loader.dos_reset_event_sem(9999, PUL), ERROR_INVALID_HANDLE);
        assert_eq!(loader.dos_query_event_sem(9999, PUL), ERROR_INVALID_HANDLE);
        assert_eq!(loader.dos_query_event_sem(hev, 0), ERROR_INVALID_PARAMETER);
        assert_eq!(loader.dos_reset_event_sem(posted, 0), ERROR_INVALID_PARAMETER);
        // A mutex is not an event.
        let hmtx = new_mutex(&loader, None);
        assert_eq!(loader.dos_query_event_sem(hmtx, PUL), ERROR_INVALID_HANDLE);
    }

    #[test]
    fn test_event_post_count_limit() {
        let loader = Loader::new_mock();
        let hev = new_event(&loader, false);
        let sem = loader.shared.sem_mgr.lock_or_recover().get_event(hev).unwrap();
        sem.0.lock_or_recover().post_count = MAX_EVENT_POSTS;
        assert_eq!(loader.dos_post_event_sem(hev), ERROR_TOO_MANY_POSTS);
        assert_eq!(sem.0.lock_or_recover().post_count, MAX_EVENT_POSTS);
    }

    #[test]
    fn test_query_mutex_reports_owner_and_requests() {
        let loader = Loader::new_mock();
        const PPID: u32 = 0x2010;
        const PTID: u32 = 0x2014;
        let hmtx = new_mutex(&loader, None);
        assert_eq!(loader.dos_query_mutex_sem(hmtx, PPID, PTID, PUL), NO_ERROR);
        assert_eq!([PPID, PTID, PUL].map(|p| loader.guest_read::<u32>(p).unwrap()), [0, 0, 0]);
        // vCPU 0 is thread 1.
        assert_eq!(loader.dos_request_mutex_sem(0, hmtx, 0), NO_ERROR);
        assert_eq!(loader.dos_request_mutex_sem(0, hmtx, 0), NO_ERROR);
        assert_eq!(loader.dos_query_mutex_sem(hmtx, PPID, PTID, PUL), NO_ERROR);
        assert_eq!([PPID, PTID, PUL].map(|p| loader.guest_read::<u32>(p).unwrap()), [PROCESS_ID, 1, 2]);
        assert_eq!(loader.dos_request_mutex_sem(3, hmtx, 0), ERROR_TIMEOUT);
        assert_eq!(loader.dos_release_mutex_sem(3, hmtx), ERROR_NOT_OWNER);
        assert_eq!(loader.dos_release_mutex_sem(0, hmtx), NO_ERROR);
        assert_eq!(loader.dos_release_mutex_sem(0, hmtx), NO_ERROR);
        assert_eq!(loader.dos_release_mutex_sem(0, hmtx), ERROR_NOT_OWNER);
        // Created owned: owned by the creating thread.
        let owned = new_mutex(&loader, Some(3));
        assert_eq!(loader.dos_query_mutex_sem(owned, PPID, PTID, PUL), NO_ERROR);
        assert_eq!([PPID, PTID, PUL].map(|p| loader.guest_read::<u32>(p).unwrap()), [PROCESS_ID, 3, 1]);
        assert_eq!(loader.dos_request_mutex_sem(0, owned, 0), ERROR_TIMEOUT);
        assert_eq!(loader.dos_query_mutex_sem(9999, PPID, PTID, PUL), ERROR_INVALID_HANDLE);
        assert_eq!(loader.dos_query_mutex_sem(owned, 0, PTID, PUL), ERROR_INVALID_PARAMETER);
    }

    #[test]
    fn test_named_semaphores_open_and_close_by_use() {
        let loader = Loader::new_mock();
        let name = put_name(&loader, "\\SEM32\\WARPINE\\EV");
        assert_eq!(loader.dos_create_event_sem(name, PH, 0, 0), NO_ERROR);
        let hev = loader.guest_read::<u32>(PH).unwrap();
        assert_eq!(loader.dos_create_mutex_sem(0, name, PH, 0, 0), ERROR_DUPLICATE_NAME);
        let bad = put_name(&loader, "\\PIPE\\X");
        assert_eq!(loader.dos_create_event_sem(bad, PH, 0, 0), ERROR_INVALID_NAME);
        // Open by name (any case) and by handle: three uses.
        let lower = put_name(&loader, "\\sem32\\warpine\\ev");
        loader.guest_write::<u32>(PH, 0).unwrap();
        assert_eq!(loader.dos_open_event_sem(lower, PH), NO_ERROR);
        assert_eq!(loader.guest_read::<u32>(PH), Some(hev));
        assert_eq!(loader.dos_open_event_sem(0, PH), NO_ERROR);
        assert_eq!(loader.dos_open_mutex_sem(lower, PH), ERROR_SEM_NOT_FOUND, "not a mutex");
        let unknown = put_name(&loader, "\\SEM32\\NONE");
        assert_eq!(loader.dos_open_event_sem(unknown, PH), ERROR_SEM_NOT_FOUND);
        for _ in 0..3 {
            assert!(matches!(loader.dos_post_event_sem(hev), NO_ERROR | ERROR_ALREADY_POSTED));
            assert_eq!(loader.dos_close_event_sem(hev), NO_ERROR);
        }
        assert_eq!(loader.dos_post_event_sem(hev), ERROR_INVALID_HANDLE, "the last close deletes it");
    }

    /// A semaphore whose handle cannot be written to the caller is closed
    /// again (code review 2026-12-08): its name is free for the next
    /// create, and an open that failed so is no use left behind.
    #[test]
    fn a_semaphore_whose_handle_cannot_be_written_is_not_kept() {
        let loader = Loader::new_mock();
        let unwritable = super::super::constants::GDT_BASE;
        let name = put_name(&loader, "\\SEM32\\WARPINE\\LOST");
        assert_eq!(loader.dos_create_event_sem(name, unwritable, 0, 0), ERROR_INVALID_PARAMETER);
        assert_eq!(loader.dos_create_mutex_sem(3, name, unwritable, 0, 1), ERROR_INVALID_PARAMETER, "owned too");
        assert_eq!(loader.dos_create_event_sem(name, PH, 0, 0), NO_ERROR, "the name is free");
        let hev = loader.guest_read::<u32>(PH).unwrap();
        assert_eq!(loader.dos_open_event_sem(name, unwritable), ERROR_INVALID_PARAMETER);
        assert_eq!(loader.dos_close_event_sem(hev), NO_ERROR);
        assert_eq!(loader.dos_post_event_sem(hev), ERROR_INVALID_HANDLE, "the one use left was the create's");
    }

    #[test]
    fn test_mux_records_checked_on_create_and_add() {
        let loader = Loader::new_mock();
        let (e1, e2) = (new_event(&loader, false), new_event(&loader, false));
        let m1 = new_mutex(&loader, None);
        let p = put_records(&loader, &[(e1, 1), (m1, 2)]);
        assert_eq!(loader.dos_create_mux_wait_sem(0, PH, 2, p, DCMW_WAIT_ANY), ERROR_WRONG_TYPE);
        let p = put_records(&loader, &[(e1, 1), (e1, 2)]);
        assert_eq!(loader.dos_create_mux_wait_sem(0, PH, 2, p, DCMW_WAIT_ANY), ERROR_DUPLICATE_HANDLE);
        let p = put_records(&loader, &[(9999, 1)]);
        assert_eq!(loader.dos_create_mux_wait_sem(0, PH, 1, p, DCMW_WAIT_ANY), ERROR_INVALID_HANDLE);
        assert_eq!(loader.dos_create_mux_wait_sem(0, PH, MAX_MUXWAIT_SEMS as u32 + 1, PREC, DCMW_WAIT_ANY),
                   ERROR_TOO_MANY_SEMAPHORES);
        let p = put_records(&loader, &[(e1, 1)]);
        for attr in [0, DCMW_WAIT_ANY | DCMW_WAIT_ALL, DCMW_WAIT_ANY | 0x100] {
            assert_eq!(loader.dos_create_mux_wait_sem(0, PH, 1, p, attr), ERROR_INVALID_PARAMETER, "{attr:#x}");
        }
        let hmux = new_mux(&loader, &[(e1, 1)], DCMW_WAIT_ANY);
        let rec = |h: u32, user: u32| put_records(&loader, &[(h, user)]);
        assert_eq!(loader.dos_add_mux_wait_sem(hmux, rec(e1, 5)), ERROR_DUPLICATE_HANDLE);
        assert_eq!(loader.dos_add_mux_wait_sem(hmux, rec(m1, 5)), ERROR_WRONG_TYPE);
        assert_eq!(loader.dos_add_mux_wait_sem(hmux, rec(hmux, 5)), ERROR_WRONG_TYPE, "no muxwait in a list");
        assert_eq!(loader.dos_add_mux_wait_sem(hmux, rec(9999, 5)), ERROR_INVALID_HANDLE);
        assert_eq!(loader.dos_add_mux_wait_sem(9999, rec(e2, 5)), ERROR_INVALID_HANDLE);
        assert_eq!(loader.dos_add_mux_wait_sem(hmux, rec(e2, 2)), NO_ERROR);
        for _ in 2..MAX_MUXWAIT_SEMS {
            let e = new_event(&loader, false);
            assert_eq!(loader.dos_add_mux_wait_sem(hmux, rec(e, 0)), NO_ERROR);
        }
        let extra = new_event(&loader, false);
        assert_eq!(loader.dos_add_mux_wait_sem(hmux, rec(extra, 0)), ERROR_TOO_MANY_SEMAPHORES);
    }

    #[test]
    fn test_query_mux_wait_sem() {
        let loader = Loader::new_mock();
        const PC: u32 = 0x2020;
        const PATTR: u32 = 0x2024;
        const PBUF: u32 = 0x4000;
        let (e1, e2) = (new_event(&loader, false), new_event(&loader, false));
        let hmux = new_mux(&loader, &[(e1, 10), (e2, 20)], DCMW_WAIT_ALL);
        loader.guest_write::<u32>(PC, 1).unwrap();
        loader.guest_write::<u32>(PBUF, 0xDEAD).unwrap();
        assert_eq!(loader.dos_query_mux_wait_sem(hmux, PC, PBUF, PATTR), ERROR_PARAM_TOO_SMALL);
        assert_eq!(loader.guest_read::<u32>(PC), Some(2), "the number needed");
        assert_eq!(loader.guest_read::<u32>(PBUF), Some(0xDEAD), "nothing written");
        loader.guest_write::<u32>(PC, 8).unwrap();
        assert_eq!(loader.dos_query_mux_wait_sem(hmux, PC, PBUF, PATTR), NO_ERROR);
        assert_eq!(loader.guest_read::<u32>(PC), Some(2));
        let got: Vec<u32> = (0..4).map(|i| loader.guest_read::<u32>(PBUF + 4 * i).unwrap()).collect();
        assert_eq!(got, vec![e1, 10, e2, 20]);
        assert_eq!(loader.guest_read::<u32>(PATTR), Some(DCMW_WAIT_ALL));
        assert_eq!(loader.dos_query_mux_wait_sem(e1, PC, PBUF, PATTR), ERROR_INVALID_HANDLE);
        // A named muxwait semaphore is shared; it opens by name.
        let name = put_name(&loader, "\\SEM32\\MUX");
        let p = put_records(&loader, &[(e1, 1)]);
        assert_eq!(loader.dos_create_mux_wait_sem(name, PH, 1, p, DCMW_WAIT_ANY), NO_ERROR);
        let named = loader.guest_read::<u32>(PH).unwrap();
        loader.guest_write::<u32>(PC, 8).unwrap();
        assert_eq!(loader.dos_query_mux_wait_sem(named, PC, PBUF, PATTR), NO_ERROR);
        assert_eq!(loader.guest_read::<u32>(PATTR), Some(DCMW_WAIT_ANY | DC_SEM_SHARED));
        loader.guest_write::<u32>(PH, 0).unwrap();
        assert_eq!(loader.dos_open_mux_wait_sem(name, PH), NO_ERROR);
        assert_eq!(loader.guest_read::<u32>(PH), Some(named));
        assert_eq!(loader.dos_open_mux_wait_sem(0, PH), NO_ERROR);
        loader.guest_write::<u32>(PH, e1).unwrap();
        assert_eq!(loader.dos_open_mux_wait_sem(0, PH), ERROR_INVALID_HANDLE, "an event is not a muxwait");
        for _ in 0..3 {
            assert_eq!(loader.dos_close_mux_wait_sem(named), NO_ERROR);
        }
        assert_eq!(loader.dos_close_mux_wait_sem(named), ERROR_INVALID_HANDLE);
    }

    #[test]
    fn test_delete_mux_wait_sem() {
        let loader = Loader::new_mock();
        let e1 = new_event(&loader, false);
        let m1 = new_mutex(&loader, None);
        let hmux = new_mux(&loader, &[(e1, 1)], DCMW_WAIT_ANY);
        assert_eq!(loader.dos_delete_mux_wait_sem(hmux, m1), ERROR_INVALID_HANDLE, "not in the list");
        assert_eq!(loader.dos_delete_mux_wait_sem(hmux, e1), NO_ERROR);
        assert_eq!(loader.dos_delete_mux_wait_sem(hmux, e1), ERROR_EMPTY_MUXWAIT);
        assert_eq!(loader.dos_wait_mux_wait_sem(0, hmux, 0, PUL), ERROR_EMPTY_MUXWAIT);
        // Empty again: the list takes the other kind.
        let p = put_records(&loader, &[(m1, 7)]);
        assert_eq!(loader.dos_add_mux_wait_sem(hmux, p), NO_ERROR);
        assert_eq!(loader.dos_delete_mux_wait_sem(9999, m1), ERROR_INVALID_HANDLE);
    }

    #[test]
    fn test_wait_mux_on_events() {
        let loader = Loader::new_mock();
        let (e1, e2) = (new_event(&loader, false), new_event(&loader, false));
        let any = new_mux(&loader, &[(e1, 11), (e2, 22)], DCMW_WAIT_ANY);
        let all = new_mux(&loader, &[(e1, 11), (e2, 22)], DCMW_WAIT_ALL);
        assert_eq!(loader.dos_wait_mux_wait_sem(0, any, 0, PUL), ERROR_TIMEOUT);
        assert_eq!(loader.dos_post_event_sem(e2), NO_ERROR);
        assert_eq!(loader.dos_wait_mux_wait_sem(0, any, 0, PUL), NO_ERROR);
        assert_eq!(loader.guest_read::<u32>(PUL), Some(22));
        assert_eq!(loader.dos_wait_mux_wait_sem(0, all, 0, PUL), ERROR_TIMEOUT);
        assert_eq!(loader.dos_post_event_sem(e1), NO_ERROR);
        assert_eq!(loader.dos_wait_mux_wait_sem(0, all, 0, PUL), NO_ERROR);
        assert_eq!(loader.dos_wait_mux_wait_sem(0, 9999, 0, PUL), ERROR_INVALID_HANDLE);
        // A semaphore of the list closed meanwhile.
        assert_eq!(loader.dos_close_event_sem(e1), NO_ERROR);
        assert_eq!(loader.dos_wait_mux_wait_sem(0, all, 0, PUL), ERROR_INVALID_HANDLE);
    }

    #[test]
    fn test_wait_mux_takes_the_mutexes() {
        let loader = Loader::new_mock();
        let (m1, m2) = (new_mutex(&loader, Some(3)), new_mutex(&loader, None));
        let any = new_mux(&loader, &[(m1, 1), (m2, 2)], DCMW_WAIT_ANY);
        let all = new_mux(&loader, &[(m1, 1), (m2, 2)], DCMW_WAIT_ALL);
        // m1 belongs to thread 3: waiting for any takes m2.
        assert_eq!(loader.dos_wait_mux_wait_sem(0, any, 0, PUL), NO_ERROR);
        assert_eq!(loader.guest_read::<u32>(PUL), Some(2));
        let owner = |h: u32| loader.shared.sem_mgr.lock_or_recover().get_mutex(h).unwrap()
            .0.lock_or_recover().owner_vcpu;
        assert_eq!(owner(m2), Some(0));
        assert_eq!(loader.dos_wait_mux_wait_sem(0, all, 0, PUL), ERROR_TIMEOUT);
        assert_eq!(owner(m1), Some(3), "nothing taken by a wait that did not end");
        assert_eq!(loader.dos_release_mutex_sem(3, m1), NO_ERROR);
        assert_eq!(loader.dos_wait_mux_wait_sem(0, all, 0, PUL), NO_ERROR);
        assert_eq!((owner(m1), owner(m2)), (Some(0), Some(0)));
        assert_eq!(loader.dos_release_mutex_sem(0, m2), NO_ERROR);
        assert_eq!(loader.dos_release_mutex_sem(0, m2), NO_ERROR, "taken twice: by both waits");
        assert_eq!(loader.dos_release_mutex_sem(0, m2), ERROR_NOT_OWNER);
    }

    /// Wait until `h` (of `kind`) has `n` blocked threads.
    fn wait_for_waiters(loader: &Loader, kind: super::SemKind, h: u32, n: u32) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let w = {
                let sm = loader.shared.sem_mgr.lock_or_recover();
                match kind {
                    super::SemKind::Event => sm.get_event(h).unwrap().0.lock_or_recover().waiters,
                    super::SemKind::Mutex => sm.get_mutex(h).unwrap().0.lock_or_recover().waiters,
                    super::SemKind::MuxWait => sm.get_mux(h).unwrap().lock_or_recover().waiters,
                }
            };
            if w == n { return; }
            assert!(std::time::Instant::now() < deadline, "no waiter came");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    #[test]
    fn test_event_postone_and_autoreset() {
        let loader = Loader::new_mock();
        assert_eq!(loader.dos_create_event_sem(0, PH, 0x0002, 0), ERROR_INVALID_PARAMETER);
        assert_eq!(loader.dos_create_event_sem(0, PH, DCE_POSTONE | DC_SEM_SHARED, 0), NO_ERROR);
        let one = loader.guest_read::<u32>(PH).unwrap();
        assert_eq!(loader.dos_create_event_sem(0, PH, DCE_AUTORESET, 0), NO_ERROR);
        let auto = loader.guest_read::<u32>(PH).unwrap();
        let count = |h: u32| { loader.dos_query_event_sem(h, PUL); loader.guest_read::<u32>(PUL).unwrap() };
        // DCE_POSTONE: each post releases one wait.
        assert_eq!(loader.dos_post_event_sem(one), NO_ERROR);
        assert_eq!(loader.dos_post_event_sem(one), ERROR_ALREADY_POSTED);
        assert_eq!(loader.dos_wait_event_sem(one, 0), NO_ERROR);
        assert_eq!(count(one), 0, "reset by the wait, with both posts");
        assert_eq!(loader.dos_wait_event_sem(one, 0), ERROR_TIMEOUT);
        // DCE_AUTORESET: a released wait resets it.
        loader.dos_post_event_sem(auto);
        loader.dos_post_event_sem(auto);
        assert_eq!(loader.dos_wait_event_sem(auto, 0), NO_ERROR);
        assert_eq!(count(auto), 0);
        assert_eq!(loader.dos_wait_event_sem(auto, 0), ERROR_TIMEOUT);
        // A plain event stays posted.
        let plain = new_event(&loader, true);
        assert_eq!(loader.dos_wait_event_sem(plain, 0), NO_ERROR);
        assert_eq!(count(plain), 1);
        // In a muxwait list the event that ends the wait takes its post.
        let any = new_mux(&loader, &[(one, 1), (auto, 2)], DCMW_WAIT_ANY);
        loader.dos_post_event_sem(auto);
        assert_eq!(loader.dos_wait_mux_wait_sem(0, any, 0, PUL), NO_ERROR);
        assert_eq!(loader.guest_read::<u32>(PUL), Some(2));
        assert_eq!(loader.dos_wait_mux_wait_sem(0, any, 0, PUL), ERROR_TIMEOUT);
    }

    /// Threads that wait for `ev`: how many a post released, seen when
    /// `at_least` have come back and no more did for a while.
    fn released(done: &std::sync::atomic::AtomicU32, at_least: u32) -> u32 {
        use std::sync::atomic::Ordering::SeqCst;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while done.load(SeqCst) < at_least {
            assert!(std::time::Instant::now() < deadline, "only {} released", done.load(SeqCst));
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
        done.load(SeqCst)
    }

    /// One post of a `DCE_AUTORESET` event releases every thread that
    /// waits, of a `DCE_POSTONE` one a single thread; both are reset at
    /// once (ADR-0247 decision 7).
    #[test]
    fn a_post_releases_all_or_one_and_resets() {
        let loader = Loader::new_mock();
        let done = std::sync::atomic::AtomicU32::new(0);
        for (flags, per_post) in [(DCE_AUTORESET, 3), (DCE_POSTONE, 1)] {
            done.store(0, std::sync::atomic::Ordering::SeqCst);
            assert_eq!(loader.dos_create_event_sem(0, PH, flags, 0), NO_ERROR);
            let ev = loader.guest_read::<u32>(PH).unwrap();
            std::thread::scope(|s| {
                for _ in 0..3 {
                    s.spawn(|| {
                        assert_eq!(loader.dos_wait_event_sem(ev, u32::MAX), NO_ERROR);
                        done.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    });
                }
                wait_for_waiters(&loader, super::SemKind::Event, ev, 3);
                let mut out = 0;
                while out < 3 {
                    assert_eq!(loader.dos_post_event_sem(ev), NO_ERROR, "reset by the post before");
                    out += per_post;
                    assert_eq!(released(&done, out), out, "flags {flags:#x}");
                }
            });
            assert_eq!(loader.dos_wait_event_sem(ev, 0), ERROR_TIMEOUT, "nothing is left of the posts");
        }
        // Posts faster than the threads run: each has a thread of its own.
        assert_eq!(loader.dos_create_event_sem(0, PH, DCE_POSTONE, 0), NO_ERROR);
        let ev = loader.guest_read::<u32>(PH).unwrap();
        std::thread::scope(|s| {
            for _ in 0..3 { s.spawn(|| assert_eq!(loader.dos_wait_event_sem(ev, u32::MAX), NO_ERROR)); }
            wait_for_waiters(&loader, super::SemKind::Event, ev, 3);
            for _ in 0..3 { assert_eq!(loader.dos_post_event_sem(ev), NO_ERROR); }
        });
        assert_eq!(loader.dos_wait_event_sem(ev, 0), ERROR_TIMEOUT);
    }

    /// A post that released a thread which left for another reason is kept.
    #[test]
    fn a_post_nobody_took_is_not_lost() {
        let mut e = super::super::ipc::EventSemaphore::new(false, DCE_POSTONE);
        e.waiters = 1;
        assert_eq!(e.post(), NO_ERROR);
        assert!(!e.posted());
        e.waiters = 0;
        super::super::ipc::Waiters::left(&mut e);
        assert!(e.take(), "the next wait gets it");
        assert!(!e.take());
    }

    /// A muxwait list sees the post of a `DCE_AUTORESET` event that other
    /// threads waited for too, though it is reset when the list looks.
    #[test]
    fn a_muxwait_sees_a_post_that_was_reset() {
        let loader = Loader::new_mock();
        assert_eq!(loader.dos_create_event_sem(0, PH, DCE_AUTORESET, 0), NO_ERROR);
        let ev = loader.guest_read::<u32>(PH).unwrap();
        for attr in [DCMW_WAIT_ANY, DCMW_WAIT_ALL] {
            let mux = new_mux(&loader, &[(ev, 9)], attr);
            std::thread::scope(|s| {
                let on_event = s.spawn(|| loader.dos_wait_event_sem(ev, 10_000));
                let on_mux = s.spawn(|| loader.dos_wait_mux_wait_sem(1, mux, 10_000, 0));
                wait_for_waiters(&loader, super::SemKind::Event, ev, 1);
                wait_for_waiters(&loader, super::SemKind::MuxWait, mux, 1);
                assert_eq!(loader.dos_post_event_sem(ev), NO_ERROR);
                assert_eq!((on_event.join().unwrap(), on_mux.join().unwrap()), (NO_ERROR, NO_ERROR));
            });
        }
    }

    /// A name and a handle, or a flag a mutex does not have, are refused.
    #[test]
    fn a_semaphore_is_opened_by_name_or_by_handle() {
        let loader = Loader::new_mock();
        let name = put_name(&loader, "\\SEM32\\BOTH");
        assert_eq!(loader.dos_create_event_sem(name, PH, 0, 0), NO_ERROR);
        let ev = loader.guest_read::<u32>(PH).unwrap();
        assert_eq!(loader.dos_open_event_sem(name, PH), ERROR_INVALID_PARAMETER, "the handle's place is not 0");
        assert_eq!(loader.guest_read::<u32>(PH), Some(ev));
        assert_eq!(loader.dos_close_event_sem(ev), NO_ERROR);
        assert_eq!(loader.dos_close_event_sem(ev), ERROR_INVALID_HANDLE, "it was not opened once more");
        // Nor while a thread waits on it (review of round 6c).
        loader.guest_write::<u32>(PH, 0).unwrap();
        assert_eq!(loader.dos_create_event_sem(name, PH, 0, 0), NO_ERROR);
        let ev = loader.guest_read::<u32>(PH).unwrap();
        std::thread::scope(|s| {
            s.spawn(|| assert_eq!(loader.dos_wait_event_sem(ev, 10_000), NO_ERROR));
            wait_for_waiters(&loader, super::SemKind::Event, ev, 1);
            assert_eq!(loader.dos_open_event_sem(name, PH), ERROR_INVALID_PARAMETER);
            assert_eq!(loader.dos_post_event_sem(ev), NO_ERROR);
        });
        assert_eq!((loader.dos_close_event_sem(ev), loader.dos_close_event_sem(ev)), (NO_ERROR, ERROR_INVALID_HANDLE));
        assert_eq!(loader.dos_create_mutex_sem(1, 0, PH, DCE_POSTONE, 0), ERROR_INVALID_PARAMETER, "an event's flag");
    }

    #[test]
    fn test_mutex_owner_died() {
        let loader = Loader::new_mock();
        let m = new_mutex(&loader, Some(3));
        assert_eq!(loader.dos_request_mutex_sem(3, m, 0), NO_ERROR);
        assert_eq!(loader.shared.sem_mgr.lock_or_recover().owner_ended(4, 4), 0, "not the owner");
        assert_eq!(loader.shared.sem_mgr.lock_or_recover().owner_ended(3, 3), 1);
        const PPID: u32 = 0x2010;
        const PTID: u32 = 0x2014;
        assert_eq!(loader.dos_query_mutex_sem(m, PPID, PTID, PUL), ERROR_SEM_OWNER_DIED);
        assert_eq!(loader.guest_read::<u32>(PTID), Some(3), "the dead owner");
        assert_eq!(loader.guest_read::<u32>(PUL), Some(2), "and its requests");
        // A new thread on the dead owner's vCPU does not own it.
        assert_eq!(loader.dos_release_mutex_sem(3, m), ERROR_NOT_OWNER);
        // The next request gets it, once with ERROR_SEM_OWNER_DIED.
        assert_eq!(loader.dos_request_mutex_sem(5, m, 0), ERROR_SEM_OWNER_DIED);
        assert_eq!(loader.dos_query_mutex_sem(m, PPID, PTID, PUL), NO_ERROR);
        assert_eq!((loader.guest_read::<u32>(PTID), loader.guest_read::<u32>(PUL)), (Some(5), Some(1)));
        assert_eq!(loader.dos_request_mutex_sem(5, m, 0), NO_ERROR);
        assert_eq!(loader.dos_release_mutex_sem(5, m), NO_ERROR);
        assert_eq!(loader.dos_release_mutex_sem(5, m), NO_ERROR);
        // Muxwait lists of mutexes report it too.
        let (m1, m2) = (new_mutex(&loader, Some(6)), new_mutex(&loader, Some(7)));
        let all = new_mux(&loader, &[(m1, 1), (m2, 2)], DCMW_WAIT_ALL);
        loader.shared.sem_mgr.lock_or_recover().owner_ended(6, 6);
        const PC: u32 = 0x2020;
        const PBUF: u32 = 0x2100;
        loader.guest_write::<u32>(PC, 2).unwrap();
        assert_eq!(loader.dos_query_mux_wait_sem(all, PC, PBUF, PUL), ERROR_SEM_OWNER_DIED);
        assert_eq!(loader.guest_read::<u32>(PBUF + 8), Some(m2), "the records all the same");
        assert_eq!(loader.dos_wait_mux_wait_sem(0, all, 0, PUL), ERROR_TIMEOUT, "m2 still owned");
        assert_eq!(loader.dos_release_mutex_sem(7, m2), NO_ERROR);
        assert_eq!(loader.dos_wait_mux_wait_sem(0, all, 0, PUL), ERROR_SEM_OWNER_DIED);
        assert_eq!(loader.guest_read::<u32>(PUL), Some(2));
        assert_eq!(loader.dos_release_mutex_sem(0, m1), NO_ERROR, "taken all the same");
    }

    #[test]
    fn test_owner_died_wakes_a_waiter() {
        let loader = Loader::new_mock();
        let m = new_mutex(&loader, Some(3));
        std::thread::scope(|s| {
            let waiter = s.spawn(|| loader.dos_request_mutex_sem(4, m, u32::MAX));
            wait_for_waiters(&loader, super::SemKind::Mutex, m, 1);
            assert_eq!(loader.dos_close_mutex_sem(m), ERROR_SEM_BUSY);
            loader.shared.sem_mgr.lock_or_recover().owner_ended(3, 3);
            assert_eq!(waiter.join().unwrap(), ERROR_SEM_OWNER_DIED);
        });
        assert_eq!(loader.dos_release_mutex_sem(4, m), NO_ERROR);
        assert_eq!(loader.dos_close_mutex_sem(m), NO_ERROR, "an owned mutex closes");
    }

    #[test]
    fn test_close_busy_while_a_thread_waits() {
        let loader = Loader::new_mock();
        let ev = new_event(&loader, false);
        let mux = new_mux(&loader, &[(ev, 9)], DCMW_WAIT_ANY);
        std::thread::scope(|s| {
            let on_event = s.spawn(|| loader.dos_wait_event_sem(ev, u32::MAX));
            let on_mux = s.spawn(|| {
                let rc = loader.dos_wait_mux_wait_sem(1, mux, u32::MAX, 0);
                (rc, std::time::Instant::now())
            });
            wait_for_waiters(&loader, super::SemKind::Event, ev, 1);
            wait_for_waiters(&loader, super::SemKind::MuxWait, mux, 1);
            assert_eq!(loader.dos_close_event_sem(ev), ERROR_SEM_BUSY);
            assert_eq!(loader.dos_close_mux_wait_sem(mux), ERROR_SEM_BUSY);
            let posted = std::time::Instant::now();
            assert_eq!(loader.dos_post_event_sem(ev), NO_ERROR);
            assert_eq!(on_event.join().unwrap(), NO_ERROR);
            let (rc, woke) = on_mux.join().unwrap();
            assert_eq!(rc, NO_ERROR);
            assert!(woke.duration_since(posted) < std::time::Duration::from_secs(5));
        });
        assert_eq!(loader.dos_close_mux_wait_sem(mux), NO_ERROR);
        assert_eq!(loader.dos_close_event_sem(ev), NO_ERROR);
    }

    /// ADR-0193 rule 1: a close racing a thread that is starting to wait
    /// either sees the waiter (ERROR_SEM_BUSY) or happens first (the
    /// waiter finds no semaphore); never a waiter left on a deleted one
    /// until its timeout.
    #[test]
    fn a_close_racing_a_new_waiter_never_strands_it() {
        let loader = Loader::new_mock();
        for _ in 0..200 {
            let ev = new_event(&loader, false);
            std::thread::scope(|s| {
                let waiter = s.spawn(|| loader.dos_wait_event_sem(ev, 2000));
                let started = std::time::Instant::now();
                match loader.dos_close_event_sem(ev) {
                    ERROR_SEM_BUSY => {
                        assert_eq!(loader.dos_post_event_sem(ev), NO_ERROR);
                        assert_eq!(waiter.join().unwrap(), NO_ERROR);
                        assert_eq!(loader.dos_close_event_sem(ev), NO_ERROR);
                    }
                    NO_ERROR => {
                        let rc = waiter.join().unwrap();
                        assert_eq!(rc, ERROR_INVALID_HANDLE, "the waiter found it gone");
                        assert!(started.elapsed() < std::time::Duration::from_millis(1500), "not stranded until its timeout");
                    }
                    other => panic!("close: {other}"),
                }
            });
        }
    }

    #[test]
    fn test_wait_all_mutexes_woken_by_release() {
        let loader = Loader::new_mock();
        let (m1, m2) = (new_mutex(&loader, Some(3)), new_mutex(&loader, Some(4)));
        let all = new_mux(&loader, &[(m1, 1), (m2, 2)], DCMW_WAIT_ALL);
        std::thread::scope(|s| {
            let waiter = s.spawn(|| loader.dos_wait_mux_wait_sem(5, all, u32::MAX, 0));
            wait_for_waiters(&loader, super::SemKind::MuxWait, all, 1);
            assert_eq!(loader.dos_release_mutex_sem(3, m1), NO_ERROR);
            assert_eq!(loader.dos_release_mutex_sem(4, m2), NO_ERROR);
            assert_eq!(waiter.join().unwrap(), NO_ERROR);
        });
        assert_eq!(loader.dos_release_mutex_sem(5, m1), NO_ERROR);
        assert_eq!(loader.dos_release_mutex_sem(5, m2), NO_ERROR);
    }

    // ── Queue ─────────────────────────────────────────────────────────────────

    #[test]
    fn test_dos_queue_create_write_query_read_close() {
        let loader = Loader::new_mock();
        let phq = 0x2000u32;
        loader.guest_write_bytes(0x3000, b"\\QUEUES\\TEST\0").unwrap();
        assert_eq!(loader.dos_create_queue(phq, 0, 0x3000), 0);
        let hq = loader.guest_read::<u32>(phq).unwrap();
        assert_ne!(hq, 0);

        // Write 3-byte payload
        loader.guest_write_bytes(0x4000, b"xyz").unwrap();
        assert_eq!(loader.dos_write_queue(hq, 0, 3, 0x4000, 0), 0);

        // Query count → 1
        let pcb = 0x5000u32;
        assert_eq!(loader.dos_query_queue(hq, pcb), 0);
        assert_eq!(loader.guest_read::<u32>(pcb), Some(1));

        // Read queue (wait=1 IO_WAIT, but item already present)
        let pcb_len = 0x6000u32;
        let ppbuf   = 0x6004u32;
        assert_eq!(loader.dos_read_queue(hq, 0, pcb_len, ppbuf, 0, 0, 0, 0), 0, "DCWW_WAIT with an element");
        assert_eq!(loader.guest_read::<u32>(pcb_len), Some(3)); // 3 bytes

        // Queue now empty — NOWAIT read must return 342 (ERROR_QUE_EMPTY)
        assert_eq!(loader.dos_read_queue(hq, 0, pcb_len, ppbuf, 0, 1, 0, 0), 87, "DCWW_NOWAIT without a semaphore");
        loader.guest_write::<u32>(0x7000, 0).unwrap();
        assert_eq!(loader.dos_create_event_sem(0, 0x7000, 0, 0), NO_ERROR);
        let hev = loader.guest_read::<u32>(0x7000).unwrap();
        assert_eq!(loader.dos_read_queue(hq, 0, pcb_len, ppbuf, 0, 1, 0, hev), 342, "DCWW_NOWAIT on an empty queue");

        assert_eq!(loader.dos_close_queue(hq), 0);
    }

    /// The semaphore of a DosReadQueue or DosPeekQueue that does not wait
    /// (ADR-0247): each new element posts the first one given, no other is
    /// taken, and a call refused for its places keeps none.
    #[test]
    fn a_queue_posts_the_semaphore_its_reader_gave() {
        let l = Loader::new_mock();
        l.guest_write_bytes(0x3000, b"\\QUEUES\\POSTS\0").unwrap();
        assert_eq!(l.dos_create_queue(0x2000, QUE_PRIORITY, 0x3000), NO_ERROR);
        let hq = l.guest_read::<u32>(0x2000).unwrap();
        let event = || {
            l.guest_write::<u32>(0x7000, 0).unwrap();
            assert_eq!(l.dos_create_event_sem(0, 0x7000, 0, 0), NO_ERROR);
            l.guest_read::<u32>(0x7000).unwrap()
        };
        let posts = |hev| {
            let rc = l.dos_reset_event_sem(hev, 0x7000);
            assert!(rc == NO_ERROR || rc == ERROR_ALREADY_RESET);
            l.guest_read::<u32>(0x7000).unwrap()
        };
        let read = |wait, hev| l.dos_read_queue(hq, 0, 0x6000, 0x6004, 0, wait, 0x6008, hev);
        let peek = |after, wait, hev| {
            l.guest_write::<u32>(0x600C, after).unwrap();
            l.dos_peek_queue(hq, 0, 0x6000, 0x6004, 0x600C, wait, 0, hev)
        };
        let (first, other) = (event(), event());
        assert_eq!(l.dos_write_queue(hq, 0, 1, 0x4000, 99), NO_ERROR);
        assert_eq!(l.dos_read_queue(hq, 0, 0xFFFF_FFF0, 0x6004, 0, 1, 0, other), ERROR_INVALID_PARAMETER);
        assert_eq!((posts(other), posts(first)), (0, 0));
        assert_eq!((read(1, first), l.guest_read::<u8>(0x6008)), (NO_ERROR, Some(15)), "a priority of 99 is 15");
        assert_eq!((peek(0, 1, other), read(1, other), read(1, 0)), (87, 87, 87), "always the same one");
        assert_eq!((read(2, first), peek(0, 2, first)), (ERROR_QUE_INVALID_WAIT, ERROR_QUE_INVALID_WAIT));
        assert_eq!((read(1, first), peek(0, 1, first)), (ERROR_QUE_EMPTY, ERROR_QUE_EMPTY));
        for _ in 0..2 { assert_eq!(l.dos_write_queue(hq, 0, 1, 0x4000, 0), NO_ERROR); }
        assert_eq!((posts(first), posts(other)), (2, 0));
        // Past the last element nothing waits: the queue is not empty.
        assert_eq!((peek(0, 0, 0), peek(l.guest_read::<u32>(0x600C).unwrap(), 0, 0)), (NO_ERROR, NO_ERROR));
        assert_eq!(peek(l.guest_read::<u32>(0x600C).unwrap(), 0, 0), ERROR_QUE_PREV_AT_END);
        assert_eq!(l.dos_close_event_sem(first), NO_ERROR);
        assert_eq!(l.dos_write_queue(hq, 0, 1, 0x4000, 0), NO_ERROR, "with its semaphore gone");
        // The queue takes another in its place, but not from a call that fails.
        let gone = |hev| l.dos_read_queue(hq, 0, 0x6000, 0x6004, 0xFFFF, 1, 0x6008, hev);
        assert_eq!(gone(event()), ERROR_QUE_ELEMENT_NOT_EXIST);
        assert_eq!((read(1, other), read(1, first), read(1, event())), (NO_ERROR, 87, 87));
    }

    /// ADR-0193 rule 1: DosCloseQueue wakes a reader blocked on the queue,
    /// which returns ERROR_QUE_INVALID_HANDLE at once.
    #[test]
    fn closing_a_queue_wakes_its_reader() {
        let loader = Loader::new_mock();
        let phq = 0x2000u32;
        loader.guest_write_bytes(0x3000, b"\\QUEUES\\CLOSEWAKE\0").unwrap();
        assert_eq!(loader.dos_create_queue(phq, 0, 0x3000), NO_ERROR);
        let hq = loader.guest_read::<u32>(phq).unwrap();
        std::thread::scope(|s| {
            let reader = s.spawn(|| loader.dos_read_queue(hq, 0, 0x6000, 0x6004, 0, 0, 0, 0));
            std::thread::sleep(std::time::Duration::from_millis(50));
            let closed = std::time::Instant::now();
            assert_eq!(loader.dos_close_queue(hq), NO_ERROR);
            assert_eq!(reader.join().unwrap(), ERROR_QUE_INVALID_HANDLE);
            assert!(closed.elapsed() < std::time::Duration::from_secs(2));
        });
    }

    /// ADR-0193 rule 6: an element is not taken off the queue for a reader
    /// whose output pointer cannot be written.
    #[test]
    fn a_queue_element_stays_when_the_reader_cannot_receive_it() {
        let loader = Loader::new_mock();
        let phq = 0x2000u32;
        loader.guest_write_bytes(0x3000, b"\\QUEUES\\KEEPIT\0").unwrap();
        assert_eq!(loader.dos_create_queue(phq, 0, 0x3000), NO_ERROR);
        let hq = loader.guest_read::<u32>(phq).unwrap();
        assert_eq!(loader.dos_write_queue(hq, 0, 3, 0x4000, 0), NO_ERROR);
        // Past the end of guest memory: no write lands there.
        let unwritable = 0xFFFF_FFF0;
        assert_eq!(loader.dos_read_queue(hq, 0, unwritable, 0x6004, 0, 0, 0, 0), ERROR_INVALID_PARAMETER);
        assert_eq!(loader.dos_query_queue(hq, 0x5000), NO_ERROR);
        assert_eq!(loader.guest_read::<u32>(0x5000), Some(1), "still there");
        assert_eq!(loader.dos_read_queue(hq, 0, 0x6000, 0x6004, 0, 0, 0, 0), NO_ERROR);
        assert_eq!(loader.dos_close_queue(hq), NO_ERROR);
    }

    /// ADR-0244: DosOpenQueue with a place it cannot write closed the
    /// program's own queue, which has one handle however often it is opened.
    #[test]
    fn a_failed_open_leaves_the_programs_own_queue() {
        let loader = Loader::new_mock();
        loader.guest_write_bytes(0x3000, b"\\QUEUES\\STAYS\0").unwrap();
        assert_eq!(loader.dos_create_queue(0x2000, 0, 0x3000), NO_ERROR);
        let hq = loader.guest_read::<u32>(0x2000).unwrap();
        for (ppid, phq) in [(0x5000, 0xFFFF_FFF0), (0xFFFF_FFF0, 0x5000)] {
            assert_eq!(loader.dos_open_queue(ppid, phq, 0x3000), ERROR_INVALID_PARAMETER);
            assert_eq!(loader.dos_query_queue(hq, 0x5000), NO_ERROR, "it is still open");
        }
        assert_eq!(loader.dos_open_queue(0x5000, 0x5004, 0x3000), NO_ERROR);
        assert_eq!(loader.guest_read::<u32>(0x5004), Some(hq));
    }

    /// A queue holds at most MAX_QUEUE_ITEMS elements (security audit
    /// 2026-11-25): a writer nobody reads cannot fill the session.
    #[test]
    fn a_queue_holds_a_bounded_number_of_elements() {
        let loader = Loader::new_mock();
        loader.guest_write_bytes(0x3000, b"\\QUEUES\\FULL\0").unwrap();
        assert_eq!(loader.dos_create_queue(0x2000, 0, 0x3000), 0);
        let hq = loader.guest_read::<u32>(0x2000).unwrap();
        for _ in 0..super::super::ipc::MAX_QUEUE_ITEMS {
            assert_eq!(loader.dos_write_queue(hq, 0, 1, 0x4000, 0), 0);
        }
        assert_eq!(loader.dos_write_queue(hq, 0, 1, 0x4000, 0), ERROR_QUE_NO_MEMORY);
        assert_eq!(loader.dos_close_queue(hq), 0);
    }

    // ── DosSleep ─────────────────────────────────────────────────────────────

    #[test]
    fn test_dos_sleep_zero_returns_immediately() {
        let loader = Loader::new_mock();
        assert_eq!(loader.dos_sleep(0), 0);
    }

    // ── DosQueryDBCSEnv / dos_query_dbcs_env ─────────────────────────────────

    #[test]
    fn test_dos_query_dbcs_env_sbcs_writes_terminator() {
        // Default codepage is CP437 (SBCS) — vector is just (0,0).
        let loader = Loader::new_mock();
        let buf = 0x5000u32;
        assert_eq!(loader.dos_query_dbcs_env(2, 0, buf), 0);
        assert_eq!(loader.guest_read::<u8>(buf),     Some(0x00));
        assert_eq!(loader.guest_read::<u8>(buf.wrapping_add(1)), Some(0x00));
    }

    #[test]
    fn test_dos_query_dbcs_env_cp932_writes_two_ranges() {
        let loader = Loader::new_mock();
        // Set active codepage to CP932 (Shift-JIS).
        loader.shared.active_codepage.store(932, Ordering::Relaxed);
        let buf = 0x5000u32;
        // CP932 has 2 ranges → needs 6 bytes.
        assert_eq!(loader.dos_query_dbcs_env(6, 0, buf), 0);
        // Range 1: (0x81, 0x9F)
        assert_eq!(loader.guest_read::<u8>(buf),     Some(0x81));
        assert_eq!(loader.guest_read::<u8>(buf.wrapping_add(1)), Some(0x9F));
        // Range 2: (0xE0, 0xFC)
        assert_eq!(loader.guest_read::<u8>(buf.wrapping_add(2)), Some(0xE0));
        assert_eq!(loader.guest_read::<u8>(buf.wrapping_add(3)), Some(0xFC));
        // Terminator
        assert_eq!(loader.guest_read::<u8>(buf.wrapping_add(4)), Some(0x00));
        assert_eq!(loader.guest_read::<u8>(buf.wrapping_add(5)), Some(0x00));
    }

    #[test]
    fn test_dos_query_dbcs_env_cp936_writes_one_range() {
        let loader = Loader::new_mock();
        loader.shared.active_codepage.store(936, Ordering::Relaxed);
        let buf = 0x5000u32;
        // CP936 has 1 range → needs 4 bytes.
        assert_eq!(loader.dos_query_dbcs_env(4, 0, buf), 0);
        assert_eq!(loader.guest_read::<u8>(buf),     Some(0x81));
        assert_eq!(loader.guest_read::<u8>(buf.wrapping_add(1)), Some(0xFE));
        assert_eq!(loader.guest_read::<u8>(buf.wrapping_add(2)), Some(0x00));
        assert_eq!(loader.guest_read::<u8>(buf.wrapping_add(3)), Some(0x00));
    }

    #[test]
    fn test_dos_query_dbcs_env_short_buffer_gets_what_fits() {
        let loader = Loader::new_mock();
        loader.shared.active_codepage.store(932, Ordering::Relaxed);
        let buf = 0x5000u32;
        loader.guest_write_bytes(buf, &[0xEE; 6]).unwrap();
        // CP932 needs 6 bytes; supply only 4: the first range and the start
        // of the second, in order, and nothing past cb.
        assert_eq!(loader.dos_query_dbcs_env(4, 0, buf), ERROR_NLS_TABLE_TRUNCATED);
        let got = loader.guest_read_bytes(buf, 6).unwrap();
        assert_eq!(got, [0x81, 0x9F, 0xE0, 0xFC, 0xEE, 0xEE]);
    }

    #[test]
    fn test_dos_query_dbcs_env_null_buf_is_invalid() {
        let loader = Loader::new_mock();
        assert_eq!(loader.dos_query_dbcs_env(256, 0, 0), ERROR_INVALID_PARAMETER);
    }

    #[test]
    fn test_nls_calls_follow_the_countrycode_codepage() {
        // COUNTRYCODE { country, codepage }: a non-zero codepage is used
        // instead of the process codepage (CP437 here).
        let loader = Loader::new_mock();
        let (pcc, buf) = (0x4000u32, 0x5000u32);
        loader.guest_write::<u32>(pcc, 0).unwrap();
        loader.guest_write::<u32>(pcc.wrapping_add(4), 936).unwrap();
        let codepage = |pcc| loader.nls_request(pcc).map(|(_, cp)| cp);
        assert_eq!(codepage(pcc), Ok(936));
        assert_eq!(loader.dos_query_dbcs_env(4, pcc, buf), NO_ERROR);
        assert_eq!(loader.guest_read::<u8>(buf), Some(0x81));
        // codepage 0 → the process codepage; no COUNTRYCODE likewise.
        loader.guest_write::<u32>(pcc.wrapping_add(4), 0).unwrap();
        assert_eq!(codepage(pcc), Ok(437));
        assert_eq!(codepage(0), Ok(437));
        // One at the top of the address space does not wrap, nor count as none.
        assert_eq!(codepage(u32::MAX - 1), Err(ERROR_INVALID_PARAMETER));
        // UTF-8 can be asked about without being the program's.
        loader.guest_write::<u32>(pcc.wrapping_add(4), 1208).unwrap();
        assert_eq!(codepage(pcc), Ok(1208));
    }

    #[test]
    fn test_dos_query_collate_returns_256_weights() {
        let loader = Loader::new_mock();
        let (buf, pcch) = (0x5000u32, 0x4800u32);
        assert_eq!(loader.dos_query_collate(256, 0, buf, pcch), NO_ERROR);
        assert_eq!(loader.guest_read::<u32>(pcch), Some(256));
        let table = loader.guest_read_bytes(buf, 256).unwrap();
        assert_eq!(table, crate::loader::codepage::collate_table(437));
        assert_eq!(table[b'a' as usize], table[b'A' as usize], "case-blind letters");
    }

    #[test]
    fn test_dos_query_collate_short_buffer_is_truncated() {
        let loader = Loader::new_mock();
        let (buf, pcch) = (0x5000u32, 0x4800u32);
        loader.guest_write::<u8>(buf.wrapping_add(16), 0xEE).unwrap();
        assert_eq!(loader.dos_query_collate(16, 0, buf, pcch), ERROR_NLS_TABLE_TRUNCATED);
        assert_eq!(loader.guest_read::<u32>(pcch), Some(16));
        assert_eq!(loader.guest_read::<u8>(buf.wrapping_add(16)), Some(0xEE), "nothing past cb");
        assert_eq!(loader.dos_query_collate(256, 0, 0, pcch), ERROR_INVALID_PARAMETER);
    }

    // ── Handle redirection (DosDupHandle) ────────────────────────────────────

    /// A mock loader whose drive C: is a fresh temporary directory, in SDL
    /// text mode (console output goes to the VIO buffer, not the test's
    /// standard output).
    fn loader_with_drive_c() -> (Loader, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let loader = Loader::new_mock();
        loader.shared.use_sdl_text.store(true, Ordering::Relaxed);
        loader.shared.drive_mgr.lock_or_recover().mount(2,
            Box::new(super::super::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).unwrap()));
        (loader, dir)
    }

    const NAME: u32 = 0x4000;
    const PHF: u32 = 0x4100;
    const PACTION: u32 = 0x4104;
    const PNEW: u32 = 0x4108;
    const TEXT: u32 = 0x4200;
    const PACTUAL: u32 = 0x4300;

    /// DosOpen of `name` for writing, created or replaced.
    fn create(loader: &Loader, name: &str) -> u32 {
        loader.guest_write_bytes(NAME, name.as_bytes()).unwrap();
        loader.guest_write::<u8>(NAME + name.len() as u32, 0).unwrap();
        // OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS, write-only, deny none.
        assert_eq!(loader.dos_open(NAME, PHF, PACTION, 0x12, 0x41), 0);
        loader.guest_read::<u32>(PHF).unwrap()
    }

    fn write(loader: &Loader, hf: u32, text: &[u8]) -> u32 {
        loader.guest_write_bytes(TEXT, text).unwrap();
        loader.dos_write(hf, TEXT, text.len() as u32, PACTUAL)
    }

    fn dup(loader: &Loader, old: u32, new: u32) -> (u32, u32) {
        loader.guest_write::<u32>(PNEW, new).unwrap();
        let rc = loader.dos_dup_handle(old, PNEW);
        (rc, loader.guest_read::<u32>(PNEW).unwrap())
    }

    /// DosOpen of an existing `name` (`OPEN_ACTION_OPEN_IF_EXISTS`) with
    /// open mode `mode`: its result code and handle.
    fn open_existing(loader: &Loader, name: &str, mode: u32) -> (u32, u32) {
        loader.guest_write_bytes(NAME, name.as_bytes()).unwrap();
        loader.guest_write::<u8>(NAME + name.len() as u32, 0).unwrap();
        let rc = loader.dos_open(NAME, PHF, PACTION, 0x01, mode);
        (rc, loader.guest_read::<u32>(PHF).unwrap())
    }

    /// Review of round forty-eight: a file duplicated onto a pipe's number
    /// takes it in one step; a pipe another thread makes meanwhile gets
    /// another number (before, the number could be a file and a pipe).
    #[test]
    fn a_duplicate_takes_a_pipes_number_in_one_step() {
        use super::super::managers::{PipeHandle, PipeObject};
        const DUPLICATES: usize = 5000;
        /// Threads that make and close pipes meanwhile.
        const PIPE_MAKERS: usize = 3;
        let (loader, _dir) = loader_with_drive_c();
        let file = create(&loader, "C:\\F.TXT");
        let null = std::sync::Arc::new(std::fs::File::open("/dev/null").expect("/dev/null"));
        let pipe = || PipeHandle { obj: PipeObject::Host(null.clone()), fh_state: 0 };
        let done = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|s| {
            for _ in 0..PIPE_MAKERS {
                s.spawn(|| while !done.load(Ordering::Relaxed) {
                    let h = loader.add_pipe_handle(pipe()).expect("a handle");
                    loader.close_pipe_handle(h);
                });
            }
            let mut broken = None;
            for _ in 0..DUPLICATES {
                let n = loader.add_pipe_handle(pipe()).expect("a handle");
                let rc = dup(&loader, file, n).0;
                let mut dm = loader.shared.drive_mgr.lock_or_recover();
                broken = dm.check_invariants().err().or_else(|| (rc != NO_ERROR).then(|| format!("rc {rc}")));
                if broken.is_some() { break; }
                dm.close_file(n).expect("the duplicate");
            }
            done.store(true, Ordering::Relaxed);
            assert_eq!(broken, None);
        });
    }

    /// A FIFO on a drive (ADR-0035 addendum): a write-only open waits for a
    /// reader and a read for a writer, in steps a signal ends with
    /// ERROR_INTERRUPT; with the other end there, data goes both ways and
    /// the writer's end reads as the end of data.
    #[test]
    fn a_fifo_on_a_drive_waits_in_steps_a_signal_ends() {
        use super::super::interrupt::{begin_call, end_call};
        use super::super::threads::MAIN_TID;
        use std::io::{Read, Write};
        use std::os::unix::fs::OpenOptionsExt;
        let (loader, dir) = loader_with_drive_c();
        let fifo = dir.path().join("FIFO");
        let c = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: mkfifo with a NUL-terminated path owned here.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        loader.dos_set_signal_exception_focus(SIG_SETFOCUS, 0);

        // No reader: a write-only open waits, and a signal ends it.
        begin_call(MAIN_TID, true);
        loader.post_signal(XCPT_SIGNAL_INTR);
        assert_eq!(open_existing(&loader, "C:\\FIFO", 0x41).0, ERROR_INTERRUPT);
        assert!(end_call(), "made again after the handler");

        // A read open does not wait; its read waits for a writer. (A fresh
        // process: the first signal is held until acknowledged.)
        drop(loader);
        let loader = Loader::new_mock();
        loader.shared.use_sdl_text.store(true, Ordering::Relaxed);
        loader.shared.drive_mgr.lock_or_recover().mount(2,
            Box::new(super::super::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).unwrap()));
        loader.dos_set_signal_exception_focus(SIG_SETFOCUS, 0);
        let (rc, hf) = open_existing(&loader, "C:\\FIFO", 0x40);
        assert_eq!(rc, NO_ERROR, "a read open does not wait for a writer");
        begin_call(MAIN_TID, true);
        loader.post_signal(XCPT_SIGNAL_INTR);
        assert_eq!(loader.dos_read(hf, TEXT, 16, PACTUAL), ERROR_INTERRUPT);
        assert!(end_call());

        // A writer: its data, then the end of data once it has gone.
        let mut writer = std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(&fifo).unwrap();
        writer.write_all(b"hi").unwrap();
        assert_eq!(loader.dos_read(hf, TEXT, 16, PACTUAL), NO_ERROR);
        assert_eq!((loader.guest_read::<u32>(PACTUAL), loader.guest_read_bytes(TEXT, 2)), (Some(2), Some(b"hi".to_vec())));
        drop(writer);
        assert_eq!(loader.dos_read(hf, TEXT, 16, PACTUAL), NO_ERROR);
        assert_eq!(loader.guest_read::<u32>(PACTUAL), Some(0), "the end of data");
        assert_eq!(loader.dos_close(hf), NO_ERROR);

        // With a reader there, a write-only open and its writes go through.
        let mut reader = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(&fifo).unwrap();
        let (rc, hw) = open_existing(&loader, "C:\\FIFO", 0x41);
        assert_eq!(rc, NO_ERROR);
        assert_eq!(write(&loader, hw, b"ok"), NO_ERROR);
        let mut got = [0u8; 2];
        reader.read_exact(&mut got).unwrap();
        assert_eq!(&got, b"ok");
        assert_eq!(loader.dos_close(hw), NO_ERROR);
    }

    /// The redirection a shell does for `echo text > file`: save the console
    /// with DosDupHandle(1, NEW), DosDupHandle(hFile, 1), write, put the
    /// console back with DosDupHandle(saved, 1). The text lands in the file,
    /// the console output after it on the screen.
    #[test]
    fn test_dup_handle_redirects_stdout_to_a_file_and_back() {
        let (loader, dir) = loader_with_drive_c();
        let hf = create(&loader, "C:\\OUT.TXT");
        let (rc, saved) = dup(&loader, 1, NEW_HANDLE_REQUEST);
        assert_eq!(rc, 0);
        assert!(saved >= 3 && saved != hf, "a new handle: {saved}");
        assert_eq!(dup(&loader, hf, 1).0, 0);
        assert_eq!(loader.dos_close(hf), 0, "the file stays open through handle 1");
        assert_eq!(write(&loader, 1, b"hello\r\n"), 0);
        assert_eq!(loader.guest_read::<u32>(PACTUAL), Some(7));
        assert_eq!(dup(&loader, saved, 1).0, 0, "back to the console");
        assert_eq!(loader.dos_close(saved), 0);
        assert_eq!(std::fs::read(dir.path().join("OUT.TXT")).unwrap(), b"hello\r\n");
        assert_eq!(write(&loader, 1, b"Z"), 0);
        let c = loader.shared.console_mgr.lock_or_recover();
        assert_eq!(c.buffer[0].0, 'Z', "console output reaches the screen again");
    }

    /// Duplicated file handles share the file pointer; the file stays open
    /// until the last of them is closed.
    #[test]
    fn test_dup_handle_shares_the_file_pointer() {
        let (loader, dir) = loader_with_drive_c();
        let hf = create(&loader, "C:\\SHARE.TXT");
        let (rc, h2) = dup(&loader, hf, NEW_HANDLE_REQUEST);
        assert_eq!(rc, 0);
        assert_eq!(write(&loader, hf, b"ab"), 0);
        assert_eq!(write(&loader, h2, b"cd"), 0);
        assert_eq!(loader.dos_close(hf), 0);
        assert_eq!(write(&loader, h2, b"ef"), 0, "still open through the duplicate");
        assert_eq!(loader.dos_close(h2), 0);
        assert_eq!(write(&loader, h2, b"x"), ERROR_INVALID_HANDLE);
        assert_eq!(std::fs::read(dir.path().join("SHARE.TXT")).unwrap(), b"abcdef");
    }

    /// DosQueryHType follows the redirection: console = character device
    /// with the console attribute, file = file, pipe = pipe.
    #[test]
    fn test_query_h_type_of_redirected_handles() {
        let (loader, _dir) = loader_with_drive_c();
        let (pt, pa) = (0x4400u32, 0x4404u32);
        assert_eq!(loader.dos_query_h_type(1, pt, pa), 0);
        assert_eq!(loader.guest_read::<u32>(pt), Some(HANDTYPE_DEVICE));
        assert_eq!(loader.guest_read::<u32>(pa), Some(CONSOLE_DEVICE_ATTR));
        let hf = create(&loader, "C:\\T.TXT");
        dup(&loader, hf, 1);
        assert_eq!(loader.dos_query_h_type(1, pt, pa), 0);
        assert_eq!(loader.guest_read::<u32>(pt), Some(HANDTYPE_FILE));
        assert_eq!(loader.dos_create_pipe(0x4500, 0x4504, 0), 0);
        let hw = loader.guest_read::<u32>(0x4504).unwrap();
        dup(&loader, hw, 2);
        assert_eq!(loader.dos_query_h_type(2, pt, pa), 0);
        assert_eq!(loader.guest_read::<u32>(pt), Some(HANDTYPE_PIPE));
        assert_eq!(loader.dos_query_h_type(0x0FFF, pt, pa), ERROR_INVALID_HANDLE);
    }

    /// A read into a buffer the program may not write fails before it
    /// takes the data (security audit 2026-11-25): the next read gets it.
    #[test]
    fn a_read_into_an_unwritable_buffer_takes_nothing() {
        let (loader, _dir) = loader_with_drive_c();
        assert_eq!(loader.dos_create_pipe(0x4500, 0x4504, 0), 0);
        let (hr, hw) = (loader.guest_read::<u32>(0x4500).unwrap(), loader.guest_read::<u32>(0x4504).unwrap());
        assert_eq!(write(&loader, hw, b"piped"), 0);
        let gdt = crate::loader::constants::SYSTEM_AREA_BASE;
        assert_eq!(loader.dos_read(hr, gdt, 5, PACTUAL), ERROR_INVALID_PARAMETER);
        assert_eq!(loader.dos_read(hr, 0x4600, 5, PACTUAL), 0);
        assert_eq!(loader.guest_read::<u32>(PACTUAL), Some(5), "still there");
    }

    /// A pipe duplicated into handle 1 receives DosWrite(1).
    #[test]
    fn test_dup_handle_redirects_stdout_to_a_pipe() {
        let (loader, _dir) = loader_with_drive_c();
        assert_eq!(loader.dos_create_pipe(0x4500, 0x4504, 0), 0);
        let (hr, hw) = (loader.guest_read::<u32>(0x4500).unwrap(), loader.guest_read::<u32>(0x4504).unwrap());
        assert_eq!(dup(&loader, hw, 1).0, 0);
        assert_eq!(write(&loader, 1, b"piped"), 0);
        assert_eq!(loader.dos_read(hr, 0x4600, 5, PACTUAL), 0);
        assert_eq!(loader.guest_read::<u32>(PACTUAL), Some(5));
        let mut got = [0u8; 5];
        for (i, b) in got.iter_mut().enumerate() { *b = loader.guest_read::<u8>(0x4600 + i as u32).unwrap(); }
        assert_eq!(&got, b"piped");
    }

    /// Files and pipes share one handle space: a pipe takes the lowest free
    /// number, a file opened next does not get the same one, closed numbers
    /// are used again, and a second close fails.
    #[test]
    fn test_pipes_and_files_share_small_handle_numbers() {
        let (loader, _dir) = loader_with_drive_c();
        assert_eq!(loader.dos_create_pipe(0x4500, 0x4504, 0), 0);
        let (hr, hw) = (loader.guest_read::<u32>(0x4500).unwrap(), loader.guest_read::<u32>(0x4504).unwrap());
        assert_eq!((hr, hw), (3, 4), "the lowest free numbers");
        loader.guest_write_bytes(0x4700, b"C:\\SHARE.TXT\0").unwrap();
        assert_eq!(loader.dos_open(0x4700, 0x4800, 0x4804, 0x12, 0x42), 0);
        let hf = loader.guest_read::<u32>(0x4800).unwrap();
        assert_eq!(hf, 5, "a file after the pipe");
        assert_eq!(loader.dos_close(hr), 0);
        assert_eq!(loader.dos_close(hr), ERROR_INVALID_HANDLE, "closed twice");
        assert_eq!(loader.dos_create_pipe(0x4500, 0x4504, 0), 0);
        assert_eq!(loader.guest_read::<u32>(0x4500), Some(3), "number 3 used again");
        assert_eq!(loader.guest_read::<u32>(0x4504), Some(6));
        assert_eq!(loader.dos_close(hf), 0);
        assert_eq!(loader.dos_close(hw), 0);
        // A pipe duplicated over a file closes the file.
        assert_eq!(loader.dos_open(0x4700, 0x4800, 0x4804, 0x01, 0x42), 0);
        let hf = loader.guest_read::<u32>(0x4800).unwrap();
        assert_eq!(dup(&loader, 3, hf).0, 0);
        assert_eq!(loader.handle_target(hf), Some(super::HandleTarget::Pipe));
        assert_eq!(loader.dos_create_pipe(0, 0x4504, 0), ERROR_INVALID_PARAMETER);
    }

    /// DosQueryFHState / DosSetFHState on pipe handles: access mode and the
    /// inheritance flag; a duplicate copies the state.
    #[test]
    fn test_pipe_handle_state() {
        let loader = Loader::new_mock();
        assert_eq!(loader.dos_create_pipe(0x4500, 0x4504, 0), 0);
        let (hr, hw) = (loader.guest_read::<u32>(0x4500).unwrap(), loader.guest_read::<u32>(0x4504).unwrap());
        assert_eq!(loader.dos_query_fh_state(hr, 0x4600), 0);
        assert_eq!(loader.guest_read::<u32>(0x4600), Some(OPEN_ACCESS_READONLY));
        assert_eq!(loader.dos_query_fh_state(hw, 0x4600), 0);
        assert_eq!(loader.guest_read::<u32>(0x4600), Some(OPEN_ACCESS_WRITEONLY));
        // Only the settable flags may be given; the access mode stays.
        assert_eq!(loader.dos_set_fh_state(hw, OPEN_FLAGS_NOINHERIT | OPEN_ACCESS_READWRITE), ERROR_INVALID_PARAMETER);
        assert_eq!(loader.dos_set_fh_state(hw, OPEN_FLAGS_NOINHERIT), 0);
        assert_eq!(loader.dos_query_fh_state(hw, 0x4600), 0);
        assert_eq!(loader.guest_read::<u32>(0x4600), Some(OPEN_ACCESS_WRITEONLY | OPEN_FLAGS_NOINHERIT));
        assert_eq!(dup(&loader, hw, 9).0, ERROR_INVALID_TARGET_HANDLE, "9 is no open handle");
        let (rc, second) = dup(&loader, hw, NEW_HANDLE_REQUEST);
        assert_eq!((rc, loader.dos_query_fh_state(second, 0x4600)), (0, 0));
        // Neither end does the other's work.
        assert_eq!(write(&loader, hr, b"x"), ERROR_ACCESS_DENIED);
        assert_eq!(loader.dos_read(hw, TEXT, 1, PACTUAL), ERROR_ACCESS_DENIED);
        assert_eq!(loader.guest_read::<u32>(0x4600), Some(OPEN_ACCESS_WRITEONLY | OPEN_FLAGS_NOINHERIT));
        // Only the read end is passed to a child (both write handles are not).
        let spec = loader.child_handles(true).spec();
        assert!(spec.starts_with(&format!("{hr},")) && !spec.contains(';'), "{spec}");
    }

    /// DosClose(1) closes standard output: writes fail until something is
    /// duplicated into it again.
    #[test]
    fn test_closed_standard_handle_until_duplicated_into() {
        let (loader, _dir) = loader_with_drive_c();
        let (_, saved) = dup(&loader, 1, NEW_HANDLE_REQUEST);
        assert_eq!(loader.dos_close(1), 0);
        assert_eq!(write(&loader, 1, b"x"), ERROR_INVALID_HANDLE);
        assert_eq!(write(&loader, saved, b"y"), 0, "the duplicate still writes to the screen");
        assert_eq!(dup(&loader, saved, 1).0, 0);
        assert_eq!(write(&loader, 1, b"z"), 0);
        let c = loader.shared.console_mgr.lock_or_recover();
        assert_eq!((c.buffer[0].0, c.buffer[1].0), ('y', 'z'));
    }

    #[test]
    fn test_dup_handle_rejects_unknown_handles() {
        let (loader, _dir) = loader_with_drive_c();
        assert_eq!(dup(&loader, 0x0FFF, NEW_HANDLE_REQUEST).0, ERROR_INVALID_HANDLE);
        // Dup into itself: nothing to do.
        assert_eq!(dup(&loader, 1, 1).0, 0);
        assert_eq!(dup(&loader, 1, PIPE_HANDLE_BASE + 5).0, ERROR_INVALID_TARGET_HANDLE);
    }

    /// DosWrite to the console carries out ANSI sequences (OS/2 routes it
    /// through VioWrtTTY).
    #[test]
    fn test_dos_write_interprets_ansi_on_the_console() {
        let (loader, _dir) = loader_with_drive_c();
        assert_eq!(write(&loader, 1, b"abc\x1b[2;3H\x1b[1;32mX"), 0);
        assert_eq!(loader.guest_read::<u32>(PACTUAL), Some(17), "every byte counts as written");
        let c = loader.shared.console_mgr.lock_or_recover();
        let cols = c.cols as usize;
        assert_eq!(c.buffer[cols + 2], ('X', 0x0A));
        assert_eq!((c.cursor_row, c.cursor_col), (1, 3));
    }
}
