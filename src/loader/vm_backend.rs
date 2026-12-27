// SPDX-License-Identifier: GPL-3.0-or-later
//
// Virtualization backend abstraction.
//
// Defines the `VmBackend` and `VcpuBackend` traits along with the portable
// register/segment types they operate on.  All KVM-specific code lives in
// `kvm_backend.rs`; this module is hypervisor-agnostic.

// ── Exit reason ─────────────────────────────────────────────────────────────

/// Normalized VM-exit reason returned by [`VcpuBackend::run`].
///
/// Covers only the cases that `run_vcpu` actually handles.  Unrecognised
/// exits are reported as [`VmExit::Other`] so the loop can log and terminate
/// without knowing every possible hypervisor-specific exit code.
/// `VmExit::Debug`'s vector of a single step or debug-register stop.
pub const DB_VECTOR: u32 = 1;
/// `VmExit::Debug`'s vector of an INT 3.
pub const BP_VECTOR: u32 = 3;

#[derive(Debug)]
pub enum VmExit {
    /// Software breakpoint (INT 3) or hardware debug event, with its
    /// exception vector: `BP_VECTOR` for an INT 3 (RIP at the INT 3),
    /// `DB_VECTOR` for a single step or a debug register.
    Debug(u32),
    /// Guest executed HLT.
    Hlt,
    /// Guest read from an unmapped MMIO address.
    MmioRead { addr: u64, size: usize },
    /// Guest wrote to an unmapped MMIO address.
    MmioWrite { addr: u64 },
    /// Guest triple-faulted (shutdown condition).
    Shutdown,
    /// [`VcpuKick::kick`] made the vCPU leave the guest (KVM: `KVM_RUN`
    /// returned `EINTR`). Guest state is untouched: the loop looks at its
    /// flags and enters the guest again where it left off.
    Interrupted,
    /// Any other exit reason not handled above.
    Other(String),
}

// ── General-purpose registers ────────────────────────────────────────────────

/// Guest general-purpose register state (32-bit guest; upper 32 bits of each
/// field are zero for a 32-bit OS/2 guest but stored as `u64` for KVM ABI
/// compatibility).
#[derive(Clone, Default, Debug)]
pub struct GuestRegs {
    pub rip:    u64,
    pub rsp:    u64,
    pub rax:    u64,
    pub rbx:    u64,
    pub rcx:    u64,
    pub rdx:    u64,
    pub rsi:    u64,
    pub rdi:    u64,
    pub rbp:    u64,
    pub rflags: u64,
}

// ── Segment descriptor ───────────────────────────────────────────────────────

/// A single x86 segment descriptor in decoded form.
///
/// Field names and semantics mirror `kvm_segment` from `kvm_bindings` so that
/// the KVM backend can map between the two with trivial field copies.
#[derive(Clone, Default, Debug)]
pub struct GuestSegment {
    pub base:     u64,
    pub limit:    u32,
    pub selector: u16,
    pub type_:    u8,
    pub present:  u8,
    pub dpl:      u8,
    pub db:       u8,  // 0 = 16-bit, 1 = 32-bit default operand/stack size
    pub s:        u8,
    pub l:        u8,
    pub g:        u8,
    pub avl:      u8,
    pub unusable: u8,
}

impl GuestSegment {
    /// Whether the limit agrees with the granularity bit, as Intel's VM
    /// entry demands of a usable segment (SDM vol. 3, 28.3.1.2): a limit
    /// whose low 12 bits are not all ones needs G = 0, one above 1 MB − 1
    /// needs G = 1. AMD does not check; Warpine holds every CPU to it, so
    /// that a state Intel would refuse fails everywhere.
    pub fn granularity_consistent(&self) -> bool {
        if self.present == 0 || self.unusable != 0 { return true; }
        (self.limit & 0xFFF == 0xFFF || self.g == 0) && (self.limit <= 0xF_FFFF || self.g == 1)
    }
}

// ── Special registers ────────────────────────────────────────────────────────

/// Guest special-register state: segment registers, descriptor table bases,
/// and the control registers that the loader configures.
#[derive(Clone, Default, Debug)]
pub struct GuestSregs {
    pub cs: GuestSegment,
    pub ds: GuestSegment,
    pub es: GuestSegment,
    pub fs: GuestSegment,
    pub gs: GuestSegment,
    pub ss: GuestSegment,
    /// The task register: the thread's TSS (ADR-0113).
    pub tr: GuestSegment,
    /// The LDT register: the process's LDT (ADR-0134).
    pub ldt: GuestSegment,
    pub gdt_base:  u64,
    pub gdt_limit: u32,
    pub idt_base:  u64,
    pub idt_limit: u32,
    pub cr0: u64,
    pub cr2: u64,
    /// The page directory's guest-physical address when CR0.PG is set
    /// (`paging.rs`).
    pub cr3: u64,
    pub cr4: u64,
    /// The extended feature enable register (`EFER.NXE`, ADR-0131).
    pub efer: u64,
}

impl GuestSregs {
    /// The first segment register whose limit and granularity disagree
    /// (`GuestSegment::granularity_consistent`), by name.
    pub fn inconsistent_segment(&self) -> Option<&'static str> {
        [("CS", &self.cs), ("DS", &self.ds), ("ES", &self.es), ("FS", &self.fs), ("GS", &self.gs), ("SS", &self.ss)]
            .into_iter().find(|(_, s)| !s.granularity_consistent()).map(|(n, _)| n)
    }
}

// ── vCPU kick ────────────────────────────────────────────────────────────────

/// Makes a vCPU that runs guest code leave it, from any host thread.
///
/// A kick is never lost: a vCPU in the guest exits with
/// [`VmExit::Interrupted`] at once; one that is outside the guest returns
/// `Interrupted` from its next [`VcpuBackend::run`]. Several kicks before
/// that exit count as one. Whoever kicks first sets the flag the vCPU
/// loop is to look at (kill, critical section, suspension, process end).
pub trait VcpuKick: Send + Sync {
    fn kick(&self);
}

// ── vCPU trait ───────────────────────────────────────────────────────────────

/// Abstraction over a single virtual CPU.
///
/// Implementors must be `Send` so that `Box<dyn VcpuBackend>` can be moved
/// into a spawned OS/2 thread.
pub trait VcpuBackend: Send {
    /// Execute the guest until the next VM exit and return the exit reason.
    fn run(&mut self) -> Result<VmExit, String>;

    /// Read the current general-purpose register state.
    fn get_regs(&self) -> Result<GuestRegs, String>;

    /// Write the general-purpose register state.
    fn set_regs(&mut self, regs: &GuestRegs) -> Result<(), String>;

    /// R8–R15, which only a WE program's 64-bit code uses (ADR-0180: R8
    /// and R9 carry its fifth and sixth arguments). A backend without them
    /// gives zeros.
    fn get_upper_regs(&self) -> Result<[u64; 8], String> { Ok([0; 8]) }

    /// Read the current special-register state.
    fn get_sregs(&self) -> Result<GuestSregs, String>;

    /// Write the special-register state.
    fn set_sregs(&mut self, sregs: &GuestSregs) -> Result<(), String>;

    /// Enable guest-mode software-breakpoint (INT 3) interception.
    ///
    /// Must be called once after vCPU creation and before the first `run()`.
    fn enable_software_breakpoints(&mut self) -> Result<(), String>;

    /// Enable or disable single-step execution (TF flag via `KVM_GUESTDBG_SINGLESTEP`).
    ///
    /// When `enabled` is `true` the vCPU will exit after every instruction with
    /// `VmExit::Debug`.  Call with `false` to return to normal execution.
    fn set_single_step(&mut self, enabled: bool) -> Result<(), String>;

    /// Drop an exception, interrupt or NMI the vCPU was about to deliver,
    /// before it is set to run elsewhere after a fault (an exit-list
    /// routine): a fault left half-delivered would hit the new code.
    fn clear_pending_events(&mut self) -> Result<(), String>;

    /// A handle that makes this vCPU leave the guest (see [`VcpuKick`]),
    /// valid for as long as the vCPU exists.
    fn kicker(&self) -> std::sync::Arc<dyn VcpuKick>;

    /// Give this vCPU a WE program's CPU (ADR-0180 addendum, robustness
    /// part 2): a CPUID table reporting the instruction sets of the psABI
    /// levels the host can give (`VmBackend::we_cpu_level`), and physical
    /// addresses of `phys_bits` bits (ADR-0242). Returns the
    /// XCR0 to set once CR4.OSXSAVE is on, or 0 when XSAVE is not given (a
    /// backend without it: x87 and SSE only, through FXSR).
    fn enable_we_cpu(&mut self, _phys_bits: u8) -> Result<u64, String> { Ok(0) }

    /// Set XCR0, after CR4.OSXSAVE (`enable_we_cpu`'s value).
    fn set_xcr0(&mut self, _value: u64) -> Result<(), String> { Ok(()) }

    /// Set R8–R15 (a WE program's context put back after its exception
    /// handler, ADR-0180 addendum). A backend without them ignores it.
    fn set_upper_regs(&mut self, _upper: &[u64; 8]) -> Result<(), String> { Ok(()) }

    /// The vCPU's x87, SSE and AVX state, opaque (KVM's XSAVE area), to put
    /// back with [`restore_fpu_state`](Self::restore_fpu_state): a WE
    /// program's exception handler may change it before the faulting code
    /// goes on. Empty from a backend without it.
    fn save_fpu_state(&self) -> Result<Vec<u8>, String> { Ok(Vec::new()) }

    /// Put back what [`save_fpu_state`](Self::save_fpu_state) gave (an
    /// empty state: nothing).
    fn restore_fpu_state(&mut self, _state: &[u8]) -> Result<(), String> { Ok(()) }
}

// ── VM trait ─────────────────────────────────────────────────────────────────

/// Abstraction over a virtual machine instance.
///
/// A `VmBackend` is a factory for [`VcpuBackend`] instances and owns the
/// registration of the guest physical address space with the hypervisor.
///
/// `Send + Sync` is required so that `Arc<dyn VmBackend>` can be shared
/// between the main thread, vCPU threads, and `dos_create_thread`.
pub trait VmBackend: Send + Sync {
    /// Register a contiguous guest physical memory region with the hypervisor.
    ///
    /// `guest_phys` — guest physical base address (typically 0).
    /// `size`       — region size in bytes.
    /// `host_ptr`   — host virtual address of the backing allocation.
    ///
    /// Called exactly once during loader initialisation after `mmap`.
    fn register_guest_memory(&self, guest_phys: u64, size: u64, host_ptr: u64) -> Result<(), String>;

    /// Register more guest memory as memory slot `slot` (1 and up): a WE
    /// process's high-memory pool (ADR-0187).
    fn register_guest_memory_slot(&self, slot: u32, guest_phys: u64, size: u64, host_ptr: u64) -> Result<(), String>;

    /// Create a new virtual CPU with the given numeric ID.
    ///
    /// `id` must be unique within the VM for the lifetime of the vCPU.
    fn create_vcpu(&self, id: u64) -> Result<Box<dyn VcpuBackend>, String>;

    /// The highest x86-64 psABI microarchitecture level (1 to 4) a WE
    /// program's vCPU can be given here; 1 without a way to tell.
    fn we_cpu_level(&self) -> u8 { 1 }

    /// How many bits a guest-physical address may have here (ADR-0242).
    fn phys_bits(&self) -> u8 { super::constants::PHYS_BITS_UNNAMED }
}

// ── Mock backend (test-only) ─────────────────────────────────────────────────

/// Test doubles for [`VmBackend`] / [`VcpuBackend`] that require no `/dev/kvm`.
///
/// Import with `use loader::vm_backend::mock::{MockVcpu, MockVmBackend};`
/// inside `#[cfg(test)]` blocks.
#[cfg(test)]
pub mod mock {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    /// Kick handle of a [`MockVcpu`]: counts kicks, and the next `run()`
    /// after a kick returns [`VmExit::Interrupted`] like KVM's.
    #[derive(Default)]
    pub struct MockKick {
        pub kicks: AtomicUsize,
        pending: AtomicBool,
    }

    impl VcpuKick for MockKick {
        fn kick(&self) {
            self.kicks.fetch_add(1, Ordering::SeqCst);
            self.pending.store(true, Ordering::SeqCst);
        }
    }

    /// Scriptable vCPU for unit-testing API handlers.
    ///
    /// Register state is directly accessible (`pub regs`, `pub sregs`) so
    /// tests can set up ESP / EIP before invoking a handler.  VM exits are
    /// queued with [`push_exit`]; when the queue is empty `run()` returns
    /// `VmExit::Hlt`.
    pub struct MockVcpu {
        pub regs:  GuestRegs,
        pub sregs: GuestSregs,
        exits:     VecDeque<VmExit>,
        pub kick:  Arc<MockKick>,
    }

    impl Default for MockVcpu {
        fn default() -> Self { Self::new() }
    }

    impl MockVcpu {
        pub fn new() -> Self {
            MockVcpu {
                regs:  GuestRegs::default(),
                sregs: GuestSregs::default(),
                exits: VecDeque::new(),
                kick:  Arc::new(MockKick::default()),
            }
        }

        /// Queue a VM exit to be returned on the next `run()` call.
        pub fn push_exit(&mut self, exit: VmExit) {
            self.exits.push_back(exit);
        }
    }

    impl VcpuBackend for MockVcpu {
        fn run(&mut self) -> Result<VmExit, String> {
            if self.kick.pending.swap(false, Ordering::SeqCst) {
                return Ok(VmExit::Interrupted);
            }
            Ok(self.exits.pop_front().unwrap_or(VmExit::Hlt))
        }
        fn get_regs(&self) -> Result<GuestRegs, String>          { Ok(self.regs.clone()) }
        fn set_regs(&mut self, r: &GuestRegs) -> Result<(), String> { self.regs = r.clone(); Ok(()) }
        fn get_sregs(&self) -> Result<GuestSregs, String>         { Ok(self.sregs.clone()) }
        fn set_sregs(&mut self, s: &GuestSregs) -> Result<(), String> {
            if let Some(seg) = s.inconsistent_segment() {
                return Err(format!("{seg}: limit and granularity disagree"));
            }
            self.sregs = s.clone();
            Ok(())
        }
        fn enable_software_breakpoints(&mut self) -> Result<(), String> { Ok(()) }
        fn set_single_step(&mut self, _enabled: bool) -> Result<(), String> { Ok(()) }
        fn clear_pending_events(&mut self) -> Result<(), String> { Ok(()) }
        fn kicker(&self) -> Arc<dyn VcpuKick> { self.kick.clone() }
    }

    /// No-op VM backend for unit tests — no KVM file descriptors opened.
    pub struct MockVmBackend;

    impl VmBackend for MockVmBackend {
        /// No-op: mock tests use `GuestMemory` directly; no hypervisor registration needed.
        fn register_guest_memory(&self, _: u64, _: u64, _: u64) -> Result<(), String> { Ok(()) }
        fn register_guest_memory_slot(&self, _: u32, _: u64, _: u64, _: u64) -> Result<(), String> { Ok(()) }
        fn create_vcpu(&self, _id: u64) -> Result<Box<dyn VcpuBackend>, String> {
            Ok(Box::new(MockVcpu::new()))
        }
        fn phys_bits(&self) -> u8 { 48 }
    }

    /// As [`MockVmBackend`], on a machine whose physical addresses have as
    /// many bits as it holds.
    pub struct NarrowVmBackend(pub u8);

    impl VmBackend for NarrowVmBackend {
        fn register_guest_memory(&self, _: u64, _: u64, _: u64) -> Result<(), String> { Ok(()) }
        fn register_guest_memory_slot(&self, _: u32, _: u64, _: u64, _: u64) -> Result<(), String> { Ok(()) }
        fn create_vcpu(&self, _id: u64) -> Result<Box<dyn VcpuBackend>, String> {
            Ok(Box::new(MockVcpu::new()))
        }
        fn phys_bits(&self) -> u8 { self.0 }
    }

    /// A VM backend that refuses more guest memory while `refuse` is set,
    /// and keeps the (slot, base) of each request.
    #[derive(Default)]
    pub struct RefusingVmBackend {
        pub refuse: std::sync::atomic::AtomicBool,
        pub slots: std::sync::Mutex<Vec<(u32, u64)>>,
    }

    impl VmBackend for RefusingVmBackend {
        fn register_guest_memory(&self, _: u64, _: u64, _: u64) -> Result<(), String> { Ok(()) }
        fn register_guest_memory_slot(&self, slot: u32, base: u64, _: u64, _: u64) -> Result<(), String> {
            self.slots.lock().unwrap().push((slot, base));
            if self.refuse.load(Ordering::Relaxed) { Err("refused".into()) } else { Ok(()) }
        }
        fn create_vcpu(&self, _id: u64) -> Result<Box<dyn VcpuBackend>, String> {
            Ok(Box::new(MockVcpu::new()))
        }
    }

    #[test]
    fn a_kick_interrupts_the_next_run_once() {
        let mut vcpu = MockVcpu::new();
        vcpu.push_exit(VmExit::Debug(BP_VECTOR));
        let kicker = vcpu.kicker();
        kicker.kick();
        kicker.kick();
        assert!(matches!(vcpu.run(), Ok(VmExit::Interrupted)));
        assert!(matches!(vcpu.run(), Ok(VmExit::Debug(_))), "kicks before the exit count once");
        assert_eq!(vcpu.kick.kicks.load(Ordering::SeqCst), 2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Intel's VM-entry rule for limit and granularity: the flat 4 GB
    /// segments need G = 1, 64 KB tiles G = 0, and a 4 GB limit with G = 0
    /// (the Far16 bypass's old mistake) is refused, by the mock too.
    #[test]
    fn limits_must_agree_with_granularity() {
        let seg = |limit, g| GuestSegment { limit, g, present: 1, s: 1, type_: 3, ..Default::default() };
        assert!(seg(0xFFFF_FFFF, 1).granularity_consistent());
        assert!(seg(0xFFFF, 0).granularity_consistent());
        assert!(seg(0xFFF, 0).granularity_consistent() && seg(0xFFF, 1).granularity_consistent());
        assert!(!seg(0xFFFF_FFFF, 0).granularity_consistent(), "a 4 GB limit needs G = 1");
        assert!(!seg(0x1FF, 1).granularity_consistent(), "a byte limit needs G = 0");
        assert!(GuestSegment { limit: 0xFFFF_FFFF, ..Default::default() }.granularity_consistent(), "not present: not checked");
        let mut vcpu = mock::MockVcpu::new();
        let bad = GuestSregs { ss: seg(0xFFFF_FFFF, 0), ..Default::default() };
        assert_eq!(bad.inconsistent_segment(), Some("SS"));
        assert!(vcpu.set_sregs(&bad).is_err());
    }
}
