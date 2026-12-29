// SPDX-License-Identifier: GPL-3.0-or-later
//
// Exception handlers for WE programs (ADR-0180 addendum, robustness part 7;
// Warpine's own layouts, unverified): OS/2's handler chain carried to WE's
// 64-bit model, every pointer and pointer-sized value 8 bytes.
//
// - The chain's head is the 64-bit TIB's `tib_pexchain` (0 or -1: empty);
//   a registration record is { prev, handler }, 16 bytes.
// - `DosSetExceptionHandler` / `DosUnsetExceptionHandler` link and unlink
//   records; `DosRaiseException` and the CPU's exceptions call the
//   handlers; `DosUnwindException` calls those above a target with
//   `EH_UNWINDING`, then goes on at a target address or returns.
// - A handler is called as a System V function: RDI the report record, RSI
//   its registration record, RDX the context record, RCX 0; its return
//   address is `XCPT_RET_TRAP`. Both records are written on the faulting
//   stack below its red zone.
// - `XCPT_CONTINUE_EXECUTION` resumes with the context as the handler left
//   it (its RIP and RSP canonical; segments and privileged flags Warpine's);
//   any other answer asks the next handler; past the last, the program ends
//   after its exit list (`TC_EXCEPTION`, `TC_KILLPROCESS` for a signal). The x87, SSE and AVX state is kept
//   across the handler.
// - Signals reach thread 1's handlers as `XCPT_SIGNAL` (part 9); a continue
//   acknowledges the signal.
// - As on the 32-bit path (part 13): a guard page is
//   `XCPT_GUARD_PAGE_VIOLATION`, going on past the last handler; the
//   stack's bottom `XCPT_UNABLE_TO_GROW_STACK`; a privileged instruction
//   `XCPT_PRIVILEGED_INSTRUCTION`; access violations and fatal exceptions
//   flagged `EH_NONCONTINUABLE`.

use std::collections::HashMap;

use tracing::{debug, warn};

use super::constants::*;
use super::guest_ptr::GuestPtr;
use super::mutex_ext::MutexExt;
use super::vm_backend::VcpuBackend;

/// The bytes read at a #GP's RIP to tell a privileged instruction
/// (prefixes, REX, a two-byte opcode and its ModRM), as `seh.rs` reads.
const PRIVILEGED_SCAN_LEN: usize = 8;

/// A registration record: `prev` and `handler`, 8 bytes each.
pub const XREG_PREV: u64 = 0;
pub const XREG_HANDLER: u64 = 8;
pub const XREG_SIZE: u64 = 16;
/// The report record: ExceptionNum, fHandlerFlags, the nested record, the
/// address, cParameters, and four 8-byte `ExceptionInfo` values.
pub mod report {
    pub const NUM: u32 = 0;
    pub const FLAGS: u32 = 4;
    pub const NESTED: u32 = 8;
    pub const ADDRESS: u32 = 16;
    pub const CPARAMS: u32 = 24;
    pub const INFO: u32 = 32;
    pub const MAX_PARAMS: usize = 4;
    pub const SIZE: u32 = INFO + 8 * MAX_PARAMS as u32;
}
/// The context record: ContextFlags, the 16 general registers (RAX, RBX,
/// RCX, RDX, RSI, RDI, RBP, RSP, R8–R15), RIP, RFLAGS, then the six
/// segment selectors as ULONGs.
pub mod context {
    pub const FLAGS: u32 = 0;
    pub const GPR: u32 = 8;
    pub const RIP: u32 = GPR + 16 * 8;
    pub const RFLAGS: u32 = RIP + 8;
    pub const SEGMENTS: u32 = RFLAGS + 8;
    pub const SIZE: u32 = SEGMENTS + 6 * 4;
    /// CONTEXT_CONTROL | CONTEXT_INTEGER | CONTEXT_SEGMENTS: what the
    /// record holds (no CONTEXT_FLOATING_POINT: that state stays the CPU's).
    pub const HELD: u32 = 0x1 | 0x2 | 0x4;
}
/// The psABI's red zone below RSP, left alone.
const RED_ZONE: u64 = 128;
/// The x87 control and status words (FCW, FSW) and MXCSR in the XSAVE
/// area's legacy region: what a handler of a floating-point exception
/// changes to clear or mask it.
const FPU_CONTROLS: [std::ops::Range<usize>; 2] = [0..4, 24..28];
/// The x87 floating-point error (#MF) and the SIMD floating-point
/// exception (#XM).
const FP_VECTORS: [u32; 2] = [16, 19];
/// Bytes a handler call takes below RSP at most: the red zone, both
/// records, the alignment and the return address.
pub const FRAME_BYTES: u32 = RED_ZONE as u32 + report::SIZE + context::SIZE + 16 + 8;
/// Handlers called one inside another (a fault in a handler), at most.
pub const MAX_NESTING: usize = 8;
/// Records a chain walk visits, at most (a damaged chain loops).
const MAX_CHAIN: usize = 1024;
/// The flags a handler may set in RFLAGS: CF, PF, AF, ZF, SF, DF, OF.
const STATUS_FLAGS: u64 = 0x0CD5;

/// A thread's registers as a context record holds them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Ctx {
    pub gpr: [u64; 16],
    pub rip: u64,
    pub rflags: u64,
    pub segments: [u32; 6],
}

impl Ctx {
    const RSP: usize = 7;
    const RAX: usize = 0;

    fn of(regs: &super::vm_backend::GuestRegs, upper: &[u64; 8], sregs: &super::vm_backend::GuestSregs) -> Ctx {
        let mut gpr = [regs.rax, regs.rbx, regs.rcx, regs.rdx, regs.rsi, regs.rdi, regs.rbp, regs.rsp, 0, 0, 0, 0, 0, 0, 0, 0];
        gpr[8..].copy_from_slice(upper);
        let sel = |s: &super::vm_backend::GuestSegment| u32::from(s.selector);
        Ctx { gpr, rip: regs.rip, rflags: regs.rflags,
              segments: [sel(&sregs.cs), sel(&sregs.ss), sel(&sregs.ds), sel(&sregs.es), sel(&sregs.fs), sel(&sregs.gs)] }
    }
}

/// What a handler call is part of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// An exception: its handlers until one continues execution.
    Exception,
    /// `DosUnwindException`: the handlers above `target`, then on.
    Unwind { target: u64 },
}

/// A handler call in progress on a thread.
#[derive(Debug)]
pub struct Dispatch {
    report: u32,
    context: u32,
    record: u64,
    /// The record before it, read as its handler was called: the handler
    /// may free its record, which then says nothing (as `seh.rs` reads it).
    prev: u64,
    /// The stack the handler was called on (its return address's slot): a
    /// later exception above it means the handler never returned.
    ret_slot: u64,
    fpu: Vec<u8>,
    /// A floating-point exception's: a continue keeps the handler's control
    /// and status words (`FPU_CONTROLS`), so it may clear or mask what
    /// faulted (code review 2026-12-11: put back, the exception was still
    /// pending and unmasked, and the instruction faulted again for good).
    fp_controls: bool,
    kind: Kind,
    /// Past the last handler the thread goes on where it was rather than
    /// ending: `XCPT_GUARD_PAGE_VIOLATION`, as for 32-bit programs
    /// (`continues_by_default`; ADR-0180 addendum part 13).
    continues: bool,
    /// The termination code exit-list routines get when no handler takes
    /// it: `TC_EXCEPTION`, or `TC_KILLPROCESS` for a signal (as for 32-bit
    /// programs; `TC_TRAP` is a 16-bit program's, by the reference).
    tc: u32,
}

/// The handler calls in progress, by vCPU.
pub type Dispatches = HashMap<u32, Vec<Dispatch>>;

/// Whether `v` ends a chain: NULL or `END_OF_CHAIN` (-1).
fn chain_end(v: u64) -> bool { v == 0 || v == u64::MAX }

/// What a handler's return came to.
#[derive(Debug, PartialEq, Eq)]
pub enum Returned {
    /// The thread goes on (resumed, or in the next handler).
    Running,
    /// No handler took the exception: the program ends, its exit-list
    /// routines given `tc`.
    Unhandled { tc: u32 },
}

impl super::Loader {
    /// Where thread `vcpu_id`'s 64-bit `tib_pexchain` is.
    fn we_chain_head_at(&self, vcpu_id: u32) -> Option<u32> {
        let tid = super::threads::tid_of_vcpu(vcpu_id);
        let tib = self.shared.threads.table.lock_or_recover().tib_of(tid)?;
        tib.checked_add(super::we_thread::WE_TIB_OFFSET)
    }

    /// Forget thread `vcpu_id`'s handlers (code review 2026-12-11): its
    /// chain emptied (`END_OF_CHAIN`) and its handler calls in progress
    /// dropped, when its stack is reset for an exit-list routine and when
    /// it ends, so neither a routine's own frames, written over the old
    /// records, nor the next thread on this vCPU meet them.
    pub(crate) fn we_reset_handlers(&self, vcpu_id: u32) {
        if let Some(head_at) = self.we_chain_head_at(vcpu_id) {
            self.write_out::<u64>(head_at, u64::MAX);
        }
        self.shared.we_xcpt.lock_or_recover().remove(&vcpu_id);
    }

    fn we_chain_head(&self, vcpu_id: u32) -> Option<u64> {
        self.guest_read::<u64>(self.we_chain_head_at(vcpu_id)?)
    }

    /// The record at `rec`, wherever the program has it (its stack, or
    /// any of its memory: round forty-one): its `prev` and its handler.
    fn we_record(&self, rec: u64) -> Option<(u64, u64)> {
        if rec == 0 { return None; }
        let b = self.read_bytes_at(GuestPtr::wide(rec), XREG_SIZE as usize)?;
        let word = |off: u64| u64::from_le_bytes(b[off as usize..off as usize + 8].try_into().expect("8 bytes"));
        Some((word(XREG_PREV), word(XREG_HANDLER)))
    }

    /// DosSetExceptionHandler for a WE thread: `rec` becomes the chain's head.
    pub(crate) fn we_set_exception_handler(&self, vcpu_id: u32, rec: u64) -> u32 {
        let (Some(_), Some(head_at)) = (self.we_record(rec), self.we_chain_head_at(vcpu_id)) else { return ERROR_INVALID_PARAMETER };
        let head = self.guest_read::<u64>(head_at).unwrap_or(0);
        if self.write_at::<u64>(GuestPtr::wide(rec + XREG_PREV), head).is_none() || self.guest_write::<u64>(head_at, rec).is_none() {
            return ERROR_INVALID_PARAMETER;
        }
        NO_ERROR
    }

    /// DosUnsetExceptionHandler for a WE thread: the head becomes `rec`'s
    /// previous record, as for 32-bit programs.
    pub(crate) fn we_unset_exception_handler(&self, vcpu_id: u32, rec: u64) -> u32 {
        if chain_end(rec) || !self.we_chain_holds(vcpu_id, rec) { return ERROR_INVALID_PARAMETER; }
        let (Some((prev, _)), Some(head_at)) = (self.we_record(rec), self.we_chain_head_at(vcpu_id)) else { return ERROR_INVALID_PARAMETER };
        if self.guest_write::<u64>(head_at, prev).is_none() { return ERROR_INVALID_PARAMETER; }
        NO_ERROR
    }

    /// Whether `target` is in thread `vcpu_id`'s chain (or ends it).
    fn we_chain_holds(&self, vcpu_id: u32, target: u64) -> bool {
        if chain_end(target) { return true; }
        let mut rec = self.we_chain_head(vcpu_id).unwrap_or(0);
        for _ in 0..MAX_CHAIN {
            if rec == target { return true; }
            if chain_end(rec) { return false; }
            let Some((prev, _)) = self.we_record(rec) else { return false };
            rec = prev;
        }
        false
    }

    /// Call the handlers of thread `vcpu_id` for exception `num` (flags,
    /// address, parameters) raised in state `ctx`, starting at the chain's
    /// head; false when there is none (or they cannot be called), and the
    /// thread is as it was.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn we_dispatch(&self, vcpu: &mut dyn VcpuBackend, vcpu_id: u32, ctx: Ctx, num: u32, flags: u32,
                              address: u64, params: &[u64], kind: Kind, tc: u32) -> bool {
        let Some(head) = self.we_chain_head(vcpu_id) else { return false };
        if chain_end(head) { return false; }
        let rsp = ctx.gpr[Ctx::RSP];
        let nested = {
            let mut all = self.shared.we_xcpt.lock_or_recover();
            let stack = all.entry(vcpu_id).or_default();
            // Handlers left without returning (a longjmp out): their calls
            // were made below this stack.
            stack.retain(|d| d.ret_slot > rsp);
            if stack.len() >= MAX_NESTING { return false; }
            stack.last().map(|d| d.report)
        };
        // The records below the red zone, 16-byte aligned, the return
        // address below them.
        let area = u64::from(report::SIZE + context::SIZE);
        let Some(recs) = rsp.checked_sub(RED_ZONE + area).map(|a| a & !0xF) else { return false };
        let Some(ret_slot) = recs.checked_sub(8) else { return false };
        // Not below the thread's stack (code review 2026-12-11: an overflow
        // past it wrote the records over what lies beneath): the 64-bit
        // TIB's `tib_pstack` is its lowest address.
        let bottom = self.we_chain_head_at(vcpu_id)
            .and_then(|at| self.guest_read::<u64>(at + super::we_thread::we_tib::PSTACK - super::we_thread::we_tib::PEXCHAIN));
        if bottom.is_some_and(|b| b != 0 && ret_slot < b) { return false; }
        let (Some(report_at), Some(context_at)) = (self.we_lower(recs), self.we_lower(recs + u64::from(report::SIZE))) else { return false };
        let flags = flags | if nested.is_some() { EH_NESTED_CALL } else { 0 };
        if !self.we_write_report(report_at, num, flags, nested.map_or(0, u64::from), address, params)
            || !self.we_write_context(context_at, &ctx) {
            return false;
        }
        let fpu = vcpu.save_fpu_state().unwrap_or_default();
        let mut d = Dispatch { report: report_at, context: context_at, record: head, prev: 0, ret_slot, fpu, fp_controls: false, kind, continues: false, tc };
        if !self.we_call_handler(vcpu, &mut d) { return false; }
        debug!("[VCPU {vcpu_id}] WE exception {num:#x} to handler record {head:#x}");
        self.shared.we_xcpt.lock_or_recover().entry(vcpu_id).or_default().push(d);
        true
    }

    fn we_write_report(&self, at: u32, num: u32, flags: u32, nested: u64, address: u64, params: &[u64]) -> bool {
        let params = &params[..params.len().min(report::MAX_PARAMS)];
        let mut b = vec![0u8; report::SIZE as usize];
        let mut put = |off: u32, v: &[u8]| b[off as usize..off as usize + v.len()].copy_from_slice(v);
        put(report::NUM, &num.to_le_bytes());
        put(report::FLAGS, &flags.to_le_bytes());
        put(report::NESTED, &nested.to_le_bytes());
        put(report::ADDRESS, &address.to_le_bytes());
        put(report::CPARAMS, &(params.len() as u32).to_le_bytes());
        for (i, p) in params.iter().enumerate() { put(report::INFO + 8 * i as u32, &p.to_le_bytes()); }
        self.guest_write_bytes(at, &b).is_some()
    }

    fn we_write_context(&self, at: u32, ctx: &Ctx) -> bool {
        let mut b = vec![0u8; context::SIZE as usize];
        let mut put = |off: u32, v: &[u8]| b[off as usize..off as usize + v.len()].copy_from_slice(v);
        put(context::FLAGS, &context::HELD.to_le_bytes());
        for (i, r) in ctx.gpr.iter().enumerate() { put(context::GPR + 8 * i as u32, &r.to_le_bytes()); }
        put(context::RIP, &ctx.rip.to_le_bytes());
        put(context::RFLAGS, &ctx.rflags.to_le_bytes());
        for (i, s) in ctx.segments.iter().enumerate() { put(context::SEGMENTS + 4 * i as u32, &s.to_le_bytes()); }
        self.guest_write_bytes(at, &b).is_some()
    }

    fn we_read_context(&self, at: u32) -> Option<Ctx> {
        let b = self.guest_read_bytes(at, context::SIZE as usize)?;
        let u64_at = |off: u32| u64::from_le_bytes(b[off as usize..off as usize + 8].try_into().expect("8 bytes"));
        let mut gpr = [0u64; 16];
        for (i, r) in gpr.iter_mut().enumerate() { *r = u64_at(context::GPR + 8 * i as u32); }
        Some(Ctx { gpr, rip: u64_at(context::RIP), rflags: u64_at(context::RFLAGS), segments: [0; 6] })
    }

    /// Call `d`'s record's handler on its records, at ring 3.
    fn we_call_handler(&self, vcpu: &mut dyn VcpuBackend, d: &mut Dispatch) -> bool {
        let Some((prev, handler)) = self.we_record(d.record) else { return false };
        d.prev = prev;
        if handler == 0 || u32::try_from(handler).is_err() { return false; }
        let Some(slot) = self.we_lower(d.ret_slot) else { return false };
        if self.guest_write::<u64>(slot, u64::from(XCPT_RET_TRAP)).is_none() { return false; }
        let (Ok(mut regs), Ok(mut sregs)) = (vcpu.get_regs(), vcpu.get_sregs()) else { return false };
        let flags = match d.kind { Kind::Unwind { .. } => EH_UNWINDING, Kind::Exception => 0 };
        if flags != 0 {
            let old = self.guest_read::<u32>(d.report + report::FLAGS).unwrap_or(0);
            self.write_out::<u32>(d.report + report::FLAGS, old | flags);
        }
        regs.rip = handler;
        regs.rsp = d.ret_slot;
        regs.rdi = u64::from(d.report);
        regs.rsi = d.record;
        regs.rdx = u64::from(d.context);
        regs.rcx = 0;
        regs.rax = 0;
        regs.rflags = super::ring::guest_eflags(0x202);
        // From an exception stub (ring 0) back to the program's ring.
        let (cs, ds) = super::we_thread::user_segments(&sregs.cs);
        sregs.cs = cs;
        sregs.ss = ds;
        vcpu.clear_pending_events().is_ok() && vcpu.set_sregs(&sregs).is_ok() && vcpu.set_regs(&regs).is_ok()
    }

    /// Put thread state `ctx` back (a handler's context record, checked):
    /// its RIP and RSP canonical, RFLAGS' status flags only, Warpine's
    /// segments, and the x87 / SSE / AVX state `fpu`.
    fn we_resume_context(&self, vcpu: &mut dyn VcpuBackend, ctx: &Ctx, fpu: &[u8]) -> bool {
        if !super::we_exec::is_canonical(ctx.rip) || !super::we_exec::is_canonical(ctx.gpr[Ctx::RSP]) { return false; }
        let (Ok(mut regs), Ok(mut sregs)) = (vcpu.get_regs(), vcpu.get_sregs()) else { return false };
        let g = &ctx.gpr;
        regs.rax = g[0]; regs.rbx = g[1]; regs.rcx = g[2]; regs.rdx = g[3];
        regs.rsi = g[4]; regs.rdi = g[5]; regs.rbp = g[6]; regs.rsp = g[7];
        regs.rip = ctx.rip;
        regs.rflags = super::ring::guest_eflags(((ctx.rflags & STATUS_FLAGS) | 0x202) as u32);
        let mut upper = [0u64; 8];
        upper.copy_from_slice(&g[8..]);
        let (cs, ds) = super::we_thread::user_segments(&sregs.cs);
        sregs.cs = cs;
        sregs.ss = ds;
        if let Err(e) = vcpu.restore_fpu_state(fpu) { warn!("a WE handler's FPU state was not put back: {e}"); }
        vcpu.set_sregs(&sregs).is_ok() && vcpu.set_regs(&regs).is_ok() && vcpu.set_upper_regs(&upper).is_ok()
    }

    /// A WE handler returned (the thread reached `XCPT_RET_TRAP`): resume,
    /// ask the next handler, or go on with an unwind.
    pub(crate) fn we_handler_returned(&self, vcpu: &mut dyn VcpuBackend, vcpu_id: u32) -> Returned {
        let Some(mut d) = self.shared.we_xcpt.lock_or_recover().get_mut(&vcpu_id).and_then(Vec::pop) else {
            return Returned::Unhandled { tc: TC_EXCEPTION };
        };
        let unhandled = Returned::Unhandled { tc: d.tc };
        let answer = vcpu.get_regs().map_or(XCPT_CONTINUE_SEARCH, |r| r.rax as u32);
        let prev = d.prev;
        let resume = |l: &Self, vcpu: &mut dyn VcpuBackend, d: &Dispatch| {
            let mut fpu = d.fpu.clone();
            if d.fp_controls && let Ok(now) = vcpu.save_fpu_state() && now.len() == fpu.len() {
                for r in FPU_CONTROLS { fpu[r.clone()].copy_from_slice(&now[r]); }
            }
            match l.we_read_context(d.context) {
                Some(ctx) if l.we_resume_context(vcpu, &ctx, &fpu) => Returned::Running,
                _ => Returned::Unhandled { tc: d.tc },
            }
        };
        match d.kind {
            Kind::Exception if answer == XCPT_CONTINUE_EXECUTION => {
                // A signal a handler continued counts as acknowledged, as
                // for 32-bit programs (`signal_continued`).
                if self.guest_read::<u32>(d.report + report::NUM) == Some(XCPT_SIGNAL)
                    && let Some(signal) = self.guest_read::<u64>(d.report + report::INFO) {
                    self.dos_acknowledge_signal_exception(signal as u32);
                }
                resume(self, vcpu, &d)
            }
            Kind::Exception => {
                if chain_end(prev) {
                    return if d.continues { resume(self, vcpu, &d) } else { unhandled };
                }
                d.record = prev;
                if !self.we_call_handler(vcpu, &mut d) { return unhandled; }
                self.shared.we_xcpt.lock_or_recover().entry(vcpu_id).or_default().push(d);
                Returned::Running
            }
            Kind::Unwind { target } => {
                // The handler is unwound: its record leaves the chain.
                if let Some(head_at) = self.we_chain_head_at(vcpu_id) { self.write_out::<u64>(head_at, prev); }
                if prev == target || chain_end(prev) {
                    if let Some(head_at) = self.we_chain_head_at(vcpu_id) { self.write_out::<u64>(head_at, target); }
                    // Handler calls whose records were unwound (a handler
                    // left by longjmp) are over (code review 2026-12-11:
                    // they stayed, flagging later calls as nested).
                    let calls = self.shared.we_xcpt.lock_or_recover().remove(&vcpu_id).unwrap_or_default();
                    let calls: Vec<Dispatch> = calls.into_iter().filter(|c| self.we_chain_holds(vcpu_id, c.record)).collect();
                    if !calls.is_empty() { self.shared.we_xcpt.lock_or_recover().insert(vcpu_id, calls); }
                    return resume(self, vcpu, &d);
                }
                d.record = prev;
                if !self.we_call_handler(vcpu, &mut d) { return unhandled; }
                self.shared.we_xcpt.lock_or_recover().entry(vcpu_id).or_default().push(d);
                Returned::Running
            }
        }
    }

    /// The caller of a WE call as a context: where the call returns to,
    /// its stack past the return address, RAX `rax`.
    fn we_caller_context(&self, vcpu: &dyn VcpuBackend, rax: u64) -> Option<Ctx> {
        let (regs, upper, sregs) = (vcpu.get_regs().ok()?, vcpu.get_upper_regs().ok()?, vcpu.get_sregs().ok()?);
        let ret = self.guest_read::<u64>(self.we_lower(regs.rsp)?)?;
        let mut ctx = Ctx::of(&regs, &upper, &sregs);
        ctx.rip = ret;
        ctx.gpr[Ctx::RSP] = regs.rsp + 8;
        ctx.gpr[Ctx::RAX] = rax;
        Some(ctx)
    }

    /// DosRaiseException for a WE thread, `p_report` a 64-bit report:
    /// its handlers are called as for a CPU exception; one continuing
    /// execution returns from the call with `NO_ERROR`. `None`: nothing
    /// handled it (the program ends as a trap); `Some(rc)`: the call
    /// returns `rc` now (a report that cannot be read).
    pub(crate) fn we_raise_exception(&self, vcpu: &mut dyn VcpuBackend, vcpu_id: u32, p_report: u64) -> Option<Option<u32>> {
        // The report where the program has it (ADR-0213 stage 3b): it is
        // read once, and the handlers get Warpine's copy on the stack. A
        // page that is not there would be read as zeros.
        if !self.input_there(GuestPtr::wide(p_report), report::SIZE) { return Some(Some(ERROR_INVALID_PARAMETER)); }
        let Some(b) = self.read_bytes_at(GuestPtr::wide(p_report), report::SIZE as usize) else {
            return Some(Some(ERROR_INVALID_PARAMETER));
        };
        let u32_at = |o: u32| u32::from_le_bytes(b[o as usize..o as usize + 4].try_into().expect("4 bytes"));
        let u64_at = |o: u32| u64::from_le_bytes(b[o as usize..o as usize + 8].try_into().expect("8 bytes"));
        let count = (u32_at(report::CPARAMS) as usize).min(report::MAX_PARAMS);
        let params: Vec<u64> = (0..count).map(|i| u64_at(report::INFO + 8 * i as u32)).collect();
        let Some(ctx) = self.we_caller_context(vcpu, u64::from(NO_ERROR)) else { return Some(Some(ERROR_INVALID_PARAMETER)) };
        let address = if u64_at(report::ADDRESS) != 0 { u64_at(report::ADDRESS) } else { ctx.rip };
        if self.we_dispatch(vcpu, vcpu_id, ctx, u32_at(report::NUM), u32_at(report::FLAGS) & !EH_UNWINDING, address, &params,
                            Kind::Exception, TC_EXCEPTION) {
            Some(None)
        } else {
            None
        }
    }

    /// DosUnwindException for a WE thread: the handlers above `target`
    /// (`END_OF_CHAIN` or 0: all) are called with `EH_UNWINDING` and leave
    /// the chain; then the thread goes on at `target_ip` (0: returns from
    /// the call). `Some(rc)`: the call returns `rc` now.
    pub(crate) fn we_unwind_exception(&self, vcpu: &mut dyn VcpuBackend, vcpu_id: u32, target: u64, target_ip: u64, p_report: u64) -> Option<u32> {
        if !self.we_chain_holds(vcpu_id, target) { return Some(ERROR_INVALID_FUNCTION); }
        if p_report != 0 && !self.input_there(GuestPtr::wide(p_report), report::SIZE) { return Some(ERROR_INVALID_PARAMETER); }
        let Some(mut ctx) = self.we_caller_context(vcpu, u64::from(NO_ERROR)) else { return Some(ERROR_INVALID_PARAMETER) };
        if target_ip != 0 {
            if !super::we_exec::is_canonical(target_ip) { return Some(ERROR_INVALID_PARAMETER); }
            ctx.rip = target_ip;
        }
        let head = self.we_chain_head(vcpu_id).unwrap_or(0);
        if head == target || chain_end(head) {
            // Nothing above the target: on at once.
            if let Some(head_at) = self.we_chain_head_at(vcpu_id) { self.write_out::<u64>(head_at, target); }
            return if self.we_resume_context(vcpu, &ctx, &[]) { None } else { Some(ERROR_INVALID_PARAMETER) };
        }
        let report_at = GuestPtr::wide(p_report);
        let (num, params) = match report_at.checked_add(u64::from(report::NUM)).filter(|_| p_report != 0)
            .and_then(|at| self.read_at::<u32>(at)) {
            Some(num) => (num, Vec::new()),
            None => (XCPT_UNWIND, Vec::new()),
        };
        if self.we_dispatch(vcpu, vcpu_id, ctx, num, EH_UNWINDING, ctx.rip, &params, Kind::Unwind { target }, TC_EXCEPTION) {
            None
        } else {
            Some(ERROR_INVALID_PARAMETER)
        }
    }

    /// A WE program's CPU exception `frame` (vector, error code, RIP, CS,
    /// RFLAGS, RSP, SS), as `fault` sorted it, to its handlers; false when
    /// none takes it. As for 32-bit programs (`seh.rs`): a guard page is
    /// `XCPT_GUARD_PAGE_VIOLATION` (going on where it faulted when no
    /// handler takes it), the stack's bottom `XCPT_UNABLE_TO_GROW_STACK`, a
    /// #GP at ring 3 from an instruction only ring 0 may run
    /// `XCPT_PRIVILEGED_INSTRUCTION`; an access violation and a fatal
    /// exception are flagged `EH_NONCONTINUABLE` (ADR-0180 addendum part 13).
    pub(crate) fn we_fault_to_handlers(&self, vcpu: &mut dyn VcpuBackend, vcpu_id: u32, frame: [u64; 7],
                                       fault: super::we_thread::WeFault) -> bool {
        use super::we_thread::WeFault;
        let [vector, error, rip, cs, rflags, rsp, ss] = frame;
        let (Ok(regs), Ok(upper), Ok(sregs)) = (vcpu.get_regs(), vcpu.get_upper_regs(), vcpu.get_sregs()) else { return false };
        let mut ctx = Ctx::of(&regs, &upper, &sregs);
        ctx.rip = rip;
        ctx.rflags = rflags;
        ctx.gpr[Ctx::RSP] = rsp;
        ctx.segments[0] = cs as u32;
        ctx.segments[1] = ss as u32;
        let (vector, error) = (vector as u32, error as u32);
        const PAGE_FAULT: u32 = 14;
        const GP: u32 = 13;
        let (num, params): (u32, Vec<u64>) = match fault {
            WeFault::Guard { write, addr } => {
                let access = if write { XCPT_WRITE_ACCESS } else { XCPT_READ_ACCESS };
                (XCPT_GUARD_PAGE_VIOLATION, vec![u64::from(access), addr])
            }
            WeFault::StackExhausted => (XCPT_UNABLE_TO_GROW_STACK, Vec::new()),
            WeFault::Settled | WeFault::Other => {
                let privileged = vector == GP && error == 0 && cs & 3 == 3
                    && self.we_lower(rip)
                        .and_then(|at| self.guest_read_bytes(at, PRIVILEGED_SCAN_LEN).or_else(|| self.guest_read_bytes(at, 1)))
                        .is_some_and(|code| super::ring::is_privileged_instruction_64(&code));
                let num = if privileged { XCPT_PRIVILEGED_INSTRUCTION } else { super::seh::xcpt_code_for_vector(vector, error) };
                let params = if vector == PAGE_FAULT {
                    let access = if error & PF_ERROR_FETCH != 0 { XCPT_EXECUTE_ACCESS }
                                 else if error & PF_ERROR_WRITE != 0 { XCPT_WRITE_ACCESS } else { XCPT_READ_ACCESS };
                    vec![u64::from(access), sregs.cr2]
                } else {
                    Vec::new()
                };
                (num, params)
            }
        };
        let flags = if num == XCPT_ACCESS_VIOLATION || num == XCPT_FATAL_EXCEPTION { EH_NONCONTINUABLE } else { 0 };
        if !self.we_dispatch(vcpu, vcpu_id, ctx, num, flags, rip, &params, Kind::Exception, TC_EXCEPTION) { return false; }
        if let Some(d) = self.shared.we_xcpt.lock_or_recover().get_mut(&vcpu_id).and_then(|s| s.last_mut()) {
            d.fp_controls = FP_VECTORS.contains(&vector);
            d.continues = matches!(fault, WeFault::Guard { .. });
        }
        true
    }

    /// A WE program's own INT 3 at `rip` (`len` bytes) to its handlers as
    /// `XCPT_BREAKPOINT`, continuing after the instruction.
    pub(crate) fn we_breakpoint_to_handlers(&self, vcpu: &mut dyn VcpuBackend, vcpu_id: u32, rip: u64, len: u64) -> bool {
        let (Ok(regs), Ok(upper), Ok(sregs)) = (vcpu.get_regs(), vcpu.get_upper_regs(), vcpu.get_sregs()) else { return false };
        let mut ctx = Ctx::of(&regs, &upper, &sregs);
        ctx.rip = rip + len;
        self.we_dispatch(vcpu, vcpu_id, ctx, XCPT_BREAKPOINT, 0, rip, &[], Kind::Exception, TC_EXCEPTION)
    }

    /// Signal exception `signal` to thread 1's handlers (a WE program),
    /// where the thread is now: `XCPT_SIGNAL` with the signal as its
    /// parameter; false when none can be called.
    pub(crate) fn we_signal_to_handlers(&self, vcpu: &mut dyn VcpuBackend, vcpu_id: u32, signal: u32) -> bool {
        let (Ok(regs), Ok(upper), Ok(sregs)) = (vcpu.get_regs(), vcpu.get_upper_regs(), vcpu.get_sregs()) else { return false };
        let ctx = Ctx::of(&regs, &upper, &sregs);
        self.we_dispatch(vcpu, vcpu_id, ctx, XCPT_SIGNAL, 0, ctx.rip, &[u64::from(signal)], Kind::Exception, TC_KILLPROCESS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::Loader;
    use super::super::vm_backend::mock::MockVcpu;

    const STACK_TOP: u64 = 0x0003_0000;

    fn we_loader() -> Loader {
        let l = Loader::new_mock();
        l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
        // Thread 1 (vCPU 0) has its TIB at TIB_BASE; its 64-bit chain head
        // starts NULL.
        l
    }

    /// Records link and unlink through the 64-bit TIB; a chain walk finds
    /// a record and stops at a loop.
    #[test]
    fn records_link_into_the_64_bit_chain() {
        let l = we_loader();
        let (a, b) = (0x0002_0000u64, 0x0002_0100u64);
        assert_eq!(l.we_set_exception_handler(0, a), NO_ERROR);
        assert_eq!(l.we_set_exception_handler(0, b), NO_ERROR);
        assert_eq!(l.we_chain_head(0), Some(b));
        assert_eq!(l.guest_read::<u64>(b as u32), Some(a), "b's prev is a");
        assert!(l.we_chain_holds(0, a) && l.we_chain_holds(0, u64::MAX) && !l.we_chain_holds(0, 0x0002_0200));
        assert_eq!(l.we_unset_exception_handler(0, b), NO_ERROR);
        assert_eq!(l.we_chain_head(0), Some(a));
        assert_eq!(l.we_set_exception_handler(0, 0x1_0000_0000), ERROR_INVALID_PARAMETER, "above 4 GB");
        // A loop: a's prev is a. The walk ends.
        l.guest_write::<u64>(a as u32, a).unwrap();
        assert!(!l.we_chain_holds(0, 0x0002_0200));
    }

    /// A record in the reservation area links, is called and leaves the
    /// chain as one on the stack does; one that is no memory, or that the
    /// program may not write, is refused with the chain as it was.
    #[test]
    fn a_record_in_the_reservation_area_is_one_like_any_other() {
        let l = we_loader();
        assert!(l.enable_we_pool());
        let mut at = 0u64;
        assert_eq!(l.ext_alloc_mem(0x2000, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { at = v; true }), NO_ERROR);
        // Across two pages: a record is read whole, wherever it lies.
        let (low, far) = (0x0002_0000u64, at + 0xFF8);
        l.write_at::<u64>(GuestPtr::wide(far + XREG_HANDLER), 0x0001_5000).unwrap();
        l.guest_write::<u64>(low as u32 + XREG_HANDLER as u32, 0x0001_6000).unwrap();
        assert_eq!((l.we_set_exception_handler(0, low), l.we_set_exception_handler(0, far)), (NO_ERROR, NO_ERROR));
        assert_eq!((l.we_chain_head(0), l.we_record(far)), (Some(far), Some((low, 0x0001_5000))));
        assert!(l.we_chain_holds(0, low));
        let mut vcpu = MockVcpu::new();
        let frame = [14, 6, 0x0001_1000, 0x0B, 0x246, STACK_TOP - 0x100, 0x13];
        assert!(l.we_fault_to_handlers(&mut vcpu, 0, frame, super::super::we_thread::WeFault::Other));
        let mut r = vcpu.get_regs().unwrap();
        assert_eq!((r.rip, r.rsi), (0x0001_5000, far));
        // It searches on: the record below it is asked next, though the
        // handler let go of its own.
        assert_eq!(l.write_at::<u64>(GuestPtr::wide(far + XREG_PREV), 0), Some(()));
        r.rax = u64::from(XCPT_CONTINUE_SEARCH);
        vcpu.set_regs(&r).unwrap();
        assert_eq!(l.we_handler_returned(&mut vcpu, 0), Returned::Running);
        let r = vcpu.get_regs().unwrap();
        assert_eq!((r.rip, r.rsi), (0x0001_6000, low));
        assert_eq!(l.write_at::<u64>(GuestPtr::wide(far + XREG_PREV), low), Some(()));
        assert_eq!(l.we_unset_exception_handler(0, far), NO_ERROR);
        assert_eq!(l.we_chain_head(0), Some(low));
        for (rec, why) in [(at + 0x2000, "past the block"), (at + 0x1FF8, "half in it"), (u64::MAX - 8, "no address"), (0, "NULL")] {
            assert_eq!(l.we_set_exception_handler(0, rec), ERROR_INVALID_PARAMETER, "{why}");
        }
        assert_eq!(l.ext_set_mem(l.ext_offset(at).unwrap(), 0x1000, PAG_READ), NO_ERROR);
        assert_eq!(l.we_set_exception_handler(0, at), ERROR_INVALID_PARAMETER, "read-only");
        assert_eq!(l.we_chain_head(0), Some(low));
    }

    /// A fault goes to the head's handler, at ring 3 with System V
    /// arguments; its records below the red zone; a continue resumes with
    /// the context the handler changed, its RIP checked.
    #[test]
    fn a_fault_calls_the_handler_and_a_continue_resumes_its_context() {
        let l = we_loader();
        let rec = 0x0002_0000u64;
        l.guest_write::<u64>(rec as u32 + XREG_HANDLER as u32, 0x0001_5000).unwrap();
        assert_eq!(l.we_set_exception_handler(0, rec), NO_ERROR);
        let mut vcpu = MockVcpu::new();
        let frame = [14, 6, 0x0001_1000, 0x0B, 0x246, STACK_TOP - 0x100, 0x13];
        assert!(l.we_fault_to_handlers(&mut vcpu, 0, frame, super::super::we_thread::WeFault::Other));
        let r = vcpu.get_regs().unwrap();
        assert_eq!(r.rip, 0x0001_5000);
        assert_eq!(r.rsi, rec);
        assert!(r.rdi < STACK_TOP - 0x100 - RED_ZONE && (r.rsp + 8).is_multiple_of(16), "below the red zone, aligned for a call");
        assert_eq!(l.guest_read::<u64>(r.rsp as u32), Some(u64::from(XCPT_RET_TRAP)));
        assert_eq!(l.guest_read::<u32>(r.rdi as u32 + report::NUM), Some(XCPT_ACCESS_VIOLATION));
        assert_eq!(l.guest_read::<u64>(r.rdi as u32 + report::ADDRESS), Some(0x0001_1000));
        assert_eq!(l.guest_read::<u64>(r.rdx as u32 + context::RIP), Some(0x0001_1000));
        // The handler moves RIP on and answers XCPT_CONTINUE_EXECUTION.
        l.guest_write::<u64>(r.rdx as u32 + context::RIP, 0x0001_1004).unwrap();
        let mut regs = r;
        regs.rax = u64::from(XCPT_CONTINUE_EXECUTION);
        vcpu.set_regs(&regs).unwrap();
        assert_eq!(l.we_handler_returned(&mut vcpu, 0), Returned::Running);
        let r = vcpu.get_regs().unwrap();
        assert_eq!((r.rip, r.rsp), (0x0001_1004, STACK_TOP - 0x100));
        // A non-canonical RIP is not resumed.
        assert!(l.we_fault_to_handlers(&mut vcpu, 0, frame, super::super::we_thread::WeFault::Other));
        let r = vcpu.get_regs().unwrap();
        l.guest_write::<u64>(r.rdx as u32 + context::RIP, 0x8000_0000_0000_0000).unwrap();
        let mut regs = r;
        regs.rax = u64::from(XCPT_CONTINUE_EXECUTION);
        vcpu.set_regs(&regs).unwrap();
        assert_eq!(l.we_handler_returned(&mut vcpu, 0), Returned::Unhandled { tc: TC_EXCEPTION });
    }

    /// A handler searching on passes to the next record; past the last
    /// one, the exception is unhandled; with no chain there is no call.
    #[test]
    fn a_search_goes_down_the_chain_then_ends() {
        let l = we_loader();
        let mut vcpu = MockVcpu::new();
        let frame = [0, 0, 0x0001_1000, 0x0B, 0x246, STACK_TOP - 0x100, 0x13];
        assert!(!l.we_fault_to_handlers(&mut vcpu, 0, frame, super::super::we_thread::WeFault::Other), "no handler");
        let (a, b) = (0x0002_0000u64, 0x0002_0100u64);
        l.guest_write::<u64>(a as u32 + 8, 0x0001_5000).unwrap();
        l.guest_write::<u64>(b as u32 + 8, 0x0001_6000).unwrap();
        l.we_set_exception_handler(0, a);
        l.we_set_exception_handler(0, b);
        assert!(l.we_fault_to_handlers(&mut vcpu, 0, frame, super::super::we_thread::WeFault::Other));
        assert_eq!(vcpu.get_regs().unwrap().rip, 0x0001_6000, "the head first");
        assert_eq!(l.we_handler_returned(&mut vcpu, 0), Returned::Running);
        assert_eq!(vcpu.get_regs().unwrap().rip, 0x0001_5000, "then the next");
        assert_eq!(l.we_handler_returned(&mut vcpu, 0), Returned::Unhandled { tc: TC_EXCEPTION });
    }

    /// A guard page goes to the handlers as `XCPT_GUARD_PAGE_VIOLATION`
    /// (flags 0, the access and address its parameters), and past the last
    /// handler the thread goes on where it faulted rather than ending; the
    /// stack's bottom is `XCPT_UNABLE_TO_GROW_STACK` (ADR-0180 addendum
    /// part 13).
    #[test]
    fn a_guard_page_reaches_the_handlers_and_goes_on_past_them() {
        use super::super::we_thread::WeFault;
        let l = we_loader();
        let rec = 0x0002_0000u64;
        l.guest_write::<u64>(rec as u32 + XREG_HANDLER as u32, 0x0001_5000).unwrap();
        l.we_set_exception_handler(0, rec);
        let mut vcpu = MockVcpu::new();
        let frame = [14, 2, 0x0001_1000, 0x0B, 0x246, STACK_TOP - 0x100, 0x13];
        assert!(l.we_fault_to_handlers(&mut vcpu, 0, frame, WeFault::Guard { write: true, addr: 0x0004_0000 }));
        let r = vcpu.get_regs().unwrap();
        assert_eq!(l.guest_read::<u32>(r.rdi as u32 + report::NUM), Some(XCPT_GUARD_PAGE_VIOLATION));
        assert_eq!(l.guest_read::<u32>(r.rdi as u32 + report::FLAGS), Some(0));
        assert_eq!(l.guest_read::<u64>(r.rdi as u32 + report::INFO), Some(u64::from(XCPT_WRITE_ACCESS)));
        assert_eq!(l.guest_read::<u64>(r.rdi as u32 + report::INFO + 8), Some(0x0004_0000));
        // The handler searches on: nobody else, so the thread resumes.
        assert_eq!(l.we_handler_returned(&mut vcpu, 0), Returned::Running);
        let r = vcpu.get_regs().unwrap();
        assert_eq!((r.rip, r.rsp), (0x0001_1000, STACK_TOP - 0x100));
        // The stack's bottom: its own exception, unhandled past the chain.
        assert!(l.we_fault_to_handlers(&mut vcpu, 0, frame, WeFault::StackExhausted));
        let r = vcpu.get_regs().unwrap();
        assert_eq!(l.guest_read::<u32>(r.rdi as u32 + report::NUM), Some(XCPT_UNABLE_TO_GROW_STACK));
        assert_eq!(l.we_handler_returned(&mut vcpu, 0), Returned::Unhandled { tc: TC_EXCEPTION });
    }

    /// A #GP with error code 0 at ring 3 from an instruction only ring 0
    /// may run (CLI, MOV CR3 with REX.W) is `XCPT_PRIVILEGED_INSTRUCTION`;
    /// another #GP an access violation, flagged non-continuable; a vector
    /// with no OS/2 exception of its own `XCPT_FATAL_EXCEPTION`, flagged so
    /// too.
    #[test]
    fn privileged_instructions_and_fatal_exceptions_are_told_apart() {
        use super::super::we_thread::WeFault;
        let l = we_loader();
        let rec = 0x0002_0000u64;
        l.guest_write::<u64>(rec as u32 + XREG_HANDLER as u32, 0x0001_5000).unwrap();
        l.we_set_exception_handler(0, rec);
        let num_and_flags = |code: &[u8], vector: u64| {
            l.guest_write_bytes(0x0001_1000, code).unwrap();
            let mut vcpu = MockVcpu::new();
            assert!(l.we_fault_to_handlers(&mut vcpu, 0, [vector, 0, 0x0001_1000, 0x2B, 0x246, STACK_TOP - 0x100, 0x23], WeFault::Other));
            let r = vcpu.get_regs().unwrap();
            let got = (l.guest_read::<u32>(r.rdi as u32 + report::NUM).unwrap(), l.guest_read::<u32>(r.rdi as u32 + report::FLAGS).unwrap());
            l.shared.we_xcpt.lock_or_recover().remove(&0);
            got
        };
        assert_eq!(num_and_flags(&[0xFA, 0x90], 13), (XCPT_PRIVILEGED_INSTRUCTION, 0));
        assert_eq!(num_and_flags(&[0x48, 0x0F, 0x22, 0xD8], 13), (XCPT_PRIVILEGED_INSTRUCTION, 0));
        assert_eq!(num_and_flags(&[0x8B, 0x00], 13), (XCPT_ACCESS_VIOLATION, EH_NONCONTINUABLE));
        assert_eq!(num_and_flags(&[0x90], 18), (XCPT_FATAL_EXCEPTION, EH_NONCONTINUABLE));
    }

    /// A signal for thread 1 of a WE program at ring 3 goes to its handlers
    /// (robustness part 9): `signal_action` names it, the handler gets
    /// `XCPT_SIGNAL` with the signal as its parameter, and continuing
    /// acknowledges it, so the next one can be delivered; nobody to take
    /// one ends the process with `TC_KILLPROCESS`.
    #[test]
    fn a_signal_reaches_a_we_handler_and_a_continue_acknowledges_it() {
        use super::super::signals::SignalAction;
        let l = we_loader();
        let mut vcpu = MockVcpu::new();
        let mut sregs = vcpu.get_sregs().unwrap();
        let (cs, ss) = super::super::we_thread::user_segments(&sregs.cs);
        sregs.cs = cs;
        sregs.ss = ss;
        vcpu.set_sregs(&sregs).unwrap();
        let mut regs = vcpu.get_regs().unwrap();
        regs.rip = 0x0001_1000;
        regs.rsp = STACK_TOP - 0x100;
        vcpu.set_regs(&regs).unwrap();
        l.dos_set_signal_exception_focus(SIG_SETFOCUS, 0);
        l.post_signal(XCPT_SIGNAL_INTR);
        assert!(l.can_take_signal(&vcpu));
        let SignalAction::We(signal) = l.signal_action(&vcpu, 0) else { panic!("not a WE program's signal") };
        assert_eq!(signal, XCPT_SIGNAL_INTR);
        assert!(!l.we_signal_to_handlers(&mut vcpu, 0, signal), "no handler: the default action");
        let rec = 0x0002_0000u64;
        l.guest_write::<u64>(rec as u32 + XREG_HANDLER as u32, 0x0001_5000).unwrap();
        assert_eq!(l.we_set_exception_handler(0, rec), NO_ERROR);
        assert!(l.we_signal_to_handlers(&mut vcpu, 0, signal));
        let r = vcpu.get_regs().unwrap();
        assert_eq!(l.guest_read::<u32>(r.rdi as u32 + report::NUM), Some(XCPT_SIGNAL));
        assert_eq!(l.guest_read::<u64>(r.rdi as u32 + report::INFO), Some(u64::from(XCPT_SIGNAL_INTR)));
        assert_eq!(l.guest_read::<u64>(r.rdx as u32 + context::RIP), Some(0x0001_1000));
        // Held until acknowledged: a second one waits.
        l.post_signal(XCPT_SIGNAL_INTR);
        assert!(!l.shared.threads.signals.lock_or_recover().deliverable());
        let mut regs = r;
        regs.rax = u64::from(XCPT_CONTINUE_EXECUTION);
        vcpu.set_regs(&regs).unwrap();
        assert_eq!(l.we_handler_returned(&mut vcpu, 0), Returned::Running);
        assert_eq!(vcpu.get_regs().unwrap().rip, 0x0001_1000);
        assert!(l.shared.threads.signals.lock_or_recover().deliverable(), "continuing acknowledged it");
        // A search past the last handler: the process ends, TC_KILLPROCESS.
        assert!(l.we_signal_to_handlers(&mut vcpu, 0, signal));
        let mut regs = vcpu.get_regs().unwrap();
        regs.rax = u64::from(XCPT_CONTINUE_SEARCH);
        vcpu.set_regs(&regs).unwrap();
        assert_eq!(l.we_handler_returned(&mut vcpu, 0), Returned::Unhandled { tc: TC_KILLPROCESS });
    }

    /// A thread's handlers are forgotten when its stack is reset for an
    /// exit-list routine (the chain emptied, its calls in progress
    /// dropped); an unwind drops the calls whose records it unwound (a
    /// handler left by longjmp); records never go below the thread's
    /// stack (code review 2026-12-11).
    #[test]
    fn handler_calls_end_with_their_records() {
        let l = we_loader();
        let mut vcpu = MockVcpu::new();
        let rec = 0x0002_0000u64;
        l.guest_write::<u64>(rec as u32 + XREG_HANDLER as u32, 0x0001_5000).unwrap();
        assert_eq!(l.we_set_exception_handler(0, rec), NO_ERROR);
        let frame = [0, 0, 0x0001_1000, 0x0B, 0x246, STACK_TOP - 0x100, 0x13];
        assert!(l.we_fault_to_handlers(&mut vcpu, 0, frame, super::super::we_thread::WeFault::Other));
        assert_eq!(l.shared.we_xcpt.lock_or_recover()[&0].len(), 1);
        // The handler longjmps: DosUnwindException(END_OF_CHAIN) from its
        // frame, its return address at the stack pointer.
        let mut regs = vcpu.get_regs().unwrap();
        regs.rsp -= 0x40;
        l.guest_write::<u64>(regs.rsp as u32, 0x0001_2000).unwrap();
        vcpu.set_regs(&regs).unwrap();
        assert_eq!(l.we_unwind_exception(&mut vcpu, 0, u64::MAX, 0, 0), None);
        assert_eq!(l.shared.we_xcpt.lock_or_recover()[&0].len(), 2, "the unwind's call too");
        assert_eq!(l.we_handler_returned(&mut vcpu, 0), Returned::Running);
        assert_eq!(vcpu.get_regs().unwrap().rip, 0x0001_2000, "back in longjmp");
        assert!(!l.shared.we_xcpt.lock_or_recover().contains_key(&0), "the unwound handler's call is over");
        // An exit routine's reset: the chain is empty, nothing in progress.
        assert_eq!(l.we_set_exception_handler(0, rec), NO_ERROR);
        assert!(l.we_fault_to_handlers(&mut vcpu, 0, frame, super::super::we_thread::WeFault::Other));
        l.we_reset_handlers(0);
        assert_eq!(l.we_chain_head(0), Some(u64::MAX));
        assert!(!l.shared.we_xcpt.lock_or_recover().contains_key(&0));
        // A stack whose bottom is above where the records would go.
        assert_eq!(l.we_set_exception_handler(0, rec), NO_ERROR);
        let pstack = l.we_chain_head_at(0).unwrap() + super::super::we_thread::we_tib::PSTACK;
        l.guest_write::<u64>(pstack, STACK_TOP - 0x110).unwrap();
        assert!(!l.we_fault_to_handlers(&mut vcpu, 0, frame, super::super::we_thread::WeFault::Other), "no room below the stack pointer");
        l.guest_write::<u64>(pstack, STACK_TOP - 0x1000).unwrap();
        assert!(l.we_fault_to_handlers(&mut vcpu, 0, frame, super::super::we_thread::WeFault::Other));
    }
}
