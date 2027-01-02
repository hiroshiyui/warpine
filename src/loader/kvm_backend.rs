// SPDX-License-Identifier: GPL-3.0-or-later
//
// KVM implementation of VmBackend / VcpuBackend.
//
// This is the ONLY file in the codebase that imports `kvm_ioctls` or
// `kvm_bindings`.  All other modules interact with KVM exclusively through
// the `VmBackend` / `VcpuBackend` traits defined in `vm_backend.rs`.

use kvm_ioctls::{Cap, Kvm, VmFd, VcpuFd};
use kvm_bindings::{
    kvm_userspace_memory_region, kvm_segment,
    kvm_guest_debug, KVM_GUESTDBG_ENABLE, KVM_GUESTDBG_USE_SW_BP, KVM_GUESTDBG_SINGLESTEP,
};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicI32, AtomicU8, Ordering};
use super::host_signal;
use super::mutex_ext::MutexExt;
use super::vm_backend::{GuestRegs, GuestSegment, GuestSregs, VcpuBackend, VcpuKick, VmBackend, VmExit};

// ── VM backend ───────────────────────────────────────────────────────────────

/// KVM-backed virtual machine.
///
/// Holds the `/dev/kvm` handle (`_kvm`) and the VM file descriptor (`vm`).
/// `_kvm` must outlive `vm`; keeping both in the same struct guarantees
/// the correct drop order.
pub struct KvmVmBackend {
    _kvm: Kvm,
    vm:   Arc<VmFd>,
    /// A WE program's CPU, built once from what KVM supports.
    we_cpu: Arc<WeCpu>,
}

impl KvmVmBackend {
    /// Open `/dev/kvm` and create a new VM.
    pub fn new() -> Self {
        let kvm = Kvm::new().expect("Failed to open /dev/kvm");
        let vm  = Arc::new(kvm.create_vm().expect("Failed to create KVM VM"));
        // Without it a kick can miss a vCPU about to enter guest code, and
        // a TLB shootdown (ADR-0114 addendum) or a thread's end then waits
        // on a thread spinning there: Warpine does not start (security
        // review 2026-12-08; Linux has had it since 4.11, and Landlock
        // already needs 5.13).
        assert!(kvm.check_extension(Cap::ImmediateExit),
                "KVM_CAP_IMMEDIATE_EXIT is missing: this kernel's KVM is too old for Warpine");
        host_signal::install_kick_handler();
        let we_cpu = Arc::new(WeCpu::from_supported(&kvm));
        KvmVmBackend { _kvm: kvm, vm, we_cpu }
    }
}

impl VmBackend for KvmVmBackend {
    fn register_guest_memory(&self, guest_phys: u64, size: u64, host_ptr: u64) -> Result<(), String> {
        self.register_guest_memory_slot(0, guest_phys, size, host_ptr)
    }

    fn register_guest_memory_slot(&self, slot: u32, guest_phys: u64, size: u64, host_ptr: u64) -> Result<(), String> {
        let region = kvm_userspace_memory_region {
            slot,
            guest_phys_addr:  guest_phys,
            memory_size:      size,
            userspace_addr:   host_ptr,
            flags:            0,
        };
        // SAFETY: the host memory at `host_ptr` is the guest's own mapping, which
        // outlives the VM (`VmBackend`'s contract).
        unsafe { self.vm.set_user_memory_region(region) }.map_err(|e| e.to_string())
    }

    fn create_vcpu(&self, id: u64) -> Result<Box<dyn VcpuBackend>, String> {
        let mut fd = self.vm.create_vcpu(id).map_err(|e| e.to_string())?;
        // KVM accepts EFER.NXE only when the guest's CPUID reports NX
        // (ADR-0131): that leaf alone, so CPUID shows programs nothing else.
        fd.set_cpuid2(&nx_cpuid()?).map_err(|e| format!("set_cpuid2: {e}"))?;
        // Only the address is taken here; the byte is accessed atomically
        // through `KvmKick` (see its safety argument).
        let immediate_exit = std::ptr::addr_of_mut!(fd.get_kvm_run().immediate_exit);
        let kick = Arc::new(KvmKick {
            immediate_exit: Mutex::new(Some(ImmediateExit(immediate_exit))),
            host_tid: AtomicI32::new(0),
        });
        Ok(Box::new(KvmVcpu { fd, kick, we_cpu: Arc::clone(&self.we_cpu) }))
    }

    fn we_cpu_level(&self) -> u8 { self.we_cpu.level }

    fn phys_bits(&self) -> u8 { self.we_cpu.phys_bits }
}

// ── A WE program's CPU ───────────────────────────────────────────────────────

/// XCR0's state components: x87, SSE, AVX (YMM), and AVX-512's opmask,
/// ZMM_Hi256 and Hi16_ZMM (Intel SDM Vol. 1, 13.1).
const XCR0_X87_SSE: u64 = 0b11;
const XCR0_AVX: u64 = 1 << 2;
const XCR0_AVX512: u64 = 0b111 << 5;

/// The CPUID table and XCR0 a WE program's vCPU gets (ADR-0180 addendum,
/// robustness part 2): the host's instruction sets as KVM supports them,
/// kept to those of the x86-64 psABI's microarchitecture levels (and a few
/// a compiler may assume with them: AES, PCLMULQDQ, RDRAND, ERMS, ADX,
/// SHA), with NX and long mode; every other feature, leaf and vendor
/// detail left out, as for 32-bit programs (`nx_cpuid`). A process whose
/// memory needs it is told a physical address width too, that of its
/// memory and not the machine's (ADR-0242, [`WeCpu::table`]).
struct WeCpu {
    entries: Vec<kvm_bindings::kvm_cpuid_entry2>,
    /// The highest psABI level the table gives (1 to 4).
    level: u8,
    /// XCR0 for the table (0: no XSAVE given).
    xcr0: u64,
    /// How many bits a guest-physical address may have on this machine.
    phys_bits: u8,
}

/// The leaf that says how wide addresses are, and the linear addresses'
/// width under four-level paging, WE's.
const ADDRESS_SIZES: u32 = 0x8000_0008;
const LINEAR_BITS: u32 = 48;

/// The width of guest-physical addresses KVM's leaf `ADDRESS_SIZES` gives
/// (its EAX): bits 7–0, or 23–16 where those say that a guest has fewer
/// (AMD APM Vol. 3, "GuestPhysAddrSize"; the second-level paging's reach);
/// what a CPU without the leaf has for none.
fn guest_phys_bits(eax: u32) -> u8 {
    let [physical, _, guest, _] = eax.to_le_bytes();
    let bits = if guest == 0 { physical } else { physical.min(guest) };
    if bits == 0 { super::constants::PHYS_BITS_UNNAMED } else { bits }
}

/// What each leaf keeps, by register: (leaf, subleaf, EBX, ECX, EDX masks).
mod we_bits {
    // Leaf 1 ECX.
    pub const SSE3: u32 = 1 << 0;
    pub const PCLMULQDQ: u32 = 1 << 1;
    pub const SSSE3: u32 = 1 << 9;
    pub const FMA: u32 = 1 << 12;
    pub const CX16: u32 = 1 << 13;
    pub const SSE4_1: u32 = 1 << 19;
    pub const SSE4_2: u32 = 1 << 20;
    pub const MOVBE: u32 = 1 << 22;
    pub const POPCNT: u32 = 1 << 23;
    pub const AES: u32 = 1 << 25;
    pub const XSAVE: u32 = 1 << 26;
    pub const AVX: u32 = 1 << 28;
    pub const F16C: u32 = 1 << 29;
    pub const RDRAND: u32 = 1 << 30;
    // Leaf 1 EDX: x87, TSC, CX8, CMOV, MMX, FXSR, SSE, SSE2.
    pub const LEAF1_EDX: u32 = (1 << 0) | (1 << 4) | (1 << 8) | (1 << 15) | (1 << 23) | (1 << 24) | (1 << 25) | (1 << 26);
    // Leaf 7 EBX.
    pub const BMI1: u32 = 1 << 3;
    pub const AVX2: u32 = 1 << 5;
    pub const BMI2: u32 = 1 << 8;
    pub const ERMS: u32 = 1 << 9;
    pub const AVX512F: u32 = 1 << 16;
    pub const AVX512DQ: u32 = 1 << 17;
    pub const ADX: u32 = 1 << 19;
    pub const AVX512CD: u32 = 1 << 28;
    pub const SHA: u32 = 1 << 29;
    pub const AVX512BW: u32 = 1 << 30;
    pub const AVX512VL: u32 = 1 << 31;
    // Leaf 0x80000001 ECX / EDX.
    pub const LAHF: u32 = 1 << 0;
    pub const LZCNT: u32 = 1 << 5;
    pub const NX: u32 = 1 << 20;
    pub const LM: u32 = 1 << 29;
    // What each level needs (System V psABI, "Micro-architecture levels").
    pub const V2_ECX: u32 = CX16 | POPCNT | SSE3 | SSE4_1 | SSE4_2 | SSSE3;
    pub const V3_ECX: u32 = AVX | F16C | FMA | MOVBE | XSAVE;
    pub const V3_EBX7: u32 = AVX2 | BMI1 | BMI2;
    pub const V4_EBX7: u32 = AVX512F | AVX512BW | AVX512CD | AVX512DQ | AVX512VL;
}

impl WeCpu {
    /// The table from KVM's supported CPUID (only leaf 0x80000001's NX and
    /// long mode, level 1, when KVM cannot give one).
    fn from_supported(kvm: &Kvm) -> WeCpu {
        let supported = kvm.get_supported_cpuid(kvm_bindings::KVM_MAX_CPUID_ENTRIES).ok();
        let find = |f: u32, i: u32| supported.as_ref().and_then(|t| {
            t.as_slice().iter().find(|e| e.function == f && e.index == i).copied()
        }).unwrap_or_default();
        Self::build(find)
    }

    /// The table, from `leaf(function, index)`: the host's (zeros where it
    /// has none).
    fn build(leaf: impl Fn(u32, u32) -> kvm_bindings::kvm_cpuid_entry2) -> WeCpu {
        use we_bits::*;
        const MAX_LEAF: u32 = 0xD;
        const EXT_FEATURES: u32 = 0x8000_0001;
        let (l1, l7, ext) = (leaf(1, 0), leaf(7, 0), leaf(EXT_FEATURES, 0));
        let has = |reg: u32, bits: u32| reg & bits == bits;
        let v2 = has(l1.ecx, V2_ECX) && has(ext.ecx, LAHF);
        let v3 = v2 && has(l1.ecx, V3_ECX) && has(l7.ebx, V3_EBX7) && has(ext.ecx, LZCNT);
        let v4 = v3 && has(l7.ebx, V4_EBX7);
        let level = if v4 { 4 } else if v3 { 3 } else if v2 { 2 } else { 1 };
        let mut ecx1 = l1.ecx & (AES | PCLMULQDQ | RDRAND);
        if v2 { ecx1 |= l1.ecx & V2_ECX; }
        if v3 { ecx1 |= l1.ecx & V3_ECX; }
        let mut ebx7 = l7.ebx & (ERMS | ADX | SHA);
        if v3 { ebx7 |= l7.ebx & V3_EBX7; }
        if v4 { ebx7 |= l7.ebx & V4_EBX7; }
        let mut ext_ecx = 0;
        if v2 { ext_ecx |= LAHF; }
        if v3 { ext_ecx |= LZCNT; }
        let xcr0 = if v3 { XCR0_X87_SSE | XCR0_AVX | if v4 { XCR0_AVX512 } else { 0 } } else { 0 };
        let entry = |function: u32, index: u32, flags: u32, eax: u32, ebx: u32, ecx: u32, edx: u32| {
            kvm_bindings::kvm_cpuid_entry2 { function, index, flags, eax, ebx, ecx, edx, ..Default::default() }
        };
        let sub = kvm_bindings::KVM_CPUID_FLAG_SIGNIFCANT_INDEX;
        let l0 = leaf(0, 0);
        let mut entries = vec![
            entry(0, 0, 0, MAX_LEAF.min(l0.eax.max(1)), l0.ebx, l0.ecx, l0.edx),
            entry(1, 0, 0, l1.eax, 0, ecx1, l1.edx & LEAF1_EDX),
            entry(7, 0, sub, 0, ebx7, 0, 0),
            entry(0x8000_0000, 0, 0, EXT_FEATURES, 0, 0, 0),
            entry(EXT_FEATURES, 0, 0, 0, 0, ext_ecx, NX | LM),
        ];
        if xcr0 != 0 {
            // XSAVE's sizes (leaf 0xD): the main leaf for the components
            // given, and each component's own subleaf.
            let d0 = leaf(0xD, 0);
            entries.push(entry(0xD, 0, sub, xcr0 as u32, d0.ebx, d0.ecx, 0));
            entries.push(entry(0xD, 1, sub, 0, 0, 0, 0));
            for c in (2..8).filter(|c| xcr0 & (1 << c) != 0) {
                let d = leaf(0xD, c);
                entries.push(entry(0xD, c, sub, d.eax, d.ebx, d.ecx, d.edx));
            }
        }
        WeCpu { entries, level, xcr0, phys_bits: guest_phys_bits(leaf(ADDRESS_SIZES, 0).eax) }
    }

    /// The table for a process whose memory needs physical addresses of
    /// `phys_bits` bits: the leaf that names them where a CPU without it
    /// has fewer, and no more than these bits (its other bits, features
    /// and core counts, are zero).
    fn table(&self, phys_bits: u8) -> Vec<kvm_bindings::kvm_cpuid_entry2> {
        let mut entries = self.entries.clone();
        if phys_bits > super::constants::PHYS_BITS_UNNAMED {
            const EXT_MAX: u32 = 0x8000_0000;
            for e in entries.iter_mut().filter(|e| e.function == EXT_MAX) { e.eax = ADDRESS_SIZES; }
            entries.push(kvm_bindings::kvm_cpuid_entry2 {
                function: ADDRESS_SIZES, eax: LINEAR_BITS << 8 | u32::from(phys_bits), ..Default::default()
            });
        }
        entries
    }
}

/// The guest's CPUID table: the extended leaves up to `0x80000001`, whose
/// EDX reports NX (ADR-0131) and long mode (ADR-0180: KVM accepts
/// EFER.LME only then, for WE programs); nothing else.
fn nx_cpuid() -> Result<kvm_bindings::CpuId, String> {
    const EXT_MAX: u32 = 0x8000_0000;
    const EXT_FEATURES: u32 = 0x8000_0001;
    const EDX_NX: u32 = 1 << 20;
    const EDX_LM: u32 = 1 << 29;
    let entries = [
        kvm_bindings::kvm_cpuid_entry2 { function: EXT_MAX, eax: EXT_FEATURES, ..Default::default() },
        kvm_bindings::kvm_cpuid_entry2 { function: EXT_FEATURES, edx: EDX_NX | EDX_LM, ..Default::default() },
    ];
    kvm_bindings::CpuId::from_entries(&entries).map_err(|e| format!("CPUID table: {e:?}"))
}

// ── vCPU kick ────────────────────────────────────────────────────────────────

/// Address of the `immediate_exit` byte of a vCPU's `kvm_run` page.
struct ImmediateExit(*mut u8);

// SAFETY: the pointer refers to the vCPU's `kvm_run` mapping (MAP_SHARED,
// written by the kernel concurrently anyway), not to thread-local data; it
// is only dereferenced while `KvmKick::immediate_exit` is locked and holds
// `Some`, which `KvmVcpu::drop` clears before the mapping goes away.
unsafe impl Send for ImmediateExit {}

impl ImmediateExit {
    fn atomic(&self) -> &AtomicU8 {
        // SAFETY: `self.0` points into the vCPU's live `kvm_run` page (see
        // `Send` above; callers hold the lock that keeps it alive), is
        // aligned for `u8`, and every access to this byte from Warpine goes
        // through this atomic (`VcpuFd::set_kvm_immediate_exit` is never
        // used), so there is no non-atomic access to race with.
        unsafe { AtomicU8::from_ptr(self.0) }
    }
}

/// Kicks a KVM vCPU out of `KVM_RUN` (Linux KVM API, `kvm_run.immediate_exit`:
/// "polled once when KVM_RUN starts; if non-zero, KVM_RUN exits immediately,
/// returning -EINTR"). A kick sets `immediate_exit` — so a vCPU about to
/// enter the guest exits at once — and then signals the vCPU's host thread
/// while it runs the guest, which makes a running `KVM_RUN` return `EINTR`.
/// The vCPU thread clears the byte when it sees `EINTR`.
///
/// This sets the byte from the kicking thread rather than from a signal
/// handler (as the documentation suggests); the effect is the same and
/// needs no thread-local state in the handler.
struct KvmKick {
    /// `None` once the vCPU (and its `kvm_run` mapping) is gone.
    immediate_exit: Mutex<Option<ImmediateExit>>,
    /// Linux thread id of the host thread inside `KVM_RUN`, 0 outside.
    host_tid: AtomicI32,
}

impl VcpuKick for KvmKick {
    fn kick(&self) {
        let guard = self.immediate_exit.lock_or_recover();
        let Some(flag) = guard.as_ref() else { return };
        flag.atomic().store(1, Ordering::SeqCst);
        // Read after the store: a thread that stores its id later sees
        // the flag in its `KVM_RUN`.
        let tid = self.host_tid.load(Ordering::SeqCst);
        drop(guard);
        host_signal::kick_thread(tid);
    }
}

// ── vCPU backend ─────────────────────────────────────────────────────────────

struct KvmVcpu {
    fd: VcpuFd,
    kick: Arc<KvmKick>,
    we_cpu: Arc<WeCpu>,
}

impl Drop for KvmVcpu {
    fn drop(&mut self) {
        // The `kvm_run` page is unmapped when `fd` drops after this.
        *self.kick.immediate_exit.lock_or_recover() = None;
    }
}

impl KvmVcpu {
    /// A kick ended `KVM_RUN`: clear the request so that the next run
    /// enters the guest.
    fn clear_kick(&self) {
        if let Some(flag) = self.kick.immediate_exit.lock_or_recover().as_ref() {
            flag.atomic().store(0, Ordering::SeqCst);
        }
    }
}

impl VcpuBackend for KvmVcpu {
    fn enable_we_cpu(&mut self, phys_bits: u8) -> Result<u64, String> {
        let table = kvm_bindings::CpuId::from_entries(&self.we_cpu.table(phys_bits)).map_err(|e| format!("CPUID table: {e:?}"))?;
        self.fd.set_cpuid2(&table).map_err(|e| format!("set_cpuid2: {e}"))?;
        Ok(self.we_cpu.xcr0)
    }

    fn set_upper_regs(&mut self, u: &[u64; 8]) -> Result<(), String> {
        let mut r = self.fd.get_regs().map_err(|e| e.to_string())?;
        [r.r8, r.r9, r.r10, r.r11, r.r12, r.r13, r.r14, r.r15] = *u;
        self.fd.set_regs(&r).map_err(|e| e.to_string())
    }

    fn save_fpu_state(&self) -> Result<Vec<u8>, String> {
        let x = self.fd.get_xsave().map_err(|e| format!("get_xsave: {e}"))?;
        Ok(x.region.iter().flat_map(|w| w.to_le_bytes()).collect())
    }

    fn restore_fpu_state(&mut self, state: &[u8]) -> Result<(), String> {
        if state.is_empty() { return Ok(()); }
        let mut x = kvm_bindings::kvm_xsave::default();
        if state.len() != x.region.len() * 4 { return Err("an XSAVE area of another size".into()); }
        for (w, b) in x.region.iter_mut().zip(state.as_chunks::<4>().0) {
            *w = u32::from_le_bytes(*b);
        }
        // SAFETY: `x` is a whole legacy `kvm_xsave` (4096 bytes) as
        // `get_xsave` gave it for this vCPU. KVM_SET_XSAVE copies the
        // vCPU's `uabi_size` bytes, which stays at sizeof(kvm_xsave): no
        // dynamic state component (AMX) is ever permitted (no
        // ARCH_REQ_XCOMP_GUEST_PERM; WE's CPUID leaf 0xD lists components
        // 0–7 at most), so the kernel reads no more than this structure.
        unsafe { self.fd.set_xsave(&x) }.map_err(|e| format!("set_xsave: {e}"))
    }

    fn set_xcr0(&mut self, value: u64) -> Result<(), String> {
        let mut xcrs = kvm_bindings::kvm_xcrs { nr_xcrs: 1, ..Default::default() };
        xcrs.xcrs[0].xcr = 0;
        xcrs.xcrs[0].value = value;
        self.fd.set_xcrs(&xcrs).map_err(|e| format!("set_xcrs: {e}"))
    }

    fn run(&mut self) -> Result<VmExit, String> {
        use kvm_ioctls::VcpuExit;
        self.kick.host_tid.store(host_signal::current_tid(), Ordering::SeqCst);
        let result = self.fd.run();
        self.kick.host_tid.store(0, Ordering::SeqCst);
        let exit = match result {
            Ok(exit) => exit,
            Err(e) if e.errno() == libc::EINTR => {
                // Clear before the caller looks at its flags: a kick after
                // this point sets the byte again and is not lost.
                self.clear_kick();
                return Ok(VmExit::Interrupted);
            }
            Err(e) => return Err(e.to_string()),
        };
        match exit {
            VcpuExit::Debug(d) => Ok(VmExit::Debug(d.exception)),
            VcpuExit::Hlt     => Ok(VmExit::Hlt),
            VcpuExit::MmioRead(addr, data) => {
                // Fill the KVM-owned read buffer with zeros before returning;
                // the caller only sees the normalised exit variant.
                for b in data.iter_mut() { *b = 0; }
                Ok(VmExit::MmioRead { addr, size: data.len() })
            }
            VcpuExit::MmioWrite(addr, _data) => Ok(VmExit::MmioWrite { addr }),
            VcpuExit::Shutdown => Ok(VmExit::Shutdown),
            other => Ok(VmExit::Other(format!("{:?}", other))),
        }
    }

    fn get_regs(&self) -> Result<GuestRegs, String> {
        let r = self.fd.get_regs().map_err(|e| e.to_string())?;
        Ok(GuestRegs {
            rip: r.rip, rsp: r.rsp, rax: r.rax, rbx: r.rbx,
            rcx: r.rcx, rdx: r.rdx, rsi: r.rsi, rdi: r.rdi,
            rbp: r.rbp, rflags: r.rflags,
        })
    }

    fn get_upper_regs(&self) -> Result<[u64; 8], String> {
        let r = self.fd.get_regs().map_err(|e| e.to_string())?;
        Ok([r.r8, r.r9, r.r10, r.r11, r.r12, r.r13, r.r14, r.r15])
    }

    fn set_regs(&mut self, g: &GuestRegs) -> Result<(), String> {
        // Read first to preserve fields not covered by GuestRegs (r8–r15).
        // For a 32-bit OS/2 guest these are always zero, but being correct
        // costs nothing.
        let mut r = self.fd.get_regs().map_err(|e| e.to_string())?;
        r.rip = g.rip; r.rsp = g.rsp; r.rax = g.rax; r.rbx = g.rbx;
        r.rcx = g.rcx; r.rdx = g.rdx; r.rsi = g.rsi; r.rdi = g.rdi;
        r.rbp = g.rbp; r.rflags = g.rflags;
        self.fd.set_regs(&r).map_err(|e| e.to_string())
    }

    fn get_sregs(&self) -> Result<GuestSregs, String> {
        let s = self.fd.get_sregs().map_err(|e| e.to_string())?;
        Ok(GuestSregs {
            cs: kseg_to_guest(s.cs), ds: kseg_to_guest(s.ds),
            es: kseg_to_guest(s.es), fs: kseg_to_guest(s.fs),
            gs: kseg_to_guest(s.gs), ss: kseg_to_guest(s.ss),
            tr: kseg_to_guest(s.tr), ldt: kseg_to_guest(s.ldt),
            gdt_base:  s.gdt.base,  gdt_limit: s.gdt.limit as u32,
            idt_base:  s.idt.base,  idt_limit: s.idt.limit as u32,
            cr0: s.cr0, cr2: s.cr2, cr3: s.cr3, cr4: s.cr4, efer: s.efer,
        })
    }

    fn set_sregs(&mut self, g: &GuestSregs) -> Result<(), String> {
        // A segment Intel's VM entry would refuse is refused on every CPU.
        if let Some(seg) = g.inconsistent_segment() {
            return Err(format!("{seg}: limit and granularity disagree"));
        }
        // Read current sregs first so that KVM-internal fields (EFER,
        // interrupt shadow, APIC base, etc.) are preserved.
        let mut s = self.fd.get_sregs().map_err(|e| e.to_string())?;
        s.cs = guest_to_kseg(&g.cs); s.ds = guest_to_kseg(&g.ds);
        s.es = guest_to_kseg(&g.es); s.fs = guest_to_kseg(&g.fs);
        s.gs = guest_to_kseg(&g.gs); s.ss = guest_to_kseg(&g.ss);
        s.tr = guest_to_kseg(&g.tr);
        s.ldt = guest_to_kseg(&g.ldt);
        s.gdt.base  = g.gdt_base;  s.gdt.limit = g.gdt_limit as u16;
        s.idt.base  = g.idt_base;  s.idt.limit = g.idt_limit as u16;
        s.cr0 = g.cr0; s.cr3 = g.cr3; s.cr4 = g.cr4; s.efer = g.efer;
        self.fd.set_sregs(&s).map_err(|e| e.to_string())
    }

    fn enable_software_breakpoints(&mut self) -> Result<(), String> {
        let dbg = kvm_guest_debug {
            control: KVM_GUESTDBG_ENABLE | KVM_GUESTDBG_USE_SW_BP,
            ..Default::default()
        };
        self.fd.set_guest_debug(&dbg).map_err(|e| e.to_string())
    }

    fn set_single_step(&mut self, enabled: bool) -> Result<(), String> {
        let control = if enabled {
            KVM_GUESTDBG_ENABLE | KVM_GUESTDBG_USE_SW_BP | KVM_GUESTDBG_SINGLESTEP
        } else {
            KVM_GUESTDBG_ENABLE | KVM_GUESTDBG_USE_SW_BP
        };
        let dbg = kvm_guest_debug { control, ..Default::default() };
        self.fd.set_guest_debug(&dbg).map_err(|e| e.to_string())
    }

    fn clear_pending_events(&mut self) -> Result<(), String> {
        let mut ev = self.fd.get_vcpu_events().map_err(|e| e.to_string())?;
        ev.exception.injected = 0;
        ev.exception.pending = 0;
        ev.exception.has_error_code = 0;
        ev.interrupt.injected = 0;
        ev.nmi.injected = 0;
        ev.nmi.pending = 0;
        self.fd.set_vcpu_events(&ev).map_err(|e| e.to_string())
    }

    fn kicker(&self) -> Arc<dyn VcpuKick> {
        self.kick.clone()
    }
}

// ── Segment conversion helpers ───────────────────────────────────────────────

fn kseg_to_guest(k: kvm_segment) -> GuestSegment {
    GuestSegment {
        base: k.base, limit: k.limit, selector: k.selector,
        type_: k.type_, present: k.present, dpl: k.dpl,
        db: k.db, s: k.s, l: k.l, g: k.g, avl: k.avl, unusable: k.unusable,
    }
}

fn guest_to_kseg(g: &GuestSegment) -> kvm_segment {
    kvm_segment {
        base: g.base, limit: g.limit, selector: g.selector,
        type_: g.type_, present: g.present, dpl: g.dpl,
        db: g.db, s: g.s, l: g.l, g: g.g, avl: g.avl,
        unusable: g.unusable, padding: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::constants::PHYS_BITS_UNNAMED;
    use kvm_bindings::kvm_cpuid_entry2;

    /// A machine of level 1 whose leaf for address sizes has this EAX.
    fn cpu_with_sizes(eax: u32) -> WeCpu {
        WeCpu::build(|f, _| kvm_cpuid_entry2 {
            function: f, eax: if f == ADDRESS_SIZES { eax } else { 0 }, ebx: 0xFFFF_FFFF, ecx: 0xFF, ..Default::default()
        })
    }

    #[test]
    fn the_machines_address_width_is_read_from_its_leaf() {
        assert_eq!(cpu_with_sizes(0x3027).phys_bits, 39);
        assert_eq!(cpu_with_sizes(0x3934).phys_bits, 52);
        assert_eq!(cpu_with_sizes(0x30_3934).phys_bits, 48, "a guest's are narrower than the processor's");
        assert_eq!(cpu_with_sizes(0x34_3030).phys_bits, 48, "and never wider");
        assert_eq!(cpu_with_sizes(0).phys_bits, PHYS_BITS_UNNAMED, "no leaf");
    }

    /// A program is told a width only where its memory needs more than a
    /// CPU without one has, and then that of its memory: nothing of the
    /// machine's, its features and core counts neither.
    #[test]
    fn a_program_sees_the_width_of_its_memory_alone() {
        let cpu = cpu_with_sizes(0x3030);
        let find = |t: &[kvm_cpuid_entry2], f: u32| t.iter().find(|e| e.function == f).copied();
        let plain = cpu.table(PHYS_BITS_UNNAMED);
        assert!(find(&plain, ADDRESS_SIZES).is_none());
        assert_eq!(find(&plain, 0x8000_0000).unwrap().eax, 0x8000_0001);
        let wide = cpu.table(40);
        let sizes = find(&wide, ADDRESS_SIZES).expect("the leaf");
        assert_eq!((sizes.eax, sizes.ebx, sizes.ecx, sizes.edx), (0x3028, 0, 0, 0));
        assert_eq!(find(&wide, 0x8000_0000).unwrap().eax, ADDRESS_SIZES);
        assert_eq!(wide.len(), plain.len() + 1, "and nothing else");
    }

    /// On this machine's KVM (skipped without one, or with physical
    /// addresses of 36 bits): long-mode code writes and reads memory at
    /// guest-physical 64 GB, past what 36 bits reach, and CPUID tells it
    /// the width.
    #[test]
    fn code_reaches_memory_past_36_bits() {
        use crate::loader::guest_mem::GuestMemory;
        if Kvm::new().is_err() { return; }
        let vm = KvmVmBackend::new();
        const HIGH: u64 = 1 << PHYS_BITS_UNNAMED;
        const SIZE: u64 = 2 << 20;
        if vm.phys_bits() <= PHYS_BITS_UNNAMED { return; }
        let mem = GuestMemory::alloc(SIZE as usize);
        let high = mem.add_region(HIGH, SIZE).expect("a region past 64 GB");
        let low = mem.regions().next().unwrap();
        vm.register_guest_memory(0, SIZE, low.host_addr()).unwrap();
        vm.register_guest_memory_slot(high.slot, HIGH, SIZE, high.host_addr()).expect("a slot past 64 GB");
        // PML4, PDPT and directory: the first 2 MB as they are, the second
        // the memory past 64 GB.
        const PRESENT: u64 = 0b11;
        const LARGE: u64 = 1 << 7;
        for (at, entry) in [(0x1000, 0x2000 | PRESENT), (0x2000, 0x3000 | PRESENT), (0x3000, PRESENT | LARGE), (0x3008, HIGH | PRESENT | LARGE)] {
            mem.write_bytes_phys(at, &u64::to_le_bytes(entry)).unwrap();
        }
        // mov eax, 0x80000008; cpuid; mov [rsi], eax; mov ebx, [rsi + 4]; hlt
        mem.write_bytes_phys(0x4000, &[0xB8, 0x08, 0, 0, 0x80, 0x0F, 0xA2, 0x89, 0x06, 0x8B, 0x5E, 0x04, 0xF4]).unwrap();
        mem.write_bytes_phys(HIGH + 4, &0xCAFE_F00Du32.to_le_bytes()).unwrap();
        let mut vcpu = vm.create_vcpu(0).unwrap();
        vcpu.enable_we_cpu(37).unwrap();
        let mut sregs = vcpu.get_sregs().unwrap();
        sregs.cs.base = 0;
        sregs.cs.selector = 8;
        (sregs.cs.l, sregs.cs.db) = (1, 0);
        sregs.cr3 = 0x1000;
        sregs.cr4 |= 1 << 5;                       // PAE
        sregs.cr0 |= 1 | 1 << 31;                  // protected mode, paging
        sregs.efer |= 1 << 8 | 1 << 10;            // long mode, on and active
        vcpu.set_sregs(&sregs).unwrap();
        vcpu.set_regs(&GuestRegs { rip: 0x4000, rsi: SIZE, rflags: 2, ..Default::default() }).unwrap();
        let exit = vcpu.run();
        assert!(matches!(exit, Ok(VmExit::Hlt)), "{exit:?}");
        assert_eq!(vcpu.get_regs().unwrap().rbx, 0xCAFE_F00D, "read past 64 GB");
        let told = mem.read_bytes_phys(HIGH, 4).unwrap();
        assert_eq!(u32::from_le_bytes(told.try_into().unwrap()), 0x3025, "48 linear and 37 physical bits, written past 64 GB");
    }
}
