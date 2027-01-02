// SPDX-License-Identifier: GPL-3.0-or-later
//! High-level OS/2 API wrappers for Warpine guest programs.
//!
//! Provides ergonomic Rust interfaces over the raw `warpine-os2-sys` bindings.

#![no_std]

/// The raw bindings, for what these wrappers do not cover.
pub use warpine_os2_sys as sys;

extern crate alloc;

mod ime_wire;
pub mod text;

// ── Input method engines ─────────────────────────────────────────────────────

/// An input method engine (ADR-0215): a WE DLL Warpine's input service
/// asks about each key typed into a text field. It says what is composed,
/// which candidates there are and what is committed; Warpine draws all of it.
///
/// Implement [`Engine`](ime::Engine) and hand it to [`ime_engine!`](crate::ime_engine),
/// which exports it. `apps/common/rust_engine.mk` builds the DLL, and
/// `warpine --try-engine ENGINE.DLL` tries it; `apps/codeinput` is a whole one.
pub mod ime {
    use alloc::{format, string::String};

    use super::{file, sys};
    pub use super::ime_wire::*;

    /// Serve on the standard streams until Warpine closes them. An engine's
    /// standard output is its answers' alone: it writes nothing else there.
    pub fn run(engine: &mut impl Engine) -> Result<(), Stop> {
        serve(engine, file::read_stdin, file::write_stdout)
    }

    /// What [`ime_engine!`](crate::ime_engine) exports: make the engine, run
    /// it, and say on the error output why it ended before its time (never
    /// what was typed). 0, or 1 for an engine that could not go on.
    pub fn export<E: Engine>(name: &str, make: impl FnOnce() -> Result<E, String>) -> u32 {
        let Err(why) = make().and_then(|mut engine| run(&mut engine).map_err(|stop| format!("{stop:?}"))) else { return 0 };
        let _ = file::write_stderr(format!("{name}: {why}\n").as_bytes());
        1
    }

    const _: () = assert!(super::ime_wire::SHIFT as u32 == sys::KC_SHIFT && super::ime_wire::CTRL as u32 == sys::KC_CTRL
        && super::ime_wire::ALT as u32 == sys::KC_ALT && super::ime_wire::KEYUP as u32 == sys::KC_KEYUP);
}

/// Export this DLL's input method engine, as `WrpImeEngine`: its name, for
/// what it says on its error output, and what makes it, a
/// `Result<impl ime::Engine, String>`.
#[macro_export]
macro_rules! ime_engine {
    ($name:literal, $engine:expr) => {
        #[allow(non_snake_case)]
        #[unsafe(no_mangle)]
        pub extern "C" fn WrpImeEngine() -> u32 { $crate::ime::export($name, || $engine) }
    };
}

// ── File / I/O ───────────────────────────────────────────────────────────────

pub mod file {
    use super::sys;

    /// Write `buf` to the standard output (handle 1).
    ///
    /// Returns `Ok(bytes_written)` or `Err(rc)` on failure.
    pub fn write_stdout(buf: &[u8]) -> Result<usize, u32> {
        write_handle(1, buf)
    }

    /// Write `buf` to the standard error output (handle 2).
    ///
    /// Returns `Ok(bytes_written)` or `Err(rc)` on failure.
    pub fn write_stderr(buf: &[u8]) -> Result<usize, u32> {
        write_handle(2, buf)
    }

    /// The standard input's handle.
    pub const STDIN: sys::HFILE = 0;
    /// The standard output's handle.
    pub const STDOUT: sys::HFILE = 1;

    /// Read from the standard input (handle 0) into `buf`: how much was
    /// read, 0 at its end.
    pub fn read_stdin(buf: &mut [u8]) -> Result<usize, u32> {
        read_handle(STDIN, buf)
    }

    /// Read from open handle `hfile` into `buf`.
    pub fn read_handle(hfile: sys::HFILE, buf: &mut [u8]) -> Result<usize, u32> {
        let mut got: sys::ULONG = 0;
        let len = sys::ULONG::try_from(buf.len()).unwrap_or(sys::ULONG::MAX);
        // SAFETY: `buf` is writable for `len` bytes; `got` is a valid place.
        let rc = unsafe { sys::DosRead(hfile, buf.as_mut_ptr().cast(), len, &mut got) };
        if rc == 0 { Ok(got as usize) } else { Err(rc) }
    }

    /// What handle `hfile` is (`DosQueryHType`): its type (`HANDTYPE_*` in
    /// the low byte) and its device attribute.
    pub fn handle_type(hfile: sys::HFILE) -> Result<(u32, u32), u32> {
        let (mut kind, mut attr): (sys::ULONG, sys::ULONG) = (0, 0);
        // SAFETY: both are valid places for the results.
        let rc = unsafe { sys::DosQueryHType(hfile, &mut kind, &mut attr) };
        if rc == 0 { Ok((kind, attr)) } else { Err(rc) }
    }

    /// The device attribute bit of the console's standard output.
    const DEVATTR_STDOUT: u32 = 0x0002;

    /// Whether the standard output is the screen (a character device that
    /// is the console's output), not a file or a pipe.
    pub fn stdout_is_screen() -> bool {
        handle_type(STDOUT).is_ok_and(|(kind, attr)| kind & 0xFF == sys::HANDTYPE_DEVICE && attr & DEVATTR_STDOUT != 0)
    }

    /// Whether the standard input is a device (the keyboard), not a file
    /// or a pipe.
    pub fn stdin_is_device() -> bool {
        handle_type(STDIN).is_ok_and(|(kind, _)| kind & 0xFF == sys::HANDTYPE_DEVICE)
    }

    /// The standard output, buffered (the SDK's C `stdout` is not): written
    /// when 4 KB are held, at [`Stdout::flush`], and when dropped. A tool
    /// reading the keyboard flushes as it answers. It takes `write!`
    /// (`core::fmt::Write`).
    pub struct Stdout {
        buf: [u8; STDOUT_BUFFER],
        len: usize,
    }

    const STDOUT_BUFFER: usize = 4096;

    impl Default for Stdout {
        fn default() -> Self { Self::new() }
    }

    impl Stdout {
        pub const fn new() -> Self { Stdout { buf: [0; STDOUT_BUFFER], len: 0 } }

        /// Hold `bytes`, writing what is held when the buffer fills.
        pub fn write(&mut self, mut bytes: &[u8]) {
            while !bytes.is_empty() {
                let n = bytes.len().min(STDOUT_BUFFER - self.len);
                self.buf[self.len..self.len + n].copy_from_slice(&bytes[..n]);
                self.len += n;
                bytes = &bytes[n..];
                if self.len == STDOUT_BUFFER { self.flush(); }
            }
        }

        /// Write what is held.
        pub fn flush(&mut self) {
            let mut at = 0;
            while at < self.len {
                match write_handle(STDOUT, &self.buf[at..self.len]) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => at += n,
                }
            }
            self.len = 0;
        }
    }

    impl core::fmt::Write for Stdout {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            self.write(s.as_bytes());
            Ok(())
        }
    }

    impl Drop for Stdout {
        fn drop(&mut self) { self.flush(); }
    }

    /// An OS/2 path as the calls take it, behind it its NUL.
    fn terminated(name: &[u8]) -> Result<alloc::vec::Vec<u8>, u32> {
        let mut path = alloc::vec::Vec::new();
        path.try_reserve_exact(name.len() + 1).map_err(|_| sys::ERROR_NOT_ENOUGH_MEMORY)?;
        path.extend_from_slice(name);
        if path.contains(&0) { return Err(sys::ERROR_INVALID_NAME); }
        path.push(0);
        Ok(path)
    }

    /// An open file, closed when dropped.
    pub struct File(sys::HFILE);

    impl File {
        /// Open the existing file `name` (an OS/2 path, without its NUL)
        /// for reading, others allowed to read and write it too.
        pub fn open(name: &[u8]) -> Result<File, u32> {
            File::open_as(name, sys::OPEN_ACTION_FAIL_IF_NEW | sys::OPEN_ACTION_OPEN_IF_EXISTS,
                          sys::OPEN_ACCESS_READONLY | sys::OPEN_SHARE_DENYNONE)
        }

        /// Make the file `name`, empty and in the place of one there is, for
        /// writing; no other program writes it meanwhile.
        pub fn create(name: &[u8]) -> Result<File, u32> {
            File::open_as(name, sys::OPEN_ACTION_CREATE_IF_NEW | sys::OPEN_ACTION_REPLACE_IF_EXISTS,
                          sys::OPEN_ACCESS_WRITEONLY | sys::OPEN_SHARE_DENYWRITE)
        }

        fn open_as(name: &[u8], action: sys::ULONG, mode: sys::ULONG) -> Result<File, u32> {
            let path = terminated(name)?;
            let (mut handle, mut done): (sys::HFILE, sys::ULONG) = (0, 0);
            // SAFETY: `path` is NUL-terminated; the results' places are
            // valid; no extended attributes are passed.
            let rc = unsafe {
                sys::DosOpen(path.as_ptr().cast(), &mut handle, &mut done, 0, sys::FILE_NORMAL, action,
                             mode | sys::OPEN_FLAGS_NOINHERIT, core::ptr::null_mut())
            };
            if rc == 0 { Ok(File(handle)) } else { Err(rc) }
        }

        /// Write all of `buf`; [`sys::ERROR_DISK_FULL`] where not all of it
        /// found room.
        pub fn write_all(&mut self, mut buf: &[u8]) -> Result<(), u32> {
            while !buf.is_empty() {
                let n = write_handle(self.0, buf)?;
                if n == 0 { return Err(sys::ERROR_DISK_FULL); }
                buf = buf.get(n..).unwrap_or_default();
            }
            Ok(())
        }

        /// Read into `buf`: how much was read, 0 at the end.
        pub fn read(&mut self, buf: &mut [u8]) -> Result<usize, u32> {
            read_handle(self.0, buf)
        }

        /// How many bytes it has now.
        pub fn size(&self) -> Result<usize, u32> {
            // SAFETY: FILESTATUS3 is plain data, valid zeroed.
            let mut status: sys::FILESTATUS3 = unsafe { core::mem::zeroed() };
            let size = core::mem::size_of::<sys::FILESTATUS3>() as sys::ULONG;
            // SAFETY: `status` is a FILESTATUS3 of the size given.
            let rc = unsafe { sys::DosQueryFileInfo(self.0, sys::FIL_STANDARD, (&raw mut status).cast(), size) };
            if rc == 0 { Ok(status.cbFile as usize) } else { Err(rc) }
        }
    }

    impl Drop for File {
        fn drop(&mut self) {
            // SAFETY: the handle is this file's own, closed once.
            unsafe { sys::DosClose(self.0) };
        }
    }

    /// All of the existing file `name`; [`sys::ERROR_BUFFER_OVERFLOW`] for
    /// one longer than `most` bytes.
    pub fn read_whole(name: &[u8], most: usize) -> Result<alloc::vec::Vec<u8>, u32> {
        const STEP: usize = 64 * 1024;
        let mut file = File::open(name)?;
        let (mut whole, mut used) = (alloc::vec::Vec::new(), 0);
        // Room for all of it at once, and for a byte more, which shows its
        // end: a large file fits no second time beside itself. It may still
        // have grown.
        // (A pipe or a device has no size.)
        let mut room = file.size().unwrap_or(STEP).min(most) + 1;
        loop {
            whole.try_reserve_exact(room).map_err(|_| sys::ERROR_NOT_ENOUGH_MEMORY)?;
            whole.resize(used + room, 0);
            while used < whole.len() {
                let n = file.read(&mut whole[used..])?;
                used += n;
                if used > most { return Err(sys::ERROR_BUFFER_OVERFLOW); }
                if n == 0 {
                    whole.truncate(used);
                    return Ok(whole);
                }
            }
            room = STEP;
        }
    }

    /// Write the file `name` anew, `whole` and no more. It is `whole` only
    /// where this comes back with success: who must not lose the old one
    /// writes another file and renames it.
    pub fn write_whole(name: &[u8], whole: &[u8]) -> Result<(), u32> {
        File::create(name)?.write_all(whole)
    }

    /// Delete the file `name`.
    pub fn delete(name: &[u8]) -> Result<(), u32> {
        let path = terminated(name)?;
        // SAFETY: `path` is NUL-terminated.
        let rc = unsafe { sys::DosDelete(path.as_ptr().cast()) };
        if rc == 0 { Ok(()) } else { Err(rc) }
    }

    /// Rename the file `from` to `to`, which must not exist (`DosMove`).
    pub fn rename(from: &[u8], to: &[u8]) -> Result<(), u32> {
        let (from, to) = (terminated(from)?, terminated(to)?);
        // SAFETY: both are NUL-terminated.
        let rc = unsafe { sys::DosMove(from.as_ptr().cast(), to.as_ptr().cast()) };
        if rc == 0 { Ok(()) } else { Err(rc) }
    }

    /// Internal helper: write `buf` to any open file handle.
    fn write_handle(hfile: sys::HFILE, buf: &[u8]) -> Result<usize, u32> {
        let mut written: sys::ULONG = 0;
        // SAFETY: the slice is readable for its length, and `written` lives for the call.
        let rc = unsafe {
            sys::DosWrite(
                hfile,
                buf.as_ptr().cast(),
                buf.len() as sys::ULONG,
                &mut written,
            )
        };
        if rc == 0 {
            Ok(written as usize)
        } else {
            Err(rc)
        }
    }
}

// ── Memory ───────────────────────────────────────────────────────────────────

pub mod memory {
    use core::ops::Range;

    use super::sys;

    const PAG_RW: sys::ULONG = sys::PAG_READ | sys::PAG_WRITE;
    const PAG_RWC: sys::ULONG = PAG_RW | sys::PAG_COMMIT;

    /// Allocate `size` bytes of committed, read-write memory.
    ///
    /// Returns `Ok(ptr)` or `Err(rc)` on failure. `DosAllocMem`'s size is a
    /// `ULONG`: 4 GB and more is `ERROR_NOT_ENOUGH_MEMORY` (a [`Region`]
    /// takes such a size).
    pub fn alloc(size: usize) -> Result<*mut u8, u32> {
        let size = sys::ULONG::try_from(size).map_err(|_| sys::ERROR_NOT_ENOUGH_MEMORY)?;
        let mut ptr: *mut u8 = core::ptr::null_mut();
        // SAFETY: `ptr` is a place for the block's address.
        let rc = unsafe { sys::DosAllocMem((&raw mut ptr).cast(), size, PAG_RWC) };
        if rc == 0 { Ok(ptr) } else { Err(rc) }
    }

    /// Free a block previously returned by [`alloc`].
    ///
    /// Returns `Ok(())` or `Err(rc)` on failure.
    ///
    /// # Safety
    ///
    /// The block is the caller's own (no [`Region`]'s), and nothing uses
    /// it afterwards.
    pub unsafe fn free(ptr: *mut u8) -> Result<(), u32> {
        // SAFETY: the caller's promise.
        let rc = unsafe { sys::DosFreeMem(ptr.cast()) };
        if rc == 0 { Ok(()) } else { Err(rc) }
    }

    /// Change the access/commit attributes of a memory region.
    ///
    /// `flag` bit mask (`bsememf.h`): `0x01` PAG_READ, `0x02` PAG_WRITE,
    /// `0x04` PAG_EXECUTE, `0x08` PAG_GUARD, `0x10` PAG_COMMIT,
    /// `0x20` PAG_DECOMMIT, `0x400` PAG_DEFAULT. No block of [`alloc`]'s is
    /// 4 GB long, so a longer `size` is `ERROR_INVALID_ADDRESS`.
    ///
    /// # Safety
    ///
    /// The pages are the caller's own (no [`Region`]'s), and nothing uses
    /// them afterwards in a way the new access does not allow.
    pub unsafe fn set_mem(ptr: *mut u8, size: usize, flag: u32) -> Result<(), u32> {
        let size = sys::ULONG::try_from(size).map_err(|_| sys::ERROR_INVALID_ADDRESS)?;
        // SAFETY: the caller's promise.
        let rc = unsafe { sys::DosSetMem(ptr.cast(), size, flag) };
        if rc == 0 { Ok(()) } else { Err(rc) }
    }

    /// Address space reserved for the program, its pages committed as they
    /// are needed: `WrpAllocMem`, `WrpSetMem` and `WrpQueryMem`, whose
    /// sizes are 64-bit. In a WE program it lies in the reservation area
    /// and may be 4 GB and more; in a 32-bit program, in ordinary memory.
    /// It is freed when dropped.
    ///
    /// Its bytes are reached only through [`Region::bytes`] and
    /// [`Region::bytes_mut`], which give committed ones alone, and pages
    /// change only through `&mut self`: no slice outlives its pages. An
    /// empty range has bytes (none), but cannot be committed or
    /// decommitted (`ERROR_INVALID_PARAMETER`).
    #[derive(Debug)]
    pub struct Region {
        base: *mut u8,
        len: usize,
    }

    impl Region {
        /// Where a region is asked for: the reservation area is a WE
        /// program's.
        #[cfg(target_pointer_width = "64")]
        const PLACE: sys::ULONG = sys::WRP_OBJ_AREA;
        #[cfg(not(target_pointer_width = "64"))]
        const PLACE: sys::ULONG = 0;

        /// Reserve `size` bytes, rounded up to whole pages, none committed.
        pub fn reserve(size: usize) -> Result<Region, u32> {
            let mut base: *mut u8 = core::ptr::null_mut();
            let mut given = size as sys::ULONGLONG;
            // SAFETY: `base` and `given` are places for the address and
            // the size the call writes.
            let rc = unsafe { sys::WrpAllocMem((&raw mut base).cast(), &mut given, PAG_RW | Self::PLACE) };
            if rc != 0 { return Err(rc); }
            // What was given fits the address width it was given in.
            Ok(Region { base, len: given as usize })
        }

        /// The bytes reserved.
        #[allow(clippy::len_without_is_empty)] // never empty
        pub fn len(&self) -> usize { self.len }

        /// The address the region starts at.
        pub fn as_ptr(&self) -> *const u8 { self.base }

        /// The address of `range`'s first byte, when the range lies in the
        /// region.
        fn at(&self, range: &Range<usize>) -> Result<*mut u8, u32> {
            if range.start > range.end || range.end > self.len { return Err(sys::ERROR_INVALID_ADDRESS); }
            Ok(self.base.wrapping_add(range.start))
        }

        fn set(&mut self, range: Range<usize>, flag: sys::ULONG) -> Result<(), u32> {
            let at = self.at(&range)?;
            let mut size = range.len() as sys::ULONGLONG;
            // SAFETY: the range lies in this region, and `&mut self` says
            // no slice of it is held.
            let rc = unsafe { sys::WrpSetMem(at.cast(), &mut size, flag) };
            if rc == 0 { Ok(()) } else { Err(rc) }
        }

        /// Commit the pages `range` touches, readable, writable and zeroed.
        /// `ERROR_ACCESS_DENIED` when one is committed already;
        /// `ERROR_NOT_ENOUGH_MEMORY` when there is no memory for them.
        pub fn commit(&mut self, range: Range<usize>) -> Result<(), u32> { self.set(range, PAG_RWC) }

        /// Give the memory of the pages `range` touches back, whole pages
        /// with what they hold; the addresses stay reserved.
        /// `ERROR_ACCESS_DENIED` when one is not committed.
        pub fn decommit(&mut self, range: Range<usize>) -> Result<(), u32> { self.set(range, sys::PAG_DECOMMIT) }

        /// The run of pages in one state from the page holding `offset`:
        /// its bytes, and whether it is committed.
        pub fn query(&self, offset: usize) -> Result<(usize, bool), u32> {
            if offset >= self.len { return Err(sys::ERROR_INVALID_ADDRESS); }
            let mut size = (self.len - offset) as sys::ULONGLONG;
            let mut flags: sys::ULONG = 0;
            // SAFETY: the address lies in the region; `size` and `flags`
            // are places the call reads and writes.
            let rc = unsafe { sys::WrpQueryMem(self.base.wrapping_add(offset).cast(), &mut size, &mut flags) };
            if rc == 0 { Ok((size as usize, flags & sys::PAG_COMMIT != 0)) } else { Err(rc) }
        }

        /// `range`'s address, when each of its pages is committed.
        fn committed(&self, range: &Range<usize>) -> Result<*mut u8, u32> {
            const PAGE: usize = 4096;
            let at = self.at(range)?;
            let mut offset = range.start / PAGE * PAGE;
            while offset < range.end {
                match self.query(offset)? {
                    (run, true) if run > 0 => offset = offset.saturating_add(run),
                    _ => return Err(sys::ERROR_ACCESS_DENIED),
                }
            }
            Ok(at)
        }

        /// The bytes of `range`, committed whole (`ERROR_ACCESS_DENIED`
        /// when a page of it is not).
        pub fn bytes(&self, range: Range<usize>) -> Result<&[u8], u32> {
            let at = self.committed(&range)?;
            // SAFETY: the pages are committed, so readable and set (zeroed
            // when committed); they change only through `&mut self`, which
            // the slice's borrow keeps out.
            Ok(unsafe { core::slice::from_raw_parts(at, range.len()) })
        }

        /// The bytes of `range` to write, as [`Region::bytes`].
        pub fn bytes_mut(&mut self, range: Range<usize>) -> Result<&mut [u8], u32> {
            let at = self.committed(&range)?;
            // SAFETY: as in `bytes`; `&mut self` makes the slice the only
            // one, and `commit` is the only way a page gets its access:
            // writable.
            Ok(unsafe { core::slice::from_raw_parts_mut(at, range.len()) })
        }
    }

    impl Drop for Region {
        fn drop(&mut self) {
            // SAFETY: the region is this value's own, and no slice of it
            // outlives the value.
            let _ = unsafe { sys::DosFreeMem(self.base.cast()) };
        }
    }
}

// ── Process ──────────────────────────────────────────────────────────────────

pub mod process {
    use super::sys;

    /// Terminate the current process with the given exit code.
    ///
    /// Never returns.
    pub fn exit(code: u32) -> ! {
        // EXIT_PROCESS: the whole process ends, so the call does not return.
        // SAFETY: takes no pointer.
        unsafe { sys::DosExit(sys::EXIT_PROCESS, code) };
        loop {}
    }

    /// The program's command line as typed (the PIB's `pib_pchcmd`): its
    /// name, and the tail after it, quotes still there.
    pub fn command_line() -> (&'static [u8], &'static [u8]) {
        let mut tib: sys::PTIB = core::ptr::null_mut();
        let mut pib: sys::PPIB = core::ptr::null_mut();
        // SAFETY: both are valid places for the blocks' addresses.
        if unsafe { sys::DosGetInfoBlocks(&mut tib, &mut pib) } != 0 || pib.is_null() { return (b"", b""); }
        // SAFETY: the PIB is the process's own, valid for its life.
        let cmd = unsafe { (*pib).pib_pchcmd };
        if cmd.is_null() { return (b"", b""); }
        // SAFETY: the command line is two NUL-terminated strings, the
        // program's name and its arguments, kept for the process's life.
        unsafe {
            let name = core::ffi::CStr::from_ptr(cmd.cast());
            let tail = core::ffi::CStr::from_ptr(cmd.cast::<core::ffi::c_char>().add(name.to_bytes().len() + 1));
            (name.to_bytes(), tail.to_bytes())
        }
    }

    /// The file this program was started from, with its whole path.
    pub fn program_file() -> Result<alloc::vec::Vec<u8>, u32> {
        let mut tib: sys::PTIB = core::ptr::null_mut();
        let mut pib: sys::PPIB = core::ptr::null_mut();
        // SAFETY: both are valid places for the blocks' addresses.
        let rc = unsafe { sys::DosGetInfoBlocks(&mut tib, &mut pib) };
        if rc != 0 { return Err(rc); }
        if pib.is_null() { return Err(sys::ERROR_INVALID_HANDLE); }
        // SAFETY: the PIB is the process's own, valid for its life.
        let module = unsafe { (*pib).pib_hmte };
        let mut name = alloc::vec![0u8; sys::CCHMAXPATH as usize];
        // SAFETY: `name` is writable for CCHMAXPATH bytes.
        let rc = unsafe { sys::DosQueryModuleName(module as sys::HMODULE, sys::CCHMAXPATH, name.as_mut_ptr().cast()) };
        if rc != 0 { return Err(rc); }
        name.truncate(name.iter().position(|&b| b == 0).unwrap_or(name.len()));
        Ok(name)
    }

    /// The program's arguments, split as the SDK's C runtime splits them
    /// ([`crate::text::split_args`]; the name not among them).
    pub fn args() -> alloc::vec::Vec<alloc::vec::Vec<u8>> {
        crate::text::split_args(command_line().1)
    }
}

// ── Thread ───────────────────────────────────────────────────────────────────

pub mod thread {
    use super::sys;

    /// Suspend execution for `ms` milliseconds.
    ///
    /// Returns the OS/2 error code (0 = success).
    pub fn sleep(ms: u32) -> u32 {
        // SAFETY: takes no pointer.
        unsafe { sys::DosSleep(ms) }
    }

    /// Create a new thread running `func(param)`.
    ///
    /// The parameter is pointer-sized (`sys::ULONG_PTR`, ADR-0214): 32
    /// bits in a 32-bit program, 64 in a WE program, so a pointer to the
    /// thread's own data fits wherever that memory lies.
    /// `stack_size`: requested stack size in bytes; 0 uses the system default.
    /// Returns `Ok(tid)` or `Err(rc)` on failure.
    ///
    /// # Safety
    /// `func` may be called once, on another thread, with `param`; what
    /// `param` points to stays valid, and is not used elsewhere without
    /// care for that thread, until it has ended.
    pub unsafe fn create(
        func: unsafe extern "C" fn(sys::ULONG_PTR),
        param: usize,
        stack_size: u32,
    ) -> Result<u32, u32> {
        let mut tid: sys::ULONG = 0;
        // SAFETY: `tid` lives for the call; `func` has the signature OS/2 calls.
        let rc = unsafe {
            sys::DosCreateThread(
                &mut tid,
                Some(func),
                // Lossless: ULONG_PTR is the pointer's width.
                param as sys::ULONG_PTR,
                0, // DCWW_WAIT — run immediately
                stack_size,
            )
        };
        if rc == 0 { Ok(tid) } else { Err(rc) }
    }

    /// Wait for thread `tid` to terminate.
    ///
    /// Returns `Ok(tid_that_exited)` or `Err(rc)` on failure.
    pub fn wait(tid: u32) -> Result<u32, u32> {
        let mut out_tid: sys::ULONG = tid;
        // SAFETY: `out_tid` lives for the call.
        let rc = unsafe { sys::DosWaitThread(&mut out_tid, 0) }; // DCWW_WAIT
        if rc == 0 { Ok(out_tid) } else { Err(rc) }
    }

    /// Forcibly terminate thread `tid`.
    ///
    /// Returns the OS/2 error code (0 = success).
    pub fn kill(tid: u32) -> u32 {
        // SAFETY: takes no pointer.
        unsafe { sys::DosKillThread(tid) }
    }
}

// ── VIO (Video I/O) ──────────────────────────────────────────────────────────

/// For 32-bit (LX) and WE programs alike (see `warpine-os2-sys` for the
/// calling conventions).
pub mod vio {
    use super::sys;

    /// Write a byte slice to the VIO screen at the current cursor position.
    ///
    /// Returns the OS/2 error code (0 = success).
    pub fn write_tty(s: &[u8]) -> u32 {
        // SAFETY: the slice is readable for the length given.
        u32::from(unsafe { sys::VioWrtTTY(s.as_ptr().cast(), s.len() as sys::USHORT, 0) })
    }

    /// Get the current cursor position.
    ///
    /// Returns `Ok((row, col))` or `Err(rc)` on failure.
    pub fn get_cur_pos() -> Result<(u16, u16), u32> {
        let mut row: sys::USHORT = 0;
        let mut col: sys::USHORT = 0;
        // SAFETY: both words live for the call.
        let rc = unsafe { sys::VioGetCurPos(&mut row, &mut col, 0) };
        if rc == 0 { Ok((row, col)) } else { Err(u32::from(rc)) }
    }

    /// The screen's rows and columns (`VioGetMode`).
    pub fn mode() -> Result<(u16, u16), u32> {
        // SAFETY: VIOMODEINFO is plain data, valid all zero.
        let mut info: sys::VIOMODEINFO = unsafe { core::mem::zeroed() };
        info.cb = core::mem::size_of::<sys::VIOMODEINFO>() as u16;
        // SAFETY: `info` is a valid VIOMODEINFO of `cb` bytes.
        let rc = unsafe { sys::VioGetMode(&mut info, 0) };
        let (row, col) = (info.row, info.col);
        if rc == 0 { Ok((row, col)) } else { Err(u32::from(rc)) }
    }

    /// Set the cursor to position (`row`, `col`), both 0-based.
    ///
    /// Returns the OS/2 error code (0 = success).
    pub fn set_cur_pos(row: u16, col: u16) -> u32 {
        // SAFETY: takes no pointer.
        u32::from(unsafe { sys::VioSetCurPos(row, col, 0) })
    }
}

// ── Keyboard ─────────────────────────────────────────────────────────────────

/// For 32-bit (LX) and WE programs alike.
pub mod kbd {
    use super::sys;

    /// Block until a key is pressed; returns the raw `KBDKEYINFO`.
    pub fn getchar() -> sys::KBDKEYINFO {
        let mut info = sys::KBDKEYINFO {
            chChar: 0, chScan: 0, fbStatus: 0, bNlsShift: 0,
            fsState: 0, time: 0,
        };
        // IO_WAIT = 0
        // SAFETY: `info` is a whole `KBDKEYINFO` and lives for the call.
        unsafe { sys::KbdCharIn(&mut info, 0, 0) };
        info
    }

    /// The keyboard's status (`KbdGetStatus`): its input mode, turn-around
    /// character and shift state, or the OS/2 error code.
    pub fn status() -> Result<sys::KBDINFO, u32> {
        let mut info = sys::KBDINFO {
            cb: core::mem::size_of::<sys::KBDINFO>() as u16,
            fsMask: 0, chTurnAround: 0, fsInterim: 0, fsState: 0,
        };
        // SAFETY: `info` is a whole `KBDINFO`, its size in `cb`, and lives for the call.
        let rc = unsafe { sys::KbdGetStatus(&mut info, 0) };
        if rc == 0 { Ok(info) } else { Err(u32::from(rc)) }
    }
}

// ── Presentation Manager ─────────────────────────────────────────────────────

/// A small safe layer over Presentation Manager, for 32-bit (LX) and WE
/// programs alike: the thread's anchor block and message queue (each
/// released when dropped), a window class with its procedure, a standard
/// frame window (its menu and other resources from the program's, linked
/// from an `os2rc` script), menus (pop-ups too) and accelerator keys,
/// dialogs from resources and the standard ones, the built-in controls'
/// own messages, the clipboard, help instances, drag and drop
/// ([`pm::drag`]), painting and the message loop. Anything else is reached
/// through [`sys`](crate::sys), whose bindings are generated from the C
/// SDK's headers.
pub mod pm {
    use super::sys;
    use core::ffi::CStr;

    /// A window procedure, as PM calls it.
    pub type WindowProc = unsafe extern "C" fn(sys::HWND, sys::ULONG, sys::MPARAM, sys::MPARAM) -> sys::MRESULT;

    /// The thread's anchor block (`WinInitialize`), ended by
    /// `WinTerminate` when dropped.
    pub struct Anchor(sys::HAB);

    impl Anchor {
        /// Handle this thread's messages, as [`run`](Anchor::run) does, until
        /// `done` says so or `WM_QUIT` comes, which stays for `run`. `done`
        /// is asked after each message, and ten times a second: a message
        /// another program sends is handled within `WinGetMsg`, which goes
        /// on waiting.
        pub fn run_until(&self, done: impl Fn() -> bool) {
            const ASK_EVERY_MS: u32 = 100;
            if done() { return; }
            // SAFETY: QMSG is plain data, valid zeroed.
            let mut msg: sys::QMSG = unsafe { core::mem::zeroed() };
            // SAFETY: plain values; a timer of the queue's, no window's.
            let timer = unsafe { sys::WinStartTimer(self.0, 0, 0, ASK_EVERY_MS) };
            while !done() {
                // SAFETY: `msg` is writable; plain values.
                unsafe {
                    if sys::WinGetMsg(self.0, &mut msg, 0, 0, 0) == 0 {
                        sys::WinPostQueueMsg(sys::HMQ_CURRENT, sys::WM_QUIT, core::ptr::null_mut(), core::ptr::null_mut());
                        break;
                    }
                    sys::WinDispatchMsg(self.0, &mut msg);
                }
            }
            // SAFETY: plain values; the timer started above.
            if timer != 0 { unsafe { sys::WinStopTimer(self.0, 0, timer) }; }
        }

        /// Initialize PM for this thread; `None` when it refuses.
        pub fn new() -> Option<Self> {
            // SAFETY: plain values.
            let hab = unsafe { sys::WinInitialize(0) };
            (hab != 0).then_some(Anchor(hab))
        }

        /// Its handle, for the calls of [`sys`](crate::sys).
        pub fn handle(&self) -> sys::HAB {
            self.0
        }

        /// Register a window class of this program, served by `proc`.
        ///
        /// # Safety
        /// `proc` is a window procedure: it may be called with any message,
        /// also while another call of it has not returned, and trusts a
        /// message's parameters no further than the message's page says.
        pub unsafe fn register_class(&self, name: &CStr, proc: WindowProc, style: u32) -> bool {
            // SAFETY: `name` is NUL-terminated and outlives the call (PM
            // copies it); `proc` is a window procedure, as the caller says.
            unsafe { sys::WinRegisterClass(self.0, name.as_ptr().cast(), Some(proc), style, 0) != 0 }
        }

        /// Get and dispatch `queue`'s messages until `WM_QUIT`.
        pub fn run(&self, queue: &Queue) {
            let _ = queue;
            let mut msg = sys::QMSG { hwnd: 0, msg: 0, mp1: core::ptr::null_mut(), mp2: core::ptr::null_mut(),
                                      time: 0, ptl: sys::POINTL { x: 0, y: 0 }, reserved: 0 };
            // SAFETY: `msg` is a QMSG the calls fill and read.
            while unsafe { sys::WinGetMsg(self.0, &mut msg, 0, 0, 0) } != 0 {
                unsafe { sys::WinDispatchMsg(self.0, &mut msg) };
            }
        }
    }

    impl Drop for Anchor {
        fn drop(&mut self) {
            // SAFETY: the anchor block this value holds.
            unsafe { sys::WinTerminate(self.0) };
        }
    }

    /// The thread's message queue (`WinCreateMsgQueue`), destroyed when
    /// dropped.
    pub struct Queue(sys::HMQ);

    impl Queue {
        /// Create the queue of `anchor`'s thread; `None` when PM refuses.
        pub fn new(anchor: &Anchor) -> Option<Self> {
            // SAFETY: plain values; 0 asks for the default size.
            let hmq = unsafe { sys::WinCreateMsgQueue(anchor.0, 0) };
            (hmq != 0).then_some(Queue(hmq))
        }
    }

    impl Drop for Queue {
        fn drop(&mut self) {
            // SAFETY: the queue this value holds.
            unsafe { sys::WinDestroyMsgQueue(self.0) };
        }
    }

    /// A visible standard frame window (`frame_flags`: `FCF_*`) with a
    /// client of `class`: its frame and client, or `None`.
    pub fn create_std_window(class: &CStr, title: &CStr, frame_flags: u32) -> Option<(sys::HWND, sys::HWND)> {
        create_std_window_from(class, title, frame_flags, 0)
    }

    /// [`create_std_window`] whose menu, icon and accelerators
    /// (`FCF_MENU`, `FCF_ICON`, `FCF_ACCELTABLE`) are the program's
    /// resources with `id` (an `os2rc` script linked by `lx-link`).
    pub fn create_std_window_from(class: &CStr, title: &CStr, frame_flags: u32, id: u32) -> Option<(sys::HWND, sys::HWND)> {
        let mut flags = frame_flags;
        let mut client: sys::HWND = 0;
        // SAFETY: the strings are NUL-terminated, `flags` and `client` are
        // written by the call; module 0 is the program.
        let frame = unsafe {
            sys::WinCreateStdWindow(sys::HWND_DESKTOP, sys::WS_VISIBLE, &mut flags, class.as_ptr().cast(),
                                    title.as_ptr().cast(), 0, 0, id, &mut client)
        };
        (frame != 0).then_some((frame, client))
    }

    /// Destroy `hwnd` and its children (`WinDestroyWindow`).
    pub fn destroy(hwnd: sys::HWND) -> bool {
        // SAFETY: plain values; PM refuses a handle that is no window.
        unsafe { sys::WinDestroyWindow(hwnd) != 0 }
    }

    /// Paint `hwnd` (in its `WM_PAINT`): `draw` gets the presentation
    /// space and the rectangle to paint.
    pub fn paint(hwnd: sys::HWND, draw: impl FnOnce(sys::HPS, &sys::RECTL)) {
        let mut rect = sys::RECTL { xLeft: 0, yBottom: 0, xRight: 0, yTop: 0 };
        // SAFETY: `rect` is written by the call.
        let hps = unsafe { sys::WinBeginPaint(hwnd, 0, &mut rect) };
        if hps == 0 { return; }
        draw(hps, &rect);
        // SAFETY: the presentation space WinBeginPaint gave.
        unsafe { sys::WinEndPaint(hps) };
    }

    /// Fill `rect` of `hps` with `color` (`CLR_*` / `SYSCLR_*`).
    pub fn fill(hps: sys::HPS, rect: &sys::RECTL, color: sys::LONG) -> bool {
        let mut r = *rect;
        // SAFETY: `r` is a RECTL the call reads.
        unsafe { sys::WinFillRect(hps, &mut r, color) != 0 }
    }

    /// Draw `text` with its baseline starting at (`x`, `y`).
    pub fn text_at(hps: sys::HPS, x: i32, y: i32, text: &[u8]) -> bool {
        let mut at = sys::POINTL { x, y };
        // SAFETY: `text` holds the bytes the count names.
        unsafe { sys::GpiCharStringAt(hps, &mut at, text.len() as sys::LONG, text.as_ptr().cast()) != 0 }
    }

    /// Post `msg` to `hwnd`'s queue.
    pub fn post(hwnd: sys::HWND, msg: sys::ULONG) -> bool {
        // SAFETY: plain values.
        unsafe { sys::WinPostMsg(hwnd, msg, core::ptr::null_mut(), core::ptr::null_mut()) != 0 }
    }

    /// The default processing of a message (`WinDefWindowProc`).
    ///
    /// # Safety
    ///
    /// The parameters are those of a message the procedure was called with,
    /// or what such a message takes (see [`send`]).
    pub unsafe fn default(hwnd: sys::HWND, msg: sys::ULONG, mp1: sys::MPARAM, mp2: sys::MPARAM) -> sys::MRESULT {
        // SAFETY: the caller's promise.
        unsafe { sys::WinDefWindowProc(hwnd, msg, mp1, mp2) }
    }

    // ── Message parameters (the C SDK's MPFROM… / …FROMMP macros) ────────

    /// A message parameter holding `v`.
    pub fn mp_from_long(v: u32) -> sys::MPARAM {
        v as usize as sys::MPARAM
    }

    /// A message parameter holding `lo` in its low 16 bits and `hi` above.
    pub fn mp_from_2short(lo: u16, hi: u16) -> sys::MPARAM {
        mp_from_long(u32::from(lo) | (u32::from(hi) << 16))
    }

    /// A message parameter's low 32 bits.
    pub fn long_from_mp(mp: sys::MPARAM) -> u32 {
        mp as usize as u32
    }

    /// A message parameter's low 16 bits (`SHORT1FROMMP`).
    pub fn short1_from_mp(mp: sys::MPARAM) -> u16 {
        long_from_mp(mp) as u16
    }

    /// A message parameter's bits 16 to 31 (`SHORT2FROMMP`).
    pub fn short2_from_mp(mp: sys::MPARAM) -> u16 {
        (long_from_mp(mp) >> 16) as u16
    }

    // ── Windows and controls ─────────────────────────────────────────────

    /// A window class: one of this program's, by name, or a control PM
    /// has built in (`WC_BUTTON`, `WC_ENTRYFIELD`, `WC_STATIC` …).
    #[derive(Clone, Copy)]
    pub enum Class<'a> {
        Named(&'a CStr),
        BuiltIn(sys::PSZ),
    }

    impl Class<'_> {
        fn as_ptr(&self) -> sys::PCSZ {
            match self {
                Class::Named(n) => n.as_ptr().cast(),
                Class::BuiltIn(p) => p.cast_const().cast(),
            }
        }
    }

    /// Where a child window goes and how big it is, in its parent's
    /// coordinates (origin at the bottom left).
    #[derive(Clone, Copy, Debug)]
    pub struct Place {
        pub x: i32,
        pub y: i32,
        pub cx: i32,
        pub cy: i32,
    }

    /// A child window of `parent` (owned by it too) with `id`: a control
    /// sends its notifications (`WM_COMMAND`, `WM_CONTROL`) to `parent`.
    pub fn create_child(parent: sys::HWND, class: Class, text: &CStr, style: u32, at: Place, id: u32) -> Option<sys::HWND> {
        // SAFETY: the strings are NUL-terminated (a built-in class is a
        // WC_* value PM knows); no control data or presentation parameters.
        let hwnd = unsafe {
            sys::WinCreateWindow(parent, class.as_ptr(), text.as_ptr().cast(), style, at.x, at.y, at.cx, at.cy,
                                 parent, sys::HWND_TOP as sys::HWND, id, core::ptr::null_mut(), core::ptr::null_mut())
        };
        (hwnd != 0).then_some(hwnd)
    }

    /// The child of `parent` with `id`.
    pub fn child(parent: sys::HWND, id: u32) -> Option<sys::HWND> {
        // SAFETY: plain values.
        let hwnd = unsafe { sys::WinWindowFromID(parent, id) };
        (hwnd != 0).then_some(hwnd)
    }

    /// Send `msg` to `hwnd` and wait for its result (`WinSendMsg`).
    ///
    /// # Safety
    ///
    /// `mp1` and `mp2` are what the message takes: a parameter that is an
    /// address leads to what its receiver reads and writes there. The
    /// controls' own types ([`Mle`], …) send their messages without this.
    pub unsafe fn send(hwnd: sys::HWND, msg: sys::ULONG, mp1: sys::MPARAM, mp2: sys::MPARAM) -> sys::MRESULT {
        // SAFETY: the caller's promise.
        unsafe { sys::WinSendMsg(hwnd, msg, mp1, mp2) }
    }

    /// `send`, for the functions here: each gives its message what it takes.
    fn ask(hwnd: sys::HWND, msg: sys::ULONG, mp1: sys::MPARAM, mp2: sys::MPARAM) -> sys::MRESULT {
        // SAFETY: as said, from this module alone.
        unsafe { send(hwnd, msg, mp1, mp2) }
    }

    /// Click `button`, as a user does (`BM_CLICK`).
    pub fn click(button: sys::HWND) {
        ask(button, sys::BM_CLICK, mp_from_long(1), core::ptr::null_mut());
    }

    /// Set `hwnd`'s text (a frame's title, a control's label or content).
    pub fn set_text(hwnd: sys::HWND, text: &CStr) -> bool {
        // SAFETY: the string is NUL-terminated; PM copies it.
        unsafe { sys::WinSetWindowText(hwnd, text.as_ptr().cast()) != 0 }
    }

    /// `hwnd`'s text, into `buf`: the bytes written (no NUL).
    pub fn text<'b>(hwnd: sys::HWND, buf: &'b mut [u8]) -> &'b [u8] {
        let max = sys::LONG::try_from(buf.len()).unwrap_or(sys::LONG::MAX);
        // SAFETY: `buf` holds the bytes the count names.
        let n = unsafe { sys::WinQueryWindowText(hwnd, max, buf.as_mut_ptr().cast()) };
        &buf[..usize::try_from(n).unwrap_or(0).min(buf.len())]
    }

    /// A message box owned by `owner` (`MB_*` style): the button chosen
    /// (`MBID_*`).
    pub fn message_box(owner: sys::HWND, text: &CStr, title: &CStr, style: u32) -> u32 {
        // SAFETY: the strings are NUL-terminated.
        unsafe { sys::WinMessageBox(sys::HWND_DESKTOP, owner, text.as_ptr().cast(), title.as_ptr().cast(), 0, style) }
    }

    // ── Menus ────────────────────────────────────────────────────────────

    /// A menu: a frame's menu bar, a pop-up or a submenu, whose items are
    /// named by their ids (searched in submenus too).
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Menu(sys::HWND);

    impl Menu {
        /// `frame`'s menu bar (`FID_MENU`), as `FCF_MENU` or
        /// [`Menu::load`] gave it.
        pub fn of_frame(frame: sys::HWND) -> Option<Menu> {
            child(frame, sys::FID_MENU).map(Menu)
        }

        /// The program's menu resource `id`, as `frame`'s menu bar
        /// (`WinLoadMenu`).
        pub fn load(frame: sys::HWND, id: u32) -> Option<Menu> {
            // SAFETY: plain values; module 0 is the program.
            let hwnd = unsafe { sys::WinLoadMenu(frame, 0, id) };
            (hwnd != 0).then_some(Menu(hwnd))
        }

        /// Its window handle, for [`send`] and the calls of
        /// [`sys`](crate::sys).
        pub fn handle(&self) -> sys::HWND {
            self.0
        }

        /// The number of its own items, not its submenus'
        /// (`MM_QUERYITEMCOUNT`).
        pub fn item_count(&self) -> u32 {
            long_from_mp(ask(self.0, sys::MM_QUERYITEMCOUNT, core::ptr::null_mut(), core::ptr::null_mut()))
        }

        /// Item `id`'s text, with its `~` mnemonic marker, into `buf`: the
        /// bytes written (no NUL; empty for no such item).
        pub fn item_text<'b>(&self, id: u16, buf: &'b mut [u8]) -> &'b [u8] {
            let max = u16::try_from(buf.len()).unwrap_or(u16::MAX);
            // The text and its NUL go into `buf`, at most `max` bytes.
            let n = long_from_mp(ask(self.0, sys::MM_QUERYITEMTEXT, mp_from_2short(id, max), buf.as_mut_ptr().cast()));
            &buf[..(n as usize).min(buf.len())]
        }

        fn set_attr(&self, id: u16, mask: u32, on: bool) -> bool {
            let value = if on { mask } else { 0 };
            long_from_mp(ask(self.0, sys::MM_SETITEMATTR, mp_from_2short(id, 1), mp_from_2short(mask as u16, value as u16))) != 0
        }

        fn attr(&self, id: u16, mask: u32) -> bool {
            long_from_mp(ask(self.0, sys::MM_QUERYITEMATTR, mp_from_2short(id, 1), mp_from_long(mask))) & mask != 0
        }

        /// Check or uncheck item `id` (`MIA_CHECKED`).
        pub fn set_checked(&self, id: u16, checked: bool) -> bool {
            self.set_attr(id, sys::MIA_CHECKED, checked)
        }

        /// Whether item `id` is checked.
        pub fn is_checked(&self, id: u16) -> bool {
            self.attr(id, sys::MIA_CHECKED)
        }

        /// Enable or disable item `id` (`MIA_DISABLED`).
        pub fn set_enabled(&self, id: u16, enabled: bool) -> bool {
            self.set_attr(id, sys::MIA_DISABLED, !enabled)
        }

        /// Whether item `id` is enabled.
        pub fn is_enabled(&self, id: u16) -> bool {
            !self.attr(id, sys::MIA_DISABLED)
        }

        /// A text item `id` after this menu's last (`MM_INSERTITEM`, the
        /// menu copies `text`): its position.
        pub fn push_item(&self, id: u16, text: &CStr) -> Option<u16> {
            let item = sys::MENUITEM { iPosition: sys::MIT_END as i16, afStyle: sys::MIS_TEXT as u16, afAttribute: 0, id,
                                       hwndSubMenu: 0, hItem: 0 };
            let at = long_from_mp(ask(self.0, sys::MM_INSERTITEM, mp_from_ptr(&item as *const sys::MENUITEM),
                                       mp_from_ptr(text.as_ptr()))) as u16 as i16;
            u16::try_from(at).ok()
        }

        /// Item `id`'s handle (`MM_SETITEMHANDLE`, searched in submenus
        /// too): the program's own value, pointer-sized (ADR-0214), so a
        /// pointer fits at either width.
        pub fn set_item_handle(&self, id: u16, handle: usize) -> bool {
            long_from_mp(ask(self.0, sys::MM_SETITEMHANDLE, mp_from_long(u32::from(id)), handle as sys::MPARAM)) != 0
        }

        /// Item `id`'s handle (`MM_QUERYITEM`'s `hItem`, searched in
        /// submenus too), whole; `None` for no such item.
        pub fn item_handle(&self, id: u16) -> Option<usize> {
            let mut item = sys::MENUITEM { iPosition: 0, afStyle: 0, afAttribute: 0, id: 0, hwndSubMenu: 0, hItem: 0 };
            let found = long_from_mp(ask(self.0, sys::MM_QUERYITEM, mp_from_2short(id, 1),
                                          mp_from_ptr(core::ptr::addr_of_mut!(item).cast_const())));
            (found != 0).then_some(item.hItem as usize)
        }

        /// Item `id`'s text (`MM_SETITEMTEXT`, searched in submenus too).
        pub fn set_item_text(&self, id: u16, text: &CStr) -> bool {
            long_from_mp(ask(self.0, sys::MM_SETITEMTEXT, mp_from_long(u32::from(id)), mp_from_ptr(text.as_ptr()))) != 0
        }

        /// Remove item `id`, a submenu of its own destroyed with it
        /// (`MM_DELETEITEM`, searched in submenus too): how many items
        /// this menu itself then has (unchanged when the item was in a
        /// submenu, or was not found).
        pub fn delete_item(&self, id: u16) -> u32 {
            u32::from(short1_from_mp(ask(self.0, sys::MM_DELETEITEM, mp_from_2short(id, 1), core::ptr::null_mut())))
        }

        /// The program's menu resource `id` as a menu of its own, to show
        /// with [`Menu::popup`] (`WinLoadMenu` under `HWND_OBJECT`).
        pub fn load_popup(id: u32) -> Option<Menu> {
            // SAFETY: plain values; module 0 is the program.
            let hwnd = unsafe { sys::WinLoadMenu(sys::HWND_OBJECT, 0, id) };
            (hwnd != 0).then_some(Menu(hwnd))
        }

        /// Show the menu as a pop-up at (`x`, `y`) of `owner`, which gets
        /// its `WM_COMMAND` (`WinPopupMenu`; `flags`: `PU_*`), with item
        /// `select` highlighted if one is named (`PU_SELECTITEM`).
        pub fn popup(&self, owner: sys::HWND, x: i32, y: i32, select: Option<u16>, flags: u32) -> bool {
            let (item, flags) = match select {
                Some(id) => (i32::from(id), flags | sys::PU_SELECTITEM),
                None => (0, flags),
            };
            // SAFETY: plain values.
            unsafe { sys::WinPopupMenu(owner, owner, self.0, x, y, item, flags) != 0 }
        }
    }

    /// A table of accelerator keys (`ACCELTABLE` resource): keys that
    /// become `WM_COMMAND`s for a frame's window, or for the whole queue.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Accelerators(sys::HACCEL);

    impl Accelerators {
        /// The program's accelerator-table resource `id`
        /// (`WinLoadAccelTable`).
        pub fn load(anchor: &Anchor, id: u32) -> Option<Accelerators> {
            // SAFETY: plain values; module 0 is the program.
            let h = unsafe { sys::WinLoadAccelTable(anchor.handle(), 0, id) };
            (h != 0).then_some(Accelerators(h))
        }

        /// The table `frame` uses (`None`: the queue's), if it has one
        /// (`WinQueryAccelTable`).
        pub fn of(anchor: &Anchor, frame: Option<sys::HWND>) -> Option<Accelerators> {
            // SAFETY: plain values.
            let h = unsafe { sys::WinQueryAccelTable(anchor.handle(), frame.unwrap_or(0)) };
            (h != 0).then_some(Accelerators(h))
        }

        /// Make it `frame`'s table (`None`: the queue's, for every window
        /// of the thread; `WinSetAccelTable`).
        pub fn set_for(self, anchor: &Anchor, frame: Option<sys::HWND>) -> bool {
            // SAFETY: plain values.
            unsafe { sys::WinSetAccelTable(anchor.handle(), self.0, frame.unwrap_or(0)) != 0 }
        }

        /// Its handle, for the calls of [`sys`](crate::sys).
        pub fn handle(self) -> sys::HACCEL {
            self.0
        }

        /// Free it (`WinDestroyAccelTable`); a frame that used it has none.
        pub fn destroy(self) -> bool {
            // SAFETY: plain values.
            unsafe { sys::WinDestroyAccelTable(self.0) != 0 }
        }
    }

    // ── Dialogs ──────────────────────────────────────────────────────────

    /// The program's dialog resource `id`, owned by `owner` and served by
    /// `proc`, run until it is dismissed (`WinDlgBox`): the result given
    /// to [`dismiss`] (by [`default_dialog`], the id of the button that
    /// ended it), or `DID_ERROR`.
    ///
    /// # Safety
    /// `proc` is a dialog procedure, with what
    /// [`register_class`](Anchor::register_class) asks of one.
    pub unsafe fn dialog_box(owner: sys::HWND, proc: WindowProc, id: u32) -> u32 {
        // SAFETY: plain values; `proc` is a window procedure; module 0 is
        // the program; no creation parameters.
        unsafe { sys::WinDlgBox(sys::HWND_DESKTOP, owner, Some(proc), 0, id, core::ptr::null_mut()) }
    }

    /// The program's dialog resource `id` as a modeless window owned by
    /// `owner` (`WinLoadDlg`), for [`process_dialog`] or the program's
    /// own message loop; [`destroy`] it.
    ///
    /// # Safety
    /// As for [`dialog_box`].
    pub unsafe fn load_dialog(owner: sys::HWND, proc: WindowProc, id: u32) -> Option<sys::HWND> {
        // SAFETY: as in `dialog_box`.
        let hwnd = unsafe { sys::WinLoadDlg(sys::HWND_DESKTOP, owner, Some(proc), 0, id, core::ptr::null_mut()) };
        (hwnd != 0).then_some(hwnd)
    }

    /// Run a loaded dialog modally until it is dismissed
    /// (`WinProcessDlg`): its result.
    pub fn process_dialog(dialog: sys::HWND) -> u32 {
        // SAFETY: plain values.
        unsafe { sys::WinProcessDlg(dialog) }
    }

    /// End a dialog's modal loop with `result` (`WinDismissDlg`).
    pub fn dismiss(dialog: sys::HWND, result: u32) -> bool {
        // SAFETY: plain values.
        unsafe { sys::WinDismissDlg(dialog, result) != 0 }
    }

    /// The default processing of a dialog's message (`WinDefDlgProc`): a
    /// push button's `WM_COMMAND` dismisses the dialog with its id.
    ///
    /// # Safety
    ///
    /// The parameters are those of a message the procedure was called with,
    /// or what such a message takes (see [`send`]).
    pub unsafe fn default_dialog(dialog: sys::HWND, msg: sys::ULONG, mp1: sys::MPARAM, mp2: sys::MPARAM) -> sys::MRESULT {
        // SAFETY: the caller's promise.
        unsafe { sys::WinDefDlgProc(dialog, msg, mp1, mp2) }
    }

    /// Set the text of `dialog`'s item `id` (`WinSetDlgItemText`).
    pub fn set_item_text(dialog: sys::HWND, id: u32, text: &CStr) -> bool {
        // SAFETY: the string is NUL-terminated; PM copies it.
        unsafe { sys::WinSetDlgItemText(dialog, id, text.as_ptr().cast()) != 0 }
    }

    /// The text of `dialog`'s item `id`, into `buf`: the bytes written
    /// (no NUL).
    pub fn item_text<'b>(dialog: sys::HWND, id: u32, buf: &'b mut [u8]) -> &'b [u8] {
        let max = sys::LONG::try_from(buf.len()).unwrap_or(sys::LONG::MAX);
        // SAFETY: `buf` holds the bytes the count names.
        let n = unsafe { sys::WinQueryDlgItemText(dialog, id, max, buf.as_mut_ptr().cast()) };
        &buf[..(n as usize).min(buf.len())]
    }

    /// Send `msg` to `dialog`'s item `id` (`WinSendDlgItemMsg`).
    ///
    /// # Safety
    ///
    /// As for [`send`].
    pub unsafe fn send_item(dialog: sys::HWND, id: u32, msg: sys::ULONG, mp1: sys::MPARAM, mp2: sys::MPARAM) -> sys::MRESULT {
        // SAFETY: the caller's promise.
        unsafe { sys::WinSendDlgItemMsg(dialog, id, msg, mp1, mp2) }
    }

    // ── The controls' own messages (round eight T2) ──────────────────────

    /// `mp` as a signed 32-bit result (a list box's index, `LIT_NONE`).
    fn long_result(mr: sys::MRESULT) -> i32 {
        mr as usize as u32 as i32
    }

    /// A pointer as a message parameter.
    fn mp_from_ptr<T>(p: *const T) -> sys::MPARAM {
        p.cast_mut().cast()
    }

    /// A multi-line entry field (`WC_MLE`) and its `MLM_*` messages.
    /// Insertion points count characters from 0.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Mle(pub sys::HWND);

    impl Mle {
        /// `MLM_INSERT`: `text` in place of the selection, at the cursor;
        /// how many characters went in.
        pub fn insert(self, text: &CStr) -> u32 {
            long_from_mp(ask(self.0, sys::MLM_INSERT, mp_from_ptr(text.as_ptr()), core::ptr::null_mut()))
        }

        /// `MLM_QUERYTEXTLENGTH`: how many characters it holds.
        pub fn text_length(self) -> u32 {
            long_from_mp(ask(self.0, sys::MLM_QUERYTEXTLENGTH, core::ptr::null_mut(), core::ptr::null_mut()))
        }

        /// `MLM_SETSEL`: the selection from `anchor` to `cursor`.
        pub fn set_selection(self, anchor: u32, cursor: u32) -> bool {
            ask(self.0, sys::MLM_SETSEL, mp_from_long(anchor), mp_from_long(cursor)) as usize != 0
        }

        /// `MLM_QUERYSEL`: the selection's start and end (`MLFQS_MINSEL`,
        /// `MLFQS_MAXSEL`).
        pub fn selection(self) -> (u32, u32) {
            let at = |which| long_from_mp(ask(self.0, sys::MLM_QUERYSEL, mp_from_long(which), core::ptr::null_mut()));
            (at(sys::MLFQS_MINSEL), at(sys::MLFQS_MAXSEL))
        }

        /// `MLM_SETREADONLY`; whether it was read-only before.
        pub fn set_read_only(self, on: bool) -> bool {
            ask(self.0, sys::MLM_SETREADONLY, mp_from_long(u32::from(on)), core::ptr::null_mut()) as usize != 0
        }

        /// `MLM_QUERYREADONLY`.
        pub fn is_read_only(self) -> bool {
            ask(self.0, sys::MLM_QUERYREADONLY, core::ptr::null_mut(), core::ptr::null_mut()) as usize != 0
        }

        /// `MLM_DELETE`: `count` characters from `at`; how many went.
        pub fn delete(self, at: u32, count: u32) -> u32 {
            long_from_mp(ask(self.0, sys::MLM_DELETE, mp_from_long(at), mp_from_long(count)))
        }
    }

    /// A list box (`WC_LISTBOX`) and its `LM_*` messages. Items count from
    /// 0; `None` for `LIT_NONE` or an error.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct ListBox(pub sys::HWND);

    impl ListBox {
        /// An index as `LM_*`'s `SHORT`, or `None` past it.
        fn index(i: u32) -> Option<sys::MPARAM> {
            u16::try_from(i).ok().filter(|&i| i <= i16::MAX as u16).map(|i| mp_from_long(u32::from(i)))
        }

        /// `LM_INSERTITEM`: `text` at the end (`LIT_END`); its index.
        pub fn push(self, text: &CStr) -> Option<u32> {
            let i = long_result(ask(self.0, sys::LM_INSERTITEM, mp_from_long(sys::LIT_END as u32), mp_from_ptr(text.as_ptr())));
            u32::try_from(i).ok()
        }

        /// `LM_QUERYITEMCOUNT`.
        pub fn count(self) -> u32 {
            long_from_mp(ask(self.0, sys::LM_QUERYITEMCOUNT, core::ptr::null_mut(), core::ptr::null_mut()))
        }

        /// `LM_SETITEMHANDLE`: item `i`'s handle, the program's own value,
        /// pointer-sized (ADR-0214), so a pointer fits at either width.
        pub fn set_item_handle(self, i: u32, handle: usize) -> bool {
            Self::index(i).is_some_and(|i| ask(self.0, sys::LM_SETITEMHANDLE, i, handle as sys::MPARAM) as usize != 0)
        }

        /// `LM_QUERYITEMHANDLE`: item `i`'s handle, whole; 0 for an item
        /// given none or not there.
        pub fn item_handle(self, i: u32) -> usize {
            Self::index(i).map_or(0, |i| ask(self.0, sys::LM_QUERYITEMHANDLE, i, core::ptr::null_mut()) as usize)
        }

        /// `LM_QUERYITEMTEXT`: item `i`'s text, in `buf`.
        pub fn item_text<'b>(self, i: u32, buf: &'b mut [u8]) -> &'b [u8] {
            let Some(cch) = u16::try_from(buf.len()).ok().filter(|&n| n > 0) else { return &[] };
            let Ok(i) = u16::try_from(i) else { return &[] };
            let n = long_from_mp(ask(self.0, sys::LM_QUERYITEMTEXT, mp_from_2short(i, cch), mp_from_ptr(buf.as_mut_ptr())));
            &buf[..(n as usize).min(buf.len())]
        }

        /// `LM_SELECTITEM`: item `i` selected (or not).
        pub fn select(self, i: u32, on: bool) -> bool {
            Self::index(i).is_some_and(|i| ask(self.0, sys::LM_SELECTITEM, i, mp_from_long(u32::from(on))) as usize != 0)
        }

        /// `LM_QUERYSELECTION` from the first (`LIT_FIRST`): the first
        /// selected item.
        pub fn selection(self) -> Option<u32> {
            u32::try_from(long_result(ask(self.0, sys::LM_QUERYSELECTION, mp_from_long(sys::LIT_FIRST as u32),
                                           core::ptr::null_mut()))).ok()
        }

        /// `LM_DELETEITEM`: item `i` removed; how many are left.
        pub fn remove(self, i: u32) -> Option<u32> {
            Self::index(i).map(|i| long_from_mp(ask(self.0, sys::LM_DELETEITEM, i, core::ptr::null_mut())))
        }

        /// `LM_DELETEALL`.
        pub fn clear(self) -> bool {
            ask(self.0, sys::LM_DELETEALL, core::ptr::null_mut(), core::ptr::null_mut()) as usize != 0
        }
    }

    /// An entry field (`WC_ENTRYFIELD`) and its `EM_*` messages; its text
    /// is the window's ([`set_text`], [`text`]).
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct EntryField(pub sys::HWND);

    impl EntryField {
        /// `EM_SETTEXTLIMIT`: at most `limit` characters.
        pub fn set_limit(self, limit: u16) -> bool {
            ask(self.0, sys::EM_SETTEXTLIMIT, mp_from_long(u32::from(limit)), core::ptr::null_mut()) as usize != 0
        }

        /// `EM_SETSEL`: characters `start` to `end` selected.
        pub fn set_selection(self, start: u16, end: u16) -> bool {
            ask(self.0, sys::EM_SETSEL, mp_from_2short(start, end), core::ptr::null_mut()) as usize != 0
        }

        /// `EM_QUERYSEL`: the selection's start and end.
        pub fn selection(self) -> (u16, u16) {
            let r = ask(self.0, sys::EM_QUERYSEL, core::ptr::null_mut(), core::ptr::null_mut());
            (short1_from_mp(r), short2_from_mp(r))
        }

        /// `EM_SETREADONLY`; whether it was read-only before.
        pub fn set_read_only(self, on: bool) -> bool {
            ask(self.0, sys::EM_SETREADONLY, mp_from_long(u32::from(on)), core::ptr::null_mut()) as usize != 0
        }

        /// `EM_QUERYREADONLY`.
        pub fn is_read_only(self) -> bool {
            ask(self.0, sys::EM_QUERYREADONLY, core::ptr::null_mut(), core::ptr::null_mut()) as usize != 0
        }

        /// `EM_QUERYCHANGED`: whether its text changed since last asked.
        pub fn changed(self) -> bool {
            ask(self.0, sys::EM_QUERYCHANGED, core::ptr::null_mut(), core::ptr::null_mut()) as usize != 0
        }
    }

    /// A combination box (`WC_COMBOBOX`): an entry field over a list,
    /// which takes a list box's `LM_*` messages ([`ComboBox::list`]); its
    /// text is the window's ([`text`], [`set_text`]).
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct ComboBox(pub sys::HWND);

    impl ComboBox {
        /// Its list's messages.
        pub fn list(self) -> ListBox {
            ListBox(self.0)
        }
    }

    /// A spin button (`WC_SPINBUTTON`) over a range of numbers and its
    /// `SPBM_*` messages.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct SpinButton(pub sys::HWND);

    impl SpinButton {
        /// `SPBM_SETLIMITS`: the values from `lower` to `upper`.
        pub fn set_limits(self, lower: i32, upper: i32) -> bool {
            ask(self.0, sys::SPBM_SETLIMITS, mp_from_long(upper as u32), mp_from_long(lower as u32)) as usize != 0
        }

        /// `SPBM_SETCURRENTVALUE`.
        pub fn set_value(self, value: i32) -> bool {
            ask(self.0, sys::SPBM_SETCURRENTVALUE, mp_from_long(value as u32), core::ptr::null_mut()) as usize != 0
        }

        /// `SPBM_QUERYVALUE` (`SPBQ_DONOTUPDATE`): the value it shows.
        pub fn value(self) -> Option<i32> {
            let mut v: sys::LONG = 0;
            let ok = ask(self.0, sys::SPBM_QUERYVALUE, mp_from_ptr(&mut v as *mut sys::LONG),
                          mp_from_2short(0, sys::SPBQ_DONOTUPDATE as u16)) as usize != 0;
            ok.then_some(v)
        }
    }

    /// A slider (`WC_SLIDER`) and its arm's position (`SLM_*`), in
    /// increments from its home end.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Slider(pub sys::HWND);

    impl Slider {
        /// A slider child of `parent` with `id` and `increments` steps on
        /// its scale (its `SLDCDATA`), each `spacing` pels apart (0: as
        /// its length gives).
        pub fn create(parent: sys::HWND, style: u32, at: Place, id: u32, increments: u16, spacing: u16) -> Option<Slider> {
            let data = sys::SLDCDATA { cbSize: core::mem::size_of::<sys::SLDCDATA>() as u32, usScale1Increments: increments,
                                       usScale1Spacing: spacing, usScale2Increments: 0, usScale2Spacing: 0 };
            // SAFETY: the class is PM's slider, whose control data is the
            // SLDCDATA given, alive for the call; no presentation parameters.
            let hwnd = unsafe {
                sys::WinCreateWindow(parent, sys::WC_SLIDER.cast_const().cast(), c"".as_ptr().cast(), style, at.x, at.y, at.cx,
                                     at.cy, parent, sys::HWND_TOP as sys::HWND, id,
                                     (&data as *const sys::SLDCDATA).cast_mut().cast(), core::ptr::null_mut())
            };
            (hwnd != 0).then_some(Slider(hwnd))
        }

        /// `SLM_SETSLIDERINFO` (`SMA_SLIDERARMPOSITION`,
        /// `SMA_INCREMENTVALUE`): the arm at increment `at`.
        pub fn set_position(self, at: u16) -> bool {
            ask(self.0, sys::SLM_SETSLIDERINFO, mp_from_2short(sys::SMA_SLIDERARMPOSITION as u16, sys::SMA_INCREMENTVALUE as u16),
                 mp_from_long(u32::from(at))) as usize != 0
        }

        /// `SLM_QUERYSLIDERINFO`: the arm's increment.
        pub fn position(self) -> u16 {
            short1_from_mp(ask(self.0, sys::SLM_QUERYSLIDERINFO,
                                mp_from_2short(sys::SMA_SLIDERARMPOSITION as u16, sys::SMA_INCREMENTVALUE as u16),
                                core::ptr::null_mut()))
        }
    }

    /// A notebook (`WC_NOTEBOOK`) and its pages (`BKM_*`), each named by
    /// the id the notebook gives it.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Notebook(pub sys::HWND);

    impl Notebook {
        /// `BKM_INSERTPAGE`: a major tab's page after the last
        /// (`BKA_LAST`, `BKA_AUTOPAGESIZE`) with a status line; its id.
        pub fn push_page(self) -> Option<u32> {
            let id = long_from_mp(ask(self.0, sys::BKM_INSERTPAGE, core::ptr::null_mut(),
                                       mp_from_2short((sys::BKA_MAJOR | sys::BKA_AUTOPAGESIZE | sys::BKA_STATUSTEXTON) as u16, sys::BKA_LAST as u16)));
            (id != 0).then_some(id)
        }

        /// `BKM_SETPAGEDATA`: page `page`'s data, the program's own value,
        /// pointer-sized (ADR-0214), so a pointer fits at either width.
        pub fn set_page_data(self, page: u32, data: usize) -> bool {
            ask(self.0, sys::BKM_SETPAGEDATA, mp_from_long(page), data as sys::MPARAM) as usize != 0
        }

        /// `BKM_QUERYPAGEDATA`: page `page`'s data, whole; `None` for no
        /// such page (`BOOKERR_INVALID_PARAMETERS`, which a page's data
        /// cannot be told from: a program that keeps that value asks
        /// with [`Self::page_info_of`]).
        pub fn page_data(self, page: u32) -> Option<usize> {
            let data = ask(self.0, sys::BKM_QUERYPAGEDATA, mp_from_long(page), core::ptr::null_mut()) as usize;
            (data != sys::BOOKERR_INVALID_PARAMETERS as u32 as usize).then_some(data)
        }

        /// `BKM_SETTABTEXT`: page `page`'s tab text (the notebook copies it).
        pub fn set_tab_text(self, page: u32, text: &CStr) -> bool {
            ask(self.0, sys::BKM_SETTABTEXT, mp_from_long(page), mp_from_ptr(text.as_ptr())) as usize != 0
        }

        /// `BKM_QUERYTABTEXT` (its `BOOKTEXT`): page `page`'s tab text, in
        /// `buf` (as much as fits; empty for no such page).
        pub fn tab_text<'b>(self, page: u32, buf: &'b mut [u8]) -> &'b [u8] {
            let bt = sys::BOOKTEXT { pString: buf.as_mut_ptr().cast(), textLen: u32::try_from(buf.len()).unwrap_or(u32::MAX) };
            // The text and its NUL go into `buf`, at most `textLen` bytes;
            // a failed query answers `BOOKERR_INVALID_PARAMETERS` (-1).
            let n = long_from_mp(ask(self.0, sys::BKM_QUERYTABTEXT, mp_from_long(page), mp_from_ptr(&bt as *const sys::BOOKTEXT)));
            if n == u32::MAX { return &[]; }
            &buf[..(n as usize).min(buf.len())]
        }

        /// A `BOOKPAGEINFO` naming nothing, its `cb` set, for `fl`'s parts.
        fn page_info(fl: u32) -> sys::BOOKPAGEINFO {
            use core::ptr::null_mut;
            sys::BOOKPAGEINFO {
                cb: core::mem::size_of::<sys::BOOKPAGEINFO>() as u32, fl, bLoadDlg: 0, ulPageData: 0, hwndPage: 0,
                pfnPageDlgProc: None, idPageDlg: 0, hmodPageDlg: 0, pPageDlgCreateParams: null_mut(), pdlgtPage: null_mut(),
                cbStatusLine: 0, pszStatusLine: null_mut(), hbmMajorTab: 0, hbmMinorTab: 0, cbMajorTab: 0,
                pszMajorTab: null_mut(), cbMinorTab: 0, pszMinorTab: null_mut(), pBidiInfo: null_mut(),
            }
        }

        /// `BKM_SETPAGEINFO` (its `BOOKPAGEINFO`, `BFA_PAGEDATA` and
        /// `BFA_STATUSLINE`): page `page`'s data and its status line
        /// (the notebook copies the text). The data is the program's own
        /// value, pointer-sized (ADR-0214): a pointer fits at either width.
        pub fn set_page_info(self, page: u32, data: usize, status: &CStr) -> bool {
            let mut info = Self::page_info(sys::BFA_PAGEDATA | sys::BFA_STATUSLINE);
            // Lossless: ULONG_PTR is the pointer's width.
            info.ulPageData = data as sys::ULONG_PTR;
            info.cbStatusLine = u32::try_from(status.to_bytes().len()).unwrap_or(u32::MAX);
            info.pszStatusLine = status.as_ptr().cast_mut().cast();
            ask(self.0, sys::BKM_SETPAGEINFO, mp_from_long(page), mp_from_ptr(&info as *const sys::BOOKPAGEINFO)) as usize != 0
        }

        /// `BKM_QUERYPAGEINFO`: page `page`'s data, and its status
        /// line in `buf` (as much as fits, without its NUL); `None` for
        /// no such page.
        pub fn page_info_of<'b>(self, page: u32, buf: &'b mut [u8]) -> Option<(usize, &'b [u8])> {
            let mut info = Self::page_info(sys::BFA_PAGEDATA | sys::BFA_STATUSLINE);
            info.cbStatusLine = u32::try_from(buf.len()).unwrap_or(u32::MAX);
            info.pszStatusLine = buf.as_mut_ptr().cast();
            if ask(self.0, sys::BKM_QUERYPAGEINFO, mp_from_long(page), mp_from_ptr(&info as *const sys::BOOKPAGEINFO)) as usize == 0 {
                return None;
            }
            let n = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
            Some((info.ulPageData as usize, &buf[..n]))
        }

        /// `BKM_SETPAGEWINDOWHWND`: the window page `page` shows.
        pub fn set_page_window(self, page: u32, window: sys::HWND) -> bool {
            ask(self.0, sys::BKM_SETPAGEWINDOWHWND, mp_from_long(page), window as usize as sys::MPARAM) as usize != 0
        }

        /// `BKM_QUERYPAGECOUNT` from the first page to the last (0, `BKA_END`).
        pub fn page_count(self) -> u32 {
            u32::from(short1_from_mp(ask(self.0, sys::BKM_QUERYPAGECOUNT, core::ptr::null_mut(), mp_from_2short(sys::BKA_END as u16, 0))))
        }

        /// `BKM_TURNTOPAGE`: page `page` shown.
        pub fn turn_to(self, page: u32) -> bool {
            ask(self.0, sys::BKM_TURNTOPAGE, mp_from_long(page), core::ptr::null_mut()) as usize != 0
        }

        /// `BKM_DELETEPAGE` (`BKA_SINGLE`): page `page` removed.
        pub fn remove_page(self, page: u32) -> bool {
            ask(self.0, sys::BKM_DELETEPAGE, mp_from_long(page), mp_from_long(sys::BKA_SINGLE)) as usize != 0
        }

        /// `BKM_QUERYPAGEID` (`BKA_TOP`): the page shown.
        pub fn top_page(self) -> Option<u32> {
            let id = long_from_mp(ask(self.0, sys::BKM_QUERYPAGEID, core::ptr::null_mut(),
                                       mp_from_2short(sys::BKA_TOP as u16, 0)));
            (id != 0).then_some(id)
        }
    }

    /// A container (`WC_CONTAINER`): records in the view of its choice
    /// (`CM_*`), as a list, as icons, as a tree or with columns. Its
    /// records are PM's (`CM_ALLOCRECORD`), at the program's width; their
    /// texts are `'static`, as the container keeps their pointers.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Container(pub sys::HWND);

    /// A record of a container, as it names it. One that was removed names
    /// nothing any more, and what is asked of it fails, until a record made
    /// later takes its place in memory.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Record(sys::PRECORDCORE);

    /// What a new record shows: its text in every view, its icon (0: none),
    /// and what stands in the columns of the details view, each of its
    /// column's kind; those left out are empty.
    #[derive(Clone, Copy, Debug, Default)]
    pub struct Row<'a> {
        pub text: &'static CStr,
        pub icon: sys::HPOINTER,
        pub cells: &'a [Cell],
    }

    /// What a column of the details view shows.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum ColumnKind { Text, Number, Date, Time, Icon }

    /// What stands in a column.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Cell {
        Text(&'static CStr),
        Number(u32),
        Date { year: u16, month: u8, day: u8 },
        Time { hours: u8, minutes: u8, seconds: u8 },
        Icon(sys::HPOINTER),
    }

    /// A column of the details view: its title, what it shows, and how
    /// (`CFA_RIGHT`, `CFA_SEPARATOR` …; the kind is added).
    #[derive(Clone, Copy, Debug)]
    pub struct Column {
        pub title: &'static CStr,
        pub kind: ColumnKind,
        pub style: u32,
    }

    /// Behind a `RECORDCORE` each column has a place of this size, which
    /// takes a pointer of either width.
    const CELL_BYTES: usize = 8;
    /// The kinds of a column, as PM has them in `flData`.
    const CELL_KINDS: [(ColumnKind, u32); 5] = [(ColumnKind::Text, sys::CFA_STRING), (ColumnKind::Number, sys::CFA_ULONG), (ColumnKind::Date, sys::CFA_DATE),
        (ColumnKind::Time, sys::CFA_TIME), (ColumnKind::Icon, sys::CFA_BITMAPORICON)];
    /// More columns than anybody looks at.
    const MAX_COLUMNS: usize = 256;

    impl Cell {
        fn kind(&self) -> ColumnKind {
            match self {
                Cell::Text(_) => ColumnKind::Text,
                Cell::Number(_) => ColumnKind::Number,
                Cell::Date { .. } => ColumnKind::Date,
                Cell::Time { .. } => ColumnKind::Time,
                Cell::Icon(_) => ColumnKind::Icon,
            }
        }
    }

    impl Container {
        fn set_info(self, fill: impl FnOnce(&mut sys::CNRINFO), what: u32) -> bool {
            // SAFETY: CNRINFO is plain data, valid zeroed.
            let mut info: sys::CNRINFO = unsafe { core::mem::zeroed() };
            info.cb = core::mem::size_of::<sys::CNRINFO>() as u32;
            fill(&mut info);
            ask(self.0, sys::CM_SETCNRINFO, mp_from_ptr(&info as *const sys::CNRINFO), mp_from_long(what)) as usize != 0
        }

        fn info(self) -> Option<sys::CNRINFO> {
            // SAFETY: as in `set_info`.
            let mut info: sys::CNRINFO = unsafe { core::mem::zeroed() };
            let cb = core::mem::size_of::<sys::CNRINFO>() as u32;
            let got = long_from_mp(ask(self.0, sys::CM_QUERYCNRINFO, mp_from_ptr(&mut info as *mut sys::CNRINFO), mp_from_long(cb)));
            (got != 0).then_some(info)
        }

        /// `CM_SETCNRINFO`: the view (`CV_TEXT`, `CV_NAME`, `CV_ICON`,
        /// `CV_TREE`, `CV_DETAIL` … with `CA_DETAILSVIEWTITLES`,
        /// `CA_TREELINE` and the like).
        pub fn set_view(self, view: u32) -> bool {
            self.set_info(|i| i.flWindowAttr = view, sys::CMA_FLWINDOWATTR)
        }

        /// The view it has.
        pub fn view(self) -> u32 { self.info().map_or(0, |i| i.flWindowAttr) }

        /// `CMA_CNRTITLE`: the title above it, which the view shows with
        /// `CA_CONTAINERTITLE`.
        pub fn set_title(self, title: &'static CStr) -> bool {
            self.set_info(|i| i.pszCnrTitle = title.as_ptr().cast_mut().cast(), sys::CMA_CNRTITLE)
        }

        /// `CMA_TREEICON`: what stands before a record with others below
        /// it, open and closed, in place of the `+` and `-`; `size` in pels,
        /// and by how much each level is indented.
        pub fn set_tree_icons(self, open: sys::HPOINTER, closed: sys::HPOINTER, size: i32, indent: i32) -> bool {
            self.set_info(|i| {
                (i.hptrExpanded, i.hptrCollapsed) = (open, closed);
                i.slTreeBitmapOrIcon = sys::SIZEL { cx: size, cy: size };
                i.cxTreeIndent = indent;
            }, sys::CMA_TREEICON | sys::CMA_SLTREEBITMAPORICON | sys::CMA_CXTREEINDENT)
        }

        /// `CM_ARRANGE`: the icons in rows.
        pub fn arrange(self) -> bool {
            ask(self.0, sys::CM_ARRANGE, core::ptr::null_mut(), core::ptr::null_mut()) as usize != 0
        }

        /// Give the details view its columns (`CM_INSERTDETAILFIELDINFO`),
        /// once, before the first record: a record has a place for each.
        pub fn set_columns(self, columns: &[Column]) -> bool {
            if columns.is_empty() || columns.len() > MAX_COLUMNS || self.count() != 0 || !self.columns().is_empty() { return false; }
            let first = ask(self.0, sys::CM_ALLOCDETAILFIELDINFO, mp_from_long(columns.len() as u32), core::ptr::null_mut()) as sys::PFIELDINFO;
            if first.is_null() { return false; }
            let mut field = first;
            let mut fields = alloc::vec::Vec::with_capacity(columns.len());
            for (i, c) in columns.iter().enumerate() {
                if field.is_null() { return false; }
                fields.push(field);
                let kind = CELL_KINDS.iter().find(|k| k.0 == c.kind).map_or(0, |k| k.1);
                let mask = CELL_KINDS.iter().fold(0, |all, k| all | k.1);
                // SAFETY: `field` is one of the FIELDINFOs the container
                // just made for this program, in a chain (packed: unaligned).
                unsafe {
                    // The texts are `'static`: nobody edits them in place.
                    core::ptr::addr_of_mut!((*field).flData).write_unaligned(c.style & !mask | kind | sys::CFA_FIREADONLY);
                    core::ptr::addr_of_mut!((*field).flTitle).write_unaligned(sys::CFA_FITITLEREADONLY);
                    core::ptr::addr_of_mut!((*field).pTitleData).write_unaligned(c.title.as_ptr().cast_mut().cast());
                    core::ptr::addr_of_mut!((*field).offStruct).write_unaligned(Self::place(i) as u32);
                    field = core::ptr::addr_of!((*field).pNextFieldInfo).read_unaligned();
                }
            }
            // SAFETY: FIELDINFOINSERT is plain data, valid zeroed.
            let mut ins: sys::FIELDINFOINSERT = unsafe { core::mem::zeroed() };
            ins.cb = core::mem::size_of::<sys::FIELDINFOINSERT>() as u32;
            ins.pFieldInfoOrder = sys::CMA_FIRST as usize as sys::PFIELDINFO;
            ins.fInvalidateFieldInfo = 1;
            ins.cFieldInfoInsert = columns.len() as u32;
            if long_from_mp(ask(self.0, sys::CM_INSERTDETAILFIELDINFO, first.cast(), mp_from_ptr(&ins as *const sys::FIELDINFOINSERT))) != 0 { return true; }
            ask(self.0, sys::CM_FREEDETAILFIELDINFO, mp_from_ptr(fields.as_ptr()), mp_from_2short(columns.len() as u16, 0));
            false
        }

        /// Where column `i`'s place is in a record.
        const fn place(i: usize) -> usize { core::mem::size_of::<sys::RECORDCORE>() + i * CELL_BYTES }

        /// Whether it is a container of this program that is still there: no
        /// other's answers are pointers to memory of this program's.
        fn is_there(self) -> bool { is_own(self.0) && self.info().is_some() }

        /// What its columns show, in order, as the container has them.
        fn columns(self) -> alloc::vec::Vec<ColumnKind> {
            if !self.is_there() { return alloc::vec::Vec::new(); }
            let ask = |from: sys::PFIELDINFO, which: u32| ask(self.0, sys::CM_QUERYDETAILFIELDINFO, from.cast(), mp_from_long(which)) as sys::PFIELDINFO;
            let mut kinds = alloc::vec::Vec::new();
            let mut field = ask(core::ptr::null_mut(), sys::CMA_FIRST);
            while !field.is_null() && field as usize as u32 != u32::MAX && kinds.len() < MAX_COLUMNS {
                // SAFETY: a FIELDINFO of this container, as it gave it.
                let (data, place) = unsafe { (core::ptr::addr_of!((*field).flData).read_unaligned(), core::ptr::addr_of!((*field).offStruct).read_unaligned()) };
                // Columns that are not `set_columns`'s are none of ours.
                let Some(kind) = CELL_KINDS.iter().find(|k| data & k.1 != 0).filter(|_| place as usize == Self::place(kinds.len())) else { return alloc::vec::Vec::new() };
                kinds.push(kind.0);
                field = ask(field, sys::CMA_NEXT);
            }
            kinds
        }

        /// A record of `text` (its icon, name and text) after the last.
        pub fn push(self, text: &'static CStr) -> bool {
            self.insert(None, &Row { text, ..Row::default() }).is_some()
        }

        /// A record after the last one below `parent` (`None`: at the top),
        /// by `CM_ALLOCRECORD` and `CM_INSERTRECORD`. `None` when a cell is
        /// not of its column's kind, or there is no such column or parent;
        /// and for a container of small records (`CCS_MINIRECORDCORE`),
        /// which have no place for what a row has.
        pub fn insert(self, parent: Option<Record>, row: &Row) -> Option<Record> {
            if !self.is_there() { return None; }
            let columns = self.columns();
            if row.cells.len() > columns.len() || row.cells.iter().zip(&columns).any(|(c, k)| c.kind() != *k) { return None; }
            if parent.is_some_and(|p| !self.has(p)) { return None; }
            let more = (columns.len() * CELL_BYTES) as u32;
            let rec = ask(self.0, sys::CM_ALLOCRECORD, mp_from_long(more), mp_from_long(1)) as sys::PRECORDCORE;
            if rec.is_null() { return None; }
            let free = |mut rec: sys::PRECORDCORE| { ask(self.0, sys::CM_FREERECORD, mp_from_ptr(&mut rec as *mut sys::PRECORDCORE), mp_from_2short(1, 0)); };
            if !Self::is_whole(rec) {
                free(rec);
                return None;
            }
            let p = row.text.as_ptr().cast_mut().cast();
            // SAFETY: `rec` is the record the container just made for this
            // program, with `more` bytes behind it, all zero; its fields are
            // written in place (packed: unaligned).
            unsafe {
                core::ptr::addr_of_mut!((*rec).pszIcon).write_unaligned(p);
                core::ptr::addr_of_mut!((*rec).pszName).write_unaligned(p);
                core::ptr::addr_of_mut!((*rec).pszText).write_unaligned(p);
                core::ptr::addr_of_mut!((*rec).pszTree).write_unaligned(p);
                core::ptr::addr_of_mut!((*rec).hptrIcon).write_unaligned(row.icon);
                core::ptr::addr_of_mut!((*rec).hptrMiniIcon).write_unaligned(row.icon);
                let attributes = core::ptr::addr_of_mut!((*rec).flRecordAttr);
                attributes.write_unaligned(attributes.read_unaligned() | sys::CRA_RECORDREADONLY);
            }
            for (i, cell) in row.cells.iter().enumerate() { Self::write_cell(rec, i, cell); }
            // SAFETY: RECORDINSERT is plain data, valid zeroed.
            let mut ins: sys::RECORDINSERT = unsafe { core::mem::zeroed() };
            ins.cb = core::mem::size_of::<sys::RECORDINSERT>() as u32;
            ins.pRecordOrder = sys::CMA_END as usize as sys::PRECORDCORE;
            ins.pRecordParent = parent.map_or(core::ptr::null_mut(), |p| p.0);
            ins.zOrder = sys::CMA_TOP;
            ins.cRecordsInsert = 1;
            ins.fInvalidateRecord = 1;
            let count = long_from_mp(ask(self.0, sys::CM_INSERTRECORD, rec.cast(), mp_from_ptr(&ins as *const sys::RECORDINSERT)));
            if count == 0 {
                free(rec);
                return None;
            }
            Some(Record(rec))
        }

        /// Whether `rec`, a record the container made or knows, is a whole
        /// `RECORDCORE`, not a `MINIRECORDCORE`.
        fn is_whole(rec: sys::PRECORDCORE) -> bool {
            // SAFETY: both kinds begin with their size (packed: unaligned).
            unsafe { core::ptr::addr_of!((*rec).cb).read_unaligned() as usize >= core::mem::size_of::<sys::RECORDCORE>() }
        }

        /// Write `cell` into place `i` of `rec`, which must have one of its
        /// kind there: `insert` and `set_cell` look.
        fn write_cell(rec: sys::PRECORDCORE, i: usize, cell: &Cell) {
            // SAFETY: the record was made with a place for each column, and
            // no kind takes more than CELL_BYTES (asserted below).
            unsafe {
                let at = rec.cast::<u8>().add(Self::place(i));
                match *cell {
                    Cell::Text(t) => at.cast::<sys::PSZ>().write_unaligned(t.as_ptr().cast_mut().cast()),
                    Cell::Number(n) => at.cast::<sys::ULONG>().write_unaligned(n),
                    Cell::Date { year, month, day } => at.cast::<sys::CDATE>().write_unaligned(sys::CDATE { day, month, year }),
                    Cell::Time { hours, minutes, seconds } => at.cast::<sys::CTIME>().write_unaligned(sys::CTIME { hours, minutes, seconds, ucReserved: 0 }),
                    Cell::Icon(h) => at.cast::<sys::HPOINTER>().write_unaligned(h),
                }
            }
        }

        /// What stands in column `i` of `rec`; `None` for an empty text, and
        /// without such a record or column.
        pub fn cell(self, rec: Record, i: usize) -> Option<Cell> {
            let kind = *self.columns().get(i)?;
            if !self.has(rec) { return None; }
            // SAFETY: as in `write_cell`; what is there was written by it,
            // or is zero, which every kind but the text can be.
            unsafe {
                let at = rec.0.cast::<u8>().add(Self::place(i));
                Some(match kind {
                    ColumnKind::Text => {
                        let text = at.cast::<sys::PSZ>().read_unaligned();
                        if text.is_null() { return None; }
                        // One of this program's `'static` texts.
                        Cell::Text(CStr::from_ptr(text.cast()))
                    }
                    ColumnKind::Number => Cell::Number(at.cast::<sys::ULONG>().read_unaligned()),
                    ColumnKind::Date => {
                        let d = at.cast::<sys::CDATE>().read_unaligned();
                        Cell::Date { year: d.year, month: d.month, day: d.day }
                    }
                    ColumnKind::Time => {
                        let t = at.cast::<sys::CTIME>().read_unaligned();
                        Cell::Time { hours: t.hours, minutes: t.minutes, seconds: t.seconds }
                    }
                    ColumnKind::Icon => Cell::Icon(at.cast::<sys::HPOINTER>().read_unaligned()),
                })
            }
        }

        /// Put `cell` into column `i` of `rec`, and show it
        /// (`CM_INVALIDATERECORD`); FALSE for one of another kind.
        pub fn set_cell(self, rec: Record, i: usize, cell: Cell) -> bool {
            if self.columns().get(i) != Some(&cell.kind()) || !self.has(rec) { return false; }
            Self::write_cell(rec.0, i, &cell);
            let mut rec = rec.0;
            ask(self.0, sys::CM_INVALIDATERECORD, mp_from_ptr(&mut rec as *mut sys::PRECORDCORE), mp_from_2short(1, sys::CMA_TEXTCHANGED as u16)) as usize != 0
        }

        /// `CM_QUERYCNRINFO`: how many records it holds.
        pub fn count(self) -> u32 { self.info().map_or(0, |i| i.cRecords) }

        /// `CM_QUERYRECORD`: from `rec` on, by `which`.
        fn ask(self, rec: Option<Record>, which: u32) -> Option<Record> {
            if !self.is_there() { return None; }
            let from = rec.map_or(core::ptr::null_mut(), |r| r.0);
            let found = ask(self.0, sys::CM_QUERYRECORD, from.cast(), mp_from_2short(which as u16, sys::CMA_ITEMORDER as u16)) as sys::PRECORDCORE;
            (!Self::no_record(found)).then_some(Record(found))
        }

        /// Whether `rec` is one of its records, and one `insert` could have
        /// made: it answers for no other.
        fn has(self, rec: Record) -> bool {
            if !self.is_there() { return false; }
            let found = ask(self.0, sys::CM_QUERYRECORD, rec.0.cast(), mp_from_2short(sys::CMA_PARENT as u16, sys::CMA_ITEMORDER as u16));
            found as usize as u32 != u32::MAX && Self::is_whole(rec.0)
        }

        /// The first record at the top, and the one after `rec` beside it.
        pub fn first(self) -> Option<Record> { self.ask(None, sys::CMA_FIRST) }
        pub fn next(self, rec: Record) -> Option<Record> { self.ask(Some(rec), sys::CMA_NEXT) }

        /// The first record below `rec`, and the one `rec` is below.
        pub fn first_child(self, rec: Record) -> Option<Record> { self.ask(Some(rec), sys::CMA_FIRSTCHILD) }
        pub fn parent(self, rec: Record) -> Option<Record> { self.ask(Some(rec), sys::CMA_PARENT) }

        /// Open or close `rec` in the tree view (`CM_EXPANDTREE`,
        /// `CM_COLLAPSETREE`).
        pub fn expand(self, rec: Record, open: bool) -> bool {
            self.has(rec) && ask(self.0, if open { sys::CM_EXPANDTREE } else { sys::CM_COLLAPSETREE }, rec.0.cast(), core::ptr::null_mut()) as usize != 0
        }

        /// Whether `rec` has `emphasis` (`CRA_EXPANDED`, `CRA_SELECTED`,
        /// `CRA_CURSORED` …).
        pub fn is(self, rec: Record, emphasis: u32) -> bool {
            if !self.has(rec) { return false; }
            // The container brings the record up to date first.
            let mut p = rec.0;
            ask(self.0, sys::CM_QUERYRECORDINFO, mp_from_ptr(&mut p as *mut sys::PRECORDCORE), mp_from_long(1));
            // SAFETY: a record of this container.
            unsafe { core::ptr::addr_of!((*rec.0).flRecordAttr).read_unaligned() & emphasis != 0 }
        }

        /// `CM_QUERYRECORD` (`CMA_FIRST`): the first record's text, in
        /// `buf` (empty without records).
        pub fn first_text<'b>(self, buf: &'b mut [u8]) -> &'b [u8] { self.text_at(0, buf) }

        /// Record `index` at the top, in the order they are shown
        /// (`CM_QUERYRECORD`, `CMA_FIRST` then `CMA_NEXT`).
        pub fn record(self, index: u32) -> Option<Record> {
            let mut rec = self.first()?;
            for _ in 0..index { rec = self.next(rec)?; }
            Some(rec)
        }

        /// Whether a query's answer names no record: NULL, or the -1 of
        /// a failed query, which is a 32-bit value at both widths.
        fn no_record(rec: sys::PRECORDCORE) -> bool {
            rec.is_null() || rec as usize as u32 == u32::MAX
        }

        /// The text of `rec`, in `buf` (empty without such a record).
        pub fn text_of<'b>(self, rec: Record, buf: &'b mut [u8]) -> &'b [u8] {
            if !self.has(rec) { return &[]; }
            // SAFETY: a record of this container; its text is one of this
            // program's `'static` strings.
            let text = unsafe { core::ptr::addr_of!((*rec.0).pszText).read_unaligned() };
            if text.is_null() { return &[]; }
            // SAFETY: the string is NUL-terminated (`insert`).
            let bytes = unsafe { CStr::from_ptr(text.cast()) }.to_bytes();
            let n = bytes.len().min(buf.len());
            buf[..n].copy_from_slice(&bytes[..n]);
            &buf[..n]
        }

        /// Record `index`'s text, in `buf` (empty past the last record).
        pub fn text_at<'b>(self, index: u32, buf: &'b mut [u8]) -> &'b [u8] {
            match self.record(index) {
                Some(rec) => self.text_of(rec, buf),
                None => &[],
            }
        }

        /// `CM_SETRECORDEMPHASIS` (`CRA_SELECTED`): select record `index`,
        /// or take its selection away.
        pub fn select(self, index: u32, on: bool) -> bool {
            self.record(index).is_some_and(|rec| ask(self.0, sys::CM_SETRECORDEMPHASIS, rec.0.cast(), mp_from_2short(u16::from(on), sys::CRA_SELECTED as u16)) as usize != 0)
        }

        /// `CM_QUERYRECORDEMPHASIS` (`CRA_SELECTED`): the first selected
        /// record's text, in `buf`; `None` when none is selected.
        pub fn selected<'b>(self, buf: &'b mut [u8]) -> Option<&'b [u8]> {
            if !self.is_there() { return None; }
            let rec = ask(self.0, sys::CM_QUERYRECORDEMPHASIS, mp_from_long(sys::CMA_FIRST), mp_from_long(sys::CRA_SELECTED))
                as sys::PRECORDCORE;
            if Self::no_record(rec) { return None; }
            Some(self.text_of(Record(rec), buf))
        }

        /// `CM_REMOVERECORD` of record `index`, freed (`CMA_FREE`).
        pub fn remove(self, index: u32) -> bool { self.record(index).is_some_and(|rec| self.remove_record(rec)) }

        /// `CM_REMOVERECORD` of `rec` and those below it, freed
        /// (`CMA_FREE`).
        pub fn remove_record(self, rec: Record) -> bool {
            if !self.has(rec) { return false; }
            let mut rec = rec.0;
            // -1 says the record was not removed.
            long_from_mp(ask(self.0, sys::CM_REMOVERECORD, mp_from_ptr(&mut rec as *mut sys::PRECORDCORE),
                              mp_from_2short(1, (sys::CMA_FREE | sys::CMA_INVALIDATE) as u16))) as i32 != -1
        }

        /// `CM_REMOVERECORD` of every record, freed (`CMA_FREE`); how many
        /// are left.
        pub fn clear(self) -> u32 {
            long_from_mp(ask(self.0, sys::CM_REMOVERECORD, core::ptr::null_mut(),
                              mp_from_2short(0, (sys::CMA_FREE | sys::CMA_INVALIDATE) as u16)))
        }
    }

    const _: () = assert!(core::mem::size_of::<sys::PSZ>() <= CELL_BYTES && core::mem::size_of::<sys::CDATE>() <= CELL_BYTES
        && core::mem::size_of::<sys::CTIME>() <= CELL_BYTES && core::mem::size_of::<sys::HPOINTER>() <= CELL_BYTES);

    /// A value set (`WC_VALUESET`): a grid of items, one of them
    /// selected (`VM_*`). Rows and columns count from 1.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct ValueSet(pub sys::HWND);

    impl ValueSet {
        /// A value set child of `parent` with `id`, of `rows` by
        /// `columns` items (its `VSCDATA`); `style`: `VS_TEXT`,
        /// `VS_BORDER` …
        pub fn create(parent: sys::HWND, style: u32, at: Place, id: u32, rows: u16, columns: u16) -> Option<ValueSet> {
            let data = sys::VSCDATA { cbSize: core::mem::size_of::<sys::VSCDATA>() as u32, usRowCount: rows, usColumnCount: columns };
            // SAFETY: the class is PM's value set, whose control data is
            // the VSCDATA given, alive for the call; no presentation
            // parameters.
            let hwnd = unsafe {
                sys::WinCreateWindow(parent, sys::WC_VALUESET.cast_const().cast(), c"".as_ptr().cast(), style, at.x, at.y, at.cx,
                                     at.cy, parent, sys::HWND_TOP as sys::HWND, id,
                                     (&data as *const sys::VSCDATA).cast_mut().cast(), core::ptr::null_mut())
            };
            (hwnd != 0).then_some(ValueSet(hwnd))
        }

        /// `VM_SETITEM`: the text of the item at (`row`, `column`) of a
        /// `VS_TEXT` value set. `'static`: the API lets a control keep
        /// the pointer.
        pub fn set_text(self, row: u16, column: u16, text: &'static CStr) -> bool {
            ask(self.0, sys::VM_SETITEM, mp_from_2short(row, column), mp_from_ptr(text.as_ptr())) as usize != 0
        }

        /// `VM_QUERYITEM` (its `VSTEXT`): the text of the item at (`row`,
        /// `column`), in `buf` (as much as fits; empty for no such item).
        pub fn text<'b>(self, row: u16, column: u16, buf: &'b mut [u8]) -> &'b [u8] {
            let vt = sys::VSTEXT { pszItemText: buf.as_mut_ptr().cast(), ulBufLen: u32::try_from(buf.len()).unwrap_or(u32::MAX) };
            // The text and its NUL go into `buf`, at most `ulBufLen` bytes;
            // a failed query answers -1.
            let n = long_from_mp(ask(self.0, sys::VM_QUERYITEM, mp_from_2short(row, column), mp_from_ptr(&vt as *const sys::VSTEXT)));
            if n == u32::MAX { return &[]; }
            &buf[..(n as usize).min(buf.len())]
        }

        /// `VM_SELECTITEM`: the item at (`row`, `column`) selected.
        pub fn select(self, row: u16, column: u16) -> bool {
            ask(self.0, sys::VM_SELECTITEM, mp_from_2short(row, column), core::ptr::null_mut()) as usize != 0
        }

        /// `VM_QUERYSELECTEDITEM`: the selected item's row and column.
        pub fn selected(self) -> (u16, u16) {
            let r = ask(self.0, sys::VM_QUERYSELECTEDITEM, core::ptr::null_mut(), core::ptr::null_mut());
            (short1_from_mp(r), short2_from_mp(r))
        }
    }

    /// Whether `window` is one of this program's.
    fn is_own(window: sys::HWND) -> bool {
        let (mut pid, mut tid) = (0, 0);
        let mut pib: sys::PPIB = core::ptr::null_mut();
        // SAFETY: places for what the calls write; the PIB stays where it
        // is while the program runs.
        unsafe {
            sys::WinQueryWindowProcess(window, &mut pid, &mut tid) != 0
                && sys::DosGetInfoBlocks(core::ptr::null_mut(), &mut pib) == 0
                && core::ptr::addr_of!((*pib).pib_ulpid).read_unaligned() == pid
        }
    }

    // ── The clipboard ────────────────────────────────────────────────────

    /// The clipboard, open for this thread (`WinOpenClipbrd`) and closed
    /// when dropped.
    pub struct Clipboard(sys::HAB);

    /// A format of the clipboard's with a name. Any program that asks for
    /// the same name gets its data.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Format(u32);

    impl Format {
        /// The format called `name`: the same one whoever asks by this
        /// name (an atom of the system's table, which it stays in). `None`
        /// for `"#1"` and the like, which name the system's formats.
        pub fn named(name: &CStr) -> Option<Format> {
            /// Atoms from here on have names; those below are numbers.
            const FIRST_NAMED: u32 = 0xC000;
            // SAFETY: plain values; a NUL-terminated name.
            let atom = unsafe { sys::WinAddAtom(sys::WinQuerySystemAtomTable(), name.as_ptr().cast()) };
            (atom >= FIRST_NAMED).then_some(Format(atom))
        }
    }

    /// One of the forms in which something is put on the clipboard.
    pub enum Content<'a> {
        Text(&'a [u8]),
        /// It is the clipboard's from then on.
        Bitmap(gpi::Bitmap),
        /// The bytes of a program's own format. Whoever reads them gets
        /// whole pages: their length must be in them if it matters.
        Own(Format, &'a [u8]),
    }

    /// The bytes of a page of memory.
    const PAGE: u32 = 4096;

    /// The most forms of one thing on the clipboard.
    const MAX_CONTENTS: usize = 8;

    /// `bytes` in giveable shared memory, which lies below 4 GB at both
    /// widths: the clipboard's calls take the address as a ULONG.
    fn shared_copy(bytes: &[u8]) -> Option<u32> {
        let size = u32::try_from(bytes.len()).ok()?;
        let mut block: sys::PVOID = core::ptr::null_mut();
        let flags = sys::PAG_COMMIT | sys::PAG_READ | sys::PAG_WRITE | sys::OBJ_GIVEABLE;
        // SAFETY: `block` is a valid place for the address.
        if unsafe { sys::DosAllocSharedMem(&mut block, core::ptr::null(), size.max(1), flags) } != 0 || block.is_null() { return None; }
        let Ok(at) = u32::try_from(block as usize) else {
            // SAFETY: the block just allocated.
            unsafe { sys::DosFreeMem(block) };
            return None;
        };
        // SAFETY: the block holds `size` bytes, and nobody else knows it.
        unsafe { core::ptr::copy_nonoverlapping(bytes.as_ptr(), block.cast::<u8>(), bytes.len()) };
        Some(at)
    }

    impl Clipboard {
        /// Open it; `None` when it cannot be opened.
        pub fn open(anchor: &Anchor) -> Option<Clipboard> {
            // SAFETY: plain values.
            (unsafe { sys::WinOpenClipbrd(anchor.handle()) } != 0).then_some(Clipboard(anchor.handle()))
        }

        /// Empty it (`WinEmptyClipbrd`). It frees what this program put
        /// there: that is the clipboard's since `set`.
        pub fn clear(&self) -> bool {
            // SAFETY: plain values.
            (unsafe { sys::WinEmptyClipbrd(self.0) }) != 0
        }

        /// Put one thing on it, in place of everything it holds: in each
        /// form of `contents`, of which a program takes the one it likes
        /// best. FALSE, with the clipboard empty, for a text with a NUL in
        /// it, more than eight forms, or without memory.
        pub fn set<'a>(&self, contents: impl IntoIterator<Item = Content<'a>>) -> bool {
            if !self.clear() { return false; }
            for (n, content) in contents.into_iter().enumerate() {
                if n >= MAX_CONTENTS || !self.put(content) {
                    self.clear();
                    return false;
                }
            }
            true
        }

        /// Add `content`; a block made for it is the clipboard's.
        fn put(&self, content: Content) -> bool {
            let (format, bytes) = match content {
                Content::Bitmap(bitmap) => {
                    let handle = bitmap.into_handle();
                    // SAFETY: plain values; the bitmap is the clipboard's now.
                    if unsafe { sys::WinSetClipbrdData(self.0, handle, sys::CF_BITMAP, sys::CFI_HANDLE) } != 0 { return true; }
                    // SAFETY: not taken: it is this program's still.
                    unsafe { sys::GpiDeleteBitmap(handle) };
                    return false;
                }
                Content::Text(text) if text.contains(&0) => return false,
                Content::Text(text) => (sys::CF_TEXT, alloc::borrow::Cow::Owned([text, b"\0"].concat())),
                Content::Own(format, bytes) => (format.0, alloc::borrow::Cow::Borrowed(bytes)),
            };
            let Some(at) = shared_copy(&bytes) else { return false };
            // SAFETY: plain values; the memory is the clipboard's from then
            // on, which frees it.
            if unsafe { sys::WinSetClipbrdData(self.0, at, format, sys::CFI_POINTER) } != 0 { return true; }
            // SAFETY: the block is still this program's.
            unsafe { sys::DosFreeMem(at as usize as sys::PVOID) };
            false
        }

        /// Put `text` on it as `CF_TEXT`, in place of everything it
        /// holds. FALSE for a text with a NUL in it or without memory.
        pub fn set_text(&self, text: &[u8]) -> bool { !text.contains(&0) && self.set([Content::Text(text)]) }

        /// Its data in a program's own `format`, in `buf`: as much as fits,
        /// and no more than the memory there is, which is whole pages.
        pub fn own<'b>(&self, format: Format, buf: &'b mut [u8]) -> Option<&'b [u8]> {
            // SAFETY: plain values.
            let (at, flags) = unsafe {
                let mut flags = 0;
                if sys::WinQueryClipbrdFmtInfo(self.0, format.0, &mut flags) == 0 { return None; }
                (sys::WinQueryClipbrdData(self.0, format.0), flags)
            };
            if at == 0 || flags & sys::CFI_POINTER == 0 { return None; }
            // The call counts from the start of the page.
            let into_page = at % PAGE;
            let (mut size, mut state) = (u32::try_from(buf.len()).unwrap_or(u32::MAX).saturating_add(into_page), 0);
            // SAFETY: the call reads no memory of the address, which may be
            // none, and writes the two words.
            if unsafe { sys::DosQueryMem(at as usize as sys::PVOID, &mut size, &mut state) } != 0 || state & sys::PAG_READ == 0 || state & sys::PAG_COMMIT == 0 { return None; }
            let n = buf.len().min(size.saturating_sub(into_page) as usize);
            // SAFETY: `size` bytes from there on are committed and can be
            // read, as asked just now; the clipboard is open, so nobody
            // takes them away.
            unsafe { core::ptr::copy_nonoverlapping(at as usize as *const u8, buf.as_mut_ptr(), n) };
            Some(&buf[..n])
        }

        /// A copy of its picture (`CF_BITMAP`); `None` when it holds none.
        pub fn bitmap(&self, anchor: &Anchor) -> Option<gpi::Bitmap> {
            // SAFETY: plain values.
            let handle = unsafe { sys::WinQueryClipbrdData(self.0, sys::CF_BITMAP) };
            // The clipboard's own, and let go so: it is not to be deleted.
            if handle == 0 { None } else { gpi::Bitmap::copy_of(anchor, handle) }
        }

        /// Its `CF_TEXT`, in `buf` (as much as fits, without the NUL);
        /// `None` when it holds no text.
        pub fn text<'b>(&self, buf: &'b mut [u8]) -> Option<&'b [u8]> {
            // SAFETY: plain values.
            let addr = unsafe { sys::WinQueryClipbrdData(self.0, sys::CF_TEXT) };
            if addr == 0 { return None; }
            // SAFETY: the clipboard's CF_TEXT is a NUL-terminated string
            // in memory this process can read while the clipboard is open.
            let bytes = unsafe { CStr::from_ptr(addr as usize as *const core::ffi::c_char) }.to_bytes();
            let n = bytes.len().min(buf.len());
            buf[..n].copy_from_slice(&bytes[..n]);
            Some(&buf[..n])
        }
    }

    impl Drop for Clipboard {
        fn drop(&mut self) {
            // SAFETY: plain values; opened in `open`.
            unsafe { sys::WinCloseClipbrd(self.0) };
        }
    }

    // ── Help ─────────────────────────────────────────────────────────────

    /// A Help Manager instance (`WinCreateHelpInstance`), destroyed when
    /// dropped.
    pub struct Help(sys::HWND);

    impl Help {
        /// An instance whose help window is titled `title`, showing the
        /// panels of `library` (a `.HLP` file's name; `None`: none yet).
        /// The Help Manager's error code when it cannot be made.
        pub fn create(anchor: &Anchor, title: &CStr, library: Option<&CStr>) -> Result<Help, u32> {
            // SAFETY: HELPINIT is plain data, valid zeroed.
            let mut init: sys::HELPINIT = unsafe { core::mem::zeroed() };
            init.cb = core::mem::size_of::<sys::HELPINIT>() as u32;
            init.pszHelpWindowTitle = title.as_ptr().cast_mut().cast();
            init.pszHelpLibraryName = library.map_or(core::ptr::null_mut(), |l| l.as_ptr().cast_mut().cast());
            // SAFETY: `init` is a valid HELPINIT; its strings live until
            // the call returns.
            let hwnd = unsafe { sys::WinCreateHelpInstance(anchor.handle(), &mut init) };
            let rc = init.ulReturnCode;
            if hwnd == 0 { return Err(if rc != 0 { rc } else { u32::MAX }); }
            if rc != 0 {
                // SAFETY: the instance just made.
                unsafe { sys::WinDestroyHelpInstance(hwnd) };
                return Err(rc);
            }
            Ok(Help(hwnd))
        }

        /// Serve `frame` and the windows it owns (`WinAssociateHelpInstance`).
        pub fn associate(&self, frame: sys::HWND) -> bool {
            // SAFETY: plain values.
            unsafe { sys::WinAssociateHelpInstance(self.0, frame) != 0 }
        }

        /// The help window's handle, for the `HM_*` messages ([`send`]).
        pub fn handle(&self) -> sys::HWND {
            self.0
        }
    }

    impl Drop for Help {
        fn drop(&mut self) {
            // SAFETY: plain values; made in `create`.
            unsafe { sys::WinDestroyHelpInstance(self.0) };
        }
    }

    // ── Drag and drop ────────────────────────────────────────────────────

    /// Direct manipulation (`Drg*`): what a source offers, and what a
    /// target is told in its `DM_*` messages.
    pub mod drag {
        use super::{is_own, sys};
        use alloc::rc::Rc;
        use core::ffi::CStr;

        /// One object offered: its type (`"Plain Text"`), rendering
        /// mechanisms and formats (`"<DRM_OS2FILE,DRF_TEXT>"`), where it
        /// is and what it is called there and at the target, the
        /// operations allowed (`DO_COPYABLE`, `DO_MOVEABLE` …) and the
        /// source's own number for it.
        #[derive(Clone, Copy, Debug)]
        pub struct Item<'a> {
            pub kind: &'a CStr,
            pub rmf: &'a CStr,
            pub container: &'a CStr,
            pub source_name: &'a CStr,
            pub target_name: &'a CStr,
            pub operations: u16,
            pub id: u32,
        }

        /// The fields of a drag item that are strings.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Name {
            Kind,
            Rmf,
            Container,
            Source,
            Target,
        }

        /// A `DRAGINFO`: the source's own ([`Info::new`], freed when
        /// dropped), or the one a `DM_*` message names ([`Info::access`]
        /// and, for `DM_DROP`, [`Info::accept`], let go when dropped).
        ///
        /// Its string handles are the source's until the user drops it on
        /// a window, and that window's from then on.
        pub struct Info {
            info: sys::PDRAGINFO,
            hold: Hold,
            /// Whether its string handles go with it.
            has_strings: core::cell::Cell<bool>,
        }

        /// What dropping an [`Info`] gives back.
        #[derive(Clone, Copy, PartialEq, Eq)]
        enum Hold {
            /// All of it: `new` made it.
            Made,
            /// This program's access to another's.
            Given,
            /// Nothing: a drag within the program, whose source has it.
            Lent,
        }

        impl Info {
            /// What `source` offers: `items`, at least one.
            pub fn new(source: sys::HWND, items: &[Item]) -> Option<Info> {
                let count = u32::try_from(items.len()).ok().filter(|&n| n > 0)?;
                // SAFETY: plain values.
                let info = unsafe { sys::DrgAllocDraginfo(count) };
                if info.is_null() { return None; }
                let made = Info { info, hold: Hold::Made, has_strings: core::cell::Cell::new(true) };
                // Equal texts share a counted handle, and whoever gives the
                // strings back does it once a handle
                // (`DrgDeleteDraginfoStrHandles`): one reference is kept of
                // each.
                let mut kept: alloc::vec::Vec<sys::HSTR> = alloc::vec::Vec::new();
                // SAFETY: the DRAGINFO just allocated, written in place
                // (packed: unaligned).
                unsafe { core::ptr::addr_of_mut!((*info).hwndSource).write_unaligned(source) };
                for (i, item) in items.iter().enumerate() {
                    // SAFETY: the strings are NUL-terminated.
                    let handle = |s: &CStr| unsafe { sys::DrgAddStrHandle(s.as_ptr().cast()) };
                    let before = kept.len();
                    let mut di = sys::DRAGITEM {
                        hwndItem: source, ulItemID: item.id, hstrType: handle(item.kind), hstrRMF: handle(item.rmf),
                        hstrContainerName: handle(item.container), hstrSourceName: handle(item.source_name),
                        hstrTargetName: handle(item.target_name), cxOffset: 0, cyOffset: 0, fsControl: 0,
                        fsSupportedOps: item.operations,
                    };
                    let handles = [di.hstrType, di.hstrRMF, di.hstrContainerName, di.hstrSourceName, di.hstrTargetName];
                    for hstr in handles.into_iter().filter(|&h| h != 0) {
                        if kept.contains(&hstr) {
                            // SAFETY: a reference made above, one too many.
                            unsafe { sys::DrgDeleteStrHandle(hstr) };
                        } else {
                            kept.push(hstr);
                        }
                    }
                    // A string without a handle (too long, or no room), or
                    // an item not set (SAFETY: `di` is a DRAGITEM of the
                    // size given; `i` is below the count allocated).
                    if handles.contains(&0)
                        || unsafe { sys::DrgSetDragitem(info, &mut di, core::mem::size_of::<sys::DRAGITEM>() as u32, i as u32) } == 0
                    {
                        // The item's own handles are in no DRAGINFO:
                        // deleted here; dropping `made` frees the items
                        // before it.
                        for &hstr in &kept[before..] {
                            // SAFETY: a handle made above.
                            unsafe { sys::DrgDeleteStrHandle(hstr) };
                        }
                        return None;
                    }
                }
                Some(made)
            }

            /// The `DRAGINFO` a `DM_DRAGOVER` or `DM_DRAGLEAVE` names in
            /// its first parameter (`DrgAccessDraginfo`).
            ///
            /// # Safety
            /// `mp1` must be the first parameter of such a message, while
            /// its window procedure handles it, and the value must be
            /// dropped before that procedure returns: later its address
            /// may name another drag's `DRAGINFO`.
            pub unsafe fn access(mp1: sys::MPARAM) -> Option<Info> {
                let info = mp1 as sys::PDRAGINFO;
                // SAFETY: the caller's word: a drag's DRAGINFO.
                if info.is_null() || unsafe { sys::DrgAccessDraginfo(info) } == 0 { return None; }
                let mut got = Info { info, hold: Hold::Given, has_strings: core::cell::Cell::new(false) };
                if is_own(got.source()) { got.hold = Hold::Lent; }
                Some(got)
            }

            /// The `DRAGINFO` a `DM_DROP` names in its first parameter: as
            /// [`access`](Info::access), and its strings are the target's
            /// now, given back when this value is dropped.
            ///
            /// # Safety
            /// As for `access`, with the first parameter of a `DM_DROP`,
            /// accepted once. Only what a target keeps for a [`Transfer`]
            /// the source agreed to may live on, until the source was told
            /// its end: it keeps the `DRAGINFO` so long.
            pub unsafe fn accept(mp1: sys::MPARAM) -> Option<Info> {
                // SAFETY: the caller's word.
                let got = unsafe { Info::access(mp1) }?;
                got.has_strings.set(true);
                Some(got)
            }

            /// How many items it holds.
            pub fn count(&self) -> u32 {
                // SAFETY: a DRAGINFO this value holds.
                unsafe { sys::DrgQueryDragitemCount(self.info) }
            }

            /// The window it comes from.
            pub fn source(&self) -> sys::HWND {
                // SAFETY: a DRAGINFO this value holds, read in place (packed).
                unsafe { core::ptr::addr_of!((*self.info).hwndSource).read_unaligned() }
            }

            /// The source is told that item `index` was taken or not, which
            /// ends what the two say to each other of it
            /// (`DM_ENDCONVERSATION`).
            pub fn end(&self, index: u32, taken: bool) {
                let item = self.item(index);
                if item.is_null() { return; }
                // SAFETY: an item of this DRAGINFO, read in place (packed).
                let (window, id) = unsafe { (core::ptr::addr_of!((*item).hwndItem).read_unaligned(), core::ptr::addr_of!((*item).ulItemID).read_unaligned()) };
                let how = if taken { sys::DMFL_TARGETSUCCESSFUL } else { sys::DMFL_TARGETFAIL };
                // SAFETY: plain values.
                unsafe { sys::DrgSendTransferMsg(window, sys::DM_ENDCONVERSATION, super::mp_from_long(id), super::mp_from_long(how)) };
            }

            fn item(&self, index: u32) -> sys::PDRAGITEM {
                // SAFETY: a DRAGINFO this value holds; NULL past the last.
                unsafe { sys::DrgQueryDragitemPtr(self.info, index) }
            }

            /// String `name` of item `index`, in `buf` (as much as fits;
            /// empty past the last item).
            pub fn name<'b>(&self, index: u32, name: Name, buf: &'b mut [u8]) -> &'b [u8] {
                let item = self.item(index);
                if item.is_null() || buf.is_empty() { return &[]; }
                // SAFETY: an item of this DRAGINFO, read in place (packed).
                let hstr = unsafe {
                    match name {
                        Name::Kind => core::ptr::addr_of!((*item).hstrType).read_unaligned(),
                        Name::Rmf => core::ptr::addr_of!((*item).hstrRMF).read_unaligned(),
                        Name::Container => core::ptr::addr_of!((*item).hstrContainerName).read_unaligned(),
                        Name::Source => core::ptr::addr_of!((*item).hstrSourceName).read_unaligned(),
                        Name::Target => core::ptr::addr_of!((*item).hstrTargetName).read_unaligned(),
                    }
                };
                string(hstr, buf)
            }

            /// The operations item `index` allows (0 past the last).
            pub fn operations(&self, index: u32) -> u16 {
                let item = self.item(index);
                if item.is_null() { return 0; }
                // SAFETY: an item of this DRAGINFO, read in place (packed).
                unsafe { core::ptr::addr_of!((*item).fsSupportedOps).read_unaligned() }
            }

            /// Whether item `index` is of type `kind` (`DrgVerifyType`).
            pub fn is_kind(&self, index: u32, kind: &CStr) -> bool {
                let item = self.item(index);
                // SAFETY: an item of this DRAGINFO; a NUL-terminated string.
                !item.is_null() && unsafe { sys::DrgVerifyType(item, kind.as_ptr().cast()) } != 0
            }

            /// Whether item `index` can be rendered by `mechanism` in
            /// `format` (`DrgVerifyRMF`).
            pub fn renders(&self, index: u32, mechanism: &CStr, format: &CStr) -> bool {
                let item = self.item(index);
                // SAFETY: an item of this DRAGINFO; NUL-terminated strings.
                !item.is_null() && unsafe { sys::DrgVerifyRMF(item, mechanism.as_ptr().cast(), format.as_ptr().cast()) } != 0
            }

            /// Drag it from `source` under the pointer `icon` until the
            /// user drops it or ends the drag (`DrgDrag`): the window it
            /// was dropped on, `None` for no drop. After a drop its strings
            /// are that window's.
            pub fn drag(&self, source: sys::HWND, icon: sys::HPOINTER) -> Option<sys::HWND> {
                // SAFETY: DRAGIMAGE is plain data, valid zeroed.
                let mut image: sys::DRAGIMAGE = unsafe { core::mem::zeroed() };
                image.cb = core::mem::size_of::<sys::DRAGIMAGE>() as u16;
                image.hImage = icon;
                image.fl = sys::DRG_ICON;
                // SAFETY: a DRAGINFO this value holds and one DRAGIMAGE,
                // alive for the call.
                let target = unsafe { sys::DrgDrag(source, self.info, &mut image, 1, sys::VK_ENDDRAG as i32, core::ptr::null_mut()) };
                if target != 0 { self.has_strings.set(false); }
                (target != 0).then_some(target)
            }
        }

        /// What a target asks the source of a drag for (a `DRAGTRANSFER`):
        /// that it makes one of its items into something the target can
        /// take. The target asks in `DM_DROP`, and when the source says it
        /// will, keeps this value until `DM_RENDERCOMPLETE` names it
        /// ([`is_named_by`](Transfer::is_named_by)). The drag's
        /// [`Info`] lives as long.
        pub struct Transfer {
            transfer: sys::PDRAGTRANSFER,
            info: Rc<Info>,
            index: u32,
        }

        impl Transfer {
            /// Ask for item `index` of `info` for window `target`: by `rmf`,
            /// one pair of the item's (`"<DRM_OS2FILE,DRF_TEXT>"`), under the
            /// name `to`, for `operation` (`DO_COPY` …).
            pub fn new(target: sys::HWND, info: &Rc<Info>, index: u32, rmf: &CStr, to: &CStr, operation: u16) -> Option<Transfer> {
                let item = info.item(index);
                if item.is_null() { return None; }
                // SAFETY: plain values.
                let transfer = unsafe { sys::DrgAllocDragtransfer(1) };
                if transfer.is_null() { return None; }
                let made = Transfer { transfer, info: info.clone(), index };
                // SAFETY: the DRAGTRANSFER just made, all zero but its `cb`,
                // written in place (packed: unaligned); the strings are
                // NUL-terminated. `drop` gives the handles back.
                unsafe {
                    core::ptr::addr_of_mut!((*transfer).hwndClient).write_unaligned(target);
                    core::ptr::addr_of_mut!((*transfer).pditem).write_unaligned(item);
                    core::ptr::addr_of_mut!((*transfer).hstrSelectedRMF).write_unaligned(sys::DrgAddStrHandle(rmf.as_ptr().cast()));
                    core::ptr::addr_of_mut!((*transfer).hstrRenderToName).write_unaligned(sys::DrgAddStrHandle(to.as_ptr().cast()));
                    core::ptr::addr_of_mut!((*transfer).usOperation).write_unaligned(operation);
                }
                let (rmf, to) = strings(transfer);
                (rmf != 0 && to != 0).then_some(made)
            }

            fn send(&self, message: sys::ULONG) -> bool {
                let item = self.info.item(self.index);
                if item.is_null() { return false; }
                // SAFETY: an item of the DRAGINFO this value keeps, and its
                // own DRAGTRANSFER.
                unsafe {
                    let window = core::ptr::addr_of!((*item).hwndItem).read_unaligned();
                    super::long_from_mp(sys::DrgSendTransferMsg(window, message, self.transfer.cast(), core::ptr::null_mut())) != 0
                }
            }

            /// The source is to get ready (`DM_RENDERPREPARE`), before
            /// [`render`](Transfer::render).
            pub fn prepare(&self) -> bool { self.send(sys::DM_RENDERPREPARE) }

            /// Ask the source for it (`DM_RENDER`): `true` when it will, and
            /// then says how it went by `DM_RENDERCOMPLETE`. When not,
            /// [`is_native`](Transfer::is_native) says whether the target is
            /// to do it itself.
            pub fn render(&self) -> bool { self.send(sys::DM_RENDER) }

            /// The source left it to the target (`DMFL_NATIVERENDER`).
            pub fn is_native(&self) -> bool {
                // SAFETY: this value's own DRAGTRANSFER (packed).
                unsafe { u32::from(core::ptr::addr_of!((*self.transfer).fsReply).read_unaligned()) & sys::DMFL_NATIVERENDER != 0 }
            }

            /// Whether the first parameter of a `DM_RENDERCOMPLETE` names it.
            pub fn is_named_by(&self, mp1: sys::MPARAM) -> bool { core::ptr::eq(mp1.cast(), self.transfer) }

            /// The source is told whether the target has it
            /// ([`Info::end`]), and this is let go.
            pub fn end(self, taken: bool) { self.info.end(self.index, taken); }
        }

        impl Drop for Transfer {
            fn drop(&mut self) {
                let (rmf, to) = strings(self.transfer);
                for hstr in [rmf, to] {
                    // SAFETY: plain values.
                    if hstr != 0 { unsafe { sys::DrgDeleteStrHandle(hstr) }; }
                }
                // SAFETY: the DRAGTRANSFER `new` made.
                unsafe { sys::DrgFreeDragtransfer(self.transfer) };
            }
        }

        /// How a rendering went, as the source says it
        /// (`DM_RENDERCOMPLETE`).
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Rendered {
            Done,
            Failed,
            /// It failed, and the target may ask for it once more.
            TryAgain,
        }

        impl Rendered {
            /// What the second parameter of a `DM_RENDERCOMPLETE` says.
            pub fn from_mp(mp2: sys::MPARAM) -> Rendered {
                let flags = super::long_from_mp(mp2);
                if flags & sys::DMFL_RENDEROK != 0 { Rendered::Done } else if flags & sys::DMFL_RENDERRETRY != 0 { Rendered::TryAgain } else { Rendered::Failed }
            }
        }

        /// A target's [`Transfer`], as the source sees it in `DM_RENDER` and
        /// `DM_RENDERPREPARE`. It answers the message with
        /// [`mp_from_long`](super::mp_from_long)`(1)` when it can render the
        /// item, and tells the target when that is done.
        pub struct Request(sys::PDRAGTRANSFER);

        impl Drop for Request {
            fn drop(&mut self) {
                // SAFETY: as in `leave_to_target`; another program's, of
                // which this one was given its access.
                if !is_own(self.target()) { unsafe { sys::DrgFreeDragtransfer(self.0) }; }
            }
        }

        impl Request {
            /// The `DRAGTRANSFER` such a message names in its first
            /// parameter.
            ///
            /// # Safety
            /// `mp1` must be the first parameter of such a message, and the
            /// value may be used while its window procedure handles it; when
            /// that answers TRUE, until [`complete`](Request::complete) was
            /// called.
            pub unsafe fn access(mp1: sys::MPARAM) -> Option<Request> {
                (!mp1.is_null()).then_some(Request(mp1.cast()))
            }

            /// It is left to the target, with FALSE as the answer to
            /// `DM_RENDER`.
            pub fn leave_to_target(&self) {
                // SAFETY: a DRAGTRANSFER, by the word given to `access`
                // (packed: unaligned).
                unsafe { core::ptr::addr_of_mut!((*self.0).fsReply).write_unaligned(sys::DMFL_NATIVERENDER as u16) };
            }

            /// The source's own number for the item asked for.
            pub fn item_id(&self) -> u32 {
                // SAFETY: as in `leave_to_target`; the item is the drag's.
                unsafe {
                    let item = core::ptr::addr_of!((*self.0).pditem).read_unaligned();
                    if item.is_null() { 0 } else { core::ptr::addr_of!((*item).ulItemID).read_unaligned() }
                }
            }

            /// The window that asks.
            pub fn target(&self) -> sys::HWND {
                // SAFETY: as in `leave_to_target`.
                unsafe { core::ptr::addr_of!((*self.0).hwndClient).read_unaligned() }
            }

            /// What for (`DO_COPY`, `DO_MOVE` …).
            pub fn operation(&self) -> u16 {
                // SAFETY: as in `leave_to_target`.
                unsafe { core::ptr::addr_of!((*self.0).usOperation).read_unaligned() }
            }

            /// By which mechanism and in which format, in `buf`.
            pub fn rmf<'b>(&self, buf: &'b mut [u8]) -> &'b [u8] { string(strings(self.0).0, buf) }

            /// Under which name, in `buf`.
            pub fn to<'b>(&self, buf: &'b mut [u8]) -> &'b [u8] { string(strings(self.0).1, buf) }

            /// Tell the target how it went (`DM_RENDERCOMPLETE`, posted).
            pub fn complete(self, how: Rendered) -> bool {
                let flags = match how {
                    Rendered::Done => sys::DMFL_RENDEROK,
                    Rendered::Failed => sys::DMFL_RENDERFAIL,
                    Rendered::TryAgain => sys::DMFL_RENDERFAIL | sys::DMFL_RENDERRETRY,
                };
                // SAFETY: as in `leave_to_target`.
                unsafe { sys::DrgPostTransferMsg(self.target(), sys::DM_RENDERCOMPLETE, self.0, flags, 0, 1) != 0 }
            }
        }

        /// The string handles of `transfer`, a DRAGTRANSFER: the mechanism
        /// and format, and the name.
        fn strings(transfer: sys::PDRAGTRANSFER) -> (sys::HSTR, sys::HSTR) {
            // SAFETY: the callers' own one, or one `access` was given (packed).
            unsafe { (core::ptr::addr_of!((*transfer).hstrSelectedRMF).read_unaligned(), core::ptr::addr_of!((*transfer).hstrRenderToName).read_unaligned()) }
        }

        /// The string of handle `hstr`, in `buf`.
        fn string(hstr: sys::HSTR, buf: &mut [u8]) -> &[u8] {
            if buf.is_empty() { return &[]; }
            let max = u32::try_from(buf.len()).unwrap_or(u32::MAX);
            // SAFETY: `buf` is writable for `max` bytes.
            let n = unsafe { sys::DrgQueryStrName(hstr, max, buf.as_mut_ptr().cast()) } as usize;
            &buf[..n.min(buf.len())]
        }

        impl Drop for Info {
            fn drop(&mut self) {
                // SAFETY: the DRAGINFO this value holds: the source's
                // own, or the access a message gave.
                unsafe {
                    if self.has_strings.get() { sys::DrgDeleteDraginfoStrHandles(self.info); }
                    if self.hold != Hold::Lent { sys::DrgFreeDraginfo(self.info); }
                }
            }
        }
    }

    // ── Standard dialogs ─────────────────────────────────────────────────

    /// The standard file dialog (`WinFileDlg`), owned by `owner`, titled
    /// `title`: an Open dialog, or with `save` a Save as one, starting at
    /// `initial` (a name or a pattern such as `"C:\\*.TXT"`). The file
    /// chosen, in `buf`; `None` when it was cancelled or failed.
    pub fn file_dialog<'b>(owner: sys::HWND, title: &CStr, save: bool, initial: &CStr, buf: &'b mut [u8]) -> Option<&'b [u8]> {
        // SAFETY: FILEDLG is plain data (pointers, numbers, no procedure),
        // valid zeroed.
        let mut fd: sys::FILEDLG = unsafe { core::mem::zeroed() };
        fd.cbSize = core::mem::size_of::<sys::FILEDLG>() as u32;
        fd.fl = sys::FDS_CENTER | if save { sys::FDS_SAVEAS_DIALOG } else { sys::FDS_OPEN_DIALOG };
        fd.pszTitle = title.as_ptr().cast_mut().cast();
        let start = initial.to_bytes();
        let mut full = fd.szFullFile;
        if start.len() >= full.len() { return None; }
        for (d, &s) in full.iter_mut().zip(start) { *d = s as sys::CHAR; }
        fd.szFullFile = full;
        // SAFETY: `fd` is a valid FILEDLG for the call's length; its strings
        // live until it returns.
        let hwnd = unsafe { sys::WinFileDlg(sys::HWND_DESKTOP, owner, &mut fd) };
        let full = fd.szFullFile;
        if hwnd == 0 || fd.lReturn != sys::DID_OK as i32 { return None; }
        let n = full.iter().position(|&c| c == 0).unwrap_or(full.len()).min(buf.len());
        for (d, &s) in buf.iter_mut().zip(&full[..n]) { *d = s as u8; }
        Some(&buf[..n])
    }

    /// The standard font dialog (`WinFontDlg`), owned by `owner`, titled
    /// `title`, starting at family `family` (its buffer too, which the
    /// family chosen replaces) and `points`: the family's length and the
    /// size chosen in points; `None` when it was cancelled or failed.
    pub fn font_dialog(owner: sys::HWND, title: &CStr, family: &mut [u8], points: u16) -> Option<(usize, u16)> {
        let len = u16::try_from(family.len()).ok().filter(|&n| n > 1)?;
        if !family.contains(&0) { return None; }
        // SAFETY: plain values; released below.
        let hps = unsafe { sys::WinGetPS(owner) };
        // SAFETY: FONTDLG is plain data, valid zeroed.
        let mut fd: sys::FONTDLG = unsafe { core::mem::zeroed() };
        fd.cbSize = core::mem::size_of::<sys::FONTDLG>() as u32;
        fd.hpsScreen = hps;
        fd.pszTitle = title.as_ptr().cast_mut().cast();
        fd.pszFamilyname = family.as_mut_ptr().cast();
        fd.usFamilyBufLen = len;
        fd.fxPointSize = (i32::from(points)) << 16;
        fd.fl = sys::FNTS_CENTER;
        fd.clrFore = sys::CLR_BLACK as i32;
        fd.clrBack = sys::CLR_WHITE as i32;
        // SAFETY: `fd` is a valid FONTDLG; its family buffer holds `len`
        // bytes and lives until the call returns.
        let hwnd = unsafe { sys::WinFontDlg(sys::HWND_DESKTOP, owner, &mut fd) };
        // SAFETY: the presentation space got above.
        unsafe { sys::WinReleasePS(hps) };
        if hwnd == 0 || fd.lReturn != sys::DID_OK as i32 { return None; }
        let n = family.iter().position(|&c| c == 0).unwrap_or(family.len());
        let size = fd.fxPointSize;
        Some((n, u16::try_from(size >> 16).unwrap_or(0)))
    }

    /// A window's font (`PP_FONTNAMESIZE`, `"10.Helv"`): set it.
    pub fn set_font(hwnd: sys::HWND, font: &CStr) -> bool {
        let bytes = font.to_bytes_with_nul();
        let Ok(len) = u32::try_from(bytes.len()) else { return false };
        // SAFETY: `bytes` is readable for `len` bytes.
        unsafe { sys::WinSetPresParam(hwnd, sys::PP_FONTNAMESIZE, len, bytes.as_ptr().cast_mut().cast()) != 0 }
    }

    /// A window's own font (`PP_FONTNAMESIZE`, not its owner's), in `buf`
    /// without its NUL; empty when it has none.
    pub fn font<'b>(hwnd: sys::HWND, buf: &'b mut [u8]) -> &'b [u8] {
        let len = u32::try_from(buf.len()).unwrap_or(u32::MAX);
        let mut id: sys::ULONG = 0;
        // SAFETY: `buf` is writable for `len` bytes; `id` is a valid place.
        let n = unsafe { sys::WinQueryPresParam(hwnd, sys::PP_FONTNAMESIZE, 0, &mut id, len, buf.as_mut_ptr().cast(),
                                                sys::QPF_NOINHERIT) } as usize;
        let got = &buf[..n.min(buf.len())];
        got.split(|&b| b == 0).next().unwrap_or(&[])
    }

    // ── Drawing (GPI) ────────────────────────────────────────────────────

    /// Drawing on a presentation space (inside [`paint`]): the current
    /// colour and position, lines and boxes, text in a font of one's
    /// choice, and bitmaps.
    pub mod gpi {
        use super::{sys, Anchor};
        use alloc::vec::Vec;
        use core::ffi::CStr;

        /// Set the colour of what is drawn next (`CLR_*`, as a `LONG`).
        pub fn set_color(hps: sys::HPS, color: i32) -> bool {
            // SAFETY: plain values.
            unsafe { sys::GpiSetColor(hps, color) != 0 }
        }

        /// Move the current position to (`x`, `y`).
        pub fn move_to(hps: sys::HPS, x: i32, y: i32) -> bool {
            let mut at = sys::POINTL { x, y };
            // SAFETY: `at` is a POINTL the call reads.
            unsafe { sys::GpiMove(hps, &mut at) != 0 }
        }

        /// A line from the current position to (`x`, `y`), which becomes
        /// the current position.
        pub fn line_to(hps: sys::HPS, x: i32, y: i32) -> bool {
            let mut at = sys::POINTL { x, y };
            // SAFETY: as in `move_to`.
            unsafe { sys::GpiLine(hps, &mut at) != sys::GPI_ERROR as sys::LONG }
        }

        /// A box from the current position to the corner (`x`, `y`):
        /// outlined, or filled with the current colour.
        pub fn box_to(hps: sys::HPS, x: i32, y: i32, filled: bool) -> bool {
            let mut corner = sys::POINTL { x, y };
            let control = if filled { sys::DRO_OUTLINEFILL } else { sys::DRO_OUTLINE };
            // SAFETY: as in `move_to`.
            unsafe { sys::GpiBox(hps, control as sys::LONG, &mut corner, 0, 0) != sys::GPI_ERROR as sys::LONG }
        }

        /// A font to write in: its family (`"IBM Plex Sans"`; empty: the
        /// default one), its height in pels, and how it looks.
        #[derive(Clone, Copy, Debug)]
        pub struct Font<'a> {
            pub family: &'a CStr,
            pub height: u16,
            pub bold: bool,
            pub italic: bool,
            pub underlined: bool,
            pub struck_out: bool,
        }

        impl<'a> Font<'a> {
            /// `family` at `height`, upright and plain.
            pub fn new(family: &'a CStr, height: u16) -> Font<'a> {
                Font { family, height, bold: false, italic: false, underlined: false, struck_out: false }
            }
        }

        /// The numbers [`with_font`] gives its fonts in a presentation
        /// space, from the last there is down: a program that numbers its
        /// own does so from 1 up.
        const FONTS: core::ops::RangeInclusive<sys::LONG> = 200..=254;

        /// `draw` with `font` (`GpiCreateLogFont`, `GpiSetCharSet`), and the
        /// font that was there before afterwards. A family that is not there
        /// is one that is like it, or the default one. `None`, with nothing
        /// drawn, for a family's name that is too long. One within another
        /// is fine, to a depth of fifty.
        pub fn with_font<R>(hps: sys::HPS, font: &Font, draw: impl FnOnce(sys::HPS) -> R) -> Option<R> {
            // SAFETY: FATTRS is plain data, valid zeroed.
            let mut f: sys::FATTRS = unsafe { core::mem::zeroed() };
            let name = font.family.to_bytes_with_nul();
            let mut face = f.szFacename;
            if name.len() > face.len() { return None; }
            for (to, from) in face.iter_mut().zip(name) { *to = *from as _; }
            f.szFacename = face;
            f.usRecordLength = core::mem::size_of::<sys::FATTRS>() as u16;
            f.lMaxBaselineExt = font.height.into();
            let looks = [(font.bold, sys::FATTR_SEL_BOLD), (font.italic, sys::FATTR_SEL_ITALIC), (font.underlined, sys::FATTR_SEL_UNDERSCORE), (font.struck_out, sys::FATTR_SEL_STRIKEOUT)];
            f.fsSelection = looks.iter().filter(|l| l.0).fold(0, |all, l| all | l.1) as u16;
            // SAFETY: CHARBUNDLE is plain data, valid zeroed; the call
            // writes it.
            let before = unsafe {
                let mut now: sys::CHARBUNDLE = core::mem::zeroed();
                if sys::GpiQueryAttrs(hps, sys::PRIM_CHAR as i32, sys::CBB_SET, (&raw mut now).cast()) == sys::GPI_ALTERROR { return None; }
                sys::LONG::from(now.usSet)
            };
            // One within another takes the number below it.
            let id = if FONTS.contains(&before) { before - 1 } else { *FONTS.end() };
            if !FONTS.contains(&id) { return None; }
            // SAFETY: `f` is a FATTRS the call reads.
            if unsafe { sys::GpiCreateLogFont(hps, core::ptr::null_mut(), id, &mut f) } == sys::GPI_ERROR as sys::LONG { return None; }
            // SAFETY: plain values, here and below.
            let done = (unsafe { sys::GpiSetCharSet(hps, id) } != 0).then(|| draw(hps));
            unsafe {
                sys::GpiSetCharSet(hps, before);
                sys::GpiDeleteSetId(hps, id);
            }
            done
        }

        /// How wide `text` is in the current font: where the next one would
        /// begin.
        pub fn text_width(hps: sys::HPS, text: &[u8]) -> Option<i32> {
            let mut points = [sys::POINTL { x: 0, y: 0 }; sys::TXTBOX_COUNT as usize];
            let n = i32::try_from(text.len()).ok()?;
            // SAFETY: `text` has `n` bytes, which the call only reads, and
            // `points` has as many as named.
            let ok = unsafe { sys::GpiQueryTextBox(hps, n, text.as_ptr().cast_mut().cast(), sys::TXTBOX_COUNT as i32, points.as_mut_ptr()) };
            (ok != 0).then_some(points[sys::TXTBOX_CONCAT as usize].x)
        }

        /// A presentation space of memory: what is drawn on it goes into a
        /// [`Bitmap`].
        pub struct Memory { dc: sys::HDC, ps: sys::HPS }

        impl Memory {
            pub fn new(anchor: &Anchor) -> Option<Memory> {
                // SAFETY: plain values; a NUL-terminated token, no data.
                let dc = unsafe { sys::DevOpenDC(anchor.handle(), sys::OD_MEMORY as i32, c"*".as_ptr().cast(), 0, core::ptr::null_mut(), 0) };
                if dc == 0 { return None; }
                let mut size = sys::SIZEL { cx: 0, cy: 0 };
                // SAFETY: `size` is a SIZEL the call reads.
                let ps = unsafe { sys::GpiCreatePS(anchor.handle(), dc, &mut size, sys::PU_PELS | sys::GPIT_MICRO | sys::GPIA_ASSOC) };
                // Closed when dropped, without a space too.
                let made = Memory { dc, ps };
                (ps != 0).then_some(made)
            }

            /// `draw` with `bitmap` as what is drawn on; what was before is
            /// again afterwards.
            pub fn with<R>(&self, bitmap: &Bitmap, draw: impl FnOnce(sys::HPS) -> R) -> Option<R> { self.with_handle(bitmap.0, draw) }

            fn with_handle<R>(&self, bitmap: sys::HBITMAP, draw: impl FnOnce(sys::HPS) -> R) -> Option<R> {
                // SAFETY: plain values.
                let before = unsafe { sys::GpiSetBitmap(self.ps, bitmap) };
                if before == sys::HBM_ERROR { return None; }
                let done = draw(self.ps);
                // SAFETY: as above.
                unsafe { sys::GpiSetBitmap(self.ps, before) };
                Some(done)
            }
        }

        impl Drop for Memory {
            fn drop(&mut self) {
                // SAFETY: plain values; made in `new`.
                unsafe {
                    if self.ps != 0 { sys::GpiDestroyPS(self.ps); }
                    sys::DevCloseDC(self.dc);
                }
            }
        }

        /// A bitmap of 24 bits a pel, deleted when dropped.
        #[derive(Debug)]
        pub struct Bitmap(sys::HBITMAP);

        /// The bytes of a pel, and what the bytes of a row are a multiple of.
        const PEL: usize = 3;
        const ROW: usize = 4;
        /// The longest side.
        const MAX_SIDE: u32 = 16384;

        /// The bytes of a row of `cx` pels, of a side that is allowed.
        fn row(cx: u32) -> usize { (cx as usize * PEL).next_multiple_of(ROW) }

        /// Room for the rows of `cx` by `cy` pels, black; `None` without the
        /// memory.
        fn rows(cx: u32, cy: u32) -> Option<Vec<u8>> {
            let (size, mut bytes) = (row(cx) * cy as usize, Vec::new());
            bytes.try_reserve_exact(size).ok()?;
            bytes.resize(size, 0);
            Some(bytes)
        }

        fn header(cx: u32, cy: u32) -> sys::BITMAPINFO2 {
            // SAFETY: BITMAPINFO2 is plain data, valid zeroed.
            let mut h: sys::BITMAPINFO2 = unsafe { core::mem::zeroed() };
            h.cbFix = core::mem::size_of::<sys::BITMAPINFOHEADER2>() as u32;
            (h.cx, h.cy, h.cPlanes, h.cBitCount) = (cx, cy, 1, 8 * PEL as u16);
            h
        }

        impl Bitmap {
            /// `cx` by `cy` pels. `pels`: each one's red, green and blue,
            /// row by row from the lowest one up; none for a black one.
            pub fn new(memory: &Memory, cx: u32, cy: u32, pels: Option<&[[u8; PEL]]>) -> Option<Bitmap> {
                if ![cx, cy].iter().all(|n| (1..=MAX_SIDE).contains(n)) { return None; }
                if pels.is_some_and(|p| p.len() != cx as usize * cy as usize) { return None; }
                let mut bytes = rows(cx, cy)?;
                if let Some(pels) = pels {
                    for (to, from) in bytes.chunks_mut(row(cx)).zip(pels.chunks(cx as usize)) {
                        // PM has the blue first.
                        for (to, [r, g, b]) in to.chunks_mut(PEL).zip(from) { to.copy_from_slice(&[*b, *g, *r]); }
                    }
                }
                let mut info = header(cx, cy);
                let info = &raw mut info;
                // SAFETY: a BITMAPINFO2 begins with a BITMAPINFOHEADER2; the
                // rows the header names are in `bytes`. All is only read.
                let made = unsafe { sys::GpiCreateBitmap(memory.ps, info.cast(), sys::CBM_INIT, bytes.as_mut_ptr().cast(), info) };
                (made != 0 && made != sys::GPI_ERROR as sys::HBITMAP).then_some(Bitmap(made))
            }

            /// Its width and height.
            pub fn size(&self) -> Option<(u32, u32)> { size(self.0) }

            /// Its pels, as [`new`](Bitmap::new) takes them.
            pub fn pels(&self, memory: &Memory) -> Option<Vec<[u8; PEL]>> { pels(memory, self.0) }

            /// Draw it with its lower left corner at (`x`, `y`).
            pub fn draw(&self, hps: sys::HPS, x: i32, y: i32) -> bool {
                let mut at = sys::POINTL { x, y };
                // SAFETY: `at` is a POINTL the call reads; the whole bitmap.
                unsafe { sys::WinDrawBitmap(hps, self.0, core::ptr::null_mut(), &mut at, 0, 0, sys::DBM_NORMAL) != 0 }
            }

            /// A copy of the bitmap `handle`, another's.
            pub(super) fn copy_of(anchor: &Anchor, handle: sys::HBITMAP) -> Option<Bitmap> {
                let (memory, (cx, cy)) = (Memory::new(anchor)?, size(handle)?);
                Bitmap::new(&memory, cx, cy, Some(&pels(&memory, handle)?))
            }

            /// Its handle, which the caller deletes or gives away.
            pub fn into_handle(self) -> sys::HBITMAP {
                let handle = self.0;
                core::mem::forget(self);
                handle
            }
        }

        fn size(bitmap: sys::HBITMAP) -> Option<(u32, u32)> {
            // SAFETY: BITMAPINFOHEADER2 is plain data, valid zeroed.
            let mut h: sys::BITMAPINFOHEADER2 = unsafe { core::mem::zeroed() };
            h.cbFix = core::mem::size_of::<sys::BITMAPINFOHEADER2>() as u32;
            // SAFETY: the call writes the header, as long as it says.
            (unsafe { sys::GpiQueryBitmapInfoHeader(bitmap, &mut h) } != 0).then_some((h.cx, h.cy))
        }

        fn pels(memory: &Memory, bitmap: sys::HBITMAP) -> Option<Vec<[u8; PEL]>> {
            let (cx, cy) = size(bitmap).filter(|(cx, cy)| [cx, cy].iter().all(|n| (1..=MAX_SIDE).contains(*n)))?;
            let mut bytes = rows(cx, cy)?;
            let mut info = header(cx, cy);
            // SAFETY: `bytes` takes all the rows, in the form `info` names.
            let rows = memory.with_handle(bitmap, |hps| unsafe { sys::GpiQueryBitmapBits(hps, 0, cy as i32, bytes.as_mut_ptr().cast(), &mut info) })?;
            if rows != cy as i32 { return None; }
            Some(bytes.chunks(row(cx)).flat_map(|r| r.chunks_exact(PEL).take(cx as usize).map(|p| [p[2], p[1], p[0]])).collect())
        }

        impl Drop for Bitmap {
            fn drop(&mut self) {
                // SAFETY: plain values; this value's own.
                unsafe { sys::GpiDeleteBitmap(self.0) };
            }
        }
    }
}

// ── Profiles ─────────────────────────────────────────────────────────────────

/// The user profile (`HINI_USERPROFILE`, `OS2.INI`) and the system profile
/// (`HINI_SYSTEMPROFILE`), for 32-bit (LX) and WE programs alike (round
/// eight T2): strings and binary data under an application's name and a
/// key. A key or value with a NUL in it cannot be named.
pub mod profile {
    use super::sys;
    use core::ffi::CStr;

    pub use sys::{HINI_SYSTEMPROFILE as SYSTEM, HINI_USERPROFILE as USER};

    /// `PrfWriteProfileString`: `value` under `app` and `key`, or (`None`)
    /// the key deleted.
    pub fn write_string(hini: sys::HINI, app: &CStr, key: &CStr, value: Option<&CStr>) -> bool {
        let value = value.map_or(core::ptr::null(), |v| v.as_ptr().cast());
        // SAFETY: the strings are NUL-terminated (the value may be NULL).
        unsafe { sys::PrfWriteProfileString(hini, app.as_ptr().cast(), key.as_ptr().cast(), value) != 0 }
    }

    /// `PrfQueryProfileString`: the string under `app` and `key`, in `buf`
    /// without its NUL, or `None` when there is none.
    pub fn read_string<'b>(hini: sys::HINI, app: &CStr, key: &CStr, buf: &'b mut [u8]) -> Option<&'b [u8]> {
        let len = u32::try_from(buf.len()).unwrap_or(u32::MAX);
        // SAFETY: the names are NUL-terminated; `buf` is writable for `len`.
        let n = unsafe { sys::PrfQueryProfileString(hini, app.as_ptr().cast(), key.as_ptr().cast(), core::ptr::null(),
                                                    buf.as_mut_ptr().cast(), len) } as usize;
        if n == 0 { return None; }
        let got = &buf[..n.min(buf.len())];
        Some(got.split(|&b| b == 0).next().unwrap_or(&[]))
    }

    /// `PrfWriteProfileData`: `data` under `app` and `key`.
    pub fn write_data(hini: sys::HINI, app: &CStr, key: &CStr, data: &[u8]) -> bool {
        let Ok(len) = u32::try_from(data.len()) else { return false };
        // SAFETY: the names are NUL-terminated; `data` is readable for `len`.
        unsafe { sys::PrfWriteProfileData(hini, app.as_ptr().cast(), key.as_ptr().cast(), data.as_ptr().cast_mut().cast(), len) != 0 }
    }

    /// `PrfQueryProfileData`: the data under `app` and `key`, in `buf`, or
    /// `None` when there is none (or it does not fit).
    pub fn read_data<'b>(hini: sys::HINI, app: &CStr, key: &CStr, buf: &'b mut [u8]) -> Option<&'b [u8]> {
        let mut len = u32::try_from(buf.len()).unwrap_or(u32::MAX);
        // SAFETY: the names are NUL-terminated; `buf` is writable for `len`.
        let ok = unsafe { sys::PrfQueryProfileData(hini, app.as_ptr().cast(), key.as_ptr().cast(), buf.as_mut_ptr().cast(), &mut len) };
        (ok != 0).then(|| &buf[..(len as usize).min(buf.len())])
    }
}

// ── Sockets (TCP/IP 4.0's calls, TCPIP64 for WE programs; ADR-0181 addendum) ─

/// TCP, UDP and ICMP sockets, shaped after `std::net`: `TcpListener`,
/// `TcpStream`, `UdpSocket`, `IcmpSocket`, `lookup_host` / `lookup` and
/// `name_of`, with `core::net`'s addresses. Each socket closes when
/// dropped. A 32-bit program's calls are TCP/IP 4.0's (SO32DLL / TCP32DLL:
/// `soclose`, `int` lengths, BSD 4.3 socket addresses), a WE program's
/// TCPIP64's POSIX ones (round nine T2). Warpine's own API (ADR-0181
/// addendum, unverified).
pub mod net {
    use super::sys::sockets as so;
    use core::mem::size_of;

    /// The socket calls with one signature at both widths: TCP/IP 4.0's
    /// take `int` lengths and non-`const` pointers, TCPIP64's POSIX ones.
    mod ffi {
        use super::so;
        use core::ffi::c_void;

        /// A length the 32-bit calls take as an `int`.
        #[cfg(target_arch = "x86")]
        fn int(len: usize) -> i32 {
            i32::try_from(len).unwrap_or(i32::MAX)
        }

        // SAFETY (every function): the caller's pointers are valid for the
        // lengths it passes, as the call it wraps needs.
        #[cfg(target_arch = "x86")]
        mod imp {
            use super::{int, so, c_void};
            pub unsafe fn close(s: i32) -> i32 { unsafe { so::soclose(s) } }
            pub unsafe fn bind(s: i32, a: *const so::sockaddr, len: u32) -> i32 {
                unsafe { so::bind(s, a.cast_mut(), len as i32) }
            }
            pub unsafe fn connect(s: i32, a: *const so::sockaddr, len: u32) -> i32 {
                unsafe { so::connect(s, a.cast_mut(), len as i32) }
            }
            /// A call writing an address and its length through an `int`.
            unsafe fn with_len(len: *mut u32, call: impl FnOnce(*mut i32) -> i32) -> i32 {
                let mut n = unsafe { *len } as i32;
                let rc = call(&mut n);
                unsafe { *len = n.max(0) as u32 };
                rc
            }
            pub unsafe fn accept(s: i32, a: *mut so::sockaddr, len: *mut u32) -> i32 {
                unsafe { with_len(len, |n| so::accept(s, a, n)) }
            }
            pub unsafe fn getsockname(s: i32, a: *mut so::sockaddr, len: *mut u32) -> i32 {
                unsafe { with_len(len, |n| so::getsockname(s, a, n)) }
            }
            pub unsafe fn getpeername(s: i32, a: *mut so::sockaddr, len: *mut u32) -> i32 {
                unsafe { with_len(len, |n| so::getpeername(s, a, n)) }
            }
            pub unsafe fn setsockopt(s: i32, level: i32, name: i32, v: *const c_void, len: u32) -> i32 {
                unsafe { so::setsockopt(s, level, name, v.cast_mut().cast(), len as i32) }
            }
            pub unsafe fn recv(s: i32, b: *mut u8, len: usize) -> isize {
                unsafe { so::recv(s, b.cast(), int(len), 0) as isize }
            }
            pub unsafe fn send(s: i32, b: *const u8, len: usize) -> isize {
                unsafe { so::send(s, b.cast_mut().cast(), int(len), 0) as isize }
            }
            pub unsafe fn recvfrom(s: i32, b: *mut u8, len: usize, a: *mut so::sockaddr, alen: *mut u32) -> isize {
                unsafe { with_len(alen, |n| so::recvfrom(s, b.cast(), int(len), 0, a, n)) as isize }
            }
            pub unsafe fn sendto(s: i32, b: *const u8, len: usize, a: *const so::sockaddr, alen: u32) -> isize {
                unsafe { so::sendto(s, b.cast_mut().cast(), int(len), 0, a.cast_mut(), alen as i32) as isize }
            }
            pub unsafe fn gethostname(b: *mut i8, len: usize) -> i32 { unsafe { so::gethostname(b, int(len)) } }
        }

        // SAFETY (every function): as above.
        #[cfg(target_arch = "x86_64")]
        mod imp {
            use super::{so, c_void};
            pub unsafe fn close(s: i32) -> i32 { unsafe { so::close(s) } }
            pub unsafe fn bind(s: i32, a: *const so::sockaddr, len: u32) -> i32 { unsafe { so::bind(s, a, len) } }
            pub unsafe fn connect(s: i32, a: *const so::sockaddr, len: u32) -> i32 { unsafe { so::connect(s, a, len) } }
            pub unsafe fn accept(s: i32, a: *mut so::sockaddr, len: *mut u32) -> i32 { unsafe { so::accept(s, a, len) } }
            pub unsafe fn getsockname(s: i32, a: *mut so::sockaddr, len: *mut u32) -> i32 {
                unsafe { so::getsockname(s, a, len) }
            }
            pub unsafe fn getpeername(s: i32, a: *mut so::sockaddr, len: *mut u32) -> i32 {
                unsafe { so::getpeername(s, a, len) }
            }
            pub unsafe fn setsockopt(s: i32, level: i32, name: i32, v: *const c_void, len: u32) -> i32 {
                unsafe { so::setsockopt(s, level, name, v, len) }
            }
            pub unsafe fn recv(s: i32, b: *mut u8, len: usize) -> isize { unsafe { so::recv(s, b.cast(), len, 0) } }
            pub unsafe fn send(s: i32, b: *const u8, len: usize) -> isize { unsafe { so::send(s, b.cast(), len, 0) } }
            pub unsafe fn recvfrom(s: i32, b: *mut u8, len: usize, a: *mut so::sockaddr, alen: *mut u32) -> isize {
                unsafe { so::recvfrom(s, b.cast(), len, 0, a, alen) }
            }
            pub unsafe fn sendto(s: i32, b: *const u8, len: usize, a: *const so::sockaddr, alen: u32) -> isize {
                unsafe { so::sendto(s, b.cast(), len, 0, a, alen) }
            }
            pub unsafe fn gethostname(b: *mut i8, len: usize) -> i32 { unsafe { so::gethostname(b, len) } }
        }

        pub use imp::*;
    }

    // The headers' constants are `ULONG`s; the calls take `int`s.
    const AF_INET: i32 = so::AF_INET as i32;
    const AF_INET6: i32 = so::AF_INET6 as i32;
    const SOCK_STREAM: i32 = so::SOCK_STREAM as i32;
    const SOCK_DGRAM: i32 = so::SOCK_DGRAM as i32;
    const SOCK_RAW: i32 = so::SOCK_RAW as i32;
    const IPPROTO_ICMP: i32 = so::IPPROTO_ICMP as i32;
    const IPPROTO_ICMPV6: i32 = so::IPPROTO_ICMPV6 as i32;
    const SOL_SOCKET: i32 = so::SOL_SOCKET as i32;
    const SO_REUSEADDR: i32 = so::SO_REUSEADDR as i32;
    const SO_SNDTIMEO: i32 = so::SO_SNDTIMEO as i32;
    const SO_RCVTIMEO: i32 = so::SO_RCVTIMEO as i32;
    const IPPROTO_TCP: i32 = so::IPPROTO_TCP as i32;
    /// `TCP_NODELAY` (BSD's `netinet/tcp.h`, which the SDK does not have).
    const TCP_NODELAY: i32 = 0x0001;
    use core::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6};
    use core::time::Duration;

    /// A failed socket call: `sock_errno()`'s number (`errno.h`'s), or for
    /// `lookup_host` an `EAI_*` code.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum NetError {
        /// A socket call's error, as `errno.h` numbers it.
        Os(i32),
        /// `getaddrinfo`'s `EAI_*` code.
        Lookup(i32),
        /// A name with a NUL byte or longer than the call takes.
        InvalidInput,
    }

    /// The common errors by kind.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum ErrorKind {
        WouldBlock,
        Interrupted,
        AddrInUse,
        ConnectionRefused,
        ConnectionReset,
        TimedOut,
        InvalidInput,
        NotFound,
        Other,
    }

    impl NetError {
        /// The kind of error, for the common ones.
        pub fn kind(self) -> ErrorKind {
            match self {
                NetError::Os(35) => ErrorKind::WouldBlock,
                NetError::Os(4) => ErrorKind::Interrupted,
                NetError::Os(48) => ErrorKind::AddrInUse,
                NetError::Os(61) => ErrorKind::ConnectionRefused,
                NetError::Os(54) => ErrorKind::ConnectionReset,
                NetError::Os(60) => ErrorKind::TimedOut,
                NetError::Os(22) | NetError::InvalidInput => ErrorKind::InvalidInput,
                NetError::Lookup(_) => ErrorKind::NotFound,
                NetError::Os(_) => ErrorKind::Other,
            }
        }
    }

    /// The result of a socket call.
    pub type Result<T> = core::result::Result<T, NetError>;

    fn last_error() -> NetError {
        // SAFETY: takes nothing and only reads the thread's error.
        NetError::Os(unsafe { so::sock_errno() })
    }

    fn check(rc: i32) -> Result<i32> {
        if rc < 0 { Err(last_error()) } else { Ok(rc) }
    }

    fn check_len(n: isize) -> Result<usize> {
        if n < 0 { Err(last_error()) } else { Ok(n as usize) }
    }

    /// A socket address as the guest lays it out: room for either family.
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct RawAddr {
        bytes: [u8; size_of::<so::sockaddr_in6>()],
    }

    impl RawAddr {
        fn empty() -> Self {
            RawAddr { bytes: [0; size_of::<so::sockaddr_in6>()] }
        }

        fn from(addr: &SocketAddr) -> (Self, so::socklen_t) {
            let mut raw = Self::empty();
            let len = match addr {
                SocketAddr::V4(a) => {
                    let sin = so::sockaddr_in {
                        sin_family: AF_INET as i16,
                        sin_port: a.port().to_be(),
                        sin_addr: so::in_addr { s_addr: u32::from_ne_bytes(a.ip().octets()) },
                        sin_zero: [0; 8],
                    };
                    // SAFETY: `sockaddr_in` is plain data no larger than `bytes`.
                    unsafe { core::ptr::write_unaligned(raw.bytes.as_mut_ptr().cast(), sin) };
                    size_of::<so::sockaddr_in>()
                }
                SocketAddr::V6(a) => {
                    let sin6 = so::sockaddr_in6 {
                        sin6_family: AF_INET6 as u16,
                        sin6_port: a.port().to_be(),
                        sin6_flowinfo: a.flowinfo().to_be(),
                        sin6_addr: so::in6_addr { __u6_addr: so::in6_addr_u6_addr { __u6_addr8: a.ip().octets() } },
                        sin6_scope_id: a.scope_id(),
                    };
                    // SAFETY: `sockaddr_in6` is plain data the size of `bytes`.
                    unsafe { core::ptr::write_unaligned(raw.bytes.as_mut_ptr().cast(), sin6) };
                    size_of::<so::sockaddr_in6>()
                }
            };
            (raw, len as so::socklen_t)
        }

        fn to_addr(&self) -> Result<SocketAddr> {
            let b = &self.bytes;
            let family = i32::from(u16::from_ne_bytes([b[0], b[1]]));
            let port = u16::from_be_bytes([b[2], b[3]]);
            match family {
                AF_INET => Ok(SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::new(b[4], b[5], b[6], b[7]), port))),
                AF_INET6 => {
                    let mut ip = [0u8; 16];
                    ip.copy_from_slice(&b[8..24]);
                    let flow = u32::from_be_bytes([b[4], b[5], b[6], b[7]]);
                    let scope = u32::from_ne_bytes([b[24], b[25], b[26], b[27]]);
                    Ok(SocketAddr::V6(SocketAddrV6::new(Ipv6Addr::from(ip), port, flow, scope)))
                }
                _ => Err(NetError::InvalidInput),
            }
        }
    }

    fn family_of(addr: &SocketAddr) -> i32 {
        if addr.is_ipv4() { AF_INET } else { AF_INET6 }
    }

    /// An open socket, closed on drop.
    struct Socket(i32);

    impl Socket {
        fn new(addr: &SocketAddr, kind: i32) -> Result<Self> {
            Self::open(family_of(addr), kind, 0)
        }

        fn open(family: i32, kind: i32, protocol: i32) -> Result<Self> {
            // SAFETY: plain values; the result is checked.
            check(unsafe { so::socket(family, kind, protocol) }).map(Socket)
        }

        fn bind(&self, addr: &SocketAddr) -> Result<()> {
            let (raw, len) = RawAddr::from(addr);
            // SAFETY: `raw` holds an address of `len` bytes for the call.
            check(unsafe { ffi::bind(self.0, raw.bytes.as_ptr().cast(), len) }).map(drop)
        }

        fn connect(&self, addr: &SocketAddr) -> Result<()> {
            let (raw, len) = RawAddr::from(addr);
            // SAFETY: `raw` holds an address of `len` bytes for the call.
            check(unsafe { ffi::connect(self.0, raw.bytes.as_ptr().cast(), len) }).map(drop)
        }

        fn name(&self, peer: bool) -> Result<SocketAddr> {
            let mut raw = RawAddr::empty();
            let mut len = raw.bytes.len() as so::socklen_t;
            // SAFETY: `raw` is writable for `len` bytes, `len` a valid place.
            let rc = unsafe {
                if peer {
                    ffi::getpeername(self.0, raw.bytes.as_mut_ptr().cast(), &mut len)
                } else {
                    ffi::getsockname(self.0, raw.bytes.as_mut_ptr().cast(), &mut len)
                }
            };
            check(rc)?;
            raw.to_addr()
        }

        fn set_option<T>(&self, level: i32, name: i32, value: &T) -> Result<()> {
            // SAFETY: `value` is readable for `size_of::<T>()` bytes.
            let rc = unsafe {
                ffi::setsockopt(self.0, level, name, (value as *const T).cast(), size_of::<T>() as so::socklen_t)
            };
            check(rc).map(drop)
        }

        fn set_timeout(&self, name: i32, timeout: Option<Duration>) -> Result<()> {
            let tv = match timeout {
                Some(d) if d.is_zero() => return Err(NetError::InvalidInput),
                // Less than a microsecond is one: 0 would mean no timeout.
                Some(d) => {
                    let d = d.max(Duration::from_micros(1));
                    so::timeval { tv_sec: d.as_secs().min(i32::MAX as u64) as _, tv_usec: d.subsec_micros() as _ }
                }
                None => so::timeval { tv_sec: 0, tv_usec: 0 },
            };
            self.set_option(SOL_SOCKET, name, &tv)
        }

        fn read(&self, buf: &mut [u8]) -> Result<usize> {
            // SAFETY: `buf` is writable for `buf.len()` bytes.
            check_len(unsafe { ffi::recv(self.0, buf.as_mut_ptr(), buf.len()) })
        }

        fn write(&self, buf: &[u8]) -> Result<usize> {
            // SAFETY: `buf` is readable for `buf.len()` bytes.
            check_len(unsafe { ffi::send(self.0, buf.as_ptr(), buf.len()) })
        }
    }

    impl Drop for Socket {
        fn drop(&mut self) {
            // SAFETY: this value owns the socket, closed once.
            unsafe { ffi::close(self.0) };
        }
    }

    /// A TCP server socket.
    pub struct TcpListener(Socket);

    impl TcpListener {
        /// A socket bound to `addr` (port 0: one the host picks) and
        /// listening, with `SO_REUSEADDR`.
        pub fn bind(addr: SocketAddr) -> Result<Self> {
            let s = Socket::new(&addr, SOCK_STREAM)?;
            s.set_option(SOL_SOCKET, SO_REUSEADDR, &1i32)?;
            s.bind(&addr)?;
            // SAFETY: a socket this value owns.
            check(unsafe { so::listen(s.0, 128) })?;
            Ok(TcpListener(s))
        }

        /// The address it listens on.
        pub fn local_addr(&self) -> Result<SocketAddr> {
            self.0.name(false)
        }

        /// The next connection and its peer's address.
        pub fn accept(&self) -> Result<(TcpStream, SocketAddr)> {
            let mut raw = RawAddr::empty();
            let mut len = raw.bytes.len() as so::socklen_t;
            // SAFETY: `raw` is writable for `len` bytes, `len` a valid place.
            let s = check(unsafe { ffi::accept(self.0.0, raw.bytes.as_mut_ptr().cast(), &mut len) })?;
            let stream = TcpStream(Socket(s));
            Ok((stream, raw.to_addr()?))
        }
    }

    /// A TCP connection.
    pub struct TcpStream(Socket);

    impl TcpStream {
        /// A connection to `addr`.
        pub fn connect(addr: SocketAddr) -> Result<Self> {
            let s = Socket::new(&addr, SOCK_STREAM)?;
            s.connect(&addr)?;
            Ok(TcpStream(s))
        }

        /// Bytes read into `buf`; 0 at the end of the stream.
        pub fn read(&self, buf: &mut [u8]) -> Result<usize> {
            self.0.read(buf)
        }

        /// Bytes written from `buf`.
        pub fn write(&self, buf: &[u8]) -> Result<usize> {
            self.0.write(buf)
        }

        /// The whole of `buf` written.
        pub fn write_all(&self, mut buf: &[u8]) -> Result<()> {
            while !buf.is_empty() {
                let n = self.write(buf)?;
                buf = &buf[n..];
            }
            Ok(())
        }

        /// Shuts down reading (0), writing (1) or both (2), as `shutdown`'s `how`.
        pub fn shutdown(&self, how: i32) -> Result<()> {
            // SAFETY: a socket this value owns.
            check(unsafe { so::shutdown(self.0.0, how) }).map(drop)
        }

        /// `TCP_NODELAY`.
        pub fn set_nodelay(&self, on: bool) -> Result<()> {
            self.0.set_option(IPPROTO_TCP, TCP_NODELAY, &i32::from(on))
        }

        /// `SO_RCVTIMEO`; `None` waits for ever. A zero duration is refused, as `std`'s is.
        pub fn set_read_timeout(&self, timeout: Option<Duration>) -> Result<()> {
            self.0.set_timeout(SO_RCVTIMEO, timeout)
        }

        /// `SO_SNDTIMEO`; `None` waits for ever.
        pub fn set_write_timeout(&self, timeout: Option<Duration>) -> Result<()> {
            self.0.set_timeout(SO_SNDTIMEO, timeout)
        }

        /// This end's address.
        pub fn local_addr(&self) -> Result<SocketAddr> {
            self.0.name(false)
        }

        /// The other end's address.
        pub fn peer_addr(&self) -> Result<SocketAddr> {
            self.0.name(true)
        }
    }

    /// A UDP socket.
    pub struct UdpSocket(Socket);

    impl UdpSocket {
        /// A socket bound to `addr`.
        pub fn bind(addr: SocketAddr) -> Result<Self> {
            let s = Socket::new(&addr, SOCK_DGRAM)?;
            s.bind(&addr)?;
            Ok(UdpSocket(s))
        }

        /// Its address.
        pub fn local_addr(&self) -> Result<SocketAddr> {
            self.0.name(false)
        }

        /// A datagram sent to `addr`.
        pub fn send_to(&self, buf: &[u8], addr: SocketAddr) -> Result<usize> {
            let (raw, len) = RawAddr::from(&addr);
            // SAFETY: `buf` is readable for its length, `raw` for `len` bytes.
            check_len(unsafe { ffi::sendto(self.0.0, buf.as_ptr(), buf.len(), raw.bytes.as_ptr().cast(), len) })
        }

        /// A datagram received, its length and sender.
        pub fn recv_from(&self, buf: &mut [u8]) -> Result<(usize, SocketAddr)> {
            let mut raw = RawAddr::empty();
            let mut len = raw.bytes.len() as so::socklen_t;
            // SAFETY: `buf` is writable for its length, `raw` for `len` bytes.
            let n = check_len(unsafe {
                ffi::recvfrom(self.0.0, buf.as_mut_ptr(), buf.len(), raw.bytes.as_mut_ptr().cast(), &mut len)
            })?;
            Ok((n, raw.to_addr()?))
        }

        /// Sends and receives with `addr` only.
        pub fn connect(&self, addr: SocketAddr) -> Result<()> {
            self.0.connect(&addr)
        }

        /// A datagram sent to the connected address.
        pub fn send(&self, buf: &[u8]) -> Result<usize> {
            self.0.write(buf)
        }

        /// A datagram received from the connected address.
        pub fn recv(&self, buf: &mut [u8]) -> Result<usize> {
            self.0.read(buf)
        }

        /// `SO_RCVTIMEO`; `None` waits for ever.
        pub fn set_read_timeout(&self, timeout: Option<Duration>) -> Result<()> {
            self.0.set_timeout(SO_RCVTIMEO, timeout)
        }
    }

    /// An ICMP or ICMPv6 socket for echo requests (`SOCK_RAW`; a Linux
    /// ping socket stands for it, ADR-0152): an IPv4 one receives each
    /// packet with its IP header, an IPv6 one without.
    pub struct IcmpSocket(Socket);

    impl IcmpSocket {
        /// An ICMPv6 socket with `v6`, else an ICMP one.
        pub fn new(v6: bool) -> Result<Self> {
            let (family, protocol) = if v6 { (AF_INET6, IPPROTO_ICMPV6) } else { (AF_INET, IPPROTO_ICMP) };
            Socket::open(family, SOCK_RAW, protocol).map(IcmpSocket)
        }

        /// A packet sent to `addr`.
        pub fn send_to(&self, buf: &[u8], addr: IpAddr) -> Result<usize> {
            let (raw, len) = RawAddr::from(&SocketAddr::new(addr, 0));
            // SAFETY: `buf` is readable for its length, `raw` for `len` bytes.
            check_len(unsafe { ffi::sendto(self.0.0, buf.as_ptr(), buf.len(), raw.bytes.as_ptr().cast(), len) })
        }

        /// A packet received within `wait` (`select`), its length and
        /// sender; `None` when none came.
        pub fn recv_from(&self, buf: &mut [u8], wait: Duration) -> Result<Option<(usize, IpAddr)>> {
            let mut set = so::fd_set { fd_count: 1, fd_array: [0; 64] };
            set.fd_array[0] = self.0.0;
            let mut tv = so::timeval { tv_sec: wait.as_secs().min(i32::MAX as u64) as _, tv_usec: wait.subsec_micros() as _ };
            // SAFETY: `set` and `tv` are valid places for the call.
            let ready = check(unsafe {
                so::select(self.0.0 + 1, &mut set, core::ptr::null_mut(), core::ptr::null_mut(), &mut tv)
            })?;
            if ready == 0 { return Ok(None); }
            let mut raw = RawAddr::empty();
            let mut len = raw.bytes.len() as so::socklen_t;
            // SAFETY: `buf` is writable for its length, `raw` for `len` bytes.
            let n = check_len(unsafe {
                ffi::recvfrom(self.0.0, buf.as_mut_ptr(), buf.len(), raw.bytes.as_mut_ptr().cast(), &mut len)
            })?;
            Ok(Some((n, raw.to_addr()?.ip())))
        }
    }

    /// Most addresses `lookup_host` and `lookup` give.
    pub const MAX_ADDRS: usize = 16;

    /// The addresses of a name, at most `MAX_ADDRS`.
    #[derive(Clone)]
    pub struct Addrs {
        addrs: [Option<SocketAddr>; MAX_ADDRS],
        next: usize,
    }

    impl Iterator for Addrs {
        type Item = SocketAddr;
        fn next(&mut self) -> Option<SocketAddr> {
            let a = *self.addrs.get(self.next)?;
            self.next += 1;
            a
        }
    }

    impl Addrs {
        fn push(&mut self, addr: SocketAddr) {
            if self.addrs.contains(&Some(addr)) { return; }
            if let Some(slot) = self.addrs.iter_mut().find(|a| a.is_none()) { *slot = Some(addr); }
        }
    }

    /// The address families a lookup asks for.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Family {
        Any,
        V4,
        V6,
    }

    /// Longest canonical name a lookup keeps.
    pub const MAX_NAME: usize = 255;

    /// A lookup's addresses (each once) and the name's canonical form.
    pub struct Lookup {
        pub addrs: Addrs,
        canonical: [u8; MAX_NAME],
        canonical_len: usize,
    }

    impl Lookup {
        /// The canonical name the resolver gave, if it gave one.
        pub fn canonical_name(&self) -> Option<&[u8]> {
            (self.canonical_len > 0).then(|| &self.canonical[..self.canonical_len])
        }
    }

    /// `name` as a C string in `buf`.
    fn c_name<'b>(name: &str, buf: &'b mut [u8; MAX_NAME + 1]) -> Result<&'b [u8]> {
        if name.len() > MAX_NAME || name.as_bytes().contains(&0) {
            return Err(NetError::InvalidInput);
        }
        buf[..name.len()].copy_from_slice(name.as_bytes());
        buf[name.len()] = 0;
        Ok(&buf[..=name.len()])
    }

    /// `getaddrinfo` for `host` (TCP's, so each address once) in `family`,
    /// its addresses with `port`, and with `canonical` its canonical name.
    fn resolve(host: &str, family: Family, port: u16, canonical: bool) -> Result<Lookup> {
        let mut buf = [0u8; MAX_NAME + 1];
        let name = c_name(host, &mut buf)?;
        let hints = so::addrinfo {
            ai_flags: if canonical { so::AI_CANONNAME as i32 } else { 0 },
            ai_family: match family { Family::Any => 0, Family::V4 => AF_INET, Family::V6 => AF_INET6 },
            ai_socktype: SOCK_STREAM,
            ai_protocol: 0,
            ai_addrlen: 0,
            ai_canonname: core::ptr::null_mut(),
            ai_addr: core::ptr::null_mut(),
            ai_next: core::ptr::null_mut(),
        };
        let mut res: *mut so::addrinfo = core::ptr::null_mut();
        // SAFETY: `name` is NUL-terminated, `hints` and `res` valid places.
        let rc = unsafe { so::getaddrinfo(name.as_ptr().cast(), core::ptr::null(), &hints, &mut res) };
        if rc != 0 {
            return Err(NetError::Lookup(rc));
        }
        let mut out = Lookup { addrs: Addrs { addrs: [None; MAX_ADDRS], next: 0 }, canonical: [0; MAX_NAME], canonical_len: 0 };
        let mut ai = res;
        let mut nodes = 0;
        // A chain longer than any answer is not walked to its end.
        while !ai.is_null() && nodes < 4 * MAX_ADDRS {
            nodes += 1;
            // SAFETY: `ai` is a node of the chain `getaddrinfo` gave, freed below.
            let node = unsafe { &*ai };
            if out.canonical_len == 0 && !node.ai_canonname.is_null() {
                // SAFETY: the resolver's canonical name is NUL-terminated.
                let c = unsafe { core::ffi::CStr::from_ptr(node.ai_canonname) }.to_bytes();
                let n = c.len().min(MAX_NAME);
                out.canonical[..n].copy_from_slice(&c[..n]);
                out.canonical_len = n;
            }
            let len = (node.ai_addrlen as usize).min(size_of::<RawAddr>());
            if !node.ai_addr.is_null() {
                let mut raw = RawAddr::empty();
                // SAFETY: `ai_addr` holds `ai_addrlen` bytes; at most `RawAddr`'s are copied.
                unsafe { core::ptr::copy_nonoverlapping(node.ai_addr.cast::<u8>(), raw.bytes.as_mut_ptr(), len) };
                if let Ok(mut a) = raw.to_addr() {
                    a.set_port(port);
                    out.addrs.push(a);
                }
            }
            ai = node.ai_next;
        }
        // SAFETY: the chain `getaddrinfo` gave, freed once.
        unsafe { so::freeaddrinfo(res) };
        Ok(out)
    }

    /// The addresses of `host` (a name or a numeric address) with `port`,
    /// from `getaddrinfo` (TCP's, so each address once).
    pub fn lookup_host(host: &str, port: u16) -> Result<Addrs> {
        resolve(host, Family::Any, port, false).map(|l| l.addrs)
    }

    /// The addresses of `host` in `family` (port 0), each once, and its
    /// canonical name (`AI_CANONNAME`).
    pub fn lookup(host: &str, family: Family) -> Result<Lookup> {
        resolve(host, family, 0, true)
    }

    /// The name of `addr` (`getnameinfo`, `NI_NAMEREQD`: a name, never the
    /// address again), in `buf`.
    pub fn name_of(addr: IpAddr, buf: &mut [u8]) -> Result<&[u8]> {
        let (raw, len) = RawAddr::from(&SocketAddr::new(addr, 0));
        let cap = so::socklen_t::try_from(buf.len()).unwrap_or(so::socklen_t::MAX);
        // SAFETY: `raw` holds an address of `len` bytes, `buf` is writable
        // for `cap`; no service is asked for.
        let rc = unsafe {
            so::getnameinfo(raw.bytes.as_ptr().cast(), len, buf.as_mut_ptr().cast(), cap, core::ptr::null_mut(), 0,
                            so::NI_NAMEREQD as i32)
        };
        if rc != 0 {
            return Err(NetError::Lookup(rc));
        }
        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        Ok(&buf[..end])
    }

    /// This host's name, in `buf`; the bytes before its NUL.
    pub fn hostname(buf: &mut [u8]) -> Result<&[u8]> {
        // SAFETY: `buf` is writable for its length.
        check(unsafe { ffi::gethostname(buf.as_mut_ptr().cast(), buf.len()) })?;
        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        Ok(&buf[..end])
    }

    /// Whether `addr` is one this host can bind (its family present).
    pub fn can_bind(addr: IpAddr) -> bool {
        UdpSocket::bind(SocketAddr::new(addr, 0)).is_ok()
    }
}
