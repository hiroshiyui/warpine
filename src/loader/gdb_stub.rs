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

use std::collections::HashMap;
use std::net::{TcpListener, TcpStream};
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
use gdbstub_arch::x86::X86_SSE;
use gdbstub_arch::x86::reg::{X86CoreRegs, X86SegmentRegs};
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
}

impl GdbStopInfo {
    /// Map the stop reason to the gdbstub `SingleThreadStopReason` wire type.
    fn to_stop_reason(&self) -> SingleThreadStopReason<u32> {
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
            resume_cond:    Condvar::new(),
            sw_breakpoints: Mutex::new(HashMap::new()),
            hw_breakpoints: Mutex::new([None; 4]),
            library_event:  AtomicBool::new(false),
            started:        AtomicBool::new(false),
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

    /// Called by the vCPU thread when it pauses.  Stores the stop info and
    /// wakes any thread waiting on `stop_cond`.
    pub fn notify_stopped(&self, info: GdbStopInfo) {
        *self.stopped.lock().unwrap() = Some(info);
        self.stop_cond.notify_all();
    }

    /// Called by the vCPU thread — blocks until the GDB thread sends a resume
    /// command, then returns it.
    pub fn wait_for_resume(&self) -> GdbResumeCmd {
        let mut cmd = self.resume_cmd.lock().unwrap();
        loop {
            if let Some(c) = cmd.take() {
                return c;
            }
            cmd = self.resume_cond.wait(cmd).unwrap();
        }
    }

    /// Called by the GDB thread — posts a resume command and wakes the vCPU.
    pub fn send_resume(&self, cmd: GdbResumeCmd) {
        *self.resume_cmd.lock().unwrap() = Some(cmd);
        self.resume_cond.notify_all();
    }
}

// ── GDB Target ────────────────────────────────────────────────────────────────

/// Implements `gdbstub::target::Target` for the Warpine KVM guest.
///
/// Owned exclusively by the GDB stub thread.  Guest memory is accessed only
/// while the vCPU is paused (gdbstub guarantees this through the
/// Idle/Running state machine).
pub struct WarpineTarget {
    gdb_state: Arc<GdbState>,
    /// Reference to the whole shared state for guest memory access.
    shared:    Arc<super::SharedState>,
    /// Last register snapshot received from the vCPU.
    cached_regs:  GuestRegs,
    cached_sregs: GuestSregs,
}

impl WarpineTarget {
    pub fn new(gdb_state: Arc<GdbState>, shared: Arc<super::SharedState>) -> Self {
        WarpineTarget {
            gdb_state,
            shared,
            cached_regs:  GuestRegs::default(),
            cached_sregs: GuestSregs::default(),
        }
    }

    fn update_cache(&mut self, info: &GdbStopInfo) {
        self.cached_regs  = info.regs.clone();
        self.cached_sregs = info.sregs.clone();
    }

    /// The vCPU's stop at the entry point, which it reports before the
    /// client attaches: its registers are what the client reads first, and
    /// taking it keeps the first `continue` from returning it as a new stop.
    fn take_initial_stop(&mut self, wait: Duration) {
        let guard = self.gdb_state.stopped.lock().unwrap();
        let (mut stopped, _) = self.gdb_state.stop_cond
            .wait_timeout_while(guard, wait, |s| s.is_none())
            .unwrap();
        if let Some(info) = stopped.take() {
            drop(stopped);
            self.update_cache(&info);
        }
    }
}

/// How long the stub waits for the vCPU to stop at the entry point after
/// a client attaches.
const INITIAL_STOP_WAIT_SECS: u64 = 5;

// ── Target trait ─────────────────────────────────────────────────────────────

impl Target for WarpineTarget {
    type Arch  = X86_SSE;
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

impl TargetDescriptionXmlOverride for WarpineTarget {
    fn target_description_xml(&self, annex: &[u8], offset: u64, length: usize, buf: &mut [u8]) -> TargetResult<usize, Self> {
        if annex != b"target.xml" { return Err(TargetError::NonFatal); }
        Ok(copy_window(TARGET_XML.as_bytes(), offset, length, buf))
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

impl Libraries for WarpineTarget {
    fn get_libraries(&self, offset: u64, length: usize, buf: &mut [u8]) -> TargetResult<usize, Self> {
        let modules: Vec<(PathBuf, Vec<u32>)> = self.shared.dll_mgr.lock_or_recover().loaded_files()
            .into_iter()
            .filter_map(|(file, bases)| debug_companion(&file).map(|c| (c, bases)))
            .collect();
        Ok(copy_window(library_list_xml(&modules).as_bytes(), offset, length, buf))
    }
}

// ── SingleThreadBase ──────────────────────────────────────────────────────────

impl SingleThreadBase for WarpineTarget {
    /// Populate `regs` from the cached register snapshot.
    fn read_registers(&mut self, regs: &mut X86CoreRegs) -> TargetResult<(), Self> {
        let r = &self.cached_regs;
        let s = &self.cached_sregs;
        regs.eax    = r.rax as u32;
        regs.ecx    = r.rcx as u32;
        regs.edx    = r.rdx as u32;
        regs.ebx    = r.rbx as u32;
        regs.esp    = r.rsp as u32;
        regs.ebp    = r.rbp as u32;
        regs.esi    = r.rsi as u32;
        regs.edi    = r.rdi as u32;
        regs.eip    = r.rip as u32;
        regs.eflags = r.rflags as u32;
        regs.segments = X86SegmentRegs {
            cs: s.cs.selector as u32,
            ss: s.ss.selector as u32,
            ds: s.ds.selector as u32,
            es: s.es.selector as u32,
            fs: s.fs.selector as u32,
            gs: s.gs.selector as u32,
        };
        Ok(())
    }

    /// Update the cached register state, which the vCPU takes before it
    /// resumes (`GdbState::pending_regs`).
    fn write_registers(&mut self, regs: &X86CoreRegs) -> TargetResult<(), Self> {
        self.cached_regs.rax    = regs.eax as u64;
        self.cached_regs.rcx    = regs.ecx as u64;
        self.cached_regs.rdx    = regs.edx as u64;
        self.cached_regs.rbx    = regs.ebx as u64;
        self.cached_regs.rsp    = regs.esp as u64;
        self.cached_regs.rbp    = regs.ebp as u64;
        self.cached_regs.rsi    = regs.esi as u64;
        self.cached_regs.rdi    = regs.edi as u64;
        self.cached_regs.rip    = regs.eip as u64;
        self.cached_regs.rflags = regs.eflags as u64;
        *self.gdb_state.pending_regs.lock().unwrap() = Some(self.cached_regs.clone());
        Ok(())
    }

    /// Read guest physical memory.  Returns the number of bytes read (may be
    /// less than `data.len()` if the range extends past the end of guest RAM).
    fn read_addrs(&mut self, start_addr: u32, data: &mut [u8]) -> TargetResult<usize, Self> {
        let mut n = 0usize;
        for (i, byte) in data.iter_mut().enumerate() {
            match self.shared.guest_mem.read::<u8>(start_addr.wrapping_add(i as u32)) {
                Some(b) => { *byte = b; n += 1; }
                None    => break,
            }
        }
        Ok(n)
    }

    /// Write to guest physical memory.
    fn write_addrs(&mut self, start_addr: u32, data: &[u8]) -> TargetResult<(), Self> {
        for (i, &byte) in data.iter().enumerate() {
            if self.shared.guest_mem.write::<u8>(
                start_addr.wrapping_add(i as u32), byte,
            ).is_none() {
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

impl SingleThreadResume for WarpineTarget {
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

impl SingleThreadSingleStep for WarpineTarget {
    /// Signal the vCPU to execute exactly one instruction (gdbstub calls this
    /// for 'si').
    fn step(&mut self, _signal: Option<Signal>) -> Result<(), Self::Error> {
        self.gdb_state.send_resume(GdbResumeCmd::Step);
        Ok(())
    }
}

// ── Breakpoints ───────────────────────────────────────────────────────────────

impl Breakpoints for WarpineTarget {
    fn support_sw_breakpoint(&mut self) -> Option<SwBreakpointOps<'_, Self>> {
        Some(self)
    }
}

impl SwBreakpoint for WarpineTarget {
    fn add_sw_breakpoint(&mut self, addr: u32, _kind: usize) -> TargetResult<bool, Self> {
        let mut bps = self.gdb_state.sw_breakpoints.lock().unwrap();
        if bps.contains_key(&addr) {
            return Ok(true); // already installed
        }
        let orig = match self.shared.guest_mem.read::<u8>(addr) {
            Some(b) => b,
            None    => return Ok(false),
        };
        if self.shared.guest_mem.write::<u8>(addr, 0xCC).is_none() {
            return Ok(false);
        }
        bps.insert(addr, orig);
        Ok(true)
    }

    fn remove_sw_breakpoint(&mut self, addr: u32, _kind: usize) -> TargetResult<bool, Self> {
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
pub struct GdbBlockingEventLoop;

impl BlockingEventLoop for GdbBlockingEventLoop {
    type Target     = WarpineTarget;
    type Connection = TcpStream;
    type StopReason = SingleThreadStopReason<u32>;

    fn wait_for_stop_reason(
        target: &mut WarpineTarget,
        conn:   &mut TcpStream,
    ) -> Result<
        Event<SingleThreadStopReason<u32>>,
        WaitForStopReasonError<
            <WarpineTarget as Target>::Error,
            <TcpStream as gdbstub::conn::Connection>::Error,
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
        target: &mut WarpineTarget,
    ) -> Result<Option<SingleThreadStopReason<u32>>, <WarpineTarget as Target>::Error> {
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

/// The debugger's socket, listening on `127.0.0.1:<port>`: bound before a
/// package's network filter, which refuses new sockets or `listen` (ADR-0165
/// addendum), so the filter holds while debugging too.
pub fn bind_gdb_port(port: u16) -> std::io::Result<TcpListener> {
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    info!("GDB: listening on 127.0.0.1:{port} — waiting for client");
    Ok(listener)
}

/// Spawn a background thread that:
///   1. Takes one incoming GDB TCP connection on `listener`
///      ([`bind_gdb_port`]).
///   2. Runs the full GDB RSP session via `GdbStub::run_blocking`.
///
/// The vCPU must already be paused (waiting on `GdbState::resume_cond`) when
/// this is called, so the first GDB `c` command starts a clean execution.
pub fn launch_gdb_stub(shared: Arc<super::SharedState>, listener: TcpListener) {
    std::thread::spawn(move || {
        let gdb_state = match shared.gdb_state.as_ref() {
            Some(g) => g.clone(),
            None    => { warn!("GDB: gdb_state not set in SharedState"); return; }
        };

        let (stream, peer) = match listener.accept() {
            Ok(p)  => p,
            Err(e) => { warn!("GDB: accept error: {}", e); return; }
        };
        info!("GDB: client connected from {}", peer);
        let _ = stream.set_nodelay(true);

        let mut target = WarpineTarget::new(gdb_state, shared);
        target.take_initial_stop(Duration::from_secs(INITIAL_STOP_WAIT_SECS));
        let gdb = GdbStub::new(stream);

        match gdb.run_blocking::<GdbBlockingEventLoop>(&mut target) {
            Ok(DisconnectReason::Disconnect) => info!("GDB: client disconnected"),
            Ok(DisconnectReason::Kill)       => {
                info!("GDB: session killed");
                target.gdb_state.send_resume(GdbResumeCmd::Kill);
            }
            Ok(reason) => info!("GDB: session ended ({:?})", reason),
            Err(e)     => warn!("GDB: session error: {}", e),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn library_stop_asks_the_client_to_reread_the_list() {
        let info = GdbStopInfo { reason: GdbVcpuStopReason::Library, regs: GuestRegs::default(), sregs: GuestSregs::default() };
        assert!(matches!(info.to_stop_reason(), SingleThreadStopReason::Library(())));
    }
}
