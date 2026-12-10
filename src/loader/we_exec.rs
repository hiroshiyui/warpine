// SPDX-License-Identifier: GPL-3.0-or-later
//
// Running WE programs (ADR-0180): Warpine's 64-bit format (ADR-0179) in
// long mode at ring 3, its memory below 4 GB, calling Warpine through the
// same INT 3 thunks as 32-bit programs with System V arguments.
//
// What it does so far: thread 1 of a console program, the calls in
// `WE_CALLS`; a CPU exception reaches Warpine through WE's 64-bit IDT and
// ends the program as a trap with its report. Not yet (`doc/TODOs.md`,
// "WE"): exception handlers for WE programs; the 64-bit TIB and PIB; more
// threads; callbacks.

use std::sync::atomic::Ordering;

use tracing::{debug, warn};

use super::api_registry;
use super::constants::*;
use super::threads::ThreadEnd;
use super::vm_backend::VcpuBackend;
use super::ApiResult;

/// The System V AMD64 psABI's integer argument registers, in order, as
/// `we_args` takes them: RDI, RSI, RDX, RCX, R8, R9; more arguments are on
/// the stack above the return address.
pub const REGISTER_ARGS: usize = 6;
/// The return address a call pushes: 8 bytes.
const RETURN_ADDRESS_BYTES: u64 = 8;
/// The most arguments a Warpine call takes (`handle_api_call_ex`'s array).
const MAX_ARGS: usize = 10;
/// The exception vectors the IDT holds (`setup_idt`'s stubs).
const EXCEPTION_VECTORS: u32 = 32;
/// A long-mode IDT gate's size.
const GATE_BYTES: u32 = 16;
/// Each exception stub's size (`setup_idt`: `push 0` when the CPU pushes
/// no error code, `push vector`, `int3`; the same bytes in 64-bit mode).
const STUB_BYTES: u32 = 16;
/// A 64-bit interrupt gate at DPL 0, present.
const INTERRUPT_GATE_64: u64 = 0x8E;
/// A 64-bit code descriptor's flags (granularity, long mode): `make_gdt_entry`'s high nibble.
const CODE64_FLAGS: u8 = 0xA0;
/// Ring 0's code descriptor's access byte: present, DPL 0, execute/read.
const KERNEL_CODE_ACCESS: u8 = 0x9B;
/// The words of a WE exception's frame on the ring-0 stack, 8 bytes each:
/// the stub's vector and error code (or 0), then RIP, CS, RFLAGS, RSP and
/// SS as the CPU pushed them.
const FRAME_WORDS: usize = 7;

/// A long-mode interrupt gate to `handler` through code selector
/// `selector`, as its two 8-byte halves (Intel SDM Vol. 3A, 6.14.1): offset
/// 15:0, the selector, IST 0, the type and attributes, offset 31:16; then
/// offset 63:32 and a reserved half.
pub fn long_mode_gate(handler: u64, selector: u16) -> [u64; 2] {
    let low = (handler & 0xFFFF) | (u64::from(selector) << 16) | (INTERRUPT_GATE_64 << 40) | (((handler >> 16) & 0xFFFF) << 48);
    [low, handler >> 32]
}

/// A WE exception's frame (`FRAME_WORDS`), as the crash report shows it:
/// the vector, error code, RIP, CS and RFLAGS (below 4 GB, so 32-bit).
pub fn exception_context(frame: [u64; FRAME_WORDS]) -> super::crash_dump::CrashContext {
    let [vector, error_code, rip, cs, rflags, _rsp, _ss] = frame;
    super::crash_dump::CrashContext::GuestException {
        vector: vector as u32, error_code: error_code as u32, fault_eip: rip as u32,
        fault_cs: cs as u32, fault_eflags: rflags as u32,
    }
}

/// A call WE programs may make (ADR-0180 point 4), as `gen_api
/// gen-we-calls` writes them into `we_calls.rs` from the SDK headers: the
/// registry's name; which of its arguments are pointers (bit i: argument
/// i), checked whole; which point to data laid out otherwise in 64-bit
/// code, NULL only. The others are 32-bit values, whose registers' upper
/// halves the psABI leaves undefined, truncated.
pub(crate) struct WeCall {
    pub module: &'static str,
    pub name: &'static str,
    pub pointers: u16,
    pub null_only: u16,
}

use super::we_calls::WE_CALLS;

/// Why a WE call's arguments were refused.
#[derive(Debug, PartialEq, Eq)]
pub enum ArgError {
    /// Argument `n` is a pointer at or above 4 GB (ADR-0180 point 3).
    PointerAbove4Gb(usize),
    /// Argument `n` points to data whose 64-bit layout is not defined yet:
    /// only NULL is taken.
    LayoutNotYet(usize),
    /// A stack argument could not be read.
    StackUnreadable(usize),
}

/// The 32-bit argument array the registry's handlers take, from a WE
/// call's System V arguments: `registers` (RDI … R9), then `stack(i)` for
/// argument `REGISTER_ARGS + i`. Pointers (`pointers`, bit per argument)
/// must lie below 4 GB, those of `null_only` be NULL; the other values keep
/// their low 32 bits.
pub fn we_args(argc: usize, pointers: u16, null_only: u16, registers: [u64; REGISTER_ARGS],
               stack: impl Fn(usize) -> Option<u64>) -> Result<[u32; MAX_ARGS], ArgError> {
    let mut args = [0u32; MAX_ARGS];
    for (i, slot) in args.iter_mut().enumerate().take(argc.min(MAX_ARGS)) {
        let value = match registers.get(i) {
            Some(&v) => v,
            None => stack(i - REGISTER_ARGS).ok_or(ArgError::StackUnreadable(i))?,
        };
        if pointers & (1 << i) != 0 && value > u64::from(u32::MAX) {
            return Err(ArgError::PointerAbove4Gb(i));
        }
        if null_only & (1 << i) != 0 && value != 0 {
            return Err(ArgError::LayoutNotYet(i));
        }
        *slot = value as u32;
    }
    Ok(args)
}

/// The WE call made at thunk `ordinal`: its registry entry and the table's
/// row, or None for a call WE programs cannot make yet.
fn we_call(ordinal: u32) -> Option<(&'static api_registry::ApiEntry, &'static WeCall)> {
    let entry = api_registry::find(ordinal)?;
    WE_CALLS.iter().find(|c| c.module == entry.module && c.name == entry.name).map(|c| (entry, c))
}

/// What the run loop does after a WE call.
pub(crate) enum WeCallEnd {
    /// The program goes on.
    Continue,
    /// The thread (or the process) ends.
    End(ThreadEnd),
}

impl super::Loader {
    /// Whether this process runs a WE program (ADR-0180).
    pub(crate) fn is_we(&self) -> bool {
        self.shared.we_program.load(Ordering::Relaxed)
    }

    /// Long mode for a WE thread (ADR-0180): 64-bit code at ring 3, the
    /// thread's tables under its PML4 (`cr3`), FS at its TIB as in 32-bit.
    /// The code selector's descriptor is 64-bit in a WE process
    /// (`setup_we_descriptors`); the IDT holds 16-byte gates.
    pub(crate) fn setup_vcpu_segments_64bit(&self, vcpu: &mut dyn VcpuBackend, tib_base: u64, cr3: u32) {
        use super::ring::{user_selector, USER_RING};
        const EFER_LME: u64 = 1 << 8;
        const EFER_LMA: u64 = 1 << 10;
        const CR0_PE: u64 = 1 << 0;
        const CR0_NE: u64 = 1 << 5;
        const CR0_EM: u64 = 1 << 2;
        const CR0_TS: u64 = 1 << 3;
        const CR4_OSFXSR: u64 = 1 << 9;
        const CR4_OSXMMEXCPT: u64 = 1 << 10;
        const CODE_TYPE: u8 = 11; // execute/read, accessed
        const DATA_TYPE: u8 = 3; // read/write, accessed
        let mut sregs = vcpu.get_sregs().expect("WE: the vCPU's special registers");
        let mut cs = sregs.cs.clone();
        cs.base = 0; cs.limit = 0xFFFF_FFFF; cs.g = 1; cs.present = 1; cs.s = 1; cs.type_ = CODE_TYPE;
        cs.l = 1; cs.db = 0; // 64-bit code
        cs.selector = user_selector(0x08); cs.dpl = USER_RING;
        let mut ds = cs.clone();
        ds.type_ = DATA_TYPE; ds.l = 0; ds.db = 1; ds.selector = user_selector(0x10);
        sregs.cs = cs;
        sregs.ds = ds.clone(); sregs.es = ds.clone(); sregs.gs = ds.clone(); sregs.ss = ds.clone();
        // The thread's TIB through the FS window, as for 32-bit threads.
        let mut fs = ds;
        fs.base = u64::from(FS_WINDOW) + (tib_base & 0xFFF); fs.limit = 0xFFF; fs.g = 0; fs.selector = user_selector(0x18);
        sregs.fs = fs;
        sregs.cr0 = ((sregs.cr0 | CR0_PE | CR0_NE) & !CR0_EM & !CR0_TS) | super::paging::CR0_PG | super::paging::CR0_WP;
        sregs.cr4 |= CR4_OSFXSR | CR4_OSXMMEXCPT | super::paging::CR4_PAE;
        sregs.cr3 = u64::from(cr3);
        sregs.efer |= EFER_LME | EFER_LMA | super::paging::EFER_NXE;
        sregs.tr = super::vcpu::task_register();
        sregs.ldt = super::vcpu::ldt_register();
        sregs.gdt_base = u64::from(GDT_BASE);
        sregs.gdt_limit = GDT_SIZE - 1;
        sregs.idt_base = u64::from(IDT_BASE);
        sregs.idt_limit = EXCEPTION_VECTORS * GATE_BYTES - 1;
        vcpu.set_sregs(&sregs).expect("WE: long mode refused by the hypervisor");
    }

    /// WE's descriptors and IDT (ADR-0180 addendum), once a process: the
    /// user and ring-0 code descriptors become 64-bit (a WE process runs no
    /// 32-bit code), and the IDT's gates 16-byte ones to the same stubs.
    fn setup_we_descriptors(&self) {
        use super::ring::{access_byte, USER_RING};
        const USER_CODE: u32 = 0x08;
        let user = Self::make_gdt_entry(0, 0xFFFFF, access_byte(USER_RING, true), CODE64_FLAGS);
        let kernel = Self::make_gdt_entry(0, 0xFFFFF, KERNEL_CODE_ACCESS, CODE64_FLAGS);
        self.system_write::<u64>(GDT_BASE + USER_CODE, user).expect("WE: the GDT");
        self.system_write::<u64>(GDT_BASE + u32::from(KERNEL_CODE_SEL), kernel).expect("WE: the GDT");
        for vector in 0..EXCEPTION_VECTORS {
            let gate = long_mode_gate(u64::from(IDT_HANDLER_BASE + vector * STUB_BYTES), KERNEL_CODE_SEL);
            let at = IDT_BASE + vector * GATE_BYTES;
            self.system_write::<u64>(at, gate[0]).expect("WE: the IDT");
            self.system_write::<u64>(at + 8, gate[1]).expect("WE: the IDT");
        }
    }

    /// A CPU exception in a WE program, at its stub (ring 0): the frame the
    /// CPU left on the thread's ring-0 stack, as a crash report's context;
    /// None when it cannot be read.
    pub(crate) fn we_exception(&self, vcpu: &dyn VcpuBackend) -> Option<super::crash_dump::CrashContext> {
        let rsp = u32::try_from(vcpu.get_regs().ok()?.rsp).ok()?;
        let offset = rsp.checked_sub(RING0_WINDOW).filter(|&o| o as usize + 8 * FRAME_WORDS <= PAGE_SIZE as usize)?;
        let ring0_page = super::paging::ring0_page_of_tlm(super::guest_mem::thread_tlm_backing())?;
        let mut frame = [0u64; FRAME_WORDS];
        for (i, word) in frame.iter_mut().enumerate() {
            *word = self.system_read::<u64>(ring0_page + offset + 8 * i as u32)?;
        }
        Some(exception_context(frame))
    }

    /// Thread 1 of a WE program, at `entry` with its stack top `stack_top`
    /// (ADR-0180): long mode, the stack 16-byte aligned with Warpine's
    /// exit trap as the return address (a return ends the program), and in
    /// RDI, RSI, RDX and RCX what a 32-bit program finds on its stack: the
    /// module handle, 0, the environment and the command line.
    pub(crate) fn create_initial_vcpu_we(&self, entry: u64, stack_top: u64) -> Box<dyn VcpuBackend> {
        let mut vcpu = self.vm.create_vcpu(0).expect("WE: a vCPU");
        self.setup_we_descriptors();
        let Some(cr3) = self.alloc_paging_block_we(TIB_BASE) else {
            tracing::error!("no memory for thread 1's page tables: the program cannot start");
            std::process::exit(1);
        };
        self.setup_vcpu_segments_64bit(&mut *vcpu, u64::from(TIB_BASE), cr3);
        let env = self.guest_read::<u32>(PIB_BASE + PIB_PCHENV_OFFSET).unwrap_or(ENV_ADDR);
        let cmdline = self.guest_read::<u32>(PIB_BASE + PIB_PCHCMD_OFFSET).unwrap_or(ENV_ADDR);
        let rsp = (stack_top & !0xF) - RETURN_ADDRESS_BYTES;
        self.guest_write::<u64>(rsp as u32, u64::from(EXIT_TRAP_ADDR)).expect("WE: the entry stack");
        let mut regs = vcpu.get_regs().expect("WE: the vCPU's registers");
        regs.rip = entry;
        regs.rsp = rsp;
        regs.rflags = 2;
        regs.rdi = u64::from(EXE_MODULE_HANDLE);
        regs.rsi = 0;
        regs.rdx = u64::from(env);
        regs.rcx = u64::from(cmdline);
        vcpu.set_regs(&regs).expect("WE: the vCPU's registers");
        vcpu
    }

    /// A call from a WE program at thunk `ordinal` (ADR-0180 point 4): its
    /// arguments from the registers, the registry's handler, the result in
    /// RAX and a return past the 8-byte return address. A call WE programs
    /// cannot make yet returns `ERROR_INVALID_FUNCTION`; a pointer above
    /// 4 GB, `ERROR_INVALID_PARAMETER`.
    pub(crate) fn we_api_call(&self, vcpu: &mut dyn VcpuBackend, vcpu_id: u32, ordinal: u32) -> WeCallEnd {
        let (Ok(regs), Ok(upper)) = (vcpu.get_regs(), vcpu.get_upper_regs()) else {
            warn!("[VCPU {vcpu_id}] WE call {ordinal}: the registers cannot be read");
            return WeCallEnd::End(ThreadEnd::Process);
        };
        let result = match we_call(ordinal) {
            None => {
                warn!("[VCPU {vcpu_id}] WE call {ordinal} ({}) is not available to 64-bit programs yet",
                      super::api_trace::ordinal_to_name(ordinal));
                ApiResult::Normal(ERROR_INVALID_FUNCTION)
            }
            Some((entry, call)) => {
                let registers = [regs.rdi, regs.rsi, regs.rdx, regs.rcx, upper[0], upper[1]];
                let stack = |i: usize| u32::try_from(regs.rsp + RETURN_ADDRESS_BYTES * (1 + i as u64)).ok()
                    .and_then(|at| self.guest_read::<u64>(at));
                match we_args(usize::from(entry.argc), call.pointers, call.null_only, registers, stack) {
                    Ok(args) => {
                        debug!("[VCPU {vcpu_id}] WE {}({:?})", entry.name, &args[..usize::from(entry.argc).min(MAX_ARGS)]);
                        (entry.handler)(self, vcpu, vcpu_id, args)
                    }
                    Err(e) => {
                        warn!("[VCPU {vcpu_id}] WE {}: {e:?}", entry.name);
                        ApiResult::Normal(ERROR_INVALID_PARAMETER)
                    }
                }
            }
        };
        match result {
            ApiResult::Normal(rc) => {
                let Ok(mut regs) = vcpu.get_regs() else { return WeCallEnd::End(ThreadEnd::Process) };
                let Some(ret) = u32::try_from(regs.rsp).ok().and_then(|at| self.guest_read::<u64>(at)) else {
                    warn!("[VCPU {vcpu_id}] WE call {ordinal}: the return address cannot be read");
                    self.end_process(TC_TRAP);
                    return WeCallEnd::End(ThreadEnd::Process);
                };
                regs.rax = u64::from(rc);
                regs.rip = ret;
                regs.rsp += RETURN_ADDRESS_BYTES;
                if vcpu.set_regs(&regs).is_err() { return WeCallEnd::End(ThreadEnd::Process); }
                WeCallEnd::Continue
            }
            ApiResult::ExitThread(rc) => WeCallEnd::End(ThreadEnd::Thread(rc)),
            ApiResult::ExitProcess(rc) => {
                // No exit lists for WE programs yet.
                if !self.exit_on_thread_1(vcpu_id, rc) {
                    self.end_process(rc);
                }
                WeCallEnd::End(ThreadEnd::Process)
            }
            _ => {
                warn!("[VCPU {vcpu_id}] WE call {ordinal} asked for a 32-bit callback: not for WE programs yet");
                self.end_process(TC_TRAP);
                WeCallEnd::End(ThreadEnd::Process)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Registers in order, then the stack; pointers whole, values
    /// truncated (their upper halves are undefined in the psABI).
    #[test]
    fn arguments_come_from_registers_then_the_stack() {
        let regs = [0xDEAD_0000_0000_0001, 0x0000_0000_0040_1000, 3, 4, 5, 6];
        let stack = |i: usize| Some(100 + i as u64);
        let a = we_args(8, 0b10, 0, regs, stack).expect("valid");
        assert_eq!(&a[..8], &[1, 0x0040_1000, 3, 4, 5, 6, 100, 101]);
        assert_eq!(a[8..], [0, 0], "past argc: zero");
    }

    /// A pointer at or above 4 GB is refused, never truncated; a value
    /// there is only truncated.
    #[test]
    fn pointers_above_4_gb_are_refused() {
        let regs = [1 << 32, 0, 0, 0, 0, 0];
        assert_eq!(we_args(2, 0b01, 0, regs, |_| None), Err(ArgError::PointerAbove4Gb(0)));
        assert_eq!(we_args(2, 0b10, 0, regs, |_| None).expect("a value")[0], 0);
        assert_eq!(we_args(7, 0b100_0000, 0, [0; 6], |_| Some(u64::from(u32::MAX) + 1)), Err(ArgError::PointerAbove4Gb(6)));
        assert_eq!(we_args(7, 0, 0, [0; 6], |_| None), Err(ArgError::StackUnreadable(6)));
    }

    /// A pointer to data whose 64-bit layout is not defined yet passes only
    /// as NULL.
    #[test]
    fn layout_dependent_pointers_pass_only_as_null() {
        assert!(we_args(2, 0, 0b10, [7, 0, 0, 0, 0, 0], |_| None).is_ok(), "NULL");
        assert_eq!(we_args(2, 0, 0b10, [7, 0x1000, 0, 0, 0, 0], |_| None), Err(ArgError::LayoutNotYet(1)));
    }

    /// A long-mode gate: the handler's offset split around the selector and
    /// type, its upper half in the second word (Intel SDM Vol. 3A, 6.14.1).
    #[test]
    fn long_mode_gates_hold_the_whole_offset() {
        let [low, high] = long_mode_gate(0x0001_2345_6789_ABCD, 0x1030);
        assert_eq!(low & 0xFFFF, 0xABCD);
        assert_eq!((low >> 16) & 0xFFFF, 0x1030, "the selector");
        assert_eq!((low >> 32) & 0x7, 0, "IST 0");
        assert_eq!((low >> 40) & 0xFF, 0x8E, "a present 64-bit interrupt gate at DPL 0");
        assert_eq!(low >> 48, 0x6789);
        assert_eq!(high, 0x0001_2345);
    }

    /// A WE thread's block: its TSS holds an 8-byte RSP0 (the 32-bit
    /// ESP0 and SS0 replaced), and its CR3 page is a PML4 leading to its
    /// PDPT; the process's code descriptors are 64-bit and its IDT 16-byte
    /// gates to the stubs.
    #[test]
    fn a_we_thread_gets_long_mode_tables_and_a_64_bit_tss() {
        let l = crate::loader::Loader::new_mock();
        let cr3 = l.alloc_paging_block_we(TIB_BASE).expect("a block");
        let base = crate::loader::paging::block_of_cr3(u64::from(cr3)).expect("its block");
        const RING0_PAGE: u32 = 3 * PAGE_SIZE;
        assert_eq!(l.system_read::<u64>(base + RING0_PAGE + TSS_ESP0_OFFSET), Some(u64::from(RING0_STACK_TOP)));
        let pml4 = l.system_read::<u64>(cr3).expect("the PML4");
        assert_eq!(pml4 & 0x7, 0x7, "present, writable, user");
        l.setup_we_descriptors();
        let code = l.system_read::<u64>(GDT_BASE + 0x08).expect("the user code descriptor");
        assert_eq!((code >> 53) & 1, 1, "L: 64-bit code");
        assert_eq!((code >> 54) & 1, 0, "D clear, as long mode wants");
        let gate = [l.system_read::<u64>(IDT_BASE + 14 * GATE_BYTES).unwrap(), l.system_read::<u64>(IDT_BASE + 14 * GATE_BYTES + 8).unwrap()];
        assert_eq!(gate, long_mode_gate(u64::from(IDT_HANDLER_BASE + 14 * STUB_BYTES), KERNEL_CODE_SEL), "#PF's gate");
    }

    /// The frame's words become the report's vector, error code and RIP.
    #[test]
    fn an_exception_frame_is_read_as_the_cpu_pushed_it() {
        let ctx = exception_context([14, 6, 0x0001_0040, 0x0B, 0x246, 0x0003_FF00, 0x13]);
        assert!(matches!(ctx, crate::loader::crash_dump::CrashContext::GuestException {
            vector: 14, error_code: 6, fault_eip: 0x0001_0040, fault_cs: 0x0B, fault_eflags: 0x246 }));
    }

    /// WE's calls are the registry's, by name; others are not available.
    #[test]
    fn we_calls_are_found_through_the_registry() {
        let write = api_registry::find_by_module_and_name("DOSCALLS", "DosWrite").expect("DosWrite");
        let (entry, call) = we_call(write).expect("a WE call");
        assert_eq!((entry.name, entry.argc, call.pointers, call.null_only), ("DosWrite", 4, 0b1010, 0));
        let thread = api_registry::find_by_module_and_name("DOSCALLS", "DosCreateThread").expect("DosCreateThread");
        assert!(we_call(thread).is_none(), "a function pointer: no callbacks into WE code yet");
    }

    /// No registry handler that reads the caller's registers or stack
    /// itself (`|l,v,…|`) serves WE programs: `gen_api`'s `VCPU_HANDLERS`
    /// leaves each out of the generated table.
    #[test]
    fn handlers_reading_the_vcpu_are_not_we_calls() {
        let source = include_str!("api_registry.rs");
        let mut found = 0;
        for (i, _) in source.match_indices("handler: |l,v,") {
            let before = &source[..i];
            let name = before.rsplit_once("name: \"").and_then(|(_, n)| n.split_once('"')).map(|(n, _)| n).expect("its name");
            assert!(!WE_CALLS.iter().any(|c| c.name == name), "{name} reads the vCPU");
            found += 1;
        }
        assert!(found >= 7, "the handlers that read the vCPU are found ({found})");
    }
}
