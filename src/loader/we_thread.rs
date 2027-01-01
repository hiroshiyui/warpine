// SPDX-License-Identifier: GPL-3.0-or-later
//
// A WE thread's set-up (ADR-0180): long mode at ring 3 with its
// descriptors, its 64-bit IDT and TSS, the 64-bit TIB and PIB written
// beside Warpine's 32-bit ones, and what a CPU exception's frame says
// (`we_fault_kind`, `we_resume`; the program's handlers are `we_xcpt.rs`).
// The calls a WE program makes are `we_exec.rs`.

use tracing::warn;

use super::guest_ptr::GuestPtr;
use super::constants::*;
use super::mutex_ext::MutexExt;
use super::vm_backend::VcpuBackend;

/// What a WE program's exception is to Warpine (`Loader::we_fault_kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WeFault {
    /// Settled: the program goes on where it faulted.
    Settled,
    /// A guard page, its guard now gone: `XCPT_GUARD_PAGE_VIOLATION`,
    /// which with no handler goes on where it faulted.
    Guard { write: bool, addr: u64 },
    /// The stack's bottom pages, committed now: `XCPT_UNABLE_TO_GROW_STACK`.
    StackExhausted,
    /// Anything else: the exception for its vector.
    Other,
}

/// The return address a call pushes: 8 bytes.
pub(super) const RETURN_ADDRESS_BYTES: u64 = 8;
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
pub(crate) const FRAME_WORDS: usize = 7;

/// WE's 64-bit TIB and PIB (ADR-0180 point 5): written beside Warpine's
/// 32-bit ones, which stay its records, from them; the TIB `WE_TIB_OFFSET`
/// past the thread's 32-bit TIB (its TIB2, the same in both models, shared),
/// the PIB `WE_PIB_OFFSET` past the 32-bit PIB. The members' offsets
/// follow from the psABI's rules (pointers 8 bytes, ULONG 4, natural
/// alignment), as the SDK's own `TIB` and `PIB` lay out for x86-64.
pub const WE_TIB_OFFSET: u32 = 0x80;
pub const WE_PIB_OFFSET: u32 = 0x40;
pub(crate) mod we_tib {
    pub const PEXCHAIN: u32 = 0x00;
    pub const PSTACK: u32 = 0x08;
    pub const PSTACKLIMIT: u32 = 0x10;
    pub const PTIB2: u32 = 0x18;
    pub const VERSION: u32 = 0x20;
    pub const ORDINAL: u32 = 0x24;
}
mod we_pib {
    pub const PID: u32 = 0x00;
    pub const PPID: u32 = 0x04;
    pub const HMTE: u32 = 0x08;
    pub const PCHCMD: u32 = 0x10;
    pub const PCHENV: u32 = 0x18;
    pub const STATUS: u32 = 0x20;
    pub const TYPE: u32 = 0x24;
}
/// The 32-bit TIB's members (`tib_pstack` … `tib_ordinal`) and PIB's, by
/// their offsets there.
const TIB32_PSTACK: u32 = 0x04;
const TIB32_PSTACKLIMIT: u32 = 0x08;
const TIB32_VERSION: u32 = 0x10;
const TIB32_ORDINAL: u32 = 0x14;
const PIB32_HMTE: u32 = 0x08;
const PIB32_STATUS: u32 = 0x14;
const PIB32_TYPE: u32 = 0x18;

/// A long-mode interrupt gate to `handler` through code selector
/// `selector`, as its two 8-byte halves (Intel SDM Vol. 3A, 6.14.1): offset
/// 15:0, the selector, IST 0, the type and attributes, offset 31:16; then
/// offset 63:32 and a reserved half.
pub fn long_mode_gate(handler: u64, selector: u16) -> [u64; 2] {
    let low = (handler & 0xFFFF) | (u64::from(selector) << 16) | (INTERRUPT_GATE_64 << 40) | (((handler >> 16) & 0xFFFF) << 48);
    [low, handler >> 32]
}

/// A WE thread's code and data segments at ring 3 (from `template`, a
/// segment state to fill): 64-bit code, flat data.
pub(crate) fn user_segments(template: &super::vm_backend::GuestSegment) -> (super::vm_backend::GuestSegment, super::vm_backend::GuestSegment) {
    use super::ring::{user_selector, USER_RING};
    const CODE_TYPE: u8 = 11; // execute/read, accessed
    const DATA_TYPE: u8 = 3; // read/write, accessed
    let mut cs = template.clone();
    cs.base = 0; cs.limit = 0xFFFF_FFFF; cs.g = 1; cs.present = 1; cs.s = 1; cs.type_ = CODE_TYPE;
    cs.l = 1; cs.db = 0; // 64-bit code
    cs.selector = user_selector(0x08); cs.dpl = USER_RING;
    let mut ds = cs.clone();
    ds.type_ = DATA_TYPE; ds.l = 0; ds.db = 1; ds.selector = user_selector(0x10);
    (cs, ds)
}

/// A WE exception's frame (`FRAME_WORDS`), as the crash report shows it:
/// the vector, error code, RIP, CS and RFLAGS (below 4 GB, so 32-bit).
pub fn exception_context(frame: [u64; FRAME_WORDS]) -> super::crash_dump::CrashContext {
    let [vector, error_code, rip, cs, rflags, rsp, _ss] = frame;
    // A fault above 4 GB (a jump there): the 64-bit values, not cut.
    if rip > u64::from(u32::MAX) {
        return super::crash_dump::CrashContext::UnhandledVmexit {
            description: format!("CPU exception #{vector} at RIP {rip:#018x} (RSP {rsp:#018x}, RFLAGS {rflags:#x}, error code {error_code:#x})"),
        };
    }
    super::crash_dump::CrashContext::GuestException {
        vector: vector as u32, error_code: error_code as u32, fault_eip: rip as u32,
        fault_cs: cs as u32, fault_eflags: rflags as u32,
    }
}

impl super::Loader {
    /// Long mode for a WE thread (ADR-0180): 64-bit code at ring 3, the
    /// thread's tables under its PML4 (`cr3`), FS at `fs_base`
    /// (`start_thread_locals`).
    /// The code selector's descriptor is 64-bit in a WE process
    /// (`setup_we_descriptors`); the IDT holds 16-byte gates.
    pub(crate) fn setup_vcpu_segments_64bit(&self, vcpu: &mut dyn VcpuBackend, fs_base: u64, cr3: u32) {
        use super::ring::user_selector;
        const EFER_LME: u64 = 1 << 8;
        const EFER_LMA: u64 = 1 << 10;
        const CR0_PE: u64 = 1 << 0;
        const CR0_NE: u64 = 1 << 5;
        const CR0_EM: u64 = 1 << 2;
        const CR0_TS: u64 = 1 << 3;
        const CR4_OSFXSR: u64 = 1 << 9;
        const CR4_OSXMMEXCPT: u64 = 1 << 10;
        const CR4_OSXSAVE: u64 = 1 << 18;
        // The instruction sets the host can give (AVX's state through
        // XSAVE among them), before CR4 names XSAVE (ADR-0180 addendum,
        // robustness part 2), and physical addresses as wide as the
        // process's frames need (ADR-0242).
        let xcr0 = vcpu.enable_we_cpu(self.we_phys_bits()).unwrap_or_else(|e| {
            warn!("a WE vCPU keeps the baseline CPU: {e}");
            0
        });
        let mut sregs = vcpu.get_sregs().expect("WE: the vCPU's special registers");
        let (cs, ds) = user_segments(&sregs.cs);
        sregs.cs = cs;
        sregs.ds = ds.clone(); sregs.es = ds.clone(); sregs.gs = ds.clone(); sregs.ss = ds.clone();
        let mut fs = ds;
        fs.base = fs_base;
        fs.limit = 0xFFF; fs.g = 0; fs.selector = user_selector(0x18);
        sregs.fs = fs;
        sregs.cr0 = ((sregs.cr0 | CR0_PE | CR0_NE) & !CR0_EM & !CR0_TS) | super::paging::CR0_PG | super::paging::CR0_WP;
        sregs.cr4 |= CR4_OSFXSR | CR4_OSXMMEXCPT | super::paging::CR4_PAE;
        if xcr0 != 0 { sregs.cr4 |= CR4_OSXSAVE; }
        sregs.cr3 = u64::from(cr3);
        sregs.efer |= EFER_LME | EFER_LMA | super::paging::EFER_NXE;
        sregs.tr = super::vcpu::task_register();
        sregs.ldt = super::vcpu::ldt_register();
        sregs.gdt_base = u64::from(GDT_BASE);
        sregs.gdt_limit = GDT_SIZE - 1;
        sregs.idt_base = u64::from(IDT_BASE);
        sregs.idt_limit = EXCEPTION_VECTORS * GATE_BYTES - 1;
        vcpu.set_sregs(&sregs).expect("WE: long mode refused by the hypervisor");
        if xcr0 != 0 && let Err(e) = vcpu.set_xcr0(xcr0) {
            warn!("a WE vCPU's XCR0 was refused: {e}");
        }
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

    /// The 64-bit TIB (its 32-bit one at `tib`) and PIB of a thread that
    /// starts: no registration record in its chain yet. Later writes leave
    /// the chain's head alone, which is the program's (round forty-one:
    /// each `DosGetInfoBlocks` forgot the thread's handlers).
    #[must_use]
    pub(crate) fn start_we_info_blocks(&self, tib: u32) -> bool {
        tib.checked_add(WE_TIB_OFFSET + we_tib::PEXCHAIN).is_some_and(|at| self.guest_write::<u64>(at, 0).is_some())
            && self.write_we_info_blocks(tib).is_some()
    }

    /// Write a WE thread's 64-bit TIB and the process's 64-bit PIB from the
    /// 32-bit ones (the thread's TIB at `tib`): where they are, or None when
    /// they cannot be written.
    fn write_we_info_blocks(&self, tib: u32) -> Option<(u32, u32)> {
        let read = |at: u32| self.guest_read::<u32>(at).unwrap_or(0);
        let we_tib = tib.checked_add(WE_TIB_OFFSET)?;
        let we_pib = PIB_BASE + WE_PIB_OFFSET;
        let wide = |at: u32, v: u32| self.guest_write::<u64>(at, u64::from(v));
        let narrow = |at: u32, v: u32| self.guest_write::<u32>(at, v);
        wide(we_tib + we_tib::PSTACK, read(tib + TIB32_PSTACK))?;
        wide(we_tib + we_tib::PSTACKLIMIT, read(tib + TIB32_PSTACKLIMIT))?;
        wide(we_tib + we_tib::PTIB2, read(tib + TIB_PTIB2_OFFSET))?;
        narrow(we_tib + we_tib::VERSION, read(tib + TIB32_VERSION))?;
        narrow(we_tib + we_tib::ORDINAL, read(tib + TIB32_ORDINAL))?;
        narrow(we_pib + we_pib::PID, read(PIB_BASE + PIB_PID_OFFSET))?;
        narrow(we_pib + we_pib::PPID, read(PIB_BASE + PIB_PPID_OFFSET))?;
        narrow(we_pib + we_pib::HMTE, read(PIB_BASE + PIB32_HMTE))?;
        wide(we_pib + we_pib::PCHCMD, read(PIB_BASE + PIB_PCHCMD_OFFSET))?;
        wide(we_pib + we_pib::PCHENV, read(PIB_BASE + PIB_PCHENV_OFFSET))?;
        narrow(we_pib + we_pib::STATUS, read(PIB_BASE + PIB32_STATUS))?;
        narrow(we_pib + we_pib::TYPE, read(PIB_BASE + PIB32_TYPE))?;
        Some((we_tib, we_pib))
    }

    /// `DosGetInfoBlocks(PTIB *pptib, PPIB *pppib)` for a WE program: the
    /// 64-bit TIB and PIB, written afresh, their addresses in the 8-byte
    /// places the arguments point to (either may be NULL).
    pub(super) fn we_get_info_blocks(&self, pptib: u64, pppib: u64) -> u32 {
        // The places wherever the program has them, the reservation area
        // too; both checked before either is written.
        let places = [pptib, pppib].map(GuestPtr::wide);
        if places.iter().any(|&p| !p.is_null() && !self.output_ok_at(p, 8)) { return ERROR_INVALID_PARAMETER; }
        let tib = match super::guest_mem::thread_tib() { 0 => TIB_BASE, t => t };
        let Some((we_tib, we_pib)) = self.write_we_info_blocks(tib) else { return ERROR_INVALID_PARAMETER };
        for (place, value) in places.into_iter().zip([we_tib, we_pib]) {
            if !place.is_null() && self.write_at::<u64>(place, u64::from(value)).is_none() {
                return ERROR_INVALID_PARAMETER;
            }
        }
        NO_ERROR
    }

    /// A CPU exception in a WE program, at its stub (ring 0): the frame the
    /// CPU left on the thread's ring-0 stack (`FRAME_WORDS`); None when it
    /// cannot be read.
    pub(crate) fn we_exception_frame(&self, vcpu: &dyn VcpuBackend) -> Option<[u64; FRAME_WORDS]> {
        let rsp = self.we_lower(vcpu.get_regs().ok()?.rsp)?;
        let offset = rsp.checked_sub(RING0_WINDOW).filter(|&o| o as usize + 8 * FRAME_WORDS <= PAGE_SIZE as usize)?;
        let ring0_page = super::paging::ring0_page_of_tlm(super::guest_mem::thread_tlm_backing())?;
        let mut frame = [0u64; FRAME_WORDS];
        for (i, word) in frame.iter_mut().enumerate() {
            *word = self.system_read::<u64>(ring0_page + offset + 8 * i as u32)?;
        }
        Some(frame)
    }

    /// What a WE program's exception (`frame`) is to Warpine, as for
    /// 32-bit programs (ADR-0114): settled when a TLB held older entries
    /// for the page or another thread allocated it just now (the program
    /// goes on); a guard page, now without its guard, or a thread's stack
    /// reaching its bottom pages (ADR-0180 addendum part 13: to the
    /// handlers, as `XCPT_GUARD_PAGE_VIOLATION` and
    /// `XCPT_UNABLE_TO_GROW_STACK`); anything else.
    pub(crate) fn we_fault_kind(&self, vcpu: &dyn VcpuBackend, frame: [u64; FRAME_WORDS]) -> WeFault {
        let [vector, error_code, ..] = frame;
        if vector != u64::from(PAGE_FAULT_VECTOR) { return WeFault::Other; }
        let Ok(sregs) = vcpu.get_sregs() else { return WeFault::Other };
        let error = error_code as u32;
        let (write, fetch) = (error & PF_ERROR_WRITE != 0, error & PF_ERROR_FETCH != 0);
        // Memory past 4 GB (ADR-0203 addendum): its own page states.
        if let Some(off) = self.ext_offset(sregs.cr2) {
            return match self.ext_fault(off, write, fetch) {
                Some(super::vmem::FaultKind::Retry) => WeFault::Settled,
                Some(super::vmem::FaultKind::Guard) => WeFault::Guard { write, addr: sregs.cr2 },
                _ => WeFault::Other,
            };
        }
        let Some(addr) = self.we_lower(sregs.cr2) else { return WeFault::Other };
        match self.page_fault_kind(addr, write, fetch) {
            Some(super::vmem::FaultKind::Retry) => WeFault::Settled,
            Some(super::vmem::FaultKind::Guard) => WeFault::Guard { write, addr: sregs.cr2 },
            Some(super::vmem::FaultKind::StackExhausted) => WeFault::StackExhausted,
            None if error & PF_ERROR_PRESENT == 0 && self.allocated_and_present(addr) => WeFault::Settled,
            _ => WeFault::Other,
        }
    }

    /// Go on where a WE program's exception (`frame`) happened: its RIP,
    /// RSP and RFLAGS, its ring-3 code and stack segments; the other
    /// registers are as the exception left them.
    pub(crate) fn we_resume(&self, vcpu: &mut dyn VcpuBackend, frame: [u64; FRAME_WORDS]) -> bool {
        let [_vector, _error, rip, _cs, rflags, rsp, _ss] = frame;
        let (Ok(mut regs), Ok(mut sregs)) = (vcpu.get_regs(), vcpu.get_sregs()) else { return false };
        regs.rip = rip;
        regs.rsp = rsp;
        regs.rflags = super::ring::guest_eflags(rflags as u32);
        let (cs, ds) = user_segments(&sregs.cs);
        sregs.cs = cs;
        sregs.ss = ds;
        vcpu.set_regs(&regs).is_ok() && vcpu.set_sregs(&sregs).is_ok()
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
        let Some(fs_base) = self.start_thread_locals(TIB_BASE) else {
            tracing::error!("no memory for thread 1's thread-local variables: the program cannot start");
            std::process::exit(1);
        };
        self.setup_vcpu_segments_64bit(&mut *vcpu, fs_base, cr3);
        if !self.start_we_info_blocks(TIB_BASE) {
            tracing::error!("the 64-bit TIB and PIB cannot be written: the program cannot start");
            std::process::exit(1);
        }
        let env = self.guest_read::<u32>(PIB_BASE + PIB_PCHENV_OFFSET).unwrap_or(ENV_ADDR);
        let cmdline = self.guest_read::<u32>(PIB_BASE + PIB_PCHCMD_OFFSET).unwrap_or(ENV_ADDR);
        let rsp = (stack_top & !0xF) - RETURN_ADDRESS_BYTES;
        if self.guest_write::<u64>(rsp as u32, u64::from(EXIT_TRAP_ADDR)).is_none() {
            tracing::error!("the program's stack cannot be written: the program cannot start");
            std::process::exit(1);
        }
        let mut regs = vcpu.get_regs().expect("WE: the vCPU's registers");
        regs.rip = entry;
        regs.rsp = rsp;
        regs.rflags = 2;
        regs.rdi = u64::from(EXE_MODULE_HANDLE);
        regs.rsi = 0;
        regs.rdx = u64::from(env);
        regs.rcx = u64::from(cmdline);
        // The WE DLLs the program imports initialize first (ADR-0198): it
        // starts in WARPINE.6, which calls their _DLL_InitTerm and returns
        // to the entry point with these registers, as a 32-bit program's
        // start does with its entry stack.
        if self.shared.dll_mgr.lock_or_recover().has_pending_init() {
            let start = rsp - RETURN_ADDRESS_BYTES;
            if self.guest_write::<u64>(start as u32, entry).is_none() {
                tracing::error!("the program's stack cannot be written: the program cannot start");
                std::process::exit(1);
            }
            regs.rsp = start;
            regs.rip = MAGIC_API_BASE + u64::from(WARPINE_BASE + WRP_START_PROCESS);
        }
        vcpu.set_regs(&regs).expect("WE: the vCPU's registers");
        vcpu
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::we_args::is_canonical;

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

    /// The 64-bit TIB and PIB carry the 32-bit ones' values at ADR-0180's
    /// offsets; DosGetInfoBlocks puts their addresses in 8-byte places.
    #[test]
    fn we_info_blocks_are_widened_from_the_32_bit_ones() {
        let l = crate::loader::Loader::new_mock();
        l.guest_write::<u32>(TIB_BASE + TIB32_PSTACK, 0x0003_0000).unwrap();
        l.guest_write::<u32>(TIB_BASE + TIB32_PSTACKLIMIT, 0x0004_0000).unwrap();
        l.guest_write::<u32>(TIB_BASE + TIB_PTIB2_OFFSET, TIB_BASE + 0x40).unwrap();
        l.guest_write::<u32>(PIB_BASE + PIB_PID_OFFSET, 42).unwrap();
        l.guest_write::<u32>(PIB_BASE + PIB_PCHCMD_OFFSET, 0x0005_0000).unwrap();
        let (tib, pib) = l.write_we_info_blocks(TIB_BASE).expect("written");
        assert_eq!((tib, pib), (TIB_BASE + WE_TIB_OFFSET, PIB_BASE + WE_PIB_OFFSET));
        assert_eq!(l.guest_read::<u64>(tib + we_tib::PSTACK), Some(0x0003_0000));
        assert_eq!(l.guest_read::<u64>(tib + we_tib::PSTACKLIMIT), Some(0x0004_0000));
        assert_eq!(l.guest_read::<u64>(tib + we_tib::PTIB2), Some(u64::from(TIB_BASE + 0x40)));
        assert_eq!(l.guest_read::<u32>(pib + we_pib::PID), Some(42));
        assert_eq!(l.guest_read::<u64>(pib + we_pib::PCHCMD), Some(0x0005_0000));
        // The places a WE program passes are 8 bytes; NULL is skipped, a
        // place above 4 GB refused.
        let places = 0x0006_0000u32;
        l.guest_write::<u64>(places, u64::MAX).unwrap();
        assert_eq!(l.we_get_info_blocks(u64::from(places), 0), NO_ERROR);
        assert_eq!(l.guest_read::<u64>(places), Some(u64::from(tib)), "the upper half cleared");
        assert_eq!(l.we_get_info_blocks(1 << 32, 0), ERROR_INVALID_PARAMETER);
        // The thread's handlers stay in their chain; a thread that starts
        // has none, whoever had its TIB before.
        assert_eq!(l.we_set_exception_handler(0, 0x0007_0000), NO_ERROR);
        assert_eq!(l.we_get_info_blocks(u64::from(places), 0), NO_ERROR);
        assert_eq!(l.guest_read::<u64>(tib + we_tib::PEXCHAIN), Some(0x0007_0000));
        assert!(l.start_we_info_blocks(TIB_BASE));
        assert_eq!(l.guest_read::<u64>(tib + we_tib::PEXCHAIN), Some(0));
        // The 64-bit blocks fit before what follows the 32-bit ones.
        const { assert!(WE_TIB_OFFSET + we_tib::ORDINAL + 4 <= 0x100 && WE_PIB_OFFSET >= 0x1C) };
    }

    /// Resuming after a settled fault: RIP, RSP and RFLAGS from the frame
    /// (RFLAGS limited to what a program may set), the ring-3 64-bit code
    /// and stack segments back.
    #[test]
    fn a_settled_fault_resumes_where_it_happened() {
        use crate::loader::vm_backend::mock::MockVcpu;
        let l = crate::loader::Loader::new_mock();
        let mut vcpu = MockVcpu::new();
        assert!(l.we_resume(&mut vcpu, [14, 6, 0x0001_1CCD, 0x0B, 0x0001_0246, 0x0003_EFF8, 0x13]));
        let regs = vcpu.get_regs().unwrap();
        assert_eq!((regs.rip, regs.rsp), (0x0001_1CCD, 0x0003_EFF8));
        assert_eq!(regs.rflags, crate::loader::ring::guest_eflags(0x0001_0246));
        let sregs = vcpu.get_sregs().unwrap();
        assert_eq!((sregs.cs.l, sregs.cs.db, sregs.cs.dpl), (1, 0, crate::loader::ring::USER_RING));
        assert_eq!(sregs.ss.selector & 3, 3, "the ring-3 stack");
    }

    /// The frame's words become the report's vector, error code and RIP.
    #[test]
    fn an_exception_frame_is_read_as_the_cpu_pushed_it() {
        let ctx = exception_context([14, 6, 0x0001_0040, 0x0B, 0x246, 0x0003_FF00, 0x13]);
        assert!(matches!(ctx, crate::loader::crash_dump::CrashContext::GuestException {
            vector: 14, error_code: 6, fault_eip: 0x0001_0040, fault_cs: 0x0B, fault_eflags: 0x246 }));
    }

    /// Registers in order, then the stack; pointers whole, values
    /// truncated (their upper halves are undefined in the psABI).
    /// A fault above 4 GB keeps its 64-bit address in the report.
    #[test]
    fn a_fault_above_4_gb_is_reported_whole() {
        use super::super::crash_dump::CrashContext;
        let high = exception_context([14, 0x10, 0x1_2345_6789, 0x0B, 0x202, 0x7_0000, 0x13]);
        assert!(matches!(high, CrashContext::UnhandledVmexit { ref description } if description.contains("0x0000000123456789")), "{high:?}");
        assert!(matches!(exception_context([14, 4, 0x1_0000, 0x0B, 0x202, 0x7_0000, 0x13]), CrashContext::GuestException { fault_eip: 0x1_0000, .. }));
        assert!(is_canonical(0x7FFF_FFFF_FFFF) && is_canonical(0xFFFF_8000_0000_0000) && !is_canonical(0x8000_0000_0000_0000));
    }
}
