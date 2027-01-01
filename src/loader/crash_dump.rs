// SPDX-License-Identifier: GPL-3.0-or-later
//
// Guest crash-dump facility.
//
// Collects a snapshot of guest CPU state at crash time (exception, triple
// fault, unhandled VMEXIT, KVM error) and writes a human-readable report to
// both stderr and a `warpine-crash-<pid>.txt` file in `$XDG_STATE_HOME/warpine`
// (`crash_dir`, ADR-0111).

use super::{GuestRegs, GuestSregs, Loader, ApiCallRecord};
use super::mutex_ext::MutexExt;
use super::vm_backend::VcpuBackend;
use super::guest_ptr::GuestPtr;
use super::constants::{ERROR_INVALID_PARAMETER, NO_ERROR};
use std::fmt::Write as FmtWrite;
use std::io::Write as IoWrite;

// ── Context enum ─────────────────────────────────────────────────────────────

/// Describes the event that triggered the crash dump.
#[derive(Debug)]
pub enum CrashContext {
    /// Guest CPU exception delivered via an IDT handler stub.
    GuestException {
        vector:       u32,
        error_code:   u32,
        fault_eip:    u32,
        fault_cs:     u32,
        fault_eflags: u32,
    },
    /// Guest triple-fault / KVM shutdown condition.
    TripleFault,
    /// An unhandled VMEXIT reason that the loop cannot continue past.
    UnhandledVmexit { description: String },
    /// `vcpu.run()` returned an error from the hypervisor.
    KvmRunError { description: String },
    /// A software breakpoint at an address Warpine did not install.
    UnexpectedBreakpoint,
    /// The program asked for its own dump (`DosDumpProcess` with
    /// `DDP_PERFORMPROCDUMP`); the process goes on.
    Requested,
    /// An exception every handler of the program's chain passed on
    /// (`XCPT_CONTINUE_SEARCH` to its end; ADR-0151 addendum): its
    /// `XCPT_*` number and the address it was raised at. The report's
    /// registers are those of its context record.
    PassedOn { exception: u32, address: u32 },
    /// It called an import that leads nowhere (ADR-0245, `missing.rs`).
    MissingCall { call: String, why: super::missing::Lack },
}

// ── Report struct ─────────────────────────────────────────────────────────────

/// Snapshot of guest CPU state collected at crash time.
pub struct CrashReport {
    pub vcpu_id:     u32,
    pub context:     CrashContext,
    pub regs:        GuestRegs,
    /// R8 to R15, which only a WE program has.
    pub upper:       [u64; 8],
    /// A WE program: its registers and stack at their 64-bit width.
    pub wide:        bool,
    pub sregs:       GuestSregs,
    /// Top 32 dwords from the effective guest stack (ESP / SS.base+SP);
    /// `None` where the guest could not read them either (shown `????????`).
    pub stack_words: Vec<Option<u32>>,
    /// Up to 32 bytes at the fault/current instruction pointer (flat
    /// address); `None` where the guest could not read them (shown `??`).
    pub code_bytes:  Vec<Option<u8>>,
    /// Flat guest address `code_bytes` were read from.
    pub code_addr:   u64,
    pub exe_name:    String,
    pub timestamp:   std::time::SystemTime,
    /// Snapshot of the API call ring buffer at crash time (oldest first).
    pub api_history: Vec<ApiCallRecord>,
    /// Paging: off, intact, damaged by the guest, or a CR3 the guest loaded.
    pub paging: super::paging::PagingStatus,
}

/// The code bytes a report shows at the instruction pointer.
const CRASH_CODE_BYTES: u32 = 32;
/// The stack dwords a report shows from ESP.
const CRASH_STACK_WORDS: u32 = 32;

// ── Loader methods ────────────────────────────────────────────────────────────

impl Loader {
    /// Collect a [`CrashReport`] snapshot from the current vCPU state.
    pub(crate) fn collect_crash_report(
        &self,
        vcpu: &dyn VcpuBackend,
        vcpu_id: u32,
        context: CrashContext,
    ) -> CrashReport {
        let regs  = vcpu.get_regs().unwrap_or_default();
        let sregs = vcpu.get_sregs().unwrap_or_default();
        let wide = self.is_we();

        // Effective ESP: for a 16-bit SS (D/B=0) the CPU addresses SS.base+SP.
        let stack_at = if wide {
            regs.rsp
        } else if sregs.ss.db == 0 {
            u64::from(sregs.ss.base as u32 + regs.rsp as u16 as u32)
        } else {
            u64::from(regs.rsp as u32)
        };

        // Choose the flat address to disassemble:
        // - GuestException: use fault_eip (adjusted for 16-bit CS if needed)
        // - everything else: use current RIP
        let code_addr = match &context {
            CrashContext::GuestException { fault_eip, .. } => {
                u64::from(if sregs.cs.db == 0 && !wide { sregs.cs.base as u32 + *fault_eip } else { *fault_eip })
            }
            CrashContext::PassedOn { address, .. } => u64::from(*address),
            // The caller's code: the thunk says nothing.
            CrashContext::MissingCall { .. } | CrashContext::Requested => {
                let caller = if wide { self.read_at::<u64>(GuestPtr::wide(stack_at)) } else { self.guest_read::<u32>(stack_at as u32).map(u64::from) };
                caller.unwrap_or(regs.rip)
            }
            _ => regs.rip,
        };

        let exe_name    = self.shared.exe_name.lock_or_recover().clone();
        let api_history = self.shared.api_ring.lock_or_recover().snapshot();
        let paging      = self.paging_status(&sregs);

        CrashReport {
            vcpu_id,
            context,
            regs,
            upper: vcpu.get_upper_regs().unwrap_or_default(),
            wide,
            sregs,
            stack_words: self.crash_stack_words(stack_at),
            code_bytes: self.crash_code_bytes(code_addr),
            code_addr,
            exe_name,
            timestamp: std::time::SystemTime::now(),
            api_history,
            paging,
        }
    }

    /// [`Self::collect_crash_report`] of a WE program's exception, with the
    /// frame the CPU left of it: the report shows the program's RIP, RSP and
    /// RFLAGS and its stack. The vCPU's own are Warpine's exception stub's.
    pub(crate) fn collect_we_crash_report(
        &self, vcpu: &dyn VcpuBackend, vcpu_id: u32, frame: Option<[u64; super::we_thread::FRAME_WORDS]>,
    ) -> CrashReport {
        let context = frame.map(super::we_thread::exception_context).unwrap_or(CrashContext::UnhandledVmexit {
            description: "a WE program's exception whose frame cannot be read".into(),
        });
        let mut report = self.collect_crash_report(vcpu, vcpu_id, context);
        let Some([_vector, _error, rip, _cs, rflags, rsp, _ss]) = frame else { return report };
        (report.regs.rip, report.regs.rsp, report.regs.rflags) = (rip, rsp, rflags);
        report.stack_words = self.crash_stack_words(rsp);
        (report.code_addr, report.code_bytes) = (rip, self.crash_code_bytes(rip));
        report
    }

    /// The code bytes a report shows at `addr`. The address is the guest's
    /// (its EIP, or one its exception record names), so it is read as the
    /// guest would read it: `None` in Warpine's protected memory. Code
    /// review 2026-12-04: `system_read` here printed descriptor and page
    /// tables to stderr and the report file for a guest jumping there.
    pub(crate) fn crash_code_bytes(&self, addr: u64) -> Vec<Option<u8>> {
        (0..CRASH_CODE_BYTES).map(|i| self.crash_read(addr, i)).collect()
    }

    /// The stack words a report shows from `at`, a guest-chosen address
    /// read as the guest would (see [`Self::crash_code_bytes`]).
    pub(crate) fn crash_stack_words(&self, at: u64) -> Vec<Option<u32>> {
        (0..CRASH_STACK_WORDS).map(|i| self.crash_read(at, i * 4)).collect()
    }

    /// The value `offset` bytes past `at`, at the program's width: a 32-bit
    /// program's addresses go round at 4 GB.
    fn crash_read<T: super::guest_ptr::GuestValue>(&self, at: u64, offset: u32) -> Option<T> {
        if self.is_we() {
            self.read_at(GuestPtr::wide(at.checked_add(u64::from(offset))?))
        } else {
            self.guest_read((at as u32).wrapping_add(offset))
        }
    }

    /// Format `report`, print it to stderr, and write it to
    /// `warpine-crash-<pid>.txt` in [`crash_dir`].
    ///
    /// Returns the path written (or a diagnostic string on I/O error).
    pub(crate) fn dump_crash_report(&self, report: &CrashReport) -> String {
        // An engine's memory may hold what was typed (ADR-0215).
        let text = if crate::input::engine::packaged() { format_brief_report(report) } else { format_crash_report(report) };
        eprint!("{}", text);

        let pid  = std::process::id();
        let dir = crash_dir();
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(format!("warpine-crash-{}.txt", pid)).display().to_string();
        match std::fs::File::create(&path) {
            Ok(mut f) => {
                let _ = f.write_all(text.as_bytes());
                eprintln!("[crash dump written to {}]", path);
                path
            }
            Err(e) => {
                eprintln!("[crash dump: failed to write {}: {}]", path, e);
                format!("<failed: {}>", e)
            }
        }
    }
}

/// `DosDumpProcess` flags (Control Program Reference addendum).
pub const DDP_DISABLEPROCDUMP: u32 = 0;
pub const DDP_ENABLEPROCDUMP: u32 = 1;
pub const DDP_PERFORMPROCDUMP: u32 = 2;

impl Loader {
    /// DosDumpProcess (DOSCALLS 113; the Toolkit's addendum): turn this
    /// process's dumps on (`DDP_ENABLEPROCDUMP`; the drive is not used:
    /// dumps go to [`crash_dir`]) or off, or take one now
    /// (`DDP_PERFORMPROCDUMP`) — a crash report of the calling thread,
    /// written as a crash is, and the process goes on. As OS/2 without
    /// `PROCDUMP ON`, a dump while they are off is `ERROR_INVALID_PARAMETER`,
    /// as is another process (Warpine's own: it dumps only its own process,
    /// unverified) or another flag.
    pub fn dos_dump_process(&self, vcpu: &dyn VcpuBackend, vcpu_id: u32, flag: u32, pid: u32) -> u32 {
        use std::sync::atomic::Ordering;
        match flag {
            DDP_DISABLEPROCDUMP | DDP_ENABLEPROCDUMP => {
                self.shared.proc_dump_enabled.store(flag == DDP_ENABLEPROCDUMP, Ordering::Relaxed);
                NO_ERROR
            }
            DDP_PERFORMPROCDUMP if (pid == 0 || pid == self.shared.process_id())
                && self.shared.proc_dump_enabled.load(Ordering::Relaxed) => {
                let report = self.collect_crash_report(vcpu, vcpu_id, CrashContext::Requested);
                self.dump_crash_report(&report);
                NO_ERROR
            }
            _ => ERROR_INVALID_PARAMETER,
        }
    }
}

/// Where crash dumps go (ADR-0111): `$XDG_STATE_HOME/warpine`, else
/// `~/.local/state/warpine`, else the current directory. Not the current
/// directory first: the sandbox (`src/sandbox.rs`) may write only here.
pub fn crash_dir() -> std::path::PathBuf {
    crash_dir_from(std::env::var_os("XDG_STATE_HOME"), std::env::var_os("HOME"))
}

fn crash_dir_from(state: Option<std::ffi::OsString>, home: Option<std::ffi::OsString>) -> std::path::PathBuf {
    use std::path::PathBuf;
    match (state.filter(|s| !s.is_empty()), home.filter(|h| !h.is_empty())) {
        (Some(state), _) => PathBuf::from(state).join("warpine"),
        (None, Some(home)) => PathBuf::from(home).join(".local/state/warpine"),
        (None, None) => PathBuf::from("."),
    }
}

// ── Formatting ────────────────────────────────────────────────────────────────

/// The report of an input method engine's package: what happened, and
/// nothing the program chose or worked on, not even an address, as each may
/// hold what was typed.
fn format_brief_report(r: &CrashReport) -> String {
    let what = match &r.context {
        CrashContext::GuestException { vector, .. } => format!("CPU Exception #{vector} — {}", exception_name(*vector)),
        CrashContext::TripleFault => "Triple Fault".into(),
        CrashContext::UnhandledVmexit { .. } => "Unhandled VMEXIT".into(),
        CrashContext::KvmRunError { .. } => "KVM run error".into(),
        CrashContext::UnexpectedBreakpoint => "Unexpected breakpoint".into(),
        CrashContext::Requested => "Process dump the program asked for".into(),
        CrashContext::PassedOn { exception, .. } => format!("Exception {}, passed on by every handler", xcpt_name(*exception)),
        CrashContext::MissingCall { .. } => "A call that is missing".into(),
    };
    format!("Warpine Guest Crash Dump  {}\nProcess : {}\nContext : {what}\n\
             (an input method engine: the rest is left out, as it may hold what was typed; run the program itself with --try-engine for all)\n",
            format_timestamp(r.timestamp), r.exe_name)
}

fn format_crash_report(r: &CrashReport) -> String {
    let mut out = String::new();
    let regs  = &r.regs;
    let sregs = &r.sregs;

    // Effective ESP (same logic as collection)
    let stack_at: u64 = if r.wide {
        regs.rsp
    } else if sregs.ss.db == 0 {
        u64::from(sregs.ss.base as u32 + regs.rsp as u16 as u32)
    } else {
        u64::from(regs.rsp as u32)
    };

    let ts = format_timestamp(r.timestamp);
    let _ = writeln!(out, "╔══════════════════════════════════════════════════════════════╗");
    let _ = writeln!(out, "║         Warpine Guest Crash Dump  {}         ║", ts);
    let _ = writeln!(out, "╚══════════════════════════════════════════════════════════════╝");
    let _ = writeln!(out, "Process : {}", r.exe_name);
    let _ = writeln!(out, "Host PID: {}   VCPU: {}", std::process::id(), r.vcpu_id);
    let _ = writeln!(out);

    // ── Context ───────────────────────────────────────────────────────────────
    match &r.context {
        CrashContext::GuestException { vector, error_code, fault_eip, fault_cs, fault_eflags } => {
            let _ = writeln!(out, "Context : CPU Exception #{} — {}", vector, exception_name(*vector));
            let _ = writeln!(out,
                "Fault   : EIP=0x{:08X}  CS=0x{:04X}  EFLAGS=0x{:08X}  ErrCode=0x{:08X}",
                fault_eip, fault_cs, fault_eflags, error_code);
        }
        CrashContext::TripleFault => {
            let _ = writeln!(out, "Context : Triple Fault (guest shutdown / KVM_EXIT_SHUTDOWN)");
        }
        CrashContext::UnhandledVmexit { description } => {
            let _ = writeln!(out, "Context : Unhandled VMEXIT — {}", description);
        }
        CrashContext::KvmRunError { description } => {
            let _ = writeln!(out, "Context : KVM run error — {}", description);
        }
        CrashContext::UnexpectedBreakpoint => {
            let _ = writeln!(out, "Context : Unexpected breakpoint at EIP=0x{:08X}", regs.rip);
        }
        CrashContext::Requested => {
            let _ = writeln!(out, "Context : Process dump the program asked for (DosDumpProcess); it goes on");
        }
        CrashContext::PassedOn { exception, address } => {
            let _ = writeln!(out, "Context : Exception 0x{:08X} — {}, passed on by every handler",
                             exception, xcpt_name(*exception));
            let _ = writeln!(out, "Fault   : address 0x{:08X} (registers from its context record)", address);
        }
        CrashContext::MissingCall { call, why } => {
            let _ = writeln!(out, "Context : It called {call}, {}", why.words());
        }
    }
    let _ = writeln!(out);

    // ── General-purpose registers ─────────────────────────────────────────────
    let _ = writeln!(out, "── Registers ───────────────────────────────────────────────────");
    if r.wide {
        let _ = writeln!(out, "  RIP=0x{:016X}  RFLAGS=0x{:08X}", regs.rip, regs.rflags);
        for row in [[("RAX", regs.rax), ("RBX", regs.rbx)], [("RCX", regs.rcx), ("RDX", regs.rdx)],
                    [("RSI", regs.rsi), ("RDI", regs.rdi)], [("RBP", regs.rbp), ("RSP", regs.rsp)]] {
            let _ = writeln!(out, "  {}=0x{:016X}  {}=0x{:016X}", row[0].0, row[0].1, row[1].0, row[1].1);
        }
        for (i, pair) in r.upper.chunks(2).enumerate() {
            let n = 8 + 2 * i;
            let _ = writeln!(out, "  {:<3}=0x{:016X}  {:<3}=0x{:016X}", format!("R{n}"), pair[0], format!("R{}", n + 1), pair[1]);
        }
    } else {
        let _ = writeln!(out, "  EIP=0x{:08X}  EFLAGS=0x{:08X}", regs.rip, regs.rflags);
        let _ = writeln!(out, "  EAX=0x{:08X}  EBX=0x{:08X}  ECX=0x{:08X}  EDX=0x{:08X}",
            regs.rax as u32, regs.rbx as u32, regs.rcx as u32, regs.rdx as u32);
        let _ = writeln!(out, "  ESI=0x{:08X}  EDI=0x{:08X}  EBP=0x{:08X}  ESP=0x{:08X}",
            regs.rsi as u32, regs.rdi as u32, regs.rbp as u32, regs.rsp as u32);
    }
    let _ = writeln!(out);

    // ── Segment registers ─────────────────────────────────────────────────────
    let _ = writeln!(out, "── Segments ────────────────────────────────────────────────────");
    for (name, seg) in [
        ("CS", &sregs.cs), ("DS", &sregs.ds), ("SS", &sregs.ss),
        ("ES", &sregs.es), ("FS", &sregs.fs), ("GS", &sregs.gs),
    ] {
        let _ = writeln!(out,
            "  {} sel=0x{:04X} base=0x{:08X} limit=0x{:08X} db={} type=0x{:02X} dpl={}",
            name, seg.selector, seg.base, seg.limit, seg.db, seg.type_, seg.dpl);
    }
    let _ = writeln!(out, "  CR0=0x{:08X}  CR2=0x{:08X}  CR3=0x{:08X}  CR4=0x{:08X}",
        sregs.cr0 as u32, sregs.cr2 as u32, sregs.cr3 as u32, sregs.cr4 as u32);
    let _ = writeln!(out, "  Paging: {}", r.paging);
    let _ = writeln!(out);

    // ── Code bytes at EIP ─────────────────────────────────────────────────────
    let _ = writeln!(out, "── Code at EIP (flat 0x{:08X}) ─────────────────────────────────",
        r.code_addr);
    hex_dump(&mut out, r.code_addr, &r.code_bytes);
    let _ = writeln!(out);

    // ── Stack ─────────────────────────────────────────────────────────────────
    let _ = writeln!(out, "── Stack (32 dwords from ESP flat 0x{:08X}) ─────────────────────",
        stack_at);
    for (row, chunk) in r.stack_words.chunks(4).enumerate() {
        let addr = stack_at.wrapping_add(row as u64 * 16);
        let _ = write!(out, "  0x{:08X}: ", addr);
        for w in chunk {
            match w {
                Some(w) => { let _ = write!(out, "{:08X} ", w); }
                None => out.push_str("???????? "),
            }
        }
        let _ = writeln!(out);
    }
    let _ = writeln!(out);

    // ── API call history ──────────────────────────────────────────────────────
    if r.api_history.is_empty() {
        let _ = writeln!(out, "── API Call History ─────────────────────────────────────────────");
        let _ = writeln!(out, "  (no calls recorded)");
    } else {
        let _ = writeln!(out, "── API Call History (last {} calls, oldest first) ───────────────",
            r.api_history.len());
        for rec in &r.api_history {
            let _ = writeln!(out, "  [{:>6}] {}.{} → 0x{:08X}",
                rec.seq, rec.module, rec.call_str, rec.ret_val);
        }
    }
    let _ = writeln!(out);

    out
}

/// A hex dump of `bytes` from `base_addr`; an unreadable byte (`None`)
/// shows as `??` and `.`.
fn hex_dump(out: &mut String, base_addr: u64, bytes: &[Option<u8>]) {
    for (row, chunk) in bytes.chunks(16).enumerate() {
        let addr = base_addr.wrapping_add(row as u64 * 16);
        let _ = write!(out, "  0x{:08X}: ", addr);
        for b in chunk {
            match b {
                Some(b) => { let _ = write!(out, "{:02X} ", b); }
                None => out.push_str("?? "),
            }
        }
        for _ in chunk.len()..16 {
            let _ = write!(out, "   ");
        }
        let _ = write!(out, " |");
        for &b in chunk {
            let c = match b { Some(b) if b.is_ascii_graphic() || b == b' ' => b as char, _ => '.' };
            let _ = write!(out, "{}", c);
        }
        let _ = writeln!(out, "|");
    }
}

pub(super) fn exception_name(vector: u32) -> &'static str {
    match vector {
        0  => "Divide Error (#DE)",
        1  => "Debug (#DB)",
        2  => "NMI",
        3  => "Breakpoint (#BP)",
        4  => "Overflow (#OF)",
        5  => "Bound Range Exceeded (#BR)",
        6  => "Invalid Opcode (#UD)",
        7  => "Device Not Available (#NM)",
        8  => "Double Fault (#DF)",
        10 => "Invalid TSS (#TS)",
        11 => "Segment Not Present (#NP)",
        12 => "Stack-Segment Fault (#SS)",
        13 => "General Protection Fault (#GP)",
        14 => "Page Fault (#PF)",
        16 => "x87 FP Exception (#MF)",
        17 => "Alignment Check (#AC)",
        18 => "Machine Check (#MC)",
        19 => "SIMD FP Exception (#XM)",
        _  => "Unknown",
    }
}

/// The `XCPT_*` name of OS/2 exception `number` (`<bsexcpt.h>`), or
/// "an exception of the program's own".
pub(super) fn xcpt_name(number: u32) -> &'static str {
    use super::constants::*;
    match number {
        XCPT_GUARD_PAGE_VIOLATION => "XCPT_GUARD_PAGE_VIOLATION",
        XCPT_UNABLE_TO_GROW_STACK => "XCPT_UNABLE_TO_GROW_STACK",
        XCPT_ACCESS_VIOLATION => "XCPT_ACCESS_VIOLATION",
        XCPT_IN_PAGE_ERROR => "XCPT_IN_PAGE_ERROR",
        XCPT_ILLEGAL_INSTRUCTION => "XCPT_ILLEGAL_INSTRUCTION",
        XCPT_INVALID_LOCK_SEQUENCE => "XCPT_INVALID_LOCK_SEQUENCE",
        XCPT_FLOAT_DENORMAL_OPERAND => "XCPT_FLOAT_DENORMAL_OPERAND",
        XCPT_FLOAT_DIVIDE_BY_ZERO => "XCPT_FLOAT_DIVIDE_BY_ZERO",
        XCPT_FLOAT_INEXACT_RESULT => "XCPT_FLOAT_INEXACT_RESULT",
        XCPT_FLOAT_INVALID_OPERATION => "XCPT_FLOAT_INVALID_OPERATION",
        XCPT_FLOAT_OVERFLOW => "XCPT_FLOAT_OVERFLOW",
        XCPT_FLOAT_STACK_CHECK => "XCPT_FLOAT_STACK_CHECK",
        XCPT_FLOAT_UNDERFLOW => "XCPT_FLOAT_UNDERFLOW",
        XCPT_INTEGER_DIVIDE_BY_ZERO => "XCPT_INTEGER_DIVIDE_BY_ZERO",
        XCPT_INTEGER_OVERFLOW => "XCPT_INTEGER_OVERFLOW",
        XCPT_PRIVILEGED_INSTRUCTION => "XCPT_PRIVILEGED_INSTRUCTION",
        XCPT_DATATYPE_MISALIGNMENT => "XCPT_DATATYPE_MISALIGNMENT",
        XCPT_BREAKPOINT => "XCPT_BREAKPOINT",
        XCPT_SINGLE_STEP => "XCPT_SINGLE_STEP",
        XCPT_SIGNAL => "XCPT_SIGNAL",
        _ => "an exception of the program's own",
    }
}

/// Format a `SystemTime` as `YYYY-MM-DD HH:MM:SS UTC` without external crates.
fn format_timestamp(ts: std::time::SystemTime) -> String {
    let secs = ts.duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // Compute calendar fields from Unix timestamp (no leap-seconds).
    let s   = secs % 60;
    let m   = (secs / 60) % 60;
    let h   = (secs / 3600) % 24;
    let mut days = secs / 86400;        // days since 1970-01-01
    let mut year = 1970u32;
    loop {
        let leap = (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400);
        let days_in_year: u64 = if leap { 366 } else { 365 };
        if days < days_in_year { break; }
        days -= days_in_year;
        year += 1;
    }
    let leap = (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400);
    let month_days: [u64; 12] = [31, if leap { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let mut month = 1u32;
    for &md in &month_days {
        if days < md { break; }
        days -= md;
        month += 1;
    }
    let day = days + 1;
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC", year, month, day, h, m, s)
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    #[test]
    fn crash_dumps_go_to_the_state_directory() {
        use std::path::PathBuf;
        let some = |s: &str| Some(std::ffi::OsString::from(s));
        assert_eq!(super::crash_dir_from(some("/s"), some("/h")), PathBuf::from("/s/warpine"));
        assert_eq!(super::crash_dir_from(None, some("/h")), PathBuf::from("/h/.local/state/warpine"));
        assert_eq!(super::crash_dir_from(some(""), some("/h")), PathBuf::from("/h/.local/state/warpine"), "empty is unset");
        assert_eq!(super::crash_dir_from(None, None), PathBuf::from("."));
    }

    use super::*;

    /// DosDumpProcess: off at first, so a dump is ERROR_INVALID_PARAMETER
    /// (as OS/2 without PROCDUMP ON); the enable and disable flags switch
    /// it; another process or flag is refused.
    #[test]
    fn dos_dump_process_is_off_until_enabled() {
        use super::super::vm_backend::mock::MockVcpu;
        let l = Loader::new_mock();
        let vcpu = MockVcpu::new();
        assert_eq!(l.dos_dump_process(&vcpu, 0, DDP_PERFORMPROCDUMP, 0), ERROR_INVALID_PARAMETER, "off");
        assert_eq!(l.dos_dump_process(&vcpu, 0, DDP_ENABLEPROCDUMP, 0), NO_ERROR);
        assert!(l.shared.proc_dump_enabled.load(std::sync::atomic::Ordering::Relaxed));
        assert_eq!(l.dos_dump_process(&vcpu, 0, DDP_PERFORMPROCDUMP, 0xBEEF), ERROR_INVALID_PARAMETER, "another process");
        assert_eq!(l.dos_dump_process(&vcpu, 0, 7, 0), ERROR_INVALID_PARAMETER, "another flag");
        assert_eq!(l.dos_dump_process(&vcpu, 0, DDP_DISABLEPROCDUMP, 0), NO_ERROR);
        assert!(!l.shared.proc_dump_enabled.load(std::sync::atomic::Ordering::Relaxed));
    }
    use crate::loader::Loader;

    fn make_report(context: CrashContext) -> CrashReport {
        CrashReport {
            vcpu_id: 0,
            context,
            regs: GuestRegs {
                rip: 0x12345678,
                rsp: 0x001FFFF0,
                rax: 0xDEADBEEF,
                rbx: 0xCAFEBABE,
                rcx: 1,
                rdx: 2,
                rsi: 3,
                rdi: 4,
                rbp: 0x001FFFE0,
                rflags: 0x00000246,
            },
            upper: std::array::from_fn(|i| 0x0123_4567_89AB_CD00 + i as u64 + 8),
            wide: false,
            sregs: GuestSregs::default(),
            stack_words: vec![Some(0xDEADBEEFu32); 32],
            code_bytes: (0u8..32).map(Some).collect(),
            code_addr: 0x12345678,
            exe_name: "TEST.EXE".to_string(),
            timestamp: std::time::SystemTime::UNIX_EPOCH,
            api_history: vec![],
            paging: crate::loader::paging::PagingStatus::Off,
        }
    }

    /// A WE program's report shows its own registers and stack, from the
    /// frame of its exception, at their width; the vCPU's are those of
    /// Warpine's exception stub (found with `api_abuse`, ADR-0244).
    #[test]
    fn a_we_programs_report_is_of_the_program() {
        let l = Loader::new_mock();
        l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
        let vcpu = crate::loader::vm_backend::mock::MockVcpu::new();
        l.guest_write::<u32>(0x5000, 0xFEED_F00D).unwrap();
        let r = l.collect_we_crash_report(&vcpu, 3, Some([14, 0x14, 0, 0x0B, 0x1_0046, 0x5000, 0x13]));
        assert_eq!((r.regs.rip, r.regs.rsp, r.stack_words[0]), (0, 0x5000, Some(0xFEED_F00D)));
        let text = format_crash_report(&r);
        assert!(text.contains("RIP=0x0000000000000000  RFLAGS=0x00010046") && text.contains("RSP=0x0000000000005000"), "{text}");
        assert!(text.contains("ESP flat 0x00005000") && text.contains("0x00005000: FEEDF00D"), "{text}");
        // A frame that cannot be read, and a stack at the end of memory.
        assert!(l.collect_we_crash_report(&vcpu, 3, None).wide);
        let end = l.collect_we_crash_report(&vcpu, 3, Some([14, 4, 0x1000, 0x0B, 2, u64::MAX - 4, 0x13]));
        assert_eq!(end.stack_words, vec![None; CRASH_STACK_WORDS as usize]);
    }

    /// A WE program's report has all sixteen registers, whole; a 32-bit
    /// program's the eight it has.
    #[test]
    fn a_we_programs_report_has_its_upper_registers() {
        let mut report = make_report(CrashContext::Requested);
        assert!(!format_crash_report(&report).contains("R15"));
        report.wide = true;
        report.code_addr = 0x200_1234_5678;
        let text = format_crash_report(&report);
        assert!(text.contains("  R8 =0x0123456789ABCD08  R9 =0x0123456789ABCD09"), "{text}");
        assert!(text.contains("  R14=0x0123456789ABCD0E  R15=0x0123456789ABCD0F"), "{text}");
        assert!(text.contains("0x20012345678: 00 01 02"), "{text}");
    }

    /// The report says whether paging is on and whether CR3 is the
    /// thread's own block (paging.rs, ADR-0088).
    #[test]
    fn test_report_shows_the_paging_state() {
        use crate::loader::paging::PagingStatus;
        let mut report = make_report(CrashContext::TripleFault);
        report.sregs.cr3 = 0x0200_3000;
        report.paging = PagingStatus::Own;
        let text = format_crash_report(&report);
        assert!(text.contains("CR3=0x02003000"), "{text}");
        assert!(text.contains("Paging: on, the thread's own tables"), "{text}");
        report.paging = PagingStatus::ForeignCr3(0xF000_0000);
        assert!(format_crash_report(&report).contains("CR3 0xF0000000 is not the thread's block"));
        report.paging = PagingStatus::Off;
        assert!(format_crash_report(&report).contains("Paging: off"));
    }

    #[test]
    fn test_format_exception_report_contains_key_fields() {
        let report = make_report(CrashContext::GuestException {
            vector: 13,
            error_code: 0,
            fault_eip: 0x12345678,
            fault_cs: 0x0008,
            fault_eflags: 0x00010202,
        });
        let text = format_crash_report(&report);
        assert!(text.contains("Exception #13"), "missing exception header");
        assert!(text.contains("General Protection Fault"), "missing exception name");
        assert!(text.contains("0x12345678"), "missing fault EIP");
        assert!(text.contains("EAX=0xDEADBEEF"), "missing EAX");
        assert!(text.contains("EBX=0xCAFEBABE"), "missing EBX");
    }

    #[test]
    fn test_format_triple_fault_report() {
        let text = format_crash_report(&make_report(CrashContext::TripleFault));
        assert!(text.contains("Triple Fault"));
        assert!(text.contains("EIP=0x12345678"));
    }

    /// An input method engine's report shows nothing it worked on or chose,
    /// which may be what was typed (ADR-0215).
    #[test]
    fn an_engines_report_says_only_what_happened() {
        let all = format_crash_report(&make_report(CrashContext::TripleFault));
        for (context, what) in [(CrashContext::TripleFault, "Triple Fault"),
            (CrashContext::PassedOn { exception: 0x7970_6574, address: 0x1234_5678 }, "passed on"),
            (CrashContext::GuestException { vector: 14, error_code: 0x7970, fault_eip: 0x1234_5678, fault_cs: 0x5b, fault_eflags: 0x202 }, "#14")] {
            let text = format_brief_report(&make_report(context));
            assert!(text.contains(what) && text.contains("left out"), "{text}");
            for value in ["12345678", "DEADBEEF", "CAFEBABE", "7970"] { assert!(!text.contains(value), "{value} in\n{text}"); }
        }
        assert!(all.contains("12345678") && all.contains("DEADBEEF"));
    }

    #[test]
    fn test_format_unhandled_vmexit_report() {
        let text = format_crash_report(&make_report(CrashContext::UnhandledVmexit {
            description: "ExitReason(99)".to_string(),
        }));
        assert!(text.contains("ExitReason(99)"));
    }

    #[test]
    fn test_format_kvm_run_error() {
        let text = format_crash_report(&make_report(CrashContext::KvmRunError {
            description: "ENXIO".to_string(),
        }));
        assert!(text.contains("ENXIO"));
    }

    #[test]
    fn test_format_unexpected_breakpoint() {
        let text = format_crash_report(&make_report(CrashContext::UnexpectedBreakpoint));
        assert!(text.contains("Unexpected breakpoint"));
        assert!(text.contains("0x12345678"));
    }

    #[test]
    fn test_hex_dump_ascii_printable() {
        let mut out = String::new();
        let bytes: Vec<_> = b"Hello, World!   ".iter().copied().map(Some).collect(); // exactly 16 bytes
        hex_dump(&mut out, 0x1000, &bytes);
        assert!(out.contains("0x00001000"));
        assert!(out.contains("48 65 6C 6C 6F")); // "Hello"
        assert!(out.contains("|Hello, World!   |"));
    }

    #[test]
    fn test_hex_dump_non_printable_replaced() {
        let mut out = String::new();
        hex_dump(&mut out, 0, &[0x00, 0x01, 0x1F, 0x7F, 0x80, 0xFF].map(Some));
        // Non-printable bytes should appear as '.' in the ASCII column
        assert!(out.contains("|......|"));
    }

    #[test]
    fn test_exception_name_all_known() {
        for &v in &[0u32, 1, 2, 3, 4, 5, 6, 7, 8, 10, 11, 12, 13, 14, 16, 17, 18, 19] {
            assert_ne!(exception_name(v), "Unknown", "vector {} should be named", v);
        }
    }

    /// Code review 2026-12-04: the report read the code and stack at
    /// guest-chosen addresses with `system_read`, so a guest that jumped
    /// into (or pointed ESP at) the GDT or its page tables had Warpine print
    /// that protected memory; now those words are unreadable, as to the guest.
    #[test]
    fn crash_reads_never_show_protected_memory() {
        use crate::loader::constants::SYSTEM_AREA_BASE;
        let loader = Loader::new_mock();
        loader.system_write::<u32>(SYSTEM_AREA_BASE, 0x1234_5678).unwrap();
        let code = loader.crash_code_bytes(SYSTEM_AREA_BASE.into());
        assert!(code.iter().all(Option::is_none), "{code:?}");
        let stack = loader.crash_stack_words(SYSTEM_AREA_BASE.into());
        assert!(stack.iter().all(Option::is_none), "{stack:?}");
        // A program address reads as it is.
        let program = crate::loader::constants::EXE_AREA_START;
        loader.guest_write::<u32>(program, 0xCAFE_F00D).unwrap();
        assert_eq!(loader.crash_stack_words(program.into())[0], Some(0xCAFE_F00D));
        assert_eq!(loader.crash_code_bytes(program.into())[0], Some(0x0D));
        // The stack reads on where protected memory ends (the TIB is the guest's).
        let words = loader.crash_stack_words(u64::from(crate::loader::constants::TIB_BASE - 8));
        assert!(words[0].is_none() && words[1].is_none() && words[2].is_some(), "{words:?}");

        let mut report = make_report(CrashContext::TripleFault);
        report.code_bytes = code;
        report.stack_words = stack;
        let text = format_crash_report(&report);
        assert!(text.contains("?? ?? ??"), "{text}");
        assert!(text.contains("???????? ????????"), "{text}");
        assert!(!text.contains("78 56 34 12"), "{text}");
    }

    #[test]
    fn test_exception_name_unknown() {
        assert_eq!(exception_name(255), "Unknown");
        assert_eq!(exception_name(9),   "Unknown");
    }

    #[test]
    fn test_format_timestamp_epoch() {
        let ts = std::time::SystemTime::UNIX_EPOCH;
        assert_eq!(format_timestamp(ts), "1970-01-01 00:00:00 UTC");
    }

    #[test]
    fn test_format_timestamp_known_date() {
        // 2024-03-18 12:14:56 UTC = 1710764096
        let ts = std::time::SystemTime::UNIX_EPOCH
            + std::time::Duration::from_secs(1710764096);
        let s = format_timestamp(ts);
        assert_eq!(s, "2024-03-18 12:14:56 UTC");
    }

    #[test]
    fn test_format_report_includes_api_history() {
        use crate::loader::ApiCallRecord;
        let mut report = make_report(CrashContext::TripleFault);
        report.api_history = vec![
            ApiCallRecord {
                ordinal: 282, module: "DOSCALLS", name: "DosWrite",
                call_str: "DosWrite(hFile=1, pBuf=0x1000, cbBuf=0x5, pcbActual=0x2000)".to_string(),
                ret_val: 0, seq: 41,
            },
            ApiCallRecord {
                ordinal: 257, module: "DOSCALLS", name: "DosClose",
                call_str: "DosClose(hFile=1)".to_string(),
                ret_val: 0, seq: 42,
            },
        ];
        let text = format_crash_report(&report);
        assert!(text.contains("API Call History"), "missing section header");
        assert!(text.contains("DosWrite"), "missing DosWrite entry");
        assert!(text.contains("DosClose"), "missing DosClose entry");
        assert!(text.contains("[    41]"), "missing seq 41");
        assert!(text.contains("[    42]"), "missing seq 42");
    }

    #[test]
    fn test_format_report_empty_api_history() {
        let report = make_report(CrashContext::TripleFault);
        let text = format_crash_report(&report);
        assert!(text.contains("(no calls recorded)"));
    }

    #[test]
    fn test_dump_crash_report_creates_file() {
        let loader = Loader::new_mock();
        let report = make_report(CrashContext::TripleFault);
        let path = loader.dump_crash_report(&report);
        assert!(path.ends_with(".txt"), "expected .txt, got: {}", path);
        let p = std::path::Path::new(&path);
        assert!(p.exists(), "crash file not created: {}", path);
        let content = std::fs::read_to_string(p).unwrap();
        assert!(content.contains("Triple Fault"));
        assert!(content.contains("TEST.EXE"));
        let _ = std::fs::remove_file(p);
    }
}
