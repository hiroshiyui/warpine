// SPDX-License-Identifier: GPL-3.0-or-later
//! High-level OS/2 API wrappers for Warpine guest programs.
//!
//! Provides ergonomic Rust interfaces over the raw `warpine-os2-sys` bindings.

#![no_std]

/// The raw bindings, for what these wrappers do not cover.
pub use warpine_os2_sys as sys;

extern crate alloc;

pub mod text;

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

    /// The standard output, buffered as C's `stdout` is: written when
    /// 4 KB are held, at [`Stdout::flush`], and when dropped. It takes
    /// `write!` (`core::fmt::Write`).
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

    /// A file open for reading, closed when dropped.
    pub struct File(sys::HFILE);

    impl File {
        /// Open the existing file `name` (an OS/2 path, without its NUL)
        /// for reading, others allowed to read and write it too.
        pub fn open(name: &[u8]) -> Result<File, u32> {
            let mut path = alloc::vec::Vec::new();
            path.try_reserve_exact(name.len() + 1).map_err(|_| sys::ERROR_NOT_ENOUGH_MEMORY)?;
            path.extend_from_slice(name);
            if path.contains(&0) { return Err(sys::ERROR_INVALID_NAME); }
            path.push(0);
            let (mut handle, mut action): (sys::HFILE, sys::ULONG) = (0, 0);
            // SAFETY: `path` is NUL-terminated; the results' places are
            // valid; no extended attributes are passed.
            let rc = unsafe {
                sys::DosOpen(path.as_ptr().cast(), &mut handle, &mut action, 0, sys::FILE_NORMAL,
                             sys::OPEN_ACTION_FAIL_IF_NEW | sys::OPEN_ACTION_OPEN_IF_EXISTS,
                             sys::OPEN_ACCESS_READONLY | sys::OPEN_SHARE_DENYNONE | sys::OPEN_FLAGS_NOINHERIT,
                             core::ptr::null_mut())
            };
            if rc == 0 { Ok(File(handle)) } else { Err(rc) }
        }

        /// Read into `buf`: how much was read, 0 at the end.
        pub fn read(&mut self, buf: &mut [u8]) -> Result<usize, u32> {
            read_handle(self.0, buf)
        }
    }

    impl Drop for File {
        fn drop(&mut self) {
            // SAFETY: the handle is this file's own, closed once.
            unsafe { sys::DosClose(self.0) };
        }
    }

    /// Internal helper: write `buf` to any open file handle.
    fn write_handle(hfile: sys::HFILE, buf: &[u8]) -> Result<usize, u32> {
        let mut written: sys::ULONG = 0;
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
    use super::sys;

    // PAG_READ | PAG_WRITE | PAG_COMMIT
    const PAG_RWC: sys::ULONG = 0x13;

    /// Allocate `size` bytes of committed, read-write memory.
    ///
    /// Returns `Ok(ptr)` or `Err(rc)` on failure.
    pub fn alloc(size: usize) -> Result<*mut u8, u32> {
        let mut ptr: *mut u8 = core::ptr::null_mut();
        let rc = unsafe {
            sys::DosAllocMem(
                (&raw mut ptr).cast(),
                size as sys::ULONG,
                PAG_RWC,
            )
        };
        if rc == 0 {
            Ok(ptr)
        } else {
            Err(rc)
        }
    }

    /// Free a block previously returned by [`alloc`].
    ///
    /// Returns `Ok(())` or `Err(rc)` on failure.
    pub fn free(ptr: *mut u8) -> Result<(), u32> {
        let rc = unsafe { sys::DosFreeMem(ptr.cast()) };
        if rc == 0 { Ok(()) } else { Err(rc) }
    }

    /// Change the access/commit attributes of a memory region.
    ///
    /// `flag` bit mask (`bsememf.h`): `0x01` PAG_READ, `0x02` PAG_WRITE,
    /// `0x04` PAG_EXECUTE, `0x08` PAG_GUARD, `0x10` PAG_COMMIT,
    /// `0x20` PAG_DECOMMIT, `0x400` PAG_DEFAULT.
    pub fn set_mem(ptr: *mut u8, size: usize, flag: u32) -> Result<(), u32> {
        let rc = unsafe { sys::DosSetMem(ptr.cast(), size as sys::ULONG, flag) };
        if rc == 0 { Ok(()) } else { Err(rc) }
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
        unsafe { sys::DosSleep(ms) }
    }

    /// Create a new thread running `func(param)`.
    ///
    /// `stack_size`: requested stack size in bytes; 0 uses the system default.
    /// Returns `Ok(tid)` or `Err(rc)` on failure.
    pub fn create(
        func: unsafe extern "C" fn(u32),
        param: u32,
        stack_size: u32,
    ) -> Result<u32, u32> {
        let mut tid: sys::ULONG = 0;
        let rc = unsafe {
            sys::DosCreateThread(
                &mut tid,
                Some(func),
                param,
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
        let rc = unsafe { sys::DosWaitThread(&mut out_tid, 0) }; // DCWW_WAIT
        if rc == 0 { Ok(out_tid) } else { Err(rc) }
    }

    /// Forcibly terminate thread `tid`.
    ///
    /// Returns the OS/2 error code (0 = success).
    pub fn kill(tid: u32) -> u32 {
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
        u32::from(unsafe { sys::VioWrtTTY(s.as_ptr().cast(), s.len() as sys::USHORT, 0) })
    }

    /// Get the current cursor position.
    ///
    /// Returns `Ok((row, col))` or `Err(rc)` on failure.
    pub fn get_cur_pos() -> Result<(u16, u16), u32> {
        let mut row: sys::USHORT = 0;
        let mut col: sys::USHORT = 0;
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
        let rc = unsafe { sys::KbdGetStatus(&mut info, 0) };
        if rc == 0 { Ok(info) } else { Err(u32::from(rc)) }
    }
}

// ── Presentation Manager ─────────────────────────────────────────────────────

/// A small safe layer over Presentation Manager, for 32-bit (LX) and WE
/// programs alike: the thread's anchor block and message queue (each
/// released when dropped), a window class with its procedure, a standard
/// frame window (its menu and other resources from the program's, linked
/// from an `os2rc` script), menus, dialogs from resources, painting and
/// the message loop. Anything else is reached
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
        pub fn register_class(&self, name: &CStr, proc: WindowProc, style: u32) -> bool {
            // SAFETY: `name` is NUL-terminated and outlives the call (PM
            // copies it); `proc` is a window procedure.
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
    pub fn default(hwnd: sys::HWND, msg: sys::ULONG, mp1: sys::MPARAM, mp2: sys::MPARAM) -> sys::MRESULT {
        // SAFETY: the message's own parameters, passed on.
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
    pub fn send(hwnd: sys::HWND, msg: sys::ULONG, mp1: sys::MPARAM, mp2: sys::MPARAM) -> sys::MRESULT {
        // SAFETY: plain values; a message whose parameters are pointers is
        // the caller's to get right, as in C.
        unsafe { sys::WinSendMsg(hwnd, msg, mp1, mp2) }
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
            long_from_mp(send(self.0, sys::MM_QUERYITEMCOUNT, core::ptr::null_mut(), core::ptr::null_mut()))
        }

        /// Item `id`'s text, with its `~` mnemonic marker, into `buf`: the
        /// bytes written (no NUL; empty for no such item).
        pub fn item_text<'b>(&self, id: u16, buf: &'b mut [u8]) -> &'b [u8] {
            let max = u16::try_from(buf.len()).unwrap_or(u16::MAX);
            // The text and its NUL go into `buf`, at most `max` bytes.
            let n = long_from_mp(send(self.0, sys::MM_QUERYITEMTEXT, mp_from_2short(id, max), buf.as_mut_ptr().cast()));
            &buf[..(n as usize).min(buf.len())]
        }

        fn set_attr(&self, id: u16, mask: u32, on: bool) -> bool {
            let value = if on { mask } else { 0 };
            long_from_mp(send(self.0, sys::MM_SETITEMATTR, mp_from_2short(id, 1), mp_from_2short(mask as u16, value as u16))) != 0
        }

        fn attr(&self, id: u16, mask: u32) -> bool {
            long_from_mp(send(self.0, sys::MM_QUERYITEMATTR, mp_from_2short(id, 1), mp_from_long(mask))) & mask != 0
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
    }

    // ── Dialogs ──────────────────────────────────────────────────────────

    /// The program's dialog resource `id`, owned by `owner` and served by
    /// `proc`, run until it is dismissed (`WinDlgBox`): the result given
    /// to [`dismiss`] (by [`default_dialog`], the id of the button that
    /// ended it), or `DID_ERROR`.
    pub fn dialog_box(owner: sys::HWND, proc: WindowProc, id: u32) -> u32 {
        // SAFETY: plain values; `proc` is a window procedure; module 0 is
        // the program; no creation parameters.
        unsafe { sys::WinDlgBox(sys::HWND_DESKTOP, owner, Some(proc), 0, id, core::ptr::null_mut()) }
    }

    /// The program's dialog resource `id` as a modeless window owned by
    /// `owner` (`WinLoadDlg`), for [`process_dialog`] or the program's
    /// own message loop; [`destroy`] it.
    pub fn load_dialog(owner: sys::HWND, proc: WindowProc, id: u32) -> Option<sys::HWND> {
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
    pub fn default_dialog(dialog: sys::HWND, msg: sys::ULONG, mp1: sys::MPARAM, mp2: sys::MPARAM) -> sys::MRESULT {
        // SAFETY: the message's own parameters, passed on.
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
    pub fn send_item(dialog: sys::HWND, id: u32, msg: sys::ULONG, mp1: sys::MPARAM, mp2: sys::MPARAM) -> sys::MRESULT {
        // SAFETY: as in `send`.
        unsafe { sys::WinSendDlgItemMsg(dialog, id, msg, mp1, mp2) }
    }

    // ── Drawing (GPI) ────────────────────────────────────────────────────

    /// Drawing on a presentation space (inside [`paint`]): the current
    /// colour and position, lines and boxes.
    pub mod gpi {
        use super::sys;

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
    }
}

// ── Sockets for WE programs (TCPIP64, ADR-0181 addendum) ─────────────────────

/// TCP and UDP sockets for WE programs, over TCPIP64, shaped after
/// `std::net`: `TcpListener`, `TcpStream`, `UdpSocket` and `lookup_host`,
/// with `core::net`'s addresses. Each socket closes when dropped. Warpine's
/// own API (ADR-0181 addendum, unverified).
#[cfg(target_arch = "x86_64")]
pub mod net {
    use super::sys;
    use core::mem::size_of;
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
        NetError::Os(unsafe { sys::tcpip64_sock_errno() })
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
        bytes: [u8; size_of::<sys::sockaddr_in6>()],
    }

    impl RawAddr {
        fn empty() -> Self {
            RawAddr { bytes: [0; size_of::<sys::sockaddr_in6>()] }
        }

        fn from(addr: &SocketAddr) -> (Self, sys::socklen_t) {
            let mut raw = Self::empty();
            let len = match addr {
                SocketAddr::V4(a) => {
                    let sin = sys::sockaddr_in {
                        sin_family: sys::AF_INET as u16,
                        sin_port: a.port().to_be(),
                        sin_addr: u32::from_ne_bytes(a.ip().octets()),
                        sin_zero: [0; 8],
                    };
                    // SAFETY: `sockaddr_in` is plain data no larger than `bytes`.
                    unsafe { core::ptr::write_unaligned(raw.bytes.as_mut_ptr().cast(), sin) };
                    size_of::<sys::sockaddr_in>()
                }
                SocketAddr::V6(a) => {
                    let sin6 = sys::sockaddr_in6 {
                        sin6_family: sys::AF_INET6 as u16,
                        sin6_port: a.port().to_be(),
                        sin6_flowinfo: a.flowinfo().to_be(),
                        sin6_addr: a.ip().octets(),
                        sin6_scope_id: a.scope_id(),
                    };
                    // SAFETY: `sockaddr_in6` is plain data the size of `bytes`.
                    unsafe { core::ptr::write_unaligned(raw.bytes.as_mut_ptr().cast(), sin6) };
                    size_of::<sys::sockaddr_in6>()
                }
            };
            (raw, len as sys::socklen_t)
        }

        fn to_addr(&self) -> Result<SocketAddr> {
            let b = &self.bytes;
            let family = i32::from(u16::from_ne_bytes([b[0], b[1]]));
            let port = u16::from_be_bytes([b[2], b[3]]);
            match family {
                sys::AF_INET => Ok(SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::new(b[4], b[5], b[6], b[7]), port))),
                sys::AF_INET6 => {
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
        if addr.is_ipv4() { sys::AF_INET } else { sys::AF_INET6 }
    }

    /// An open socket, closed on drop.
    struct Socket(i32);

    impl Socket {
        fn new(addr: &SocketAddr, kind: i32) -> Result<Self> {
            check(unsafe { sys::tcpip64_socket(family_of(addr), kind, 0) }).map(Socket)
        }

        fn bind(&self, addr: &SocketAddr) -> Result<()> {
            let (raw, len) = RawAddr::from(addr);
            check(unsafe { sys::tcpip64_bind(self.0, raw.bytes.as_ptr(), len) }).map(drop)
        }

        fn connect(&self, addr: &SocketAddr) -> Result<()> {
            let (raw, len) = RawAddr::from(addr);
            check(unsafe { sys::tcpip64_connect(self.0, raw.bytes.as_ptr(), len) }).map(drop)
        }

        fn name(&self, peer: bool) -> Result<SocketAddr> {
            let mut raw = RawAddr::empty();
            let mut len = raw.bytes.len() as sys::socklen_t;
            let rc = unsafe {
                if peer {
                    sys::tcpip64_getpeername(self.0, raw.bytes.as_mut_ptr(), &mut len)
                } else {
                    sys::tcpip64_getsockname(self.0, raw.bytes.as_mut_ptr(), &mut len)
                }
            };
            check(rc)?;
            raw.to_addr()
        }

        fn set_option<T>(&self, level: i32, name: i32, value: &T) -> Result<()> {
            let rc = unsafe {
                sys::tcpip64_setsockopt(self.0, level, name, (value as *const T).cast(), size_of::<T>() as sys::socklen_t)
            };
            check(rc).map(drop)
        }

        fn set_timeout(&self, name: i32, timeout: Option<Duration>) -> Result<()> {
            let tv = match timeout {
                Some(d) if d.is_zero() => return Err(NetError::InvalidInput),
                Some(d) => sys::timeval { tv_sec: d.as_secs() as i64, tv_usec: i64::from(d.subsec_micros()) },
                None => sys::timeval::default(),
            };
            self.set_option(sys::SOL_SOCKET, name, &tv)
        }

        fn read(&self, buf: &mut [u8]) -> Result<usize> {
            check_len(unsafe { sys::tcpip64_recv(self.0, buf.as_mut_ptr(), buf.len(), 0) })
        }

        fn write(&self, buf: &[u8]) -> Result<usize> {
            check_len(unsafe { sys::tcpip64_send(self.0, buf.as_ptr(), buf.len(), 0) })
        }
    }

    impl Drop for Socket {
        fn drop(&mut self) {
            unsafe { sys::tcpip64_close(self.0) };
        }
    }

    /// A TCP server socket.
    pub struct TcpListener(Socket);

    impl TcpListener {
        /// A socket bound to `addr` (port 0: one the host picks) and
        /// listening, with `SO_REUSEADDR`.
        pub fn bind(addr: SocketAddr) -> Result<Self> {
            let s = Socket::new(&addr, sys::SOCK_STREAM)?;
            s.set_option(sys::SOL_SOCKET, sys::SO_REUSEADDR, &1i32)?;
            s.bind(&addr)?;
            check(unsafe { sys::tcpip64_listen(s.0, 128) })?;
            Ok(TcpListener(s))
        }

        /// The address it listens on.
        pub fn local_addr(&self) -> Result<SocketAddr> {
            self.0.name(false)
        }

        /// The next connection and its peer's address.
        pub fn accept(&self) -> Result<(TcpStream, SocketAddr)> {
            let mut raw = RawAddr::empty();
            let mut len = raw.bytes.len() as sys::socklen_t;
            let s = check(unsafe { sys::tcpip64_accept(self.0.0, raw.bytes.as_mut_ptr(), &mut len) })?;
            let stream = TcpStream(Socket(s));
            Ok((stream, raw.to_addr()?))
        }
    }

    /// A TCP connection.
    pub struct TcpStream(Socket);

    impl TcpStream {
        /// A connection to `addr`.
        pub fn connect(addr: SocketAddr) -> Result<Self> {
            let s = Socket::new(&addr, sys::SOCK_STREAM)?;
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
            check(unsafe { sys::tcpip64_shutdown(self.0.0, how) }).map(drop)
        }

        /// `TCP_NODELAY`.
        pub fn set_nodelay(&self, on: bool) -> Result<()> {
            self.0.set_option(sys::IPPROTO_TCP, sys::TCP_NODELAY, &i32::from(on))
        }

        /// `SO_RCVTIMEO`; `None` waits for ever. A zero duration is refused, as `std`'s is.
        pub fn set_read_timeout(&self, timeout: Option<Duration>) -> Result<()> {
            self.0.set_timeout(sys::SO_RCVTIMEO, timeout)
        }

        /// `SO_SNDTIMEO`; `None` waits for ever.
        pub fn set_write_timeout(&self, timeout: Option<Duration>) -> Result<()> {
            self.0.set_timeout(sys::SO_SNDTIMEO, timeout)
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
            let s = Socket::new(&addr, sys::SOCK_DGRAM)?;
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
            check_len(unsafe { sys::tcpip64_sendto(self.0.0, buf.as_ptr(), buf.len(), 0, raw.bytes.as_ptr(), len) })
        }

        /// A datagram received, its length and sender.
        pub fn recv_from(&self, buf: &mut [u8]) -> Result<(usize, SocketAddr)> {
            let mut raw = RawAddr::empty();
            let mut len = raw.bytes.len() as sys::socklen_t;
            let n = check_len(unsafe {
                sys::tcpip64_recvfrom(self.0.0, buf.as_mut_ptr(), buf.len(), 0, raw.bytes.as_mut_ptr(), &mut len)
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
            self.0.set_timeout(sys::SO_RCVTIMEO, timeout)
        }
    }

    /// Most addresses `lookup_host` gives.
    pub const MAX_ADDRS: usize = 16;

    /// The addresses of a name, at most `MAX_ADDRS`.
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

    /// The addresses of `host` (a name or a numeric address) with `port`,
    /// from `getaddrinfo` (TCP's, so each address once).
    pub fn lookup_host(host: &str, port: u16) -> Result<Addrs> {
        const MAX_NAME: usize = 255;
        let mut name = [0u8; MAX_NAME + 1];
        if host.len() > MAX_NAME || host.as_bytes().contains(&0) {
            return Err(NetError::InvalidInput);
        }
        name[..host.len()].copy_from_slice(host.as_bytes());
        let hints = sys::addrinfo {
            ai_flags: 0,
            ai_family: 0,
            ai_socktype: sys::SOCK_STREAM,
            ai_protocol: 0,
            ai_addrlen: 0,
            ai_canonname: core::ptr::null_mut(),
            ai_addr: core::ptr::null_mut(),
            ai_next: core::ptr::null_mut(),
        };
        let mut res: *mut sys::addrinfo = core::ptr::null_mut();
        let rc = unsafe { sys::tcpip64_getaddrinfo(name.as_ptr(), core::ptr::null(), &hints, &mut res) };
        if rc != 0 {
            return Err(NetError::Lookup(rc));
        }
        let mut out = Addrs { addrs: [None; MAX_ADDRS], next: 0 };
        let mut count = 0;
        let mut ai = res;
        while !ai.is_null() && count < MAX_ADDRS {
            // SAFETY: `ai` is a node of the chain `getaddrinfo` gave, freed below.
            let node = unsafe { &*ai };
            let len = (node.ai_addrlen as usize).min(size_of::<RawAddr>());
            if !node.ai_addr.is_null() {
                let mut raw = RawAddr::empty();
                // SAFETY: `ai_addr` holds `ai_addrlen` bytes; at most `RawAddr`'s are copied.
                unsafe { core::ptr::copy_nonoverlapping(node.ai_addr, raw.bytes.as_mut_ptr(), len) };
                if let Ok(mut a) = raw.to_addr() {
                    a.set_port(port);
                    out.addrs[count] = Some(a);
                    count += 1;
                }
            }
            ai = node.ai_next;
        }
        unsafe { sys::tcpip64_freeaddrinfo(res) };
        Ok(out)
    }

    /// This host's name, in `buf`; the bytes before its NUL.
    pub fn hostname(buf: &mut [u8]) -> Result<&[u8]> {
        check(unsafe { sys::tcpip64_gethostname(buf.as_mut_ptr(), buf.len()) })?;
        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        Ok(&buf[..end])
    }

    /// Whether `addr` is one this host can bind (its family present).
    pub fn can_bind(addr: IpAddr) -> bool {
        UdpSocket::bind(SocketAddr::new(addr, 0)).is_ok()
    }
}
