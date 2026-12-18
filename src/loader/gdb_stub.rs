// SPDX-License-Identifier: GPL-3.0-or-later
//
// GDB Remote Serial Protocol stub for Warpine.
//
// Thread model:
//   • vCPU thread  — runs the guest; pauses when GDB requests a stop.
//   • GDB thread   — accepts one TCP connection, drives the gdbstub RSP loop.
//
// Synchronisation via GdbState:
//   vCPU pauses  → notify stopped/stop_cond  → GDB reads regs/memory
//   GDB 'c'/'si' → send resume_cmd/resume_cond → vCPU wakes and runs
//
// Guest memory is only accessed from the GDB thread when the vCPU is paused
// (gdbstub only calls read_addrs/write_addrs in the Idle state, before the
// next resume command), so no additional locking is needed for those reads.
//
// Several threads: the stub is single-threaded (gdbstub's SingleThread
// target), so one vCPU at a time is stopped for the client. A vCPU that
// stops while another is (two breakpoints hit at once) waits its turn
// (`GdbState::holder`) and is reported after the first resumes; before,
// both waited for one resume command, which only one took, and the other
// hung (review finding 32c).
//
// Who may attach (review finding 17): the stub listens on 127.0.0.1 and
// takes a client only of this process's user, as the kernel's TCP table
// shows the peer's socket (`peer_uid`) — what a Unix socket of mode 0600
// would allow. Other connections are closed and the stub waits on. A
// package's process of the same user, with `network = "client"` or
// `"server"`, can reach 127.0.0.1 too, and a confined Warpine cannot look
// into another process to tell (Landlock keeps it from them), so a port is
// taken only when the user sets `WARPINE_GDB_TCP=1` (ADR-0102 addendum
// 2026-12-13): `--gdb unix:PATH` listens on a Unix socket instead, mode
// 0600, whose path a package's mount namespace does not hold (ADR-0169;
// code review 2026-12-08), its peer's user from `SO_PEERCRED`. Registers the client writes change only
// EFLAGS's user bits (`USER_EFLAGS`), and Warpine's protected memory
// (`guest_mem::protected`) is neither read nor written for it.

use std::collections::HashMap;
use std::net::{TcpListener, TcpStream};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gdbstub::common::Signal;
use gdbstub::conn::ConnectionExt;
use gdbstub::stub::run_blocking::{BlockingEventLoop, Event, WaitForStopReasonError};
use gdbstub::stub::{DisconnectReason, GdbStub, SingleThreadStopReason};
use gdbstub::target::ext::base::singlethread::{
    SingleThreadBase, SingleThreadResume, SingleThreadResumeOps,
    SingleThreadSingleStep, SingleThreadSingleStepOps,
};
use gdbstub::target::ext::libraries::{Libraries, LibrariesOps};
use gdbstub::target::ext::target_description_xml_override::{
    TargetDescriptionXmlOverride, TargetDescriptionXmlOverrideOps,
};
use gdbstub::target::ext::breakpoints::{
    Breakpoints, BreakpointsOps, SwBreakpoint, SwBreakpointOps,
};
use gdbstub::target::{Target, TargetError, TargetResult};
use gdbstub::arch::Arch;
use gdbstub_arch::x86::{X86_SSE, X86_64_SSE};
use gdbstub_arch::x86::reg::{X86CoreRegs, X86SegmentRegs, X86_64CoreRegs};
use log::{info, warn};

use super::mutex_ext::MutexExt;
use super::vm_backend::{GuestRegs, GuestSregs};

// ── Stop reason ───────────────────────────────────────────────────────────────

/// Why the vCPU stopped — set by the vCPU thread, consumed by the GDB thread.
pub enum GdbVcpuStopReason {
    /// Initial pause at entry point (before the first instruction executes).
    Initial,
    /// Hit a GDB software breakpoint (INT 3 written into guest memory).
    SwBreakpoint,
    /// Hit a hardware execute breakpoint (DR0-DR3).
    HwBreakpoint,
    /// Single-step completed.
    SingleStep,
    /// Stop requested by the GDB client (Ctrl-C / interrupt packet).
    Interrupt,
    /// Guest raised a CPU exception (vector number).
    Exception(u8),
    /// A module was loaded or freed: the client reads the library list
    /// again and goes on (ADR-0104).
    Library,
}

/// Complete vCPU state snapshot taken when the CPU stops.
pub struct GdbStopInfo {
    pub reason: GdbVcpuStopReason,
    pub regs:   GuestRegs,
    pub sregs:  GuestSregs,
    /// R8–R15, which a WE program's x86-64 code uses (ADR-0180 addendum).
    pub upper:  [u64; 8],
}

impl GdbStopInfo {
    /// The stop of `vcpu` for `reason`, its registers as they are.
    pub fn of(reason: GdbVcpuStopReason, vcpu: &dyn super::vm_backend::VcpuBackend) -> GdbStopInfo {
        GdbStopInfo {
            reason,
            regs: vcpu.get_regs().unwrap_or_default(),
            sregs: vcpu.get_sregs().unwrap_or_default(),
            upper: vcpu.get_upper_regs().unwrap_or_default(),
        }
    }

    /// Map the stop reason to the gdbstub `SingleThreadStopReason` wire type.
    fn to_stop_reason<U>(&self) -> SingleThreadStopReason<U> {
        match self.reason {
            GdbVcpuStopReason::Initial      => SingleThreadStopReason::Signal(Signal::SIGTRAP),
            GdbVcpuStopReason::SwBreakpoint => SingleThreadStopReason::SwBreak(()),
            GdbVcpuStopReason::HwBreakpoint => SingleThreadStopReason::HwBreak(()),
            GdbVcpuStopReason::SingleStep   => SingleThreadStopReason::DoneStep,
            GdbVcpuStopReason::Interrupt    => SingleThreadStopReason::Signal(Signal::SIGINT),
            GdbVcpuStopReason::Library      => SingleThreadStopReason::Library(()),
            GdbVcpuStopReason::Exception(v) => {
                let sig = match v {
                    0 | 4 => Signal::SIGFPE,   // #DE, #OF
                    5     => Signal::SIGSEGV,   // #BR
                    6     => Signal::SIGILL,    // #UD invalid opcode
                    11 | 12 => Signal::SIGBUS,  // #NP, #SS
                    13 | 14 => Signal::SIGSEGV, // #GP, #PF
                    _     => Signal::SIGTRAP,
                };
                SingleThreadStopReason::Signal(sig)
            }
        }
    }
}

// ── Resume command ────────────────────────────────────────────────────────────

/// Command sent by the GDB thread to the vCPU thread.
pub enum GdbResumeCmd {
    Continue,
    Step,
    Kill,
}

// ── Shared state ──────────────────────────────────────────────────────────────

/// Synchronisation channel between the vCPU thread and the GDB stub thread.
pub struct GdbState {
    /// Set by the GDB thread to request a vCPU pause at the next safe point.
    pub stop_requested: AtomicBool,

    /// Written by the vCPU when it stops; the GDB thread reads it.
    pub stopped:   Mutex<Option<GdbStopInfo>>,
    pub stop_cond: Condvar,

    /// Written by the GDB thread to command a resume; the vCPU reads it.
    pub resume_cmd:  Mutex<Option<GdbResumeCmd>>,
    /// Registers the client wrote while the vCPU was stopped, set on it
    /// before it resumes (code review 2026-12-04: they were kept only in
    /// the stub's cache, so `set $eax` and `jump` did nothing).
    pub pending_regs: Mutex<Option<GuestRegs>>,
    /// R8–R15 the client wrote (a WE program's), set with `pending_regs`.
    pub pending_upper: Mutex<Option<[u64; 8]>>,
    pub resume_cond: Condvar,

    /// Software breakpoints: guest flat address → original byte saved before
    /// the INT 3 (0xCC) was patched in.
    pub sw_breakpoints: Mutex<HashMap<u32, u8>>,

    /// Hardware execute breakpoints (DR0-DR3).  `None` = slot unused.
    pub hw_breakpoints: Mutex<[Option<u32>; 4]>,

    /// A module was loaded or freed since the program started: the vCPU
    /// stops with [`GdbVcpuStopReason::Library`] (ADR-0104).
    pub library_event: AtomicBool,
    /// The vCPU has made its stop at the entry point; module changes
    /// before it (the program's own imports) are in the first list.
    pub started: AtomicBool,

    /// A vCPU is stopped for the client (from its `notify_stopped` to the
    /// resume command it takes): another that stops waits on `holder_cond`.
    holder: Mutex<bool>,
    holder_cond: Condvar,
    /// The client killed the program: every vCPU that stops ends.
    killed: AtomicBool,
}

impl Default for GdbState {
    fn default() -> Self { Self::new() }
}

impl GdbState {
    pub fn new() -> Self {
        GdbState {
            stop_requested: AtomicBool::new(false),
            stopped:        Mutex::new(None),
            stop_cond:      Condvar::new(),
            resume_cmd:     Mutex::new(None),
            pending_regs:   Mutex::new(None),
            pending_upper:  Mutex::new(None),
            resume_cond:    Condvar::new(),
            sw_breakpoints: Mutex::new(HashMap::new()),
            hw_breakpoints: Mutex::new([None; 4]),
            library_event:  AtomicBool::new(false),
            started:        AtomicBool::new(false),
            holder:         Mutex::new(false),
            holder_cond:    Condvar::new(),
            killed:         AtomicBool::new(false),
        }
    }

    /// A module was loaded or freed: once the program runs, the vCPU stops
    /// so that the client reads the library list again.
    pub fn libraries_changed(&self) {
        if self.started.load(Ordering::Acquire) {
            self.library_event.store(true, Ordering::Release);
            self.stop_requested.store(true, Ordering::Release);
        }
    }

    /// Called by the vCPU thread when it pauses: once no other vCPU is
    /// stopped for the client, stores the stop info and wakes any thread
    /// waiting on `stop_cond`. The vCPU then calls [`Self::wait_for_resume`].
    pub fn notify_stopped(&self, info: GdbStopInfo) {
        let mut held = self.holder.lock().unwrap_or_else(|e| e.into_inner());
        while *held && !self.killed.load(Ordering::Acquire) {
            held = self.holder_cond.wait(held).unwrap_or_else(|e| e.into_inner());
        }
        *held = true;
        drop(held);
        if self.killed.load(Ordering::Acquire) { return; }
        *self.stopped.lock().unwrap() = Some(info);
        self.stop_cond.notify_all();
    }

    /// Called by the vCPU thread after [`Self::notify_stopped`] — blocks
    /// until the GDB thread sends a resume command, then returns it and
    /// lets the next stopped vCPU report.
    pub fn wait_for_resume(&self) -> GdbResumeCmd {
        let c = if self.killed.load(Ordering::Acquire) { GdbResumeCmd::Kill } else {
            let mut cmd = self.resume_cmd.lock().unwrap();
            loop {
                if let Some(c) = cmd.take() { break c; }
                cmd = self.resume_cond.wait(cmd).unwrap();
            }
        };
        if matches!(c, GdbResumeCmd::Kill) { self.killed.store(true, Ordering::Release); }
        *self.holder.lock().unwrap_or_else(|e| e.into_inner()) = false;
        self.holder_cond.notify_all();
        c
    }

    /// The process is ending (a `SIGTERM`, its session closed): a vCPU
    /// waiting for the client's command, before the program's first
    /// instruction or at a stop, gets [`GdbResumeCmd::Kill`] and ends the
    /// process (it ignored the end before, as nothing woke it).
    pub fn end_waits(&self) {
        self.killed.store(true, Ordering::Release);
        self.send_resume(GdbResumeCmd::Kill);
    }

    /// Called by the GDB thread — posts a resume command and wakes the vCPU.
    pub fn send_resume(&self, cmd: GdbResumeCmd) {
        *self.resume_cmd.lock().unwrap() = Some(cmd);
        self.resume_cond.notify_all();
    }
}

// ── GDB Target ────────────────────────────────────────────────────────────────

/// The registers the vCPU last reported (and the client may change).
#[derive(Default)]
pub struct Cached {
    regs: GuestRegs,
    sregs: GuestSregs,
    upper: [u64; 8],
}

/// What the stub serves (ADR-0180 addendum, robustness part 8): a 32-bit
/// program's i386 registers and addresses (`I386`), or a WE program's
/// x86-64 ones (`X86_64`), whose memory lies below 4 GB.
pub trait Mode: 'static + Send {
    type Arch: Arch<BreakpointKind = usize>;
    /// The target description.
    const XML: &'static str;
    /// A client's code address as a guest address (None: beyond the
    /// guest's): breakpoints, whose code lies below 4 GB.
    fn addr(a: <Self::Arch as Arch>::Usize) -> Option<u32>;
    /// A client's data address as a guest address, in a process with the
    /// high-memory pool or without (`pool`): a WE program's window above
    /// 4 GB is its pool's (ADR-0187), as for its calls.
    fn data_addr(a: <Self::Arch as Arch>::Usize, pool: bool) -> Option<u32>;
    /// A client's data address whole, where it may lie past 4 GB (a WE
    /// program's reservation area, ADR-0210); None for 32-bit programs.
    fn wide(a: <Self::Arch as Arch>::Usize) -> Option<u64>;
    fn read(c: &Cached, regs: &mut <Self::Arch as Arch>::Registers);
    fn write(c: &mut Cached, regs: &<Self::Arch as Arch>::Registers);
}

/// A 32-bit program (LX, or an NE one through its flat view).
pub struct I386;
/// A WE program (ADR-0179 / ADR-0180).
pub struct X86_64;

fn segments(s: &GuestSregs) -> X86SegmentRegs {
    X86SegmentRegs {
        cs: s.cs.selector as u32, ss: s.ss.selector as u32, ds: s.ds.selector as u32,
        es: s.es.selector as u32, fs: s.fs.selector as u32, gs: s.gs.selector as u32,
    }
}

impl Mode for I386 {
    type Arch = X86_SSE;
    const XML: &'static str = TARGET_XML;
    fn addr(a: u32) -> Option<u32> { Some(a) }
    fn data_addr(a: u32, _pool: bool) -> Option<u32> { Some(a) }
    fn wide(_a: u32) -> Option<u64> { None }
    fn read(c: &Cached, regs: &mut X86CoreRegs) {
        let r = &c.regs;
        regs.eax = r.rax as u32; regs.ecx = r.rcx as u32; regs.edx = r.rdx as u32; regs.ebx = r.rbx as u32;
        regs.esp = r.rsp as u32; regs.ebp = r.rbp as u32; regs.esi = r.rsi as u32; regs.edi = r.rdi as u32;
        regs.eip = r.rip as u32;
        regs.eflags = r.rflags as u32;
        regs.segments = segments(&c.sregs);
    }
    fn write(c: &mut Cached, regs: &X86CoreRegs) {
        let r = &mut c.regs;
        r.rax = regs.eax as u64; r.rcx = regs.ecx as u64; r.rdx = regs.edx as u64; r.rbx = regs.ebx as u64;
        r.rsp = regs.esp as u64; r.rbp = regs.ebp as u64; r.rsi = regs.esi as u64; r.rdi = regs.edi as u64;
        r.rip = regs.eip as u64;
        r.rflags = merge_eflags(r.rflags, regs.eflags);
    }
}

/// The target description of a WE program: x86-64 with SSE, no OS ABI
/// (as for i386, ADR-0104).
pub const TARGET_XML_X86_64: &str = r#"<target version="1.0"><architecture>i386:x86-64</architecture><osabi>none</osabi><feature name="org.gnu.gdb.i386.sse"></feature></target>"#;

impl Mode for X86_64 {
    type Arch = X86_64_SSE;
    const XML: &'static str = TARGET_XML_X86_64;
    fn addr(a: u64) -> Option<u32> { u32::try_from(a).ok() }
    fn data_addr(a: u64, pool: bool) -> Option<u32> { super::we_exec::lower_address(pool, a) }
    fn wide(a: u64) -> Option<u64> { Some(a) }
    fn read(c: &Cached, regs: &mut X86_64CoreRegs) {
        let r = &c.regs;
        let mut all = [r.rax, r.rbx, r.rcx, r.rdx, r.rsi, r.rdi, r.rbp, r.rsp, 0, 0, 0, 0, 0, 0, 0, 0];
        all[8..].copy_from_slice(&c.upper);
        regs.regs = all;
        regs.rip = r.rip;
        regs.eflags = r.rflags as u32;
        regs.segments = segments(&c.sregs);
    }
    fn write(c: &mut Cached, regs: &X86_64CoreRegs) {
        let g = &regs.regs;
        let r = &mut c.regs;
        r.rax = g[0]; r.rbx = g[1]; r.rcx = g[2]; r.rdx = g[3]; r.rsi = g[4]; r.rdi = g[5]; r.rbp = g[6]; r.rsp = g[7];
        c.upper.copy_from_slice(&g[8..]);
        // RIP as the CPU takes it: a non-canonical one is not set.
        if super::we_exec::is_canonical(regs.rip) { r.rip = regs.rip; }
        r.rflags = merge_eflags(r.rflags, regs.eflags);
    }
}

/// Implements `gdbstub::target::Target` for the Warpine KVM guest, in
/// mode `M`.
///
/// Owned exclusively by the GDB stub thread.  Guest memory is accessed only
/// while the vCPU is paused (gdbstub guarantees this through the
/// Idle/Running state machine).
pub struct WarpineTarget<M: Mode> {
    gdb_state: Arc<GdbState>,
    /// Reference to the whole shared state for guest memory access.
    shared:    Arc<super::SharedState>,
    /// Last register snapshot received from the vCPU.
    cached:    Cached,
    _mode:     std::marker::PhantomData<M>,
}

impl<M: Mode> WarpineTarget<M> {
    pub fn new(gdb_state: Arc<GdbState>, shared: Arc<super::SharedState>) -> Self {
        WarpineTarget { gdb_state, shared, cached: Cached::default(), _mode: std::marker::PhantomData }
    }

    /// Whether the process has the high-memory pool (a WE program's,
    /// ADR-0187).
    fn pool(&self) -> bool {
        self.shared.we_pool.load(std::sync::atomic::Ordering::Acquire)
    }

    fn update_cache(&mut self, info: &GdbStopInfo) {
        self.cached.regs  = info.regs.clone();
        self.cached.sregs = info.sregs.clone();
        self.cached.upper = info.upper;
    }
}

/// The vCPU's stop at the entry point, which it reports before the
/// client attaches: its registers are what the client reads first, and
/// taking it keeps the first `continue` from returning it as a new stop.
fn take_initial_stop(gdb_state: &GdbState, wait: Duration) -> Option<GdbStopInfo> {
    let guard = gdb_state.stopped.lock().unwrap();
    let (mut stopped, _) = gdb_state.stop_cond
        .wait_timeout_while(guard, wait, |s| s.is_none())
        .unwrap();
    stopped.take()
}

/// How long the stub waits for the vCPU to stop at the entry point after
/// a client attaches.
const INITIAL_STOP_WAIT_SECS: u64 = 5;

/// The EFLAGS bits a client may change (`set $eflags`): the arithmetic
/// flags, TF, DF and AC. IF, IOPL (port I/O at ring 3), NT, RF, VM and the
/// rest keep the guest's values.
pub const USER_EFLAGS: u32 = 0x0000_0001 /* CF */ | 0x0000_0004 /* PF */ | 0x0000_0010 /* AF */
    | 0x0000_0040 /* ZF */ | 0x0000_0080 /* SF */ | 0x0000_0100 /* TF */ | 0x0000_0400 /* DF */
    | 0x0000_0800 /* OF */ | 0x0004_0000 /* AC */;

/// The EFLAGS the guest runs with after a client wrote `written`: the
/// user bits from it, the rest from `current`.
pub fn merge_eflags(current: u64, written: u32) -> u64 {
    (current & !u64::from(USER_EFLAGS)) | u64::from(written & USER_EFLAGS)
}

// ── Target trait ─────────────────────────────────────────────────────────────

impl<M: Mode> Target for WarpineTarget<M> {
    type Arch  = M::Arch;
    type Error = &'static str;

    fn base_ops(&mut self) -> gdbstub::target::ext::base::BaseOps<'_, Self::Arch, Self::Error> {
        gdbstub::target::ext::base::BaseOps::SingleThread(self)
    }

    fn support_breakpoints(&mut self) -> Option<BreakpointsOps<'_, Self>> {
        Some(self)
    }

    fn support_libraries(&mut self) -> Option<LibrariesOps<'_, Self>> {
        Some(self)
    }

    fn support_target_description_xml_override(&mut self) -> Option<TargetDescriptionXmlOverrideOps<'_, Self>> {
        Some(self)
    }
}

/// The target description: i386 with SSE, as `X86_SSE` gives it, and no
/// OS ABI. A Linux-hosted GDB otherwise takes the debug companion (an ELF
/// file that names none) for GNU/Linux and asks for SVR4 library lists;
/// with none it reads Warpine's (ADR-0104).
pub const TARGET_XML: &str = r#"<target version="1.0"><architecture>i386:intel</architecture><osabi>none</osabi><feature name="org.gnu.gdb.i386.sse"></feature></target>"#;

impl<M: Mode> TargetDescriptionXmlOverride for WarpineTarget<M> {
    fn target_description_xml(&self, annex: &[u8], offset: u64, length: usize, buf: &mut [u8]) -> TargetResult<usize, Self> {
        if annex != b"target.xml" { return Err(TargetError::NonFatal); }
        Ok(copy_window(M::XML.as_bytes(), offset, length, buf))
    }
}

// ── Libraries (ADR-0104) ──────────────────────────────────────────────────────

/// The debug companion `lx-link` writes beside a module (`X.DLL` →
/// `X.dbg`, ADR-0102), if there is one.
pub fn debug_companion(module: &Path) -> Option<PathBuf> {
    ["dbg", "DBG"].iter().map(|ext| module.with_extension(ext)).find(|p| p.is_file())
}

/// GDB's library list (the generic format of `qXfer:libraries:read`): each
/// module with a debug companion, named by the companion's host path, with
/// one segment address per object, in object order — the order of the
/// companion's loadable segments, so GDB moves each by its own offset.
pub fn library_list_xml(modules: &[(PathBuf, Vec<u32>)]) -> String {
    let mut xml = String::from("<library-list version=\"1.0\">\n");
    for (companion, bases) in modules {
        let name: String = companion.to_string_lossy().chars().map(|c| match c {
            '&' => "&amp;".to_string(),
            '<' => "&lt;".to_string(),
            '>' => "&gt;".to_string(),
            '"' => "&quot;".to_string(),
            '\'' => "&apos;".to_string(),
            c => c.to_string(),
        }).collect();
        xml.push_str(&format!("<library name=\"{name}\">"));
        for base in bases { xml.push_str(&format!("<segment address=\"0x{base:x}\"/>")); }
        xml.push_str("</library>\n");
    }
    xml.push_str("</library-list>\n");
    xml
}

/// Copy the part of `data` at `offset` that fits into `buf`.
fn copy_window(data: &[u8], offset: u64, length: usize, buf: &mut [u8]) -> usize {
    let Ok(start) = usize::try_from(offset) else { return 0 };
    let Some(rest) = data.get(start..) else { return 0 };
    let n = rest.len().min(length).min(buf.len());
    buf[..n].copy_from_slice(&rest[..n]);
    n
}

impl<M: Mode> Libraries for WarpineTarget<M> {
    fn get_libraries(&self, offset: u64, length: usize, buf: &mut [u8]) -> TargetResult<usize, Self> {
        let modules: Vec<(PathBuf, Vec<u32>)> = self.shared.dll_mgr.lock_or_recover().loaded_files()
            .into_iter()
            .filter_map(|(file, bases)| debug_companion(&file).map(|c| (c, bases)))
            .collect();
        Ok(copy_window(library_list_xml(&modules).as_bytes(), offset, length, buf))
    }
}

/// Read guest memory at `start` into `data` for the client, up to the
/// end of guest RAM or Warpine's protected memory: the bytes read.
fn read_guest(mem: &super::guest_mem::GuestMemory, start: u32, data: &mut [u8]) -> usize {
    let mut n = 0usize;
    for (i, byte) in data.iter_mut().enumerate() {
        let at = start.wrapping_add(i as u32);
        if super::guest_mem::protected(at, 1) { break; }
        match mem.read::<u8>(at) {
            Some(b) => { *byte = b; n += 1; }
            None    => break,
        }
    }
    n
}

// ── SingleThreadBase ──────────────────────────────────────────────────────────

impl<M: Mode> SingleThreadBase for WarpineTarget<M> {
    /// Populate `regs` from the cached register snapshot.
    fn read_registers(&mut self, regs: &mut <M::Arch as Arch>::Registers) -> TargetResult<(), Self> {
        M::read(&self.cached, regs);
        Ok(())
    }

    /// Update the cached register state, which the vCPU takes before it
    /// resumes (`GdbState::pending_regs`, `pending_upper`).
    fn write_registers(&mut self, regs: &<M::Arch as Arch>::Registers) -> TargetResult<(), Self> {
        M::write(&mut self.cached, regs);
        *self.gdb_state.pending_regs.lock().unwrap() = Some(self.cached.regs.clone());
        *self.gdb_state.pending_upper.lock().unwrap() = Some(self.cached.upper);
        Ok(())
    }

    /// Read guest memory. Returns the number of bytes read (may be less
    /// than `data.len()` if the range extends past the end of guest RAM or
    /// reaches Warpine's protected memory, which the client is not shown);
    /// an address beyond the guest's is an error.
    fn read_addrs(&mut self, start_addr: <M::Arch as Arch>::Usize, data: &mut [u8]) -> TargetResult<usize, Self> {
        // The reservation area past 4 GB: through its entries (ADR-0210).
        if let Some(off) = M::wide(start_addr).and_then(|va| super::we_ext::area_offset(&self.shared, va)) {
            return Ok(super::we_ext::debugger_read(&self.shared, off, data));
        }
        let start = M::data_addr(start_addr, self.pool()).ok_or(TargetError::NonFatal)?;
        Ok(read_guest(&self.shared.guest_mem, start, data))
    }

    /// Write to guest memory.
    fn write_addrs(&mut self, start_addr: <M::Arch as Arch>::Usize, data: &[u8]) -> TargetResult<(), Self> {
        if let Some(off) = M::wide(start_addr).and_then(|va| super::we_ext::area_offset(&self.shared, va)) {
            return if super::we_ext::debugger_write(&self.shared, off, data) { Ok(()) } else { Err(TargetError::NonFatal) };
        }
        let start = M::data_addr(start_addr, self.pool()).ok_or(TargetError::NonFatal)?;
        for (i, &byte) in data.iter().enumerate() {
            if self.shared.guest_mem.write::<u8>(start.wrapping_add(i as u32), byte).is_none() {
                return Err(TargetError::NonFatal);
            }
        }
        Ok(())
    }

    fn support_resume(&mut self) -> Option<SingleThreadResumeOps<'_, Self>> {
        Some(self)
    }
}

// ── SingleThreadResume ────────────────────────────────────────────────────────

impl<M: Mode> SingleThreadResume for WarpineTarget<M> {
    /// Signal the vCPU to continue running (gdbstub calls this for 'c').
    fn resume(&mut self, _signal: Option<Signal>) -> Result<(), Self::Error> {
        self.gdb_state.send_resume(GdbResumeCmd::Continue);
        Ok(())
    }

    fn support_single_step(&mut self) -> Option<SingleThreadSingleStepOps<'_, Self>> {
        Some(self)
    }
}

// ── SingleThreadSingleStep ────────────────────────────────────────────────────

impl<M: Mode> SingleThreadSingleStep for WarpineTarget<M> {
    /// Signal the vCPU to execute exactly one instruction (gdbstub calls this
    /// for 'si').
    fn step(&mut self, _signal: Option<Signal>) -> Result<(), Self::Error> {
        self.gdb_state.send_resume(GdbResumeCmd::Step);
        Ok(())
    }
}

// ── Breakpoints ───────────────────────────────────────────────────────────────

impl<M: Mode> Breakpoints for WarpineTarget<M> {
    fn support_sw_breakpoint(&mut self) -> Option<SwBreakpointOps<'_, Self>> {
        Some(self)
    }
}

impl<M: Mode> SwBreakpoint for WarpineTarget<M> {
    fn add_sw_breakpoint(&mut self, addr: <M::Arch as Arch>::Usize, _kind: usize) -> TargetResult<bool, Self> {
        let Some(addr) = M::addr(addr) else { return Ok(false) };
        let mut bps = self.gdb_state.sw_breakpoints.lock().unwrap();
        if bps.contains_key(&addr) {
            return Ok(true); // already installed
        }
        let mut orig = [0u8];
        if read_guest(&self.shared.guest_mem, addr, &mut orig) != 1 { return Ok(false); }
        let orig = orig[0];
        if self.shared.guest_mem.write::<u8>(addr, 0xCC).is_none() {
            return Ok(false);
        }
        bps.insert(addr, orig);
        Ok(true)
    }

    fn remove_sw_breakpoint(&mut self, addr: <M::Arch as Arch>::Usize, _kind: usize) -> TargetResult<bool, Self> {
        let Some(addr) = M::addr(addr) else { return Ok(false) };
        let mut bps = self.gdb_state.sw_breakpoints.lock().unwrap();
        if let Some(orig) = bps.remove(&addr) {
            self.shared.guest_mem.write::<u8>(addr, orig);
            Ok(true)
        } else {
            Ok(false)
        }
    }
}

// ── Blocking event loop ───────────────────────────────────────────────────────

/// Drives the gdbstub `run_blocking` event loop.
///
/// After `resume()`/`step()` is called on the target, gdbstub transitions to
/// the `Running` state and calls `wait_for_stop_reason`.  We poll the vCPU
/// stop condvar with a short timeout, checking the TCP connection for incoming
/// bytes (e.g. Ctrl-C) between each poll.
pub struct GdbBlockingEventLoop<C, M>(std::marker::PhantomData<(C, M)>);

impl<C: ConnectionExt, M: Mode> BlockingEventLoop for GdbBlockingEventLoop<C, M> {
    type Target     = WarpineTarget<M>;
    type Connection = C;
    type StopReason = SingleThreadStopReason<<M::Arch as Arch>::Usize>;

    fn wait_for_stop_reason(
        target: &mut WarpineTarget<M>,
        conn:   &mut C,
    ) -> Result<
        Event<Self::StopReason>,
        WaitForStopReasonError<
            <WarpineTarget<M> as Target>::Error,
            <C as gdbstub::conn::Connection>::Error,
        >,
    > {
        loop {
            // Wait up to 10 ms for the vCPU to report a stop.
            {
                let (mut stopped, _) = target
                    .gdb_state
                    .stop_cond
                    .wait_timeout(
                        target.gdb_state.stopped.lock().unwrap(),
                        Duration::from_millis(10),
                    )
                    .unwrap();
                if let Some(info) = stopped.take() {
                    drop(stopped); // release the lock before &mut self call
                    let reason = info.to_stop_reason();
                    target.update_cache(&info);
                    return Ok(Event::TargetStopped(reason));
                }
            }

            // Check for incoming GDB bytes (Ctrl-C = 0x03) without blocking.
            match conn.peek() {
                Ok(Some(_)) => {
                    let b = conn.read()
                        .map_err(WaitForStopReasonError::Connection)?;
                    return Ok(Event::IncomingData(b));
                }
                Ok(None) => {} // no data pending
                Err(e)   => return Err(WaitForStopReasonError::Connection(e)),
            }
        }
    }

    /// Called when the GDB client sends a Ctrl-C interrupt packet.
    /// Requests the vCPU to stop and waits up to 2 s for it.
    fn on_interrupt(
        target: &mut WarpineTarget<M>,
    ) -> Result<Option<Self::StopReason>, <WarpineTarget<M> as Target>::Error> {
        request_stop(&target.gdb_state, &target.shared);

        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while let Some(remaining) = deadline.checked_duration_since(std::time::Instant::now()) {
            let (mut stopped, _) = target
                .gdb_state
                .stop_cond
                .wait_timeout(target.gdb_state.stopped.lock().unwrap(), remaining)
                .unwrap();
            if let Some(info) = stopped.take() {
                drop(stopped); // release the lock before &mut self call
                target.update_cache(&info);
                return Ok(Some(SingleThreadStopReason::Signal(Signal::SIGINT)));
            }
        }
        warn!("GDB: interrupt timed out — vCPU did not stop within 2 s");
        Ok(None)
    }
}

/// Ask the program to stop for the client: the stop flag set, then every
/// vCPU kicked out of `KVM_RUN`. A vCPU looks at the flag before it runs
/// guest code again, so a thread spinning in guest code without exits
/// stops at once; one blocked in a host call (`DosSleep`, a semaphore
/// wait) stops when the call returns.
fn request_stop(gdb: &GdbState, shared: &super::SharedState) {
    gdb.stop_requested.store(true, Ordering::Release);
    shared.threads.table.lock_or_recover().kick_all_but(0);
}

// ── TCP listener ──────────────────────────────────────────────────────────────

/// Where `--gdb` listens: a TCP port on 127.0.0.1, or (`unix:PATH`) a Unix
/// socket at a host path, which GDB reaches as `target remote PATH` (a
/// local socket, GDB's manual, "Connecting to a Remote Target").
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GdbAddress {
    Port(u16),
    Unix(PathBuf),
}

/// The variable a user sets to let `--gdb <port>` listen on TCP (ADR-0102
/// addendum 2026-12-13): any local process of the user, a package's with
/// network access too, can reach that port, so it is not the default.
pub const GDB_TCP_ENV: &str = "WARPINE_GDB_TCP";

impl GdbAddress {
    /// Whether this address may be listened at: a Unix socket always (its
    /// path is not in a package's namespace, mode 0600); a TCP port only
    /// with the user's explicit opt-in (`tcp_allowed`, [`GDB_TCP_ENV`] =
    /// `1`), as a confined Warpine cannot tell a package's client on
    /// 127.0.0.1 from the user's debugger.
    pub fn allowed(&self, tcp_allowed: bool) -> Result<(), String> {
        match self {
            GdbAddress::Unix(_) => Ok(()),
            GdbAddress::Port(_) if tcp_allowed => Ok(()),
            GdbAddress::Port(port) => Err(format!(
                "--gdb {port}: a TCP port is open to every local process of this user, packages' too; \
                 use --gdb unix:PATH, or set {GDB_TCP_ENV}=1 to listen on the port anyway")),
        }
    }

    /// `--gdb`'s argument: a port number, or `unix:` and a path.
    pub fn parse(arg: &str) -> Option<GdbAddress> {
        match arg.strip_prefix("unix:") {
            Some(path) if !path.is_empty() => Some(GdbAddress::Unix(PathBuf::from(path))),
            Some(_) => None,
            None => arg.parse().ok().map(GdbAddress::Port),
        }
    }
}

/// The debugger's socket, listening.
#[derive(Debug)]
pub enum GdbListener {
    Tcp(TcpListener),
    Unix(UnixListener, PathBuf),
}

/// Listen at `addr`: bound before the process confines itself, so a Unix
/// socket's file can be made, and before a package's network filter.
pub fn bind_gdb(addr: &GdbAddress) -> std::io::Result<GdbListener> {
    match addr {
        GdbAddress::Port(port) => bind_gdb_port(*port).map(GdbListener::Tcp),
        GdbAddress::Unix(path) => bind_gdb_unix(path).map(|l| GdbListener::Unix(l, path.clone())),
    }
}

/// A Unix socket at `path`, its file of mode 0600 (connecting needs write
/// permission on it). A file already there is left alone (an error),
/// unless it is a socket nobody listens on: an earlier run's, which could
/// not remove it once confined to its sandbox, or which ended before a
/// client came (code review 2026-12-10). That one is replaced; bound before
/// the process confines itself, the file can still be removed here.
pub fn bind_gdb_unix(path: &Path) -> std::io::Result<UnixListener> {
    use std::os::unix::fs::PermissionsExt;
    let listener = match UnixListener::bind(path) {
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse && stale_socket(path) => {
            std::fs::remove_file(path)?;
            UnixListener::bind(path)?
        }
        other => other?,
    };
    if let Err(e) = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)) {
        let _ = std::fs::remove_file(path);
        return Err(e);
    }
    info!("GDB: listening on {} — waiting for client", path.display());
    Ok(listener)
}

/// Whether `path` is a socket file nobody listens on (connecting to it is
/// refused).
fn stale_socket(path: &Path) -> bool {
    use std::os::unix::fs::FileTypeExt;
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_socket())
        && UnixStream::connect(path).is_err_and(|e| e.kind() == std::io::ErrorKind::ConnectionRefused)
}

/// The user of the process at the other end of a Unix socket.
fn unix_peer_uid(stream: &UnixStream) -> Option<u32> {
    use std::os::fd::AsRawFd;
    let mut cred = libc::ucred { pid: 0, uid: 0, gid: 0 };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: `cred` and `len` are valid for writes of the sizes given,
    // and the descriptor is the stream's own, open while it lives.
    let rc = unsafe {
        libc::getsockopt(stream.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED,
                         (&mut cred as *mut libc::ucred).cast(), &mut len)
    };
    (rc == 0 && len as usize == std::mem::size_of::<libc::ucred>()).then_some(cred.uid)
}

/// The debugger's socket, listening on `127.0.0.1:<port>`: bound before a
/// package's network filter, which refuses new sockets or `listen` (ADR-0165
/// addendum), so the filter holds while debugging too.
pub fn bind_gdb_port(port: u16) -> std::io::Result<TcpListener> {
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    info!("GDB: listening on 127.0.0.1:{port} — waiting for client");
    Ok(listener)
}

/// The user owning the socket at the other end of `stream`, a connection
/// on the loopback interface: the kernel's TCP table (`/proc/net/tcp`)
/// lists it with the peer's address as its local one and ours as its
/// remote one. `None` when it is not found (not IPv4, gone).
pub fn peer_uid(stream: &TcpStream) -> Option<u32> {
    let (Ok(std::net::SocketAddr::V4(ours)), Ok(std::net::SocketAddr::V4(peer))) = (stream.local_addr(), stream.peer_addr()) else {
        return None;
    };
    // The table prints an address as its 32-bit word in host order, then
    // the port, in hex.
    let hex = |a: &std::net::SocketAddrV4| format!("{:08X}:{:04X}", u32::from_ne_bytes(a.ip().octets()), a.port());
    let (local, remote) = (hex(&peer), hex(&ours));
    let table = std::fs::read_to_string("/proc/net/tcp").ok()?;
    table.lines().skip(1).find_map(|line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.get(1) != Some(&local.as_str()) || fields.get(2) != Some(&remote.as_str()) { return None; }
        fields.get(7).and_then(|u| u.parse().ok())
    })
}

/// Spawn a background thread that:
///   1. Takes one incoming GDB TCP connection on `listener`
///      ([`bind_gdb_port`]).
///   2. Runs the full GDB RSP session via `GdbStub::run_blocking`.
///
/// The vCPU must already be paused (waiting on `GdbState::resume_cond`) when
/// this is called, so the first GDB `c` command starts a clean execution.
pub fn launch_gdb_stub(shared: Arc<super::SharedState>, listener: GdbListener) {
    std::thread::spawn(move || {
        let gdb_state = match shared.gdb_state.as_ref() {
            Some(g) => g.clone(),
            None    => { warn!("GDB: gdb_state not set in SharedState"); return; }
        };

        // SAFETY: getuid has no preconditions.
        let uid = unsafe { libc::getuid() };
        match listener {
            GdbListener::Tcp(listener) => {
                let (stream, peer) = loop {
                    match listener.accept() {
                        Ok((stream, peer)) if peer_uid(&stream) == Some(uid) => break (stream, peer),
                        Ok((_, peer)) => warn!("GDB: refused a client from {peer}: not of this user"),
                        Err(e) => { warn!("GDB: accept error: {}", e); return; }
                    }
                };
                info!("GDB: client connected from {}", peer);
                let _ = stream.set_nodelay(true);
                serve(gdb_state, shared, stream);
            }
            GdbListener::Unix(listener, path) => {
                let stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) if unix_peer_uid(&stream) == Some(uid) => break stream,
                        Ok(_) => warn!("GDB: refused a client on {}: not of this user", path.display()),
                        Err(e) => { warn!("GDB: accept error: {}", e); let _ = std::fs::remove_file(&path); return; }
                    }
                };
                // One client a session: the socket's file goes at once.
                let _ = std::fs::remove_file(&path);
                info!("GDB: client connected on {}", path.display());
                serve(gdb_state, shared, stream);
            }
        }
    });
}

/// Run the GDB session on `conn` to its end: as i386 for a 32-bit
/// program, as x86-64 for a WE one (known once the program stopped at its
/// entry point, ADR-0180 addendum).
fn serve<C>(gdb_state: Arc<GdbState>, shared: Arc<super::SharedState>, conn: C)
where C: ConnectionExt<Error = std::io::Error> + 'static {
    let initial = take_initial_stop(&gdb_state, Duration::from_secs(INITIAL_STOP_WAIT_SECS));
    if shared.we_program.load(Ordering::Relaxed) {
        run_session::<C, X86_64>(gdb_state, shared, conn, initial);
    } else {
        run_session::<C, I386>(gdb_state, shared, conn, initial);
    }
}

fn run_session<C, M>(gdb_state: Arc<GdbState>, shared: Arc<super::SharedState>, conn: C, initial: Option<GdbStopInfo>)
where C: ConnectionExt<Error = std::io::Error> + 'static, M: Mode {
    let mut target = WarpineTarget::<M>::new(gdb_state, shared);
    if let Some(info) = initial { target.update_cache(&info); }
    let gdb = GdbStub::new(conn);

    match gdb.run_blocking::<GdbBlockingEventLoop<C, M>>(&mut target) {
        Ok(DisconnectReason::Disconnect) => info!("GDB: client disconnected"),
        Ok(DisconnectReason::Kill)       => {
            info!("GDB: session killed");
            target.gdb_state.send_resume(GdbResumeCmd::Kill);
        }
        Ok(reason) => info!("GDB: session ended ({:?})", reason),
        Err(e)     => warn!("GDB: session error: {}", e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::constants::{WE_HIGH_BASE, WE_POOL_ALLOC_END, WE_POOL_BASE};

    /// A WE program's registers as GDB's x86-64 set: R8–R15 from the
    /// upper registers, all 64 bits; a written non-canonical RIP is not
    /// taken, and only the user flags of RFLAGS.
    #[test]
    fn x86_64_registers_map_both_ways() {
        let mut c = Cached::default();
        c.regs.rax = 0x1_0000_0001;
        c.regs.rsp = 0x7_fff0;
        c.regs.rip = 0x1_0010;
        c.regs.rflags = 0x202;
        c.upper = [8, 9, 10, 11, 12, 13, 14, 0x1_0000_000F];
        let mut regs = X86_64CoreRegs::default();
        X86_64::read(&c, &mut regs);
        assert_eq!((regs.regs[0], regs.regs[7], regs.regs[8], regs.regs[15]), (0x1_0000_0001, 0x7_fff0, 8, 0x1_0000_000F));
        assert_eq!(regs.rip, 0x1_0010);
        regs.regs[9] = 99;
        regs.rip = 0x8000_0000_0000_0000;
        regs.eflags = 0x202 | 0x1 | 0x3000; // CF, and IOPL the client may not set
        X86_64::write(&mut c, &regs);
        assert_eq!(c.upper[1], 99);
        assert_eq!(c.regs.rip, 0x1_0010, "a non-canonical RIP is not taken");
        assert_eq!(c.regs.rflags & 0x3001, 0x1, "CF taken, IOPL not");
        assert_eq!(X86_64::addr(0x1_0000_0000), None);
        assert_eq!(X86_64::addr(0x1_0000), Some(0x1_0000));
        // Data above 4 GB: the high-memory window's (ADR-0187), only with
        // the pool; never the pool's own addresses below 4 GB.
        assert_eq!(X86_64::data_addr(WE_HIGH_BASE + 0x10, true), Some(WE_POOL_BASE + 0x10));
        assert_eq!(X86_64::data_addr(WE_HIGH_BASE + 0x10, false), None);
        assert_eq!(X86_64::data_addr(WE_HIGH_BASE + u64::from(WE_POOL_ALLOC_END - WE_POOL_BASE), true), None, "past the window");
        assert_eq!(X86_64::data_addr(u64::from(WE_POOL_BASE), true), None, "the pool's own address");
        assert_eq!(X86_64::data_addr(0x1_0000, true), Some(0x1_0000));
        assert_eq!(I386::data_addr(0x1_0000, false), Some(0x1_0000));
    }

    #[test]
    fn library_list_names_each_companion_with_its_object_addresses() {
        let xml = library_list_xml(&[("/d/a.dbg".into(), vec![0x0200_0000, 0x0201_0000]),
                                     ("/d/b&<\"'>.dbg".into(), vec![0x0203_0000])]);
        assert_eq!(xml, "<library-list version=\"1.0\">\n\
                         <library name=\"/d/a.dbg\"><segment address=\"0x2000000\"/><segment address=\"0x2010000\"/></library>\n\
                         <library name=\"/d/b&amp;&lt;&quot;&apos;&gt;.dbg\"><segment address=\"0x2030000\"/></library>\n\
                         </library-list>\n");
        assert_eq!(library_list_xml(&[]), "<library-list version=\"1.0\">\n</library-list>\n");
    }

    #[test]
    fn copy_window_reads_from_an_offset_and_stops_at_the_end() {
        let mut buf = [0u8; 4];
        assert_eq!(copy_window(b"abcdef", 0, 4, &mut buf), 4);
        assert_eq!(&buf, b"abcd");
        assert_eq!(copy_window(b"abcdef", 4, 4, &mut buf), 2);
        assert_eq!(&buf[..2], b"ef");
        assert_eq!(copy_window(b"abcdef", 6, 4, &mut buf), 0);
        assert_eq!(copy_window(b"abcdef", 99, 4, &mut buf), 0);
        assert_eq!(copy_window(b"abcdef", 0, 2, &mut buf), 2);
    }

    #[test]
    fn target_description_names_no_os_abi() {
        assert!(TARGET_XML.contains("<osabi>none</osabi>"));
        assert!(TARGET_XML.contains("<architecture>i386:intel</architecture>"));
        assert!(TARGET_XML.contains("org.gnu.gdb.i386.sse"));
    }

    #[test]
    fn debug_companion_is_the_dbg_file_beside_the_module() {
        let dir = tempfile::tempdir().expect("tempdir");
        let dll = dir.path().join("x.dll");
        assert_eq!(debug_companion(&dll), None);
        std::fs::write(dir.path().join("x.dbg"), b"").expect("write");
        assert_eq!(debug_companion(&dll), Some(dir.path().join("x.dbg")));
    }

    #[test]
    fn module_changes_stop_the_vcpu_only_once_the_program_runs() {
        let g = GdbState::new();
        g.libraries_changed();
        assert!(!g.library_event.load(Ordering::Acquire) && !g.stop_requested.load(Ordering::Acquire),
                "the program's own imports are in the first list");
        g.started.store(true, Ordering::Release);
        g.libraries_changed();
        assert!(g.library_event.load(Ordering::Acquire) && g.stop_requested.load(Ordering::Acquire));
    }

    /// A stop request kicks every vCPU, so one spinning in guest code
    /// leaves KVM_RUN and sees the flag (ADR-0104 addendum).
    #[test]
    fn a_stop_request_kicks_every_vcpu() {
        use super::super::vm_backend::{VcpuBackend, mock::MockVcpu};
        let loader = super::super::Loader::new_mock();
        let (a, b) = (MockVcpu::new(), MockVcpu::new());
        {
            let mut table = loader.shared.threads.table.lock_or_recover();
            table.set_kicker(1, a.kicker());
            table.set_kicker(2, b.kicker());
        }
        let gdb = GdbState::new();
        request_stop(&gdb, &loader.shared);
        assert!(gdb.stop_requested.load(Ordering::Acquire));
        assert_eq!((a.kick.kicks.load(Ordering::SeqCst), b.kick.kicks.load(Ordering::SeqCst)), (1, 1));
    }

    /// A client is known by its socket's owner: this process's own
    /// connection is of this user (review finding 17).
    #[test]
    fn a_peer_is_known_by_its_user() {
        // (and on a Unix socket, `a_unix_socket_listens_for_this_user_alone`)
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server, _) = listener.accept().unwrap();
        // SAFETY: getuid has no preconditions.
        let uid = unsafe { libc::getuid() };
        assert_eq!(peer_uid(&server), Some(uid));
        assert_eq!(peer_uid(&client), Some(uid), "either end");
    }

    /// `--gdb`'s argument: a port, or `unix:` and a path.
    #[test]
    fn gdb_addresses_are_ports_or_unix_sockets() {
        assert_eq!(GdbAddress::parse("1234"), Some(GdbAddress::Port(1234)));
        assert_eq!(GdbAddress::parse("unix:/tmp/x.sock"), Some(GdbAddress::Unix(PathBuf::from("/tmp/x.sock"))));
        for bad in ["unix:", "99999", "", "x"] { assert_eq!(GdbAddress::parse(bad), None, "{bad}"); }
    }

    /// ADR-0102 addendum 2026-12-13: a TCP port only with the user's
    /// opt-in (a package's process could reach it); a Unix socket always.
    #[test]
    fn a_tcp_port_needs_the_users_opt_in() {
        let port = GdbAddress::Port(1234);
        let err = port.allowed(false).expect_err("refused without the opt-in");
        assert!(err.contains("unix:PATH") && err.contains(GDB_TCP_ENV), "{err}");
        assert_eq!(port.allowed(true), Ok(()));
        let unix = GdbAddress::Unix(PathBuf::from("/run/user/1/g.sock"));
        assert_eq!(unix.allowed(false), Ok(()));
        assert_eq!(unix.allowed(true), Ok(()));
    }

    /// A Unix socket's file is the user's alone (mode 0600), a file already
    /// there is not replaced, and its client is known by `SO_PEERCRED`
    /// (code review 2026-12-08: a package's process could reach the TCP
    /// port).
    #[test]
    fn a_unix_socket_listens_for_this_user_alone() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gdb.sock");
        let listener = bind_gdb_unix(&path).expect("binds");
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(bind_gdb_unix(&path).is_err(), "a file already there stays");
        let _client = UnixStream::connect(&path).unwrap();
        let (server, _) = listener.accept().unwrap();
        // SAFETY: getuid has no preconditions.
        assert_eq!(unix_peer_uid(&server), Some(unsafe { libc::getuid() }));
    }

    /// A socket file nobody listens on (a run that could not remove it in
    /// its sandbox, or ended before a client came) is replaced; a live
    /// socket and any other file are not.
    #[test]
    fn a_stale_unix_socket_is_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gdb.sock");
        drop(UnixListener::bind(&path).unwrap());
        assert!(path.exists(), "the file outlives its listener");
        let _listener = bind_gdb_unix(&path).expect("a stale socket is replaced");
        assert!(UnixStream::connect(&path).is_ok(), "the new one listens");
        assert!(bind_gdb_unix(&path).is_err(), "a live one stays");
        let file = dir.path().join("plain");
        std::fs::write(&file, b"x").unwrap();
        assert!(bind_gdb_unix(&file).is_err(), "a plain file stays");
        assert_eq!(std::fs::read(&file).unwrap(), b"x");
    }

    /// A client changes only EFLAGS's user bits: not IF, IOPL, NT, VM.
    #[test]
    fn a_client_writes_only_the_user_flags() {
        const IF: u64 = 0x200;
        const IOPL3: u32 = 0x3000;
        const VM: u32 = 0x2_0000;
        let current = IF | 0x2;
        assert_eq!(merge_eflags(current, IOPL3 | VM | 0x1 | 0x40), IF | 0x2 | 0x1 | 0x40);
        assert_eq!(merge_eflags(current, 0), IF | 0x2, "IF cannot be cleared");
        assert_eq!(merge_eflags(current | 0x1, 0), current, "a user flag can");
    }

    /// The client is not shown Warpine's protected memory (the GDT, the
    /// thunks, the page tables): a read stops where it starts.
    #[test]
    fn protected_memory_is_not_read_for_the_client() {
        let loader = super::super::Loader::new_mock();
        let mem = &loader.shared.guest_mem;
        let mut buf = [0u8; 16];
        let start = super::super::constants::SYSTEM_AREA_BASE;
        assert!(super::super::guest_mem::protected(start, 1));
        assert_eq!(read_guest(mem, start, &mut buf), 0);
        assert_eq!(read_guest(mem, 0x1_0000, &mut buf), 16, "the program's memory");
    }

    /// Two vCPUs stopping at once are reported one after the other, each
    /// resumed by its own command; neither waits for ever (review finding
    /// 32c). A kill ends every vCPU stopped or stopping.
    #[test]
    fn simultaneous_stops_are_reported_in_turn() {
        let stop_info = || GdbStopInfo { reason: GdbVcpuStopReason::SwBreakpoint, regs: GuestRegs::default(), sregs: GuestSregs::default(), upper: [0; 8] };
        let take_stop = |g: &GdbState| {
            let guard = g.stopped.lock().unwrap();
            let (mut stopped, timeout) = g.stop_cond.wait_timeout_while(guard, Duration::from_secs(10), |s| s.is_none()).unwrap();
            assert!(!timeout.timed_out(), "a stop is reported");
            stopped.take();
        };
        let g = Arc::new(GdbState::new());
        let stopper = |g: &Arc<GdbState>, expect_kill: bool| {
            let g = g.clone();
            std::thread::spawn(move || {
                g.notify_stopped(stop_info());
                matches!(g.wait_for_resume(), GdbResumeCmd::Kill) == expect_kill
            })
        };
        let (a, b) = (stopper(&g, false), stopper(&g, false));
        for _ in 0..2 {
            take_stop(&g);
            g.send_resume(GdbResumeCmd::Continue);
        }
        assert!(a.join().unwrap() && b.join().unwrap());
        // A kill: the stopped vCPU and the one waiting its turn both end.
        let (c, d) = (stopper(&g, true), stopper(&g, true));
        take_stop(&g);
        g.send_resume(GdbResumeCmd::Kill);
        assert!(c.join().unwrap() && d.join().unwrap());
    }

    #[test]
    fn library_stop_asks_the_client_to_reread_the_list() {
        let info = GdbStopInfo { reason: GdbVcpuStopReason::Library, regs: GuestRegs::default(), sregs: GuestSregs::default(), upper: [0; 8] };
        assert!(matches!(info.to_stop_reason::<u32>(), SingleThreadStopReason::Library(())));
    }
}
