// SPDX-License-Identifier: GPL-3.0-or-later

use super::constants::*;
use super::{ApiResult, CallbackFrame, FaultContext, FrameKind, MutexExt, pm_minmax};
use super::crash_dump::CrashContext;
use super::gdb_stub::{GdbResumeCmd, GdbStopInfo, GdbVcpuStopReason};
use crate::lx::LxFile;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread;
use super::vm_backend::{GuestSegment, VcpuBackend, VmExit, DB_VECTOR};
use super::threads::{tid_of_vcpu, EndOutcome, ThreadEnd, MAIN_TID, MAIN_VCPU_ID};
use super::exitlist::ExitListStart;
use super::signals::{SignalAction, SIGNAL_EXIT_CODE};
use super::interrupt;
use log::{info, debug, warn, error};

/// Length of a near `jmp rel32`.
const ENTRY_JMP_LEN: usize = 5;
/// How much of `__OS2Main` is looked at.
const OW_MAIN_SCAN_LEN: usize = 0x60;
/// Prologue of the broken `__OS2Main`: `push ebp; mov ebp,esp; sub esp,8`.
const OW_SHIFTED_PROLOGUE: [u8; 6] = [0x55, 0x89, 0xE5, 0x83, 0xEC, 0x08];
/// Its argument loads: `mov eax,[ebp+0x10]` (cmd taken from `[esp+12]`),
/// `mov ebx,[ebp+4]` (hmod from the return-address slot), `push eax`.
const OW_SHIFTED_ARGS: [u8; 7] = [0x8B, 0x45, 0x10, 0x8B, 0x5D, 0x04, 0x50];

/// The task register of a thread (ADR-0113): its TSS, at the ring-0
/// window its tables map to its own ring-0 page.
/// The LDT register (ADR-0134): the process's LDT.
pub(crate) fn ldt_register() -> GuestSegment {
    const LDT_TYPE: u8 = 2;
    GuestSegment {
        base: u64::from(LDT_BASE), limit: LDT_SIZE - 1, selector: LDT_SEL,
        type_: LDT_TYPE, present: 1, ..Default::default()
    }
}

pub(crate) fn task_register() -> GuestSegment {
    const BUSY_TSS_32: u8 = 11;
    GuestSegment {
        base: u64::from(RING0_WINDOW), limit: TSS_SIZE - 1, selector: TSS_SEL,
        type_: BUSY_TSS_32, present: 1, ..Default::default()
    }
}

/// The initial stack of an executable, from `[esp]` up: return address
/// (Warpine's exit trap), module handle, reserved, environment, command
/// line (see `create_initial_vcpu`).
fn exe_entry_stack(env_addr: u32, cmdline_addr: u32) -> [u32; 5] {
    [EXIT_TRAP_ADDR, EXE_MODULE_HANDLE, 0, env_addr, cmdline_addr]
}

/// The target of the `jmp rel32` at `at` (`code` = its bytes).
fn jmp_target(at: u32, code: &[u8]) -> Option<u32> {
    if code.len() < ENTRY_JMP_LEN || code[0] != 0xE9 { return None; }
    let rel = i32::from_le_bytes([code[1], code[2], code[3], code[4]]);
    Some(at.wrapping_add(ENTRY_JMP_LEN as u32).wrapping_add(rel as u32))
}

/// Whether `code` is the broken Open Watcom `__OS2Main` (see
/// `Loader::entry_misreads_stack`).
fn is_shifted_ow_main(code: &[u8]) -> bool {
    code.starts_with(&OW_SHIFTED_PROLOGUE)
        && code.windows(OW_SHIFTED_ARGS.len()).any(|w| w == OW_SHIFTED_ARGS)
}

/// Finish the memory access a vCPU exited for, so that it may be pointed
/// elsewhere at once: KVM completes an MMIO exit on the next `KVM_RUN`,
/// and changing the registers before that loses the change (KVM API). One
/// `KVM_RUN` with `immediate_exit` set — what a kick sets — completes it
/// and returns at once without entering the guest.
fn finish_mmio(vcpu: &mut dyn VcpuBackend) {
    vcpu.kicker().kick();
    match vcpu.run() {
        Ok(VmExit::Interrupted) => {}
        other => warn!("  finishing an MMIO access returned {:?}", other.map(|e| format!("{e:?}"))),
    }
}

/// Exits to memory past guest RAM in a row, with no other exit between
/// them, after which a thread ends as a trap (`TC_TRAP`): about a second
/// at the 1 ms each such exit sleeps.
const MMIO_STORM_LIMIT: u32 = 1000;

impl super::Loader {
    pub(crate) fn setup_guest(&self, lx_file: &LxFile) -> (u64, u64, u64) {
        self.take_inherited_files();
        let entry_eip = lx_file.object_table[lx_file.header.eip_object as usize - 1].base_address as u64 + lx_file.header.eip as u64;
        let entry_esp = lx_file.object_table[lx_file.header.esp_object as usize - 1].base_address as u64 + lx_file.header.esp as u64;

        let tib_base = TIB_BASE as u64;
        // Build OS/2 environment block: null-terminated KEY=VALUE strings, double-null terminated,
        // followed by the program name (null-terminated).
        // The program's OS/2 name (also what DosQueryModuleName reports).
        // The environment (a parent's, else Warpine's default), the
        // program's full name, then the command line (`inherit.rs`).
        let (env_block, cmdline_offset) = self.startup_block();
        let cmdline_offset = cmdline_offset as u32;
        // Allocate env block via memory manager so it's properly tracked
        let env_addr = self.shared.mem_mgr.lock_or_recover()
            .alloc(env_block.len() as u32)
            .expect("setup_guest: env alloc failed");
        let cmdline_addr = env_addr + cmdline_offset;
        debug!("  Environment block ({} bytes) at 0x{:08X}: {:02X?}",
            env_block.len(), env_addr, env_block);
        self.guest_write_bytes(env_addr, &env_block).expect("setup_guest: env write OOB");
        // TIB2 is placed right after TIB (TIB is ~0x40 bytes, TIB2 at TIB_BASE + 0x40)
        let tib2_addr = TIB_BASE + 0x40;
        // tib_pexchain (TIB+0x00): head of the SEH handler chain; XCPT_CHAIN_END = no handlers.
        self.guest_write::<u32>(TIB_BASE + TIB_EXCHAIN_OFFSET, XCPT_CHAIN_END)
            .expect("setup_guest: TIB.pexchain OOB");
        self.guest_write::<u32>(TIB_BASE + 0x0C, tib2_addr).expect("setup_guest: TIB.ptib2 OOB"); // tib_ptib2
        self.guest_write::<u32>(TIB_BASE + 0x18, TIB_BASE).expect("setup_guest: TIB self-ptr OOB");
        self.guest_write::<u32>(TIB_BASE + 0x30, PIB_BASE).expect("setup_guest: TIB->PIB OOB");
        // TIB2 fields
        self.guest_write::<u32>(tib2_addr, 1).expect("setup_guest: TIB2.tid OOB"); // tib2_ultid = thread 1
        self.guest_write::<u32>(tib2_addr + TIB2_PRI_OFFSET, self.start_priority().word()).expect("setup_guest: TIB2.pri OOB");
        self.write_pib_process_ids();
        self.guest_write::<u32>(PIB_BASE + PIB_PCHCMD_OFFSET, cmdline_addr).expect("setup_guest: PIB pchcmd OOB");
        self.guest_write::<u32>(PIB_BASE + PIB_PCHENV_OFFSET, env_addr).expect("setup_guest: PIB pchenv OOB");

        // Thread 1's stack: its bounds in the TIB, sparse (ADR-0114).
        let stack_object = &lx_file.object_table[lx_file.header.esp_object as usize - 1];
        let object_bytes = stack_object.size.max(stack_object.page_count.saturating_mul(PAGE_SIZE));
        // A WE program's extension gives its reserve and the part committed
        // at the start (ADR-0180 addendum part 14); the stack object bounds
        // both.
        let (stack_size, commit) = match &lx_file.we {
            Some(ext) if ext.stack_reserve != 0 => (u32::try_from(ext.stack_reserve).unwrap_or(u32::MAX), u32::try_from(ext.stack_commit).unwrap_or(0)),
            _ => (lx_file.header.stack_size, 0),
        };
        if let Some(stack) = super::vmem::MainStack::of(stack_object.base_address, object_bytes, entry_esp as u32, stack_size) {
            self.sparse_main_stack(stack.committing(commit));
        }

        self.setup_stubs();
        self.setup_idt();
        // Far16 calls into 16-bit APIs land in the 16-bit thunk tile
        // (ADR-0134 addendum), unless the program's objects are there.
        // A WE program runs no 16-bit code: it gets no tile, so no 64-bit
        // code reaches the 16-bit API handlers (they read a 16-bit stack and
        // return to a selector the caller chose).
        let objects: Vec<(u32, u32)> = lx_file.object_table.iter().map(|o| (o.base_address, o.size)).collect();
        if lx_file.we.is_none() { self.setup_far16_tile(&objects); }
        // Other Warpine processes may send signal exceptions (signals.rs).
        self.listen_for_signals();
        (entry_eip, entry_esp, tib_base)
    }

    pub(crate) fn create_initial_vcpu(&self, entry_eip: u64, entry_esp: u64) -> Box<dyn VcpuBackend> {
        // A WE program starts in long mode (ADR-0180).
        if self.is_we() {
            return self.create_initial_vcpu_we(entry_eip, entry_esp);
        }
        let mut vcpu = self.vm.create_vcpu(0).unwrap();
        // Set up 32-bit flat segment registers, CR0/CR4, GDT, IDT, and
        // thread 1's page tables (thread-local memory, ADR-0088).
        // Every thread runs paged at ring 3 (ADR-0113); the arena is empty
        // when thread 1 starts, so this fails only if guest memory is gone.
        let Some(cr3) = self.alloc_paging_block(TIB_BASE) else {
            error!("no memory for thread 1's page tables: the program cannot start");
            std::process::exit(1);
        };
        self.setup_vcpu_segments_32bit(&mut *vcpu, TIB_BASE as u64, cr3);
        let mut regs = vcpu.get_regs().unwrap();
        regs.rip = entry_eip;
        regs.rsp = entry_esp - 20;
        regs.rflags = 2;
        vcpu.set_regs(&regs).unwrap();

        // OS/2 initial stack of an executable (cdecl call of the entry
        // point): [esp] return address, [esp+4] module handle, [esp+8]
        // reserved (0), [esp+12] environment, [esp+16] command line — the
        // `pib_pchenv` / `pib_pchcmd` strings. Open Watcom's start-up code
        // (`__OS2Main( hmod, reserved, env, cmd )`, cstrto32.asm / main2o32.c)
        // reads it so; see `entry_misreads_stack` for a broken snapshot.
        let cmdline_addr = self.guest_read::<u32>(PIB_BASE + PIB_PCHCMD_OFFSET).unwrap_or(ENV_ADDR);
        let env_addr = self.guest_read::<u32>(PIB_BASE + PIB_PCHENV_OFFSET).unwrap_or(ENV_ADDR);
        let sp = regs.rsp as u32;
        for (slot, value) in exe_entry_stack(env_addr, cmdline_addr).into_iter().enumerate() {
            if self.guest_write::<u32>(sp.wrapping_add((slot as u32).wrapping_mul(4)), value).is_none() {
                // A stack object the program may not write (read-only).
                tracing::error!("the program's stack cannot be written: the program cannot start");
                std::process::exit(1);
            }
        }
        // DLLs the program imports initialize first: the program starts in
        // WARPINE.6, which calls their _DLL_InitTerm and "returns" to the
        // entry point with the entry stack as above.
        if self.shared.dll_mgr.lock_or_recover().has_pending_init() {
            let mut regs = vcpu.get_regs().unwrap();
            regs.rsp -= 4;
            self.guest_write::<u32>(regs.rsp as u32, entry_eip as u32).expect("create_initial_vcpu: stack write OOB");
            regs.rip = MAGIC_API_BASE + (WARPINE_BASE + WRP_START_PROCESS) as u64;
            vcpu.set_regs(&regs).unwrap();
        }
        if self.entry_misreads_stack(entry_eip as u32) {
            warn!("this program was built with an Open Watcom snapshot whose start-up code reads the \
                   entry stack one slot off (Open Watcom #1649, fixed 2026-08-11): its argv and \
                   environment are wrong; rebuild it with a newer Open Watcom");
        }
        vcpu
    }

    /// The length of the breakpoint instruction a 32-bit program executed
    /// at `rip` (`INT3` or `INT 3`), or None: 16-bit code, or no such
    /// instruction there (`seh::breakpoint_length`).
    fn program_breakpoint(&self, vcpu: &dyn VcpuBackend, rip: u64) -> Option<u32> {
        let sregs = vcpu.get_sregs().ok()?;
        if sregs.cs.db == 0 || sregs.cs.base != 0 {
            return None;
        }
        let at = u32::try_from(rip).ok()?;
        let code = self.guest_read_bytes(at, 2).or_else(|| self.guest_read_bytes(at, 1))?;
        super::seh::breakpoint_length(&code)
    }

    /// Whether the executable's entry point is the start-up code of the
    /// Open Watcom snapshots that declared `__OS2Main` "no return" (Open
    /// Watcom issue #1649): `jmp __OS2Main`, which then takes its four
    /// arguments one slot too low — the command line from `[esp+12]`, where
    /// the environment is. Only diagnosed: on OS/2 itself such programs
    /// fail at start-up.
    fn entry_misreads_stack(&self, entry: u32) -> bool {
        let Some(jmp) = self.guest_read_bytes(entry, ENTRY_JMP_LEN) else { return false };
        let Some(target) = jmp_target(entry, &jmp) else { return false };
        self.guest_read_bytes(target, OW_MAIN_SCAN_LEN).is_some_and(|code| is_shifted_ow_main(&code))
    }

    pub fn setup_and_run_cli(self, lx_file: &LxFile) -> ! {
        let (entry_eip, entry_esp, tib_base) = self.setup_guest(lx_file);
        let vcpu = self.create_initial_vcpu(entry_eip, entry_esp);
        self.run_vcpu(vcpu, super::threads::MAIN_VCPU_ID, tib_base);
        // Thread 1 may end by itself while other threads still run.
        self.wait_for_process_end();
        // Every thread has ended: the kernel's tables against each other
        // (debug builds, round eight K2).
        super::table_checks::check_tables_at_end(&self.shared);
        self.shared.end_pipes();
        // SAF_STARTCHILDAPP applications end with it (round seven P6).
        super::pm_startapp::end_child_apps(&self.shared);
        self.shared.leave_thread_session();
        let code = self.shared.exit_code.load(Ordering::Relaxed);
        // The whole code for the parent (exit_report.rs).
        super::exit_report::report(self.shared.end());
        std::process::exit(code);
    }

    pub fn setup_and_spawn_vcpu(self: Arc<Self>, lx_file: &LxFile) {
        let (entry_eip, entry_esp, tib_base) = self.setup_guest(lx_file);
        let vcpu = self.create_initial_vcpu(entry_eip, entry_esp);
        let loader = self;
        thread::spawn(move || {
            loader.run_vcpu(vcpu, MAIN_VCPU_ID, tib_base);
        });
    }

    /// Legacy run method for backwards compatibility
    pub fn run(self, lx_file: &LxFile, gui_sender: crate::gui::GUISender) -> ! {
        self.shared.window_mgr.lock_or_recover().gui_tx = Some(gui_sender);

        let (entry_eip, entry_esp, tib_base) = self.setup_guest(lx_file);
        let vcpu = self.create_initial_vcpu(entry_eip, entry_esp);
        self.run_vcpu(vcpu, super::threads::MAIN_VCPU_ID, tib_base);
        // Thread 1 may end by itself while other threads still run.
        self.wait_for_process_end();
        // Every thread has ended: the kernel's tables against each other
        // (debug builds, round eight K2).
        super::table_checks::check_tables_at_end(&self.shared);
        self.shared.end_pipes();
        // SAF_STARTCHILDAPP applications end with it (round seven P6).
        super::pm_startapp::end_child_apps(&self.shared);
        self.shared.leave_thread_session();
        let code = self.shared.exit_code.load(Ordering::Relaxed);
        // The whole code for the parent (exit_report.rs).
        super::exit_report::report(self.shared.end());
        std::process::exit(code);
    }

    /// Configure vCPU segment registers, CR0/CR4, GDT, and IDT for 32-bit flat mode.
    ///
    /// `cr3`: the thread's paging block (`paging.rs`). Every thread runs
    /// paged, at ring 3 (ADR-0113).
    pub(crate) fn setup_vcpu_segments_32bit(&self, vcpu: &mut dyn VcpuBackend, tib_base: u64, cr3: u32) {
        use super::ring::{user_selector, USER_RING};
        let mut sregs = vcpu.get_sregs().unwrap();
        sregs.cs.base = 0; sregs.cs.limit = 0xFFFFFFFF; sregs.cs.g = 1; sregs.cs.db = 1; sregs.cs.present = 1; sregs.cs.type_ = 11; sregs.cs.s = 1;
        sregs.cs.selector = user_selector(0x08); sregs.cs.dpl = USER_RING;
        let mut ds = sregs.cs.clone(); ds.type_ = 3; ds.selector = user_selector(0x10);
        sregs.ds = ds.clone(); sregs.es = ds.clone(); sregs.gs = ds.clone(); sregs.ss = ds.clone();
        // The thread sees its TIB through the FS window, as a reload of
        // selector 0x18 would (ADR-0110).
        let fs_base = u64::from(FS_WINDOW) + (tib_base & 0xFFF);
        let mut fs = ds; fs.base = fs_base; fs.limit = 0xFFF; fs.selector = user_selector(0x18); fs.g = 0; sregs.fs = fs;
        // PE=1 (protected mode), clear EM/TS to enable FPU, set NE for native FPU errors
        sregs.cr0 = (sregs.cr0 | 1 | (1 << 5)) & !(1u64 << 2) & !(1u64 << 3);
        // Also set CR4.OSFXSR to enable SSE instructions
        sregs.cr4 |= 1 << 9;
        // Paging with the thread's own tables (ADR-0088); CR0.WP: read-only
        // pages hold for Warpine's ring-0 stubs too (ADR-0113).
        sregs.cr3 = cr3 as u64;
        sregs.cr4 |= super::paging::CR4_PAE;
        sregs.efer |= super::paging::EFER_NXE;
        sregs.cr0 |= super::paging::CR0_PG | super::paging::CR0_WP;
        // The thread's TSS, in its ring-0 window (ADR-0113).
        sregs.tr = task_register();
        sregs.ldt = ldt_register();
        // Set up GDT and IDT registers
        sregs.gdt_base  = GDT_BASE as u64;
        sregs.gdt_limit = GDT_SIZE - 1;
        sregs.idt_base  = IDT_BASE as u64;
        sregs.idt_limit = 32 * 8 - 1;
        vcpu.set_sregs(&sregs).unwrap();
    }

    /// Run a guest thread on `vcpu` until it ends, then end the thread:
    /// free what Warpine allocated for it, keep its vCPU for reuse, wake
    /// `DosWaitThread`, and end the process when it was the last thread
    /// (or thread 1 returning from the program's entry point).
    /// Wait for the debugger's resume command, first setting the registers
    /// it wrote meanwhile on `vcpu`.
    fn gdb_wait_for_resume(&self, gdb: &super::gdb_stub::GdbState, vcpu: &mut dyn VcpuBackend) -> GdbResumeCmd {
        let cmd = gdb.wait_for_resume();
        if let Some(regs) = gdb.pending_regs.lock().unwrap_or_else(|e| e.into_inner()).take()
            && let Err(e) = vcpu.set_regs(&regs) {
            warn!("  GDB: the registers written could not be set: {e}");
        }
        if let Some(upper) = gdb.pending_upper.lock().unwrap_or_else(|e| e.into_inner()).take()
            && let Err(e) = vcpu.set_upper_regs(&upper) {
            warn!("  GDB: R8-R15 written could not be set: {e}");
        }
        cmd
    }

    pub(crate) fn run_vcpu(&self, mut vcpu: Box<dyn VcpuBackend>, vcpu_id: u32, tib_base: u64) {
        // Exit-list routines start from the thread's initial stack.
        let initial_esp = vcpu.get_regs().map_or(0, |r| r.rsp as u32);
        // Others may now kick this thread out of guest code.
        self.shared.threads.table.lock_or_recover().set_kicker(tid_of_vcpu(vcpu_id), vcpu.kicker());
        // This host thread's accesses to the thread-local page go where the
        // guest thread's own do (paging.rs).
        // Only a CR3 that is a valid block counts (paging.rs).
        let paged = vcpu.get_sregs().ok().filter(|s| s.cr0 & super::paging::CR0_PG != 0);
        super::guest_mem::set_thread_tlm_backing(paged.and_then(|s| super::paging::tlm_page_of(s.cr3)).unwrap_or(0));
        super::guest_mem::set_thread_tib(tib_base as u32);
        // Its stacking changes go in the Report after each call (ADR-0108).
        super::pm_types::set_api_thread(true);
        let end = self.vcpu_loop(&mut *vcpu, vcpu_id, initial_esp, false);
        // Its routines (`WrpAtThreadEnd`), while it still has all it had but
        // a critical section: they may wait for another thread.
        let end = match end {
            ThreadEnd::Thread(rc) => {
                self.shared.threads.release_crit_sec(tid_of_vcpu(vcpu_id));
                self.run_thread_end_routines(&mut *vcpu, vcpu_id, initial_esp, rc)
            }
            ThreadEnd::Process => end,
        };
        // A WE thread's handler calls in progress end with it.
        if self.is_we() { self.shared.we_xcpt.lock_or_recover().remove(&vcpu_id); }
        self.end_thread(vcpu, vcpu_id, end, initial_esp);
    }

    /// Block until the process ends: the last thread ended or one asked
    /// for the process to end (and its exit list has run).
    pub(crate) fn wait_for_process_end(&self) {
        self.shared.threads.wait_for_process_end(|| self.shared.exit_requested.load(Ordering::Relaxed));
    }

    /// The host thread of created thread `tid` (TIB at `tib`), started but
    /// waiting for its vCPU ([`ThreadLaunch::run`]). The host may refuse a
    /// thread (`EAGAIN` past its limits): `std::thread::spawn` would panic
    /// and end the process (security review 2026-12-08), so the error comes
    /// back instead, while the caller still holds the vCPU and what it
    /// reserved, and fails the call (`ERROR_MAX_THRDS_REACHED`). Started
    /// before the thread table records `tid`, so nothing need be undone
    /// there.
    pub(crate) fn spawn_guest_thread(&self, tid: u32, tib: u32) -> std::io::Result<ThreadLaunch> {
        #[cfg(test)]
        if tests::REFUSE_THREAD_SPAWN.with(|r| r.replace(false)) {
            return Err(std::io::ErrorKind::WouldBlock.into());
        }
        let (send, receive) = std::sync::mpsc::sync_channel::<Box<dyn VcpuBackend>>(1);
        let (vm, shared) = (Arc::clone(&self.vm), Arc::clone(&self.shared));
        // The host thread is detached: DosWaitThread waits on the thread
        // table, and the vCPU goes back to the table when the thread ends.
        thread::Builder::new().spawn(move || {
            // No vCPU: the call creating the thread failed after all.
            let Ok(vcpu) = receive.recv() else { return };
            let loader = super::Loader { vm, shared };
            loader.run_vcpu(vcpu, tid, u64::from(tib));
        })?;
        Ok(ThreadLaunch(send))
    }

    /// Give back what a thread was given: its stack's page states (a sparse
    /// stack's region), then its stack and TIB, then its paging block.
    ///
    /// The page states go first, while the stack is still allocated: once
    /// it is freed another thread may be given the same address
    /// (`DosCreateThread` for a thread waiting on this one's end), and
    /// writing the old region's pages "not present" then would unmap the
    /// new thread's stack — it faulted at its first push and never ran
    /// (thread_control_test's CREATE_SUSPENDED thread, CI once).
    pub(crate) fn release_thread_memory(&self, stack: u32, tib: u32, paging: u32) {
        self.free_page_states(stack);
        self.end_thread_locals(tib);
        let mut mem_mgr = self.shared.mem_mgr.lock_or_recover();
        mem_mgr.free(stack);
        mem_mgr.free(tib);
        drop(mem_mgr);
        if paging != 0 {
            self.free_paging_block(paging);
        }
    }

    /// The end of thread `vcpu_id`'s vCPU loop (see `run_vcpu`).
    fn end_thread(&self, mut vcpu: Box<dyn VcpuBackend>, vcpu_id: u32, mut end: ThreadEnd, initial_esp: u32) {
        let tid = tid_of_vcpu(vcpu_id);
        self.shared.threads.forget_must_complete(tid);
        self.shared.threads.priorities.lock_or_recover().thread_ended(tid);
        // Thread 1 ending as the last thread ends the process: its exit list
        // runs first, on this thread (decided under the table lock, so that
        // a thread ending at the same time cannot also be the last).
        if let ThreadEnd::Thread(rc) = end && tid == MAIN_TID {
            let claimed = {
                let table = self.shared.threads.table.lock_or_recover();
                table.running_count() == 1 && table.is_running(MAIN_TID)
                    && self.claim_exit_list(vcpu_id, rc, TC_EXIT, initial_esp)
            };
            if claimed {
                end = if self.next_exit_routine(&mut *vcpu) {
                    self.vcpu_loop(&mut *vcpu, vcpu_id, initial_esp, true)
                } else {
                    ThreadEnd::Process
                };
            }
        }
        // A tracking it was in ends (pm_track.rs): the capture goes back.
        let track = self.shared.window_mgr.lock_or_recover().tracks.get(&vcpu_id).copied();
        if let Some(s) = track { self.finish_track(vcpu_id, &s); }
        // So does a drag it was running (pm_drag.rs), so another may start.
        self.drag_left(vcpu_id, 0);
        // A thread's PM message queue goes with it, so that input for its
        // windows is dropped instead of waiting for a reader that is gone.
        {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let refused = wm.thread_queue(vcpu_id).map_or_else(Vec::new, |hmq| {
                // Its windows go too, without WM_DESTROY: there is no thread
                // left to run their procedures.
                wm.destroy_queue_windows(hmq);
                let refused = wm.drain_sent(hmq);
                wm.destroy_mq(vcpu_id, hmq);
                refused
            });
            // So do its hook and send-call state (pm_hook.rs), and what else
            // PM keeps by thread (ADR-0191 addendum, ADR-0193 rule 4).
            wm.hooks.forget_thread(vcpu_id);
            wm.forget_thread(vcpu_id);
            drop(wm);
            self.free_pending_guest_blocks();
            // Its last error is no later thread's on this vCPU, and its
            // pointers are the process's (pointers before window_mgr: taken
            // after it is let go).
            self.shared.pm_errors.forget_thread(vcpu_id);
            self.shared.pointers.lock_or_recover().forget_thread(vcpu_id);
            // Messages other programs sent to its windows will not run, and
            // its own sends to other programs are given up (pm_remote.rs).
            self.refuse_sent(refused);
            self.forget_remote_sends(vcpu_id);
            self.clip_thread_ended(vcpu_id);
            // Its switch-list changes (its frames destroyed) told now, not
            // with another thread's next call (round four).
            super::pm_switch::send_switch_notes(&self.shared);
        }
        // Arenas of containers destroyed with them (pm_container.rs).
        self.free_pending_guest_blocks();
        // A module it was initializing keeps no other thread waiting.
        self.end_thread_loads(vcpu_id);
        self.egl_thread_ended(vcpu_id);
        // The keyboard is free of its bond (kbd_focus.rs).
        self.shared.kbd_focus.thread_ended(&self.shared, tid);
        self.shared.socket_mgr.lock_or_recover().h_errno.thread_ended(tid);
        // Mutex semaphores it still owns lose their owner (ERROR_SEM_OWNER_DIED
        // for the next requester); before its vCPU can go to a new thread.
        self.shared.sem_mgr.lock_or_recover().owner_ended(vcpu_id, tid);
        // Its memory and its slot of the session's THREADS= limit go back
        // before the table says it ended: a DosWaitThread that sees it ended
        // (it polls, and wakes at any thread's end) must find both free for
        // the next thread or child process (a CI run of threads_limit_test
        // on a slow host, 2026-11-28). Its vCPU runs no guest code any more.
        let memory = self.shared.threads.table.lock_or_recover().take_memory(tid);
        super::guest_mem::set_thread_tlm_backing(0);
        if let Some(mem) = memory {
            self.release_thread_memory(mem.stack, mem.tib, mem.paging);
        }
        self.shared.thread_slots.lock_or_recover().release_thread();
        let (outcome, _) = {
            let mut table = self.shared.threads.table.lock_or_recover();
            let ended = table.end(tid);
            // Only created threads' vCPUs are reused (thread 1's runs on the
            // initial vCPU).
            if vcpu_id != MAIN_VCPU_ID {
                table.put_vcpu(vcpu);
            }
            ended
        };
        // A critical section the thread was in ends with it.
        self.shared.threads.release_crit_sec(tid);
        match end {
            ThreadEnd::Thread(rc) => {
                info!("  [VCPU {}] Thread {} ended (rc={}).", vcpu_id, tid, rc);
                if outcome == EndOutcome::LastThread {
                    self.end_process(rc);
                }
            }
            ThreadEnd::Process => {
                // Every path that ends a loop this way has already asked
                // for the process to end; make sure it does — unless the
                // thread stopped for another one running the exit list.
                if !self.stopped_by_exit_list(vcpu_id) {
                    self.shared.exit_requested.store(true, Ordering::Relaxed);
                }
            }
        }
        self.shared.threads.ended.notify_all();
    }

    /// The state a 32-bit program's call returns to with `NO_ERROR`: what
    /// the handlers of an exception it raises or unwinds see.
    fn caller_context(&self, vcpu: &dyn VcpuBackend) -> FaultContext {
        let (regs, sregs) = (vcpu.get_regs().unwrap(), vcpu.get_sregs().unwrap());
        FaultContext {
            eax: NO_ERROR, ebx: regs.rbx as u32, ecx: regs.rcx as u32, edx: regs.rdx as u32,
            esi: regs.rsi as u32, edi: regs.rdi as u32, ebp: regs.rbp as u32,
            esp: regs.rsp.wrapping_add(4) as u32, eip: self.guest_read::<u32>(regs.rsp as u32).unwrap_or(0), eflags: regs.rflags as u32,
            cs: sregs.cs.selector, ds: sregs.ds.selector, es: sregs.es.selector,
            fs: sregs.fs.selector, gs: sregs.gs.selector, ss: sregs.ss.selector,
        }
    }

    /// An unhandled exception ends the process with exit code 1 — after its
    /// exit list (`TC_EXCEPTION`); in an exit-list routine it ends just
    /// that routine. `None`: the vCPU now runs a routine.
    /// `tc`: the termination code exit-list routines get (`TC_EXCEPTION`,
    /// `TC_KILLPROCESS` for a signal).
    fn end_by_exception(&self, vcpu: &mut dyn VcpuBackend, vcpu_id: u32, initial_esp: u32,
                        callback_stack: &mut Vec<CallbackFrame>, tc: u32) -> Option<ThreadEnd> {
        const EXCEPTION_EXIT_CODE: u32 = 1;
        if self.runs_exit_list(vcpu_id) {
            return (!self.next_exit_routine(vcpu)).then_some(ThreadEnd::Process);
        }
        match self.begin_exit_list(vcpu, vcpu_id, EXCEPTION_EXIT_CODE, tc, initial_esp, callback_stack) {
            ExitListStart::Running => None,
            ExitListStart::Finished => Some(ThreadEnd::Process),
            ExitListStart::NotStarted => {
                if !self.stopped_by_exit_list(vcpu_id) {
                    self.shared.threads.ends_with(tc);
                    self.shared.exit_code.store(EXCEPTION_EXIT_CODE as i32, Ordering::Relaxed);
                    self.shared.exit_requested.store(true, Ordering::Relaxed);
                }
                Some(ThreadEnd::Process)
            }
        }
    }

    /// A fault no exception handler can see — a triple fault (`TC_TRAP`), a
    /// KVM error or an exit Warpine cannot handle (`TC_HARDERROR`) — on
    /// thread `vcpu_id`: the process ends with exit code 1, after its exit
    /// list where that is safe:
    /// - on another thread, thread 1 runs the exit list (asked for like a
    ///   termination from outside); the faulting thread waits for the end
    ///   (at most `KILL_GRACE`) and is not used again;
    /// - on thread 1, when `restart` holds the segment state it started
    ///   with (32-bit or WE code), which is put back; a vCPU that fails again
    ///   in a routine ends the process;
    /// - in an exit-list routine, the routine has ended (the next one runs
    ///   when the vCPU can run again).
    ///
    /// `None`: the vCPU now runs an exit-list routine.
    fn end_by_fault(&self, vcpu: &mut dyn VcpuBackend, vcpu_id: u32, initial_esp: u32,
                    restart: Option<&super::vm_backend::GuestSregs>,
                    callback_stack: &mut Vec<CallbackFrame>, tc: u32) -> Option<ThreadEnd> {
        const FAULT_EXIT_CODE: u32 = 1;
        // The segment state the thread started with (its page tables are
        // out of its reach at ring 3). A fault the vCPU was still
        // delivering is dropped.
        let reset = |vcpu: &mut dyn VcpuBackend| restart.is_some_and(|s| {
            vcpu.clear_pending_events().is_ok() && vcpu.set_sregs(s).is_ok()
        });
        if self.runs_exit_list(vcpu_id) {
            if reset(vcpu) && self.next_exit_routine(vcpu) { return None; }
            self.request_process_exit(FAULT_EXIT_CODE);
            return Some(ThreadEnd::Process);
        }
        if tid_of_vcpu(vcpu_id) != MAIN_TID {
            self.wait_for_thread_1_to_end(FAULT_EXIT_CODE, tc);
            return Some(ThreadEnd::Process);
        }
        if reset(vcpu) {
            match self.begin_exit_list(vcpu, vcpu_id, FAULT_EXIT_CODE, tc, initial_esp, callback_stack) {
                ExitListStart::Running => return None,
                ExitListStart::Finished => return Some(ThreadEnd::Process),
                ExitListStart::NotStarted => {}
            }
        }
        if !self.stopped_by_exit_list(vcpu_id) {
            self.shared.threads.ends_with(tc);
            self.request_process_exit(FAULT_EXIT_CODE);
        }
        Some(ThreadEnd::Process)
    }

    /// Run thread `vcpu_id` until it ends. `initial_esp` is where its
    /// stack started (exit-list routines start there); `resumed`: the loop
    /// goes on after the thread's own end to run the exit list.
    ///
    /// A thread that ends inside call chains (`DosExit` from a window
    /// procedure a chain called) leaves their scratch blocks (message
    /// interest, playback, standard dialogs); they are
    /// freed with the thread's other leftovers (`pending_guest_frees`,
    /// round eight R5).
    pub(crate) fn vcpu_loop(&self, vcpu: &mut dyn VcpuBackend, vcpu_id: u32, initial_esp: u32, resumed: bool) -> ThreadEnd {
        super::interrupt::runs_vcpu(vcpu_id);
        let mut callback_stack: Vec<CallbackFrame> = Vec::new();
        let end = self.vcpu_loop_with(vcpu, vcpu_id, initial_esp, resumed, &mut callback_stack);
        // What its calls held is let go (a chain's scratch block, a modal
        // dialog, round thirty-one); another program's message it was
        // answering gets its answer, or the sender would wait for ever
        // (code review 2026-12-17).
        for frame in callback_stack.into_iter().rev() { self.let_go(frame); }
        end
    }

    /// [`Self::vcpu_loop`]'s loop, on `callback_stack`.
    fn vcpu_loop_with(&self, vcpu: &mut dyn VcpuBackend, vcpu_id: u32, initial_esp: u32, resumed: bool,
                      callback_stack: &mut Vec<CallbackFrame>) -> ThreadEnd {
        let tid = tid_of_vcpu(vcpu_id);
        // The segment state an exit-list routine can run with after a fault
        // (`end_by_fault`): a 32-bit thread's, or a WE thread's long mode
        // (64-bit code: L set, D clear; ADR-0180 addendum, robustness
        // part 3).
        let restart_sregs = vcpu.get_sregs().ok().filter(|s| (s.cs.db != 0 && s.ss.db != 0) || s.cs.l != 0);

        vcpu.enable_software_breakpoints().unwrap();

        debug!("  [VCPU {}] Started at EIP=0x{:08X}", vcpu_id, vcpu.get_regs().unwrap().rip);

        // If a GDB stub is attached, pause at the entry point and wait for the
        // first 'continue' or 'step' command before executing any guest code.
        if !resumed && let Some(gdb) = self.shared.gdb_state.as_ref() {
            gdb.started.store(true, Ordering::Release);
            gdb.notify_stopped(GdbStopInfo::of(GdbVcpuStopReason::Initial, &*vcpu));
            match self.gdb_wait_for_resume(gdb, &mut *vcpu) {
                GdbResumeCmd::Kill => return ThreadEnd::Process,
                GdbResumeCmd::Step => {
                    vcpu.set_single_step(true).unwrap();
                }
                GdbResumeCmd::Continue => {}
            }
        }

        // The TLB epoch this vCPU's TLB is clean for (ADR-0114 addendum).
        let tlb = self.shared.tlb.register();
        let mut tlb_epoch = self.shared.tlb.current();
        // This thread freed memory since its TLB was last flushed. It starts
        // so: its page table can have changed since the vCPU was set up, or
        // since an earlier loop on it registered (an exit-list routine's).
        let mut freed_since_flush = true;
        // Exits to memory past guest RAM in a row (see MMIO_STORM_LIMIT).
        let mut mmio_run: u32 = 0;

        loop {
            // Another thread is in a critical section (DosEnterCritSec):
            // do not enter the guest until it ends. Giving up means the
            // thread is to end, which the checks below do.
            self.wait_crit_sec(vcpu_id);
            // Check if shutdown has been requested
            if self.shared.exit_requested.load(Ordering::Relaxed) {
                return ThreadEnd::Process;
            }
            // Another thread runs the exit list: every other thread ends.
            if self.stopped_by_exit_list(vcpu_id) {
                info!("  [VCPU {}] Thread {} stopped for exit-list processing.", vcpu_id, tid);
                return ThreadEnd::Process;
            }
            // DosSuspendThread: do not enter the guest until resumed (a
            // killed thread too: it ends when resumed), then look at
            // everything again (a critical section may have begun).
            if self.shared.threads.wait_while_suspended(tid, || self.shutting_down()) {
                continue;
            }
            // DosKillThread: end like DosExit(EXIT_THREAD).
            if self.shared.threads.table.lock_or_recover().is_killed(tid) {
                info!("  [VCPU {}] Thread {} killed.", vcpu_id, tid);
                return ThreadEnd::Thread(NO_ERROR);
            }
            // A signal exception for thread 1 (DosSendSignalException).
            match self.signal_action(&*vcpu, vcpu_id) {
                SignalAction::None => {}
                SignalAction::Dispatch(dispatch) => {
                    if !setup_exception_dispatch(&mut *vcpu, self, callback_stack, dispatch) {
    match self.end_by_exception(&mut *vcpu, vcpu_id, initial_esp, callback_stack, TC_EXCEPTION) {
        Some(end) => return end,
        None => continue,
    }
}
                    continue;
                }
                SignalAction::We(signal) if self.we_signal_to_handlers(&mut *vcpu, vcpu_id, signal) => continue,
                SignalAction::EndProcess | SignalAction::We(_) => {
                    match self.begin_exit_list(&mut *vcpu, vcpu_id, SIGNAL_EXIT_CODE, TC_KILLPROCESS,
                                               initial_esp, callback_stack) {
                        ExitListStart::Running => continue,
                        ExitListStart::Finished => return ThreadEnd::Process,
                        ExitListStart::NotStarted => {}
                    }
                    self.end_process_by(SIGNAL_EXIT_CODE, TC_KILLPROCESS);
                    return ThreadEnd::Process;
                }
                SignalAction::Terminate { rc, tc } => {
                    // The process ends as DosExit(EXIT_PROCESS) would, its exit
                    // list with `tc` (a closed session, the end of piped input,
                    // a fault on another thread).
                    match self.begin_exit_list(&mut *vcpu, vcpu_id, rc, tc, initial_esp, callback_stack) {
                        ExitListStart::Running => continue,
                        ExitListStart::Finished => return ThreadEnd::Process,
                        ExitListStart::NotStarted => {}
                    }
                    self.end_process_by(rc, tc);
                    return ThreadEnd::Process;
                }
            }

            // GDB Ctrl-C, or a module loaded or freed (ADR-0104): pause
            // the vCPU and wait for a resume command.
            if let Some(gdb) = self.shared.gdb_state.as_ref()
                && gdb.stop_requested.swap(false, Ordering::AcqRel) {
                let library = gdb.library_event.swap(false, Ordering::AcqRel);
                gdb.notify_stopped(GdbStopInfo::of(if library { GdbVcpuStopReason::Library } else { GdbVcpuStopReason::Interrupt }, &*vcpu));
                match self.gdb_wait_for_resume(gdb, &mut *vcpu) {
                    GdbResumeCmd::Kill => return ThreadEnd::Process,
                    GdbResumeCmd::Step => {
                        vcpu.set_single_step(true).unwrap();
                    }
                    GdbResumeCmd::Continue => {
                        vcpu.set_single_step(false).unwrap();
                    }
                }
            }

            // The allocator's allocations and frees into the page tables
            // (ADR-0114).
            self.sync_allocations();
            // Pages lost access since this vCPU last ran (ADR-0114):
            // reload CR3 so that its TLB forgets them.
            // So did the memory this thread freed (free memory is not
            // present), which only this thread's TLB is flushed for.
            let epoch = self.shared.tlb.enter(&tlb);
            freed_since_flush |= super::managers::take_freed_here();
            if epoch != tlb_epoch || freed_since_flush {
                // A flush that fails leaves the vCPU dirty (security
                // review 2026-12-08): it does not run guest code, and it
                // is tried again before it next does. The process ends as
                // by a failed KVM_RUN (`end_by_fault`): an exit-list
                // routine runs only once a flush has worked, and while
                // flushes fail each routine ends unrun.
                if let Err(e) = flush_tlb(&mut *vcpu) {
                    super::vmem::TlbSync::leave(&tlb);
                    let report = self.collect_crash_report(
                        &*vcpu, vcpu_id,
                        CrashContext::KvmRunError { description: format!("TLB flush: {e}") },
                    );
                    self.dump_crash_report(&report);
                    match self.end_by_fault(&mut *vcpu, vcpu_id, initial_esp, restart_sregs.as_ref(),
                                            callback_stack, TC_HARDERROR) {
                        Some(end) => return end,
                        None => continue,
                    }
                }
                tlb_epoch = epoch;
                freed_since_flush = false;
            }
            super::vmem::TlbSync::clean(&tlb, tlb_epoch);
            let res = vcpu.run();
            super::vmem::TlbSync::leave(&tlb);
            if let Err(e) = res {
                let report = self.collect_crash_report(
                    &*vcpu, vcpu_id,
                    CrashContext::KvmRunError { description: e.clone() },
                );
                self.dump_crash_report(&report);
                // KVM_RUN failed (TC_HARDERROR). The exit list is tried on
                // this vCPU with its starting segment state put back; if it
                // fails again, `end_by_fault` ends the process.
                match self.end_by_fault(&mut *vcpu, vcpu_id, initial_esp, restart_sregs.as_ref(),
                                        callback_stack, TC_HARDERROR) {
                    Some(end) => return end,
                    None => continue,
                }
            }
            let exit = res.unwrap();
            // Memory past guest RAM reads as zeros, but a run of such
            // exits with nothing else between them (kicks aside) is a guest that makes
            // no progress (a page walk through a CR3 or table entry the
            // guest pointed past its memory, a loop over memory it does
            // not have): it ends as a trap instead of spinning forever.
            if matches!(exit, VmExit::MmioRead { .. } | VmExit::MmioWrite { .. }) {
                mmio_run += 1;
                if mmio_run >= MMIO_STORM_LIMIT {
                    mmio_run = 0;
                    let report = self.collect_crash_report(&*vcpu, vcpu_id, CrashContext::UnhandledVmexit {
                        description: format!("{MMIO_STORM_LIMIT} accesses in a row to memory past guest RAM"),
                    });
                    self.dump_crash_report(&report);
                    finish_mmio(&mut *vcpu);
                    match self.end_by_fault(&mut *vcpu, vcpu_id, initial_esp, restart_sregs.as_ref(),
                                            callback_stack, TC_TRAP) {
                        Some(end) => return end,
                        None => continue,
                    }
                }
            } else if !matches!(exit, VmExit::Interrupted) {
                // A kick (the paging watch's, every 250 ms) is no progress.
                mmio_run = 0;
            }
            match exit {
                VmExit::Debug(vector) => {
                    // ── GDB single-step or software breakpoint ────────────────
                    if let Some(gdb) = self.shared.gdb_state.as_ref() {
                        let regs  = vcpu.get_regs().unwrap();
                        let flat_pc = (vcpu.get_sregs().unwrap().cs.base + regs.rip) as u32;

                        // One of GDB's software breakpoints (an INT 3 it had
                        // written): KVM stops with RIP *at* the INT 3, as the
                        // API thunks rely on (code review 2026-12-04: RIP − 1
                        // was looked up, so they were taken for single steps).
                        // The client removes and reinserts its breakpoints
                        // around the step past it, so memory is left alone.
                        let is_gdb_bp = vector != DB_VECTOR
                            && gdb.sw_breakpoints.lock().unwrap().contains_key(&flat_pc);
                        if is_gdb_bp {
                            vcpu.set_single_step(false).unwrap();
                            gdb.notify_stopped(GdbStopInfo::of(GdbVcpuStopReason::SwBreakpoint, &*vcpu));
                            match self.gdb_wait_for_resume(gdb, &mut *vcpu) {
                                GdbResumeCmd::Kill => return ThreadEnd::Process,
                                GdbResumeCmd::Step => {
                                    vcpu.set_single_step(true).unwrap();
                                }
                                GdbResumeCmd::Continue => {}
                            }
                            continue;
                        }

                        // A single step (#DB) stops outside Warpine's API
                        // thunks and exception stubs; an INT 3 of the
                        // program's own (#BP) goes on as without a debugger.
                        let rip = regs.rip;
                        let flat_rip_ss = u64::from(flat_pc);
                        let in_api_range = rip >= MAGIC_API_BASE && rip < MAGIC_API_BASE + STUB_AREA_SIZE as u64;
                        let in_idt_range = rip >= IDT_HANDLER_BASE as u64 && rip < IDT_HANDLER_BASE as u64 + 32 * 16;
                        let in_far16_range  = flat_rip_ss >= FAR16_THUNK_BASE as u64 && flat_rip_ss < (FAR16_THUNK_BASE + TILE_SIZE) as u64;
                        if vector == DB_VECTOR && !in_api_range && !in_idt_range && !in_far16_range {
                            // Single-step stop.
                            vcpu.set_single_step(false).unwrap();
                            gdb.notify_stopped(GdbStopInfo::of(GdbVcpuStopReason::SingleStep, &*vcpu));
                            match self.gdb_wait_for_resume(gdb, &mut *vcpu) {
                                GdbResumeCmd::Kill => return ThreadEnd::Process,
                                GdbResumeCmd::Step => {
                                    vcpu.set_single_step(true).unwrap();
                                }
                                GdbResumeCmd::Continue => {}
                            }
                            continue;
                        }
                    }

                    let rip = vcpu.get_regs().unwrap().rip;
                    // In 16-bit mode KVM reports rip as the segment offset, not the flat address.
                    // Compute flat_rip = CS.base + rip for range checks (harmless in 32-bit: CS.base=0).
                    let flat_rip = vcpu.get_sregs().unwrap().cs.base + rip;
                    // Check if this is from an IDT exception handler stub
                    if rip >= IDT_HANDLER_BASE as u64 && rip < IDT_HANDLER_BASE as u64 + 32 * 16 && self.is_we() {
                        // A WE program's exception (ADR-0180 addendum): to
                        // its handlers; with none taking it, it ends as a
                        // trap with its report.
                        let frame = self.we_exception_frame(&*vcpu);
                        let fault = frame.map(|f| self.we_fault_kind(&*vcpu, f));
                        // A stale TLB entry, memory allocated just now:
                        // settled, and the program goes on.
                        if let Some(frame) = frame && fault == Some(super::we_thread::WeFault::Settled)
                            && self.we_resume(&mut *vcpu, frame) {
                            continue;
                        }
                        // Its exception handlers (ADR-0180 addendum,
                        // robustness parts 7 and 13), when it has any.
                        if let (Some(frame), Some(fault)) = (frame, fault)
                            && self.we_fault_to_handlers(&mut *vcpu, vcpu_id, frame, fault) {
                            continue;
                        }
                        // A guard page nobody took (the stack growing, its
                        // guard moved down): on where it faulted.
                        if let Some(frame) = frame && matches!(fault, Some(super::we_thread::WeFault::Guard { .. }))
                            && self.we_resume(&mut *vcpu, frame) {
                            continue;
                        }
                        let report = self.collect_we_crash_report(&*vcpu, vcpu_id, frame);
                        self.dump_crash_report(&report);
                        match self.end_by_fault(&mut *vcpu, vcpu_id, initial_esp, restart_sregs.as_ref(),
                                                callback_stack, TC_EXCEPTION) {
                            Some(end) => return end,
                            None => continue,
                        }
                    }
                    if rip >= IDT_HANDLER_BASE as u64 && rip < IDT_HANDLER_BASE as u64 + 32 * 16 {
                        // An exception from ring 3 (ADR-0113): its frame
                        // moves to the guest's stack, so what follows reads
                        // it as at ring 0.
                        let lowered = match self.lower_ring3_frame(&mut *vcpu) {
                            Ok(words) => words,
                            Err(e) => {
                                let report = self.collect_crash_report(&*vcpu, vcpu_id, CrashContext::UnhandledVmexit {
                                    description: format!("an exception at ring 3 that cannot be delivered: {e}"),
                                });
                                self.dump_crash_report(&report);
                                match self.end_by_fault(&mut *vcpu, vcpu_id, initial_esp, restart_sregs.as_ref(),
                                                        callback_stack, TC_TRAP) {
                                    Some(end) => return end,
                                    None => continue,
                                }
                            }
                        };
                        let regs = vcpu.get_regs().unwrap();
                        let sregs = vcpu.get_sregs().unwrap();

                        // When SS has D/B=0 (16-bit stack segment — e.g. a tiled Far16
                        // descriptor), the CPU uses SP (the low 16 bits of ESP) as the
                        // effective stack pointer.  All pushes/pops address
                        // SS.base + SP, NOT SS.base + ESP.  The full RSP reported by KVM
                        // still holds the original 32-bit ESP with its upper 16 bits
                        // unchanged, so reading the exception frame from `regs.rsp as u32`
                        // would land in completely the wrong memory and produce all-zero
                        // values.  Detect this case and compute the correct address.
                        let frame_base = if sregs.ss.db == 0 {
                            sregs.ss.base as u32 + regs.rsp as u16 as u32
                        } else {
                            regs.rsp as u32
                        };

                        // Stack layout: [vector_num] [error_code_or_fake] [fault_EIP] [fault_CS] [fault_EFLAGS];
                        // from ring 3, the words the CPU left on the ring-0
                        // page (the guest's stack copy can be rewritten).
                        let read = |at: u32, or: u32| self.system_read::<u32>(frame_base.wrapping_add(at)).unwrap_or(or);
                        let [vector, error_code, fault_eip, fault_cs, fault_eflags] =
                            lowered.unwrap_or_else(|| [read(0, 0xFF), read(4, 0), read(8, 0), read(12, 0), read(16, 0)]);

                        // ── Far16 thunk bypass ───────────────────────────────
                        // Watcom __Far16 thunks do `JMP FAR <tiled_sel>:<off>`
                        // to enter 16-bit mode.  That works, unless the
                        // program's objects cover the 16-bit thunk tile
                        // (`setup_far16_tile`): then we intercept the #GP,
                        // fully unwind the thunk, and return 0 to the caller.
                        //
                        // Thunk prologue pattern (Watcom):
                        //   PUSH EBP/EDI/EBX/EDX/ES/DS   (6 saves, 24 bytes)
                        //   MOV EBP, ESP                  (EBP = top of saves)
                        //   PUSH SS; PUSH EBP             ([EBP-4]=SS, [EBP-8]=EBP)
                        //   ...param conversion, 16-bit SS:SP switch...
                        //   66 EA xx xx xx xx              JMP FAR ptr16:16  ← #GP
                        //
                        // To unwind: find the saved EBP on the 32-bit stack
                        // (self-referential: value at addr == addr+8, with
                        // [addr+4]==0x10 as saved SS), then read the saved
                        // registers and return address from [EBP+0..EBP+24].
                        if vector == 13 && fault_cs & !3 == 0x08 {
                            // The error code names the selector: an LDT tile
                            // (its TI bit, ADR-0134) or a GDT code tile.
                            let err_sel_index = error_code / 8;
                            let is_tiled = if error_code & u32::from(SELECTOR_TI) != 0 {
                                err_sel_index < NUM_TILES
                            } else {
                                (TILED_CODE_START_INDEX..TILED_CODE_START_INDEX + NUM_CODE_TILES).contains(&err_sel_index)
                            };
                            if is_tiled {
                                let b0 = self.system_read::<u8>(fault_eip).unwrap_or(0);
                                let b1 = self.system_read::<u8>(fault_eip.wrapping_add(1)).unwrap_or(0);
                                let b2 = self.system_read::<u8>(fault_eip.wrapping_add(2)).unwrap_or(0);

                                // Two known Far16 thunk patterns that fault with a tiled selector:
                                //   Pattern A (Watcom __Far16 JMP):  66 EA <off16> <sel16>
                                //   Pattern B (LSS stack-switch):    66 0F B2 24 24
                                //                                     66 EA <off16> <sel16>
                                // Pattern B faults at the LSS (trying to load a DPL=2 tile
                                // selector into SS at CPL=0) before ever reaching the JMP FAR.
                                // Both patterns use the same Watcom thunk frame layout so the
                                // self-referential EBP scan and unwind path are identical.
                                let is_jmp_far = b0 == 0x66 && b1 == 0xEA;
                                // `66 0F B2 24 24` = LSS SP, [ESP] with 16-bit operand override
                                let is_lss_sp_esp = b0 == 0x66 && b1 == 0x0F && b2 == 0xB2;

                                if is_jmp_far || is_lss_sp_esp {
                                    // For the JMP FAR variant the target is inline.
                                    // For the LSS variant the JMP FAR follows at +5.
                                    let jmp_base = if is_jmp_far { fault_eip.wrapping_add(2) } else { fault_eip.wrapping_add(7) };
                                    let target_off = self.guest_read::<u16>(jmp_base).unwrap_or(0);
                                    let target_sel = self.guest_read::<u16>(jmp_base.wrapping_add(2)).unwrap_or(0);

                                    // Scan the 32-bit stack for the self-referential
                                    // PUSH EBP pattern: val == addr+8, [addr+4]==0x10.
                                    let stack_upper = (regs.rsp as u32) & 0xFFFF0000;
                                    let scan_start = stack_upper | 0xFF00; // near top of page
                                    let scan_end   = stack_upper;
                                    let mut saved_ebp: Option<u32> = None;
                                    let mut addr = scan_start;
                                    while addr >= scan_end + 8 {
                                        let val = self.guest_read::<u32>(addr).unwrap_or(0);
                                        if val == addr + 8 {
                                            let ss_val = self.guest_read::<u16>(addr.wrapping_add(4)).unwrap_or(0);
                                            if ss_val & !3 == 0x10 {
                                                saved_ebp = Some(val);
                                                break;
                                            }
                                        }
                                        addr = addr.wrapping_sub(4);
                                    }

                                    if let Some(ebp) = saved_ebp {
                                        // Read saved registers from [EBP+0..EBP+24]
                                        let _s_ds = self.guest_read::<u32>(ebp).unwrap_or(0x10);
                                        let _s_es = self.guest_read::<u32>(ebp.wrapping_add(4)).unwrap_or(0x10);
                                        let s_edx = self.guest_read::<u32>(ebp.wrapping_add(8)).unwrap_or(0);
                                        let s_ebx = self.guest_read::<u32>(ebp.wrapping_add(12)).unwrap_or(0);
                                        let s_edi = self.guest_read::<u32>(ebp.wrapping_add(16)).unwrap_or(0);
                                        let s_ebp = self.guest_read::<u32>(ebp.wrapping_add(20)).unwrap_or(0);
                                        let ret_addr = self.guest_read::<u32>(ebp.wrapping_add(24)).unwrap_or(0);
                                        log::warn!("[VCPU {}] Bypassing Far16 thunk ({}): \
                                                   JMP FAR 0x{:04X}:0x{:04X} \
                                                   at EIP=0x{:08X} → return to 0x{:08X}",
                                                  vcpu_id,
                                                  if is_lss_sp_esp { "LSS+JMP" } else { "JMP" },
                                                  target_sel, target_off, fault_eip, ret_addr);

                                        let mut regs = vcpu.get_regs().unwrap();
                                        regs.rip = ret_addr as u64;
                                        regs.rsp = (ebp + 28) as u64; // past saved regs + return addr
                                        regs.rax = 0; // return "success" / null
                                        regs.rbx = s_ebx as u64;
                                        regs.rdx = s_edx as u64;
                                        regs.rdi = s_edi as u64;
                                        regs.rbp = s_ebp as u64;
                                        regs.rflags = super::ring::guest_eflags(fault_eflags);
                                        vcpu.set_regs(&regs).unwrap();

                                        let mut sregs = vcpu.get_sregs().unwrap();
                                        // Restore the 32-bit flat segments at ring 3,
                                        // each whole from its descriptor: the thunk's
                                        // LSS may have left SS a 16-bit LDT tile
                                        // (G = 0, B = 0), and patching only base and
                                        // limit made a state Intel's VM entry refuses
                                        // (a 4 GB limit with G = 0).
                                        if let (Some(cs), Some(data)) = (self.gdt_segment(super::ring::user_selector(0x08)),
                                                                         self.gdt_segment(super::ring::user_selector(0x10))) {
                                            sregs.cs = cs;
                                            sregs.ds = data.clone();
                                            sregs.es = data.clone();
                                            sregs.ss = data;
                                        }
                                        vcpu.set_sregs(&sregs).unwrap();
                                        continue;
                                    } else {
                                        log::warn!("[VCPU {}] Far16 thunk at EIP=0x{:08X}: \
                                                   could not find saved frame, crashing",
                                                  vcpu_id, fault_eip);
                                    }
                                }
                            }
                        }

                        // ── SEH dispatch ────────────────────────────────────
                        // Reconstruct the fault-time register state.  The IDT
                        // stub only pushed vector + error_code + INT3 so all
                        // general-purpose registers still reflect the fault context.
                        // The pre-fault ESP is the current frame_base + 20 (the five
                        // dwords pushed by the exception stub and CPU, both variants).
                        let fault_ctx = FaultContext {
                            eax:    regs.rax as u32,
                            ebx:    regs.rbx as u32,
                            ecx:    regs.rcx as u32,
                            edx:    regs.rdx as u32,
                            esi:    regs.rsi as u32,
                            edi:    regs.rdi as u32,
                            ebp:    regs.rbp as u32,
                            esp:    frame_base + 20,  // pre-fault stack pointer
                            eip:    fault_eip,
                            eflags: fault_eflags,
                            cs:     fault_cs as u16,
                            ds:     sregs.ds.selector,
                            es:     sregs.es.selector,
                            fs:     sregs.fs.selector,
                            gs:     sregs.gs.selector,
                            ss:     sregs.ss.selector,
                        };

                        // A page fault in memory DosAllocMem allocated
                        // (ADR-0114): a stale TLB entry runs the
                        // instruction again; a guard page, now without its
                        // guard, raises XCPT_GUARD_PAGE_VIOLATION, which
                        // with no handler goes on where it faulted.
                        if vector == PAGE_FAULT_VECTOR {
                            let write = error_code & PF_ERROR_WRITE != 0;
                            let fetch = error_code & PF_ERROR_FETCH != 0;
                            let addr = sregs.cr2 as u32;
                            match self.page_fault_kind(addr, write, fetch) {
                                Some(super::vmem::FaultKind::Retry) => {
                                    self.resume_fault(vcpu, &fault_ctx);
                                    continue;
                                }
                                Some(super::vmem::FaultKind::Guard) => {
                                    let access = if write { XCPT_WRITE_ACCESS } else { XCPT_READ_ACCESS };
                                    let dispatch = if guest_stack_ok(regs.rsp) {
                                        self.chain_dispatch(vcpu_id, fault_ctx.clone(), XCPT_GUARD_PAGE_VIOLATION, 0, &[access, addr])
                                    } else { None };
                                    if let Some(exc_dispatch) = dispatch {
                                        if !setup_exception_dispatch(&mut *vcpu, self, callback_stack, exc_dispatch) {
    match self.end_by_exception(&mut *vcpu, vcpu_id, initial_esp, callback_stack, TC_EXCEPTION) {
        Some(end) => return end,
        None => continue,
    }
}
                                    } else {
                                        self.resume_fault(vcpu, &fault_ctx);
                                    }
                                    continue;
                                }
                                // A thread's stack reached its bottom pages
                                // (now committed, for the handler).
                                Some(super::vmem::FaultKind::StackExhausted) => {
                                    let dispatch = if guest_stack_ok(regs.rsp) {
                                        self.chain_dispatch(vcpu_id, fault_ctx.clone(), XCPT_UNABLE_TO_GROW_STACK, 0, &[])
                                    } else { None };
                                    if let Some(exc_dispatch) = dispatch {
                                        if !setup_exception_dispatch(&mut *vcpu, self, callback_stack, exc_dispatch) {
    match self.end_by_exception(&mut *vcpu, vcpu_id, initial_esp, callback_stack, TC_EXCEPTION) {
        Some(end) => return end,
        None => continue,
    }
}
                                        continue;
                                    }
                                    let report = self.collect_crash_report(&*vcpu, vcpu_id, CrashContext::GuestException {
                                        vector, error_code, fault_eip, fault_cs, fault_eflags,
                                    });
                                    let path = self.dump_crash_report(&report);
                                    self.show_crash_box(&report, &path);
                                    match self.end_by_exception(&mut *vcpu, vcpu_id, initial_esp, callback_stack, TC_EXCEPTION) {
                                        Some(end) => return end,
                                        None => continue,
                                    }
                                }
                                // Memory another thread allocated just now:
                                // its page is present once the allocation
                                // is in the tables.
                                None if error_code & PF_ERROR_PRESENT == 0 && self.allocated_and_present(addr) => {
                                    debug!("  [VCPU {}] #PF at 0x{:08X}: allocated meanwhile, again", vcpu_id, addr);
                                    self.resume_fault(vcpu, &fault_ctx);
                                    continue;
                                }
                                Some(super::vmem::FaultKind::Violation) | None => {}
                            }
                        }

                        // A handler call is built below the faulting stack:
                        // with no room there, no handler runs.
                        let dispatch = if guest_stack_ok(regs.rsp) {
                            self.try_hw_exception_dispatch(vcpu_id, fault_ctx, vector, error_code, sregs.cr2 as u32)
                        } else { None };
                        match dispatch {
                            Some(exc_dispatch) => {
                                // Install exception handler call on the guest stack.
                                // We reuse the IDT-stub frame area; the pre-fault ESP
                                // is carried in saved.esp and will be used on
                                // XCPT_CONTINUE_EXECUTION.
                                if !setup_exception_dispatch(&mut *vcpu, self, callback_stack, exc_dispatch) {
    match self.end_by_exception(&mut *vcpu, vcpu_id, initial_esp, callback_stack, TC_EXCEPTION) {
        Some(end) => return end,
        None => continue,
    }
}
                                continue;
                            }
                            None => {
                                // No handlers: fall through to crash report.
                                let report = self.collect_crash_report(
                                    &*vcpu, vcpu_id,
                                    CrashContext::GuestException {
                                        vector,
                                        error_code,
                                        fault_eip,
                                        fault_cs,
                                        fault_eflags,
                                    },
                                );
                                let path = self.dump_crash_report(&report);
                                self.show_crash_box(&report, &path);
                                match self.end_by_exception(&mut *vcpu, vcpu_id, initial_esp, callback_stack, TC_EXCEPTION) {
                                    Some(end) => return end,
                                    None => continue,
                                }
                            }
                        }
                    }
                    // A Far16 call: a breakpoint in the 16-bit thunk tile.
                    // Use flat_rip (CS.base + rip) since rip is a segment offset in 16-bit mode.
                    // Any other INT 3 there is the program's own: when its
                    // objects cover the tile, which was then not set up
                    // (code review 2026-12-06), or from 32-bit code.
                    if flat_rip >= FAR16_THUNK_BASE as u64 && flat_rip < (FAR16_THUNK_BASE + TILE_SIZE) as u64
                        && !self.is_we()
                        && !self.shared.far16_tile_declined.load(Ordering::Relaxed)
                        && vcpu.get_sregs().is_ok_and(|s| s.cs.db == 0) {
                        let ordinal = (flat_rip - FAR16_THUNK_BASE as u64) as u16;
                        {
                            let regs_dbg = vcpu.get_regs().unwrap();
                            let sregs_dbg = vcpu.get_sregs().unwrap();
                            let ss_base_dbg = sregs_dbg.ss.base as u32;
                            let sp_dbg = regs_dbg.rsp as u16;
                            let ret_ip_dbg = self.guest_read::<u16>(ss_base_dbg.wrapping_add(sp_dbg as u32)).unwrap_or(0);
                            let ret_cs_dbg = self.guest_read::<u16>(ss_base_dbg.wrapping_add(sp_dbg as u32).wrapping_add(2)).unwrap_or(0);
                            debug!("  [VCPU {}] 16-bit API call: ordinal {} at flat=0x{:08X}, ret=0x{:04X}:0x{:04X}, SP=0x{:04X}",
                                vcpu_id, ordinal, flat_rip, ret_cs_dbg, ret_ip_dbg, sp_dbg);
                        }
                        // A blocking 16-bit call can be interrupted as a
                        // 32-bit one is (a kill, the process end, a signal
                        // for thread 1 when it can take it): it is made
                        // again at the thunk, after the top of the loop.
                        interrupt::begin_call(tid, tid == MAIN_TID && self.can_take_signal(&*vcpu));
                        let result = self.handle_far16_call(&mut *vcpu, vcpu_id, ordinal);
                        if interrupt::end_call() {
                            debug!("  [VCPU {}] 16-bit call {} interrupted; it is made again", vcpu_id, ordinal);
                            continue;
                        }
                        if let Some(result) = result {
                            self.return16(&mut *vcpu, ordinal, result);
                            continue;
                        }
                        // A call Warpine does not provide: the bytes it
                        // would pop are not known, so the program cannot go
                        // on (ADR-0220).
                        let name = super::far16::entry_name_16(ordinal);
                        error!("  [VCPU {}] {} is a 16-bit OS/2 call Warpine does not provide; the program ends", vcpu_id, name);
                        let report = self.collect_crash_report(&*vcpu, vcpu_id, CrashContext::UnhandledVmexit {
                            description: format!("{name} is a 16-bit OS/2 call Warpine does not provide"),
                        });
                        let path = self.dump_crash_report(&report);
                        self.show_crash_box(&report, &path);
                        match self.end_by_exception(&mut *vcpu, vcpu_id, initial_esp, callback_stack, TC_EXCEPTION) {
                            Some(end) => return end,
                            None => continue,
                        }
                    }
                    if rip >= MAGIC_API_BASE && rip < MAGIC_API_BASE + STUB_AREA_SIZE as u64 {
                        if rip == EXIT_TRAP_ADDR as u64 {
                            // The thread function returned: the thread ends with
                            // its return value; thread 1 returning from the
                            // program's entry point ends the process.
                            let rc = vcpu.get_regs().map_or(0, |r| r.rax as u32);
                            if self.runs_exit_list(vcpu_id) {
                                // An exit-list routine returned instead of
                                // calling DosExitList(EXLST_EXIT): go on.
                                warn!("  [VCPU {}] exit-list routine returned without EXLST_EXIT", vcpu_id);
                                if self.next_exit_routine(&mut *vcpu) { continue; }
                                return ThreadEnd::Process;
                            }
                            if !self.returns_from_thread_end_routine(vcpu_id) {
                                info!("  [VCPU {}] Main thread returned; the process ends.", vcpu_id);
                                match self.begin_exit_list(&mut *vcpu, vcpu_id, NO_ERROR, TC_EXIT, initial_esp, callback_stack) {
                                    ExitListStart::Running => continue,
                                    ExitListStart::Finished => return ThreadEnd::Process,
                                    ExitListStart::NotStarted => {}
                                }
                                self.end_process(NO_ERROR);
                                return ThreadEnd::Process;
                            }
                            return ThreadEnd::Thread(rc);
                        }
                        // A WE program's exception handler returned
                        // (`we_xcpt.rs`): resume, the next handler, or a trap.
                        if rip == XCPT_RET_TRAP as u64 && self.is_we() {
                            match self.we_handler_returned(&mut *vcpu, vcpu_id) {
                                super::we_xcpt::Returned::Running => continue,
                                super::we_xcpt::Returned::Unhandled { tc } => {
                                    // A signal ends the program as asked, without a report.
                                    if tc != TC_KILLPROCESS {
                                        let report = self.collect_crash_report(&*vcpu, vcpu_id, CrashContext::UnhandledVmexit {
                                            description: "a WE program's exception that no handler took".into(),
                                        });
                                        self.dump_crash_report(&report);
                                    }
                                    match self.end_by_fault(&mut *vcpu, vcpu_id, initial_esp, restart_sregs.as_ref(),
                                                            callback_stack, tc) {
                                        Some(end) => return end,
                                        None => continue,
                                    }
                                }
                            }
                        }
                        if rip == CALLBACK_RET_TRAP as u64 || rip == XCPT_RET_TRAP as u64 {
                            // Calls the guest left without returning (by a
                            // longjmp) are not the one that returns now.
                            let trap_esp = vcpu.get_regs().map_or(0, |r| r.rsp);
                            self.let_go_above_return(callback_stack, trap_esp);
                            if let Some(frame) = callback_stack.pop() {
                                let mut regs = vcpu.get_regs().unwrap();
                                let result = regs.rax as u32;
                                regs.rip = frame.saved_rip;
                                regs.rsp = frame.saved_rsp;
                                match frame.kind {
                                    FrameKind::PmCallback => {
                                        // Return the window-proc result as-is
                                        // (a WE one's whole MRESULT, ADR-0188
                                        // addendum 2). _System is caller-cleanup;
                                        // the guest caller will do `add esp, N` itself.
                                        if !self.is_we() { regs.rax = result as u64; }
                                    }
                                    FrameKind::WmCreate { h_frame, veto, client_out } => {
                                        let made = !(veto && result != 0);
                                        // WM_CREATE returned; pass the window handle
                                        // back to the caller. With `veto` (both
                                        // WinCreateWindow and WinCreateStdWindow,
                                        // round twelve P1) TRUE discards the window
                                        // (the standard window's frame, its client
                                        // with it), with no more calls into the
                                        // program, and the call returns NULLHANDLE,
                                        // `*phwndClient` too.
                                        let given = self.shared.window_mgr.lock_or_recover().start_given.take();
                                        if veto && result != 0 {
                                            warn!("WM_CREATE answered TRUE: window {h_frame:#x} discarded, its creation failed");
                                            self.discard_created_window(h_frame);
                                            // best effort: checked before the window was made.
                                            if !client_out.is_null() { let _ = self.write_at::<u32>(client_out, 0); }
                                            // WinStartApp's options wait for the
                                            // next frame (code review of round twelve).
                                            if let Some((frame, start)) = given && frame == h_frame {
                                                self.shared.window_mgr.lock_or_recover().start_options = Some(start);
                                            }
                                            regs.rax = 0;
                                        } else {
                                            regs.rax = h_frame as u64;
                                        }
                                        // The new frame is active: told now that
                                        // it is there.
                                        self.shared.window_mgr.lock_or_recover().held_focus_due(vcpu_id);
                                        vcpu.set_regs(&regs).unwrap();
                                        match self.ask_new_window(vcpu_id, h_frame).filter(|_| made) {
                                            Some(chain) => continue_call_chain(&mut *vcpu, self, callback_stack, chain, frame.saved_rip, frame.saved_rsp),
                                            None => tell_owed(&mut *vcpu, self, callback_stack, frame.saved_rip, frame.saved_rsp),
                                        }
                                        continue;
                                    }
                                    FrameKind::MinMaxFrame { frame: minimized, op, target, ret } => {
                                        // FALSE: the client lets the frame change state.
                                        if result == 0 {
                                            self.shared.window_mgr.lock_or_recover()
                                                .finish_minmax(minimized, op, target);
                                        }
                                        regs.rax = ret as u64;
                                        vcpu.set_regs(&regs).unwrap();
                                        tell_owed(&mut *vcpu, self, callback_stack, frame.saved_rip, frame.saved_rsp);
                                        continue;
                                    }
                                    FrameKind::DlgRunLoop { dlg_proc, hwnd_dlg, hmq } => {
                                        // Check whether the dialog was dismissed while the
                                        // last message callback was executing.
                                        let dismissed = {
                                            let wm = self.shared.window_mgr.lock_or_recover();
                                            wm.get_window(hwnd_dlg)
                                                .map(|w| (w.dialog_dismissed, w.dialog_result))
                                        };
                                        if let Some((true, _)) = dismissed {
                                            // Dialog dismissed: off the screen, its owner
                                            // enabled again, destroyed (with WM_DESTROY)
                                            // for WinDlgBox; then back to the caller.
                                            finish_dlg_loop(
                                                &mut *vcpu, self, callback_stack,
                                                hwnd_dlg, frame.saved_rip, frame.saved_rsp,
                                            );
                                            continue;
                                        } else {
                                            // Not yet dismissed: dispatch the next queued message.
                                            if setup_dlg_dispatch(
                                                &mut *vcpu, self, callback_stack,
                                                dlg_proc, hwnd_dlg, hmq,
                                                frame.saved_rip, frame.saved_rsp,
                                            ) {
                                                continue; // skip vcpu.set_regs — setup_dlg_dispatch did it
                                            }
                                            // setup_dlg_dispatch returned false = returning to caller.
                                            // regs were set by setup_dlg_dispatch; skip set below.
                                            continue;
                                        }
                                    }
                                    FrameKind::OwnerDraw { chain, call, hps, block_at, block_len } => {
                                        // The owner drew (or measured): finish the
                                        // call, then on with the chain.
                                        let block: Vec<u32> = (0..block_len)
                                            .map(|i| self.guest_read::<u32>(block_at.wrapping_add(i.wrapping_mul(4))).unwrap_or(0))
                                            .collect();
                                        match call.kind {
                                            // A text's address, whole.
                                            super::pm_owner::OwnerCallKind::DialogItem if self.is_we() => self.page_item_answered(call.control, regs.rax),
                                            _ => self.owner_call_finish(&call, hps, result, &block),
                                        }
                                        continue_owner_draw(
                                            &mut *vcpu, self, callback_stack,
                                            chain, frame.saved_rip, frame.saved_rsp,
                                        );
                                        continue;
                                    }
                                    FrameKind::CallChain { mut chain, stops } => {
                                        // A hook or broadcast call returned: on
                                        // with the chain (pm_hook.rs).
                                        // A WE procedure's pointer result is
                                        // lowered, not cut to its low half
                                        // (round nine W1).
                                        let wide = if self.is_we() { regs.rax } else { u64::from(result) };
                                        // Back from a signal taken while the
                                        // chain waited: no call returned.
                                        if std::mem::take(&mut chain.interrupted) {
                                            continue_call_chain(&mut *vcpu, self, callback_stack, chain, frame.saved_rip, frame.saved_rsp);
                                            continue;
                                        }
                                        // A 64-bit QMSG the hook may have
                                        // changed, back in the 32-bit one
                                        // (round nine W3).
                                        // What the procedure left in the block it was
                                        // asked with, before the stack is used again.
                                        if let Some((at, words)) = chain.block_at.take() {
                                            chain.block_back = (0..words as u32)
                                                .map_while(|i| self.guest_read::<u32>(at.wrapping_add(4 * i))).collect();
                                        }
                                        if let Some((at64, at32)) = chain.qmsg_back.take() {
                                            self.narrow_hook_qmsg(&mut chain, at64, at32);
                                        }
                                        chain.returned_wide(wide, self.we_narrow(wide), stops);
                                        continue_call_chain(
                                            &mut *vcpu, self, callback_stack,
                                            chain, frame.saved_rip, frame.saved_rsp,
                                        );
                                        continue;
                                    }
                                    FrameKind::DestroyWindows { mut chain } => {
                                        // WM_DESTROY returned: on to the next window,
                                        // or back to the caller when all are done.
                                        let next = self.advance_destroy(&mut chain);
                                        continue_destroy(
                                            &mut *vcpu, self, callback_stack,
                                            chain, next, frame.saved_rip, frame.saved_rsp,
                                        );
                                        continue;
                                    }
                                    FrameKind::UnwindHandler { unwind } => {
                                        drive_unwind(&mut *vcpu, self, vcpu_id, callback_stack, unwind);
                                        continue;
                                    }
                                    FrameKind::ExceptionHandler {
                                        saved, next_handler, exc_report, ctx_record, guest_allocs,
                                    } => {
                                        if result == XCPT_CONTINUE_EXECUTION {
                                            // Handler fixed the exception — restore the fault
                                            // context from the CONTEXTRECORD (handler may have
                                            // modified it) and resume at the fault address.
                                            let ctx = self.read_context_record(ctx_record);
                                            regs.rip    = ctx.eip as u64;
                                            regs.rsp    = ctx.esp as u64;
                                            regs.rax    = ctx.eax as u64;
                                            regs.rbx    = ctx.ebx as u64;
                                            regs.rcx    = ctx.ecx as u64;
                                            regs.rdx    = ctx.edx as u64;
                                            regs.rsi    = ctx.esi as u64;
                                            regs.rdi    = ctx.edi as u64;
                                            regs.rbp    = ctx.ebp as u64;
                                            regs.rflags = super::ring::guest_eflags(ctx.eflags);
                                            // The fault's own segments again (16-bit code's).
                                            self.load_context_segments(vcpu, &ctx);
                                            // A signal continued is acknowledged.
                                            self.signal_continued(exc_report);
                                            self.free_exception_records(guest_allocs);
                                            debug!("  [VCPU {}] SEH: XCPT_CONTINUE_EXECUTION at EIP=0x{:08X}", vcpu_id, ctx.eip);
                                        } else {
                                            // XCPT_CONTINUE_SEARCH (or any other value):
                                            // try the next handler in the chain.
                                            if next_handler == XCPT_CHAIN_END {
                                                // Chain exhausted — unhandled exception.
                                                // A guard page's default action (ADR-0114):
                                                // the guard is gone; go on where it faulted.
                                                if self.continues_by_default(exc_report) {
                                                    debug!("  [VCPU {}] SEH: guard page, no handler took it: going on", vcpu_id);
                                                    self.free_exception_records(guest_allocs);
                                                    resume_at(&mut regs, &saved);
                                                    vcpu.set_regs(&regs).unwrap();
                                                    // The handlers ran flat: the fault's own
                                                    // segments again (16-bit code's).
                                                    self.load_context_segments(vcpu, &saved);
                                                    continue;
                                                }
                                                warn!("  [VCPU {}] SEH: unhandled exception (chain exhausted)", vcpu_id);
                                                self.report_passed_on(&*vcpu, vcpu_id, exc_report, &self.read_context_record(ctx_record));
                                                self.free_exception_records(guest_allocs);
                                                let tc = self.termination_code(exc_report);
                                                match self.end_by_exception(&mut *vcpu, vcpu_id, initial_esp, callback_stack, tc) {
                                                    Some(end) => return end,
                                                    None => continue,
                                                }
                                            }
                                            // A guest-written link: checked as the head is.
                                            let plausible = self.plausible_registration(next_handler);
                                            let handler_fn = if plausible {
                                                self.guest_read::<u32>(next_handler.wrapping_add(XERREC_HANDLER)).unwrap_or(0)
                                            } else { 0 };
                                            let next_next  = self.guest_read::<u32>(next_handler.wrapping_add(XERREC_PREV)).unwrap_or(XCPT_CHAIN_END);
                                            if handler_fn == 0 {
                                                warn!("  [VCPU {}] SEH: null handler at 0x{:08X}, giving up", vcpu_id, next_handler);
                                                self.free_exception_records(guest_allocs);
                                                let tc = self.termination_code(exc_report);
                                                match self.end_by_exception(&mut *vcpu, vcpu_id, initial_esp, callback_stack, tc) {
                                                    Some(end) => return end,
                                                    None => continue,
                                                }
                                            }
                                            debug!("  [VCPU {}] SEH: XCPT_CONTINUE_SEARCH → next handler=0x{:08X} at 0x{:08X}", vcpu_id, next_handler, handler_fn);
                                            // Re-issue the exception dispatch to the next handler.
                                            let exc_dispatch = ApiResult::ExceptionDispatch {
                                                handler_addr: handler_fn,
                                                exc_report,
                                                reg_rec: next_handler,
                                                ctx_record,
                                                saved,
                                                next_handler: next_next,
                                                guest_allocs,
                                            };
                                            if !setup_exception_dispatch(&mut *vcpu, self, callback_stack, exc_dispatch) {
    match self.end_by_exception(&mut *vcpu, vcpu_id, initial_esp, callback_stack, TC_EXCEPTION) {
        Some(end) => return end,
        None => continue,
    }
}
                                            continue;
                                        }
                                    }
                                }
                                vcpu.set_regs(&regs).unwrap();
                                continue;
                            } else {
                                error!("  [VCPU {}] CALLBACK_RET_TRAP with empty callback stack!", vcpu_id);
                                return ThreadEnd::Process;
                            }
                        }
                        // A call from a thread that was running when another
                        // entered a critical section waits for the section to
                        // end. Giving up: the thread ends at the top of the
                        // loop, and RIP still points at the API thunk.
                        if !self.wait_crit_sec(vcpu_id) {
                            continue;
                        }
                        let ordinal = (rip - MAGIC_API_BASE) as u32;
                        // The host builds frames below the guest's stack
                        // pointer (owner calls, call chains, dialog calls):
                        // one too low, or outside guest memory, ends the
                        // process as a fault would, never the host.
                        let esp = vcpu.get_regs().unwrap().rsp;
                        // Also the return address must be readable, and the
                        // largest frame the host builds below the stack
                        // writable (security audit 2026-11-25: a stack
                        // pointer next to Warpine's protected memory, or in a
                        // shared block not held, made the host panic).
                        let room = guest_stack_ok(esp) && self.guest_read::<u32>(esp as u32).is_some()
                            && frame_fits(self, esp, host_frame_bytes(self.is_we())).is_some();
                        if !room {
                            log::warn!("[VCPU {}] API call {} with ESP 0x{:08X} outside the usable stack: ending the process",
                                       vcpu_id, ordinal, esp);
                            match self.end_by_exception(&mut *vcpu, vcpu_id, initial_esp, callback_stack, TC_EXCEPTION) {
                                Some(end) => return end,
                                None => continue,
                            }
                        }
                        // What the program imported and Warpine does not
                        // have (ADR-0245): the program ends as after an
                        // error it did not handle.
                        if let Some(missing) = self.missing_call(ordinal) {
                            let report = self.collect_crash_report(&*vcpu, vcpu_id, missing);
                            let path = self.dump_crash_report(&report);
                            self.show_crash_box(&report, &path);
                            match self.end_by_exception(&mut *vcpu, vcpu_id, initial_esp, callback_stack, TC_EXCEPTION) {
                                Some(end) => return end,
                                None => continue,
                            }
                        }
                        // Calls into the program it left by a longjmp end.
                        self.let_go_of_left(vcpu_id, callback_stack, esp);
                        // A blocking call may be interrupted (interrupt.rs): a
                        // signal for thread 1 only when it can take it now.
                        let signals_ok = tid == MAIN_TID && self.can_take_signal(&*vcpu);
                        interrupt::begin_call(tid, signals_ok);
                        // A WE program's call: System V arguments, its own
                        // return (ADR-0180).
                        let we_result = if self.is_we() {
                            let before = self.watch_call(vcpu_id, ordinal);
                            let noted = self.we_note_call(&*vcpu, ordinal);
                            let end = self.we_api_call(&mut *vcpu, vcpu_id, ordinal);
                            // As after a 32-bit program's (`handle_api_call_ex`):
                            // what changed of its windows is the desktop
                            // server's before the program goes on (ADR-0108).
                            self.report_activation();
                            let after = vcpu.get_regs().ok();
                            self.we_record_call(after.as_ref(), ordinal, noted);
                            let rc = after.filter(|_| matches!(end, super::we_exec::WeCallEnd::Continue)).map(|r| r.rax as u32);
                            self.check_call(vcpu_id, ordinal, before, rc);
                            interrupt::end_call();
                            match end {
                                super::we_exec::WeCallEnd::Continue => {
                                    // Owner drawing the call queued runs before
                                    // its result reaches the program
                                    // (pm_owner.rs, ADR-0188).
                                    if let Some(mut chain) = self.owner_chain_for_thread(vcpu_id, 0) {
                                        let regs = vcpu.get_regs().unwrap();
                                        chain.then = super::pm_owner::OwnerThen::Return(regs.rax as u32);
                                        continue_owner_draw(&mut *vcpu, self, callback_stack, chain, regs.rip, regs.rsp);
                                    }
                                    continue;
                                }
                                // The calls into the program a PM call makes:
                                // as for a 32-bit program, below, with WE's
                                // frames (ADR-0188).
                                super::we_exec::WeCallEnd::Result(r) => Some(r),
                                super::we_exec::WeCallEnd::End(end) => return end,
                                // As for a 32-bit program: thread 1 runs
                                // the exit list (exitlist.rs).
                                super::we_exec::WeCallEnd::ExitProcess(rc) => {
                                    if self.exit_on_thread_1(vcpu_id, rc) {
                                        return ThreadEnd::Process;
                                    }
                                    match self.begin_exit_list(&mut *vcpu, vcpu_id, rc, TC_EXIT, initial_esp, callback_stack) {
                                        ExitListStart::Running => continue,
                                        ExitListStart::Finished => return ThreadEnd::Process,
                                        ExitListStart::NotStarted => {}
                                    }
                                    self.end_process(rc);
                                    return ThreadEnd::Process;
                                }
                                super::we_exec::WeCallEnd::ExitListNext => {
                                    if self.next_exit_routine(&mut *vcpu) { continue; }
                                    return ThreadEnd::Process;
                                }
                                // An exception nobody handled: the exit list,
                                // as after a fault (ADR-0180 addendum, part 9).
                                super::we_exec::WeCallEnd::Unhandled(tc) => {
                                    match self.end_by_fault(&mut *vcpu, vcpu_id, initial_esp, restart_sregs.as_ref(),
                                                            callback_stack, tc) {
                                        Some(end) => return end,
                                        None => continue,
                                    }
                                }
                            }
                        } else {
                            None
                        };
                        let api_result = if let Some(r) = we_result { r } else {
                            let api_result = self.handle_api_call_ex(&mut *vcpu, vcpu_id, ordinal);
                            if interrupt::end_call() && matches!(api_result, ApiResult::Normal(_)) {
                                // Interrupted, to be made again: the guest stays at
                                // the thunk with the call's stack; the top of the
                                // loop delivers the signal (or ends the thread).
                                debug!("  [VCPU {}] call {} interrupted; it is made again", vcpu_id, ordinal);
                                continue;
                            }
                            api_result
                        };
                        match api_result {
                            ApiResult::ExitThread(rc) => return ThreadEnd::Thread(rc),
                            ApiResult::ExitProcess(rc) => {
                                // Thread 1 runs the exit list (exitlist.rs).
                                if self.exit_on_thread_1(vcpu_id, rc) {
                                    return ThreadEnd::Process;
                                }
                                match self.begin_exit_list(&mut *vcpu, vcpu_id, rc, TC_EXIT, initial_esp, callback_stack) {
                                    ExitListStart::Running => continue,
                                    ExitListStart::Finished => return ThreadEnd::Process,
                                    ExitListStart::NotStarted => {}
                                }
                                self.end_process(rc);
                                return ThreadEnd::Process;
                            }
                            ApiResult::ExitListNext => {
                                if self.next_exit_routine(&mut *vcpu) { continue; }
                                return ThreadEnd::Process;
                            }
                            ApiResult::Normal(res) => {
                                let mut regs = vcpu.get_regs().unwrap();
                                regs.rax = res as u64;
                                regs.rip = self.guest_read::<u32>(regs.rsp as u32)
                                    .unwrap_or(0) as u64;
                                regs.rsp += 4;
                                // VIO/KBD/MOU/MSG use the Pascal convention
                                // (callee cleanup): the arguments go too.
                                regs.rsp += self.pascal_pop32(ordinal);
                                vcpu.set_regs(&regs).unwrap();
                                // Owner drawing queued by the call runs before
                                // its result reaches the caller (pm_owner.rs).
                                if let Some(chain) = self.owner_chain_for_thread(vcpu_id, res) {
                                    continue_owner_draw(&mut *vcpu, self, callback_stack,
                                                        chain, regs.rip, regs.rsp);
                                }
                            }
                            ApiResult::Callback { wnd_proc, hwnd, msg, mp1, mp2 } => {
                                let mut regs = vcpu.get_regs().unwrap();
                                // Save current state; saved_rsp is past the return address.
                                // The caller will clean up its own args (_System is caller-cleanup).
                                let (return_addr, saved_rsp) = caller_return(self, regs.rsp);
                                let made = push_frame(callback_stack, CallbackFrame {
                                    call_cfa: 0,
                                    saved_rip: return_addr,
                                    saved_rsp,
                                    kind: FrameKind::PmCallback,
                                });
                                let top = regs.rsp;
                                set_up_callback(&mut *vcpu, self, &mut regs, callback_stack, top, wnd_proc, &[u64::from(hwnd), u64::from(msg), mp1, mp2]);
                                skip_guest_call_unless(made, &mut regs, CALLBACK_RET_TRAP);
                                vcpu.set_regs(&regs).unwrap();
                            }
                            ApiResult::MinMaxFrame { wnd_proc, client, frame, op, target, ret } => {
                                // Send WM_MINMAXFRAME (mp1 = PSWP) to the client;
                                // FrameKind::MinMaxFrame finishes the change.
                                let mut regs = vcpu.get_regs().unwrap();
                                let (return_addr, saved_rsp) = caller_return(self, regs.rsp);
                                let made = push_frame(callback_stack, CallbackFrame {
                                    call_cfa: 0,
                                    saved_rip: return_addr,
                                    saved_rsp,
                                    kind: FrameKind::MinMaxFrame { frame, op, target, ret },
                                });
                                // The SWP lies just below the caller's stack, above
                                // the callback's return address and arguments.
                                let pswp = guest_data_below(self, regs.rsp, pm_minmax::SWP_STRUCT_SIZE as u64) as u32;
                                for (i, v) in pm_minmax::minmax_swp(frame, op, target).into_iter().enumerate() {
                                    self.write_out::<u32>(pswp.wrapping_add((i as u32).wrapping_mul(4)), v);
                                }
                                set_up_callback(&mut *vcpu, self, &mut regs, callback_stack, u64::from(pswp), wnd_proc,
                                                  &[client, WM_MINMAXFRAME, pswp, 0]);
                                skip_guest_call_unless(made, &mut regs, CALLBACK_RET_TRAP);
                                vcpu.set_regs(&regs).unwrap();
                            }
                            ApiResult::WmCreateCallback { wnd_proc, hwnd, h_frame, ctl_data, veto, create, client_out } => {
                                // Dispatch WM_CREATE synchronously; after the callback
                                // returns CALLBACK_RET_TRAP, FrameKind::WmCreate writes
                                // h_frame into EAX as the call's result, or
                                // discards it on a TRUE answer (`veto`).
                                let mut regs = vcpu.get_regs().unwrap();
                                let (return_addr, saved_rsp) = caller_return(self, regs.rsp);
                                let made = push_frame(callback_stack, CallbackFrame {
                                    call_cfa: 0,
                                    saved_rip: return_addr,
                                    saved_rsp,
                                    kind: FrameKind::WmCreate { h_frame, veto, client_out },
                                });
                                // mp1 is the control data (a WE program's
                                // pointer as its own address); mp2 the
                                // CREATESTRUCT, just below the caller's
                                // stack, above the callback's frame (round
                                // twelve P1); a WE program's at 64 bits, its
                                // pointers its own addresses (round thirteen W3).
                                let mp1 = if create.ctl_data_wide != 0 {
                                    create.ctl_data_wide
                                } else if self.is_we() {
                                    self.we_raise(ctl_data)
                                } else {
                                    u64::from(ctl_data)
                                };
                                let words = if self.is_we() { create.words_we(|v| self.we_raise(v)) } else { create.words32().to_vec() };
                                // A stack past 4 GB, which Warpine's calls
                                // into a program never use: no structure.
                                let below = guest_data_below(self, regs.rsp, 4 * words.len() as u64);
                                let (top, mp2) = match u32::try_from(below) {
                                    Ok(pcs) => {
                                        for (i, v) in words.into_iter().enumerate() {
                                            self.write_out::<u32>(pcs.wrapping_add((i as u32).wrapping_mul(4)), v);
                                        }
                                        (below, below)
                                    }
                                    Err(_) => (regs.rsp, 0),
                                };
                                set_up_callback(&mut *vcpu, self, &mut regs, callback_stack, top, wnd_proc,
                                                &[u64::from(hwnd), u64::from(WM_CREATE), mp1, mp2]);
                                skip_guest_call_unless(made, &mut regs, CALLBACK_RET_TRAP);
                                vcpu.set_regs(&regs).unwrap();
                            }
                            ApiResult::DlgRunLoop { dlg_proc, hwnd_dlg, hmq } => {
                                let regs = vcpu.get_regs().unwrap();
                                // Past the return address; the caller cleans its arguments.
                                let (saved_rip, saved_rsp) = caller_return(self, regs.rsp);
                                // Restore regs so setup_dlg_dispatch sees a clean state.
                                vcpu.set_regs(&regs).unwrap();
                                // Too deep for the dialog procedure to be called:
                                // the dialog ends at once with DID_ERROR. A message
                                // box (no procedure) runs on the host; a message
                                // for a guest procedure ends it the same way
                                // (`dispatch_dlg_message`), with MBID_ERROR.
                                if dlg_proc != 0 && !frames_allow_a_call(callback_stack) {
                                    end_dlg_loop_too_deep(&mut *vcpu, self, callback_stack,
                                                          hwnd_dlg, saved_rip, saved_rsp);
                                    continue;
                                }
                                if setup_dlg_dispatch(
                                    &mut *vcpu, self, callback_stack,
                                    dlg_proc, hwnd_dlg, hmq,
                                    saved_rip, saved_rsp,
                                ) {
                                    continue;
                                }
                                // setup_dlg_dispatch returned false (dismissed immediately or
                                // no queue) — registers already set, fall through.
                            }
                            ApiResult::DestroyWindows { chain, hwnd, wnd_proc } => {
                                let regs = vcpu.get_regs().unwrap();
                                let (return_addr, saved_rsp) = caller_return(self, regs.rsp);
                                continue_destroy(
                                    &mut *vcpu, self, callback_stack,
                                    chain, Some((hwnd, wnd_proc)),
                                    return_addr, saved_rsp,
                                );
                            }
                            ApiResult::CallChain(chain) => {
                                let regs = vcpu.get_regs().unwrap();
                                let (return_addr, saved_rsp) = caller_return(self, regs.rsp);
                                continue_call_chain(
                                    &mut *vcpu, self, callback_stack,
                                    chain, return_addr, saved_rsp,
                                );
                            }
                            ApiResult::ExceptionDispatch { .. } => {
                                let mut regs = vcpu.get_regs().unwrap();
                                // Pop the API return address from the guest stack
                                // (the standard API dispatch leaves this on top).
                                let return_addr = self.guest_read::<u32>(regs.rsp as u32)
                                    .unwrap_or(0);
                                regs.rsp += 4;
                                // Rebuild the FaultContext so XCPT_CONTINUE_EXECUTION returns
                                // to the DosRaiseException caller (i.e. normal API return).
                                if let ApiResult::ExceptionDispatch {
                                    handler_addr, exc_report, reg_rec, ctx_record,
                                    mut saved, next_handler, guest_allocs,
                                } = api_result {
                                    // For DosRaiseException the "saved" context EIP/ESP should
                                    // point back to the API caller so XCPT_CONTINUE_EXECUTION
                                    // effectively returns NO_ERROR from DosRaiseException.
                                    saved.eip = return_addr;
                                    saved.esp = regs.rsp as u32;
                                    // The caller's registers too: continuing must not
                                    // clobber the callee-saved EBX / ESI / EDI / EBP, and
                                    // DosRaiseException then returns NO_ERROR in EAX.
                                    saved.eax = NO_ERROR;
                                    saved.ebx = regs.rbx as u32;
                                    saved.ecx = regs.rcx as u32;
                                    saved.edx = regs.rdx as u32;
                                    saved.esi = regs.rsi as u32;
                                    saved.edi = regs.rdi as u32;
                                    saved.ebp = regs.rbp as u32;
                                    saved.eflags = regs.rflags as u32;
                                    // Write the context into the CONTEXTRECORD so the
                                    // handler sees (and may change) it.
                                    self.write_context_record(ctx_record, &saved);
                                    let dispatch = ApiResult::ExceptionDispatch {
                                        handler_addr, exc_report, reg_rec, ctx_record,
                                        saved, next_handler, guest_allocs,
                                    };
                                    if !setup_exception_dispatch(&mut *vcpu, self, callback_stack, dispatch) {
                                        match self.end_by_exception(&mut *vcpu, vcpu_id, initial_esp, callback_stack, TC_EXCEPTION) {
                                            Some(end) => return end,
                                            None => continue,
                                        }
                                    }
                                }
                            }
                            ApiResult::CallbackFrames(query) => {
                                // The C++ unwinder asks about (or leaves) a
                                // call into the program (ADR-0207); returns as
                                // a plain call.
                                let rc = self.callback_query(callback_stack, query);
                                // A WE program's call pops its 8-byte return
                                // address (round nine follow-ups).
                                if self.is_we() {
                                    match self.we_return_raw(&mut *vcpu, vcpu_id, ordinal, u64::from(rc)) {
                                        super::we_exec::WeCallEnd::End(end) => return end,
                                        _ => continue,
                                    }
                                }
                                let mut regs = vcpu.get_regs().unwrap();
                                regs.rax = u64::from(rc);
                                regs.rip = u64::from(self.guest_read::<u32>(regs.rsp as u32).unwrap_or(0));
                                regs.rsp += 4;
                                vcpu.set_regs(&regs).unwrap();
                            }
                            ApiResult::Unwind(mut unwind) => {
                                // DosUnwindException: the caller's state, which
                                // the handlers see and the thread goes on with
                                // (at pTargetIP, or the return address).
                                let caller = self.caller_context(&*vcpu);
                                self.write_context_record(unwind.ctx, &caller);
                                if unwind.own_report {
                                    self.write_out::<u32>(unwind.report.wrapping_add(ERR_ADDR), caller.eip);
                                }
                                if unwind.target_ip != 0 { unwind.resume = FaultContext { eip: unwind.target_ip, ..caller }; } else { unwind.resume = caller; }
                                drive_unwind(&mut *vcpu, self, vcpu_id, callback_stack, unwind);
                            }
                            ApiResult::Unhandled(exc_report) => {
                                let caller = self.caller_context(&*vcpu);
                                if self.continues_by_default(exc_report) {
                                    let mut regs = vcpu.get_regs().unwrap();
                                    resume_at(&mut regs, &caller);
                                    vcpu.set_regs(&regs).unwrap();
                                    continue;
                                }
                                self.report_passed_on(&*vcpu, vcpu_id, exc_report, &caller);
                                let tc = self.termination_code(exc_report);
                                match self.end_by_exception(&mut *vcpu, vcpu_id, initial_esp, callback_stack, tc) {
                                    Some(end) => return end,
                                    None => continue,
                                }
                            }
                        }
                    }
                    // A breakpoint instruction in a 32-bit program's own
                    // code: XCPT_BREAKPOINT to its handlers, with EIP past
                    // the instruction, as the processor's trap frame has
                    // it (Control Program Reference); unhandled, it ends
                    // the process like any other exception.
                    else if let Some(len) = self.program_breakpoint(&*vcpu, rip) {
                        let regs = vcpu.get_regs().unwrap();
                        let sregs = vcpu.get_sregs().unwrap();
                        let after = (rip as u32).wrapping_add(len);
                        let fault_ctx = FaultContext {
                            eax: regs.rax as u32, ebx: regs.rbx as u32, ecx: regs.rcx as u32, edx: regs.rdx as u32,
                            esi: regs.rsi as u32, edi: regs.rdi as u32, ebp: regs.rbp as u32,
                            esp: regs.rsp as u32, eip: after, eflags: regs.rflags as u32,
                            cs: sregs.cs.selector, ds: sregs.ds.selector, es: sregs.es.selector,
                            fs: sregs.fs.selector, gs: sregs.gs.selector, ss: sregs.ss.selector,
                        };
                        let dispatch = if guest_stack_ok(regs.rsp) {
                            self.chain_dispatch(vcpu_id, fault_ctx, XCPT_BREAKPOINT, 0, &[])
                        } else { None };
                        if let Some(exc_dispatch) = dispatch {
                            debug!("  [VCPU {}] INT3 at 0x{:08X}: XCPT_BREAKPOINT", vcpu_id, rip);
                            if !setup_exception_dispatch(&mut *vcpu, self, callback_stack, exc_dispatch) {
    match self.end_by_exception(&mut *vcpu, vcpu_id, initial_esp, callback_stack, TC_EXCEPTION) {
        Some(end) => return end,
        None => continue,
    }
}
                            continue;
                        }
                        let report = self.collect_crash_report(&*vcpu, vcpu_id, CrashContext::UnexpectedBreakpoint);
                        self.dump_crash_report(&report);
                        match self.end_by_exception(&mut *vcpu, vcpu_id, initial_esp, callback_stack, TC_EXCEPTION) {
                            Some(end) => return end,
                            None => continue,
                        }
                    }
                    else {
                        // A WE program's own INT 3: `XCPT_BREAKPOINT` to
                        // its handlers first (ADR-0180 addendum).
                        if self.is_we() {
                            let len = u32::try_from(flat_rip).ok().and_then(|at| self.guest_read_bytes(at, 2))
                                .and_then(|code| super::seh::breakpoint_length(&code));
                            if let Some(len) = len && self.we_breakpoint_to_handlers(&mut *vcpu, vcpu_id, flat_rip, u64::from(len)) {
                                continue;
                            }
                        }
                        let sregs_dbg = vcpu.get_sregs().unwrap();
                        warn!("[VCPU {}] Unexpected breakpoint: raw_rip=0x{:08X} flat_rip=0x{:08X} cs.sel=0x{:04X} cs.base=0x{:08X} cs.db={}",
                            vcpu_id, rip, flat_rip, sregs_dbg.cs.selector, sregs_dbg.cs.base, sregs_dbg.cs.db);
                        let report = self.collect_crash_report(
                            &*vcpu, vcpu_id, CrashContext::UnexpectedBreakpoint,
                        );
                        self.dump_crash_report(&report);
                        // Not handled, as any exception of a WE program:
                        // with its exit list and a failing exit code.
                        if self.is_we() {
                            match self.end_by_fault(&mut *vcpu, vcpu_id, initial_esp, restart_sregs.as_ref(),
                                                    callback_stack, TC_EXCEPTION) {
                                Some(end) => return end,
                                None => continue,
                            }
                        }
                        self.shared.exit_requested.store(true, Ordering::Relaxed);
                        return ThreadEnd::Process;
                    }
                }
                // Kicked out of the guest (VcpuKick): the top of the loop
                // looks at the flags; guest state is as it was.
                VmExit::Interrupted => continue,
                VmExit::Hlt => {
                    // The guest stopped its processor: a trap, its exit
                    // list runs as after any other (TC_TRAP).
                    info!("  [VCPU {}] Guest HLT.", vcpu_id);
                    match self.end_by_fault(&mut *vcpu, vcpu_id, initial_esp, restart_sregs.as_ref(),
                                            callback_stack, TC_TRAP) {
                        Some(end) => return end,
                        None => continue,
                    }
                }
                VmExit::MmioRead { addr, size } => {
                    // zeros already filled by kvm_backend
                    warn!("  [VCPU {}] MMIO read at 0x{:08X} ({} bytes) — returning zeros",
                           vcpu_id, addr, size);
                    // Rate-limit repeated accesses to unmapped memory to avoid
                    // spinning the VCPU thread at 100% CPU.
                    std::thread::sleep(std::time::Duration::from_millis(1));
                    // The top of the loop may point the vCPU elsewhere (a
                    // termination's exit list): finish the access first.
                    finish_mmio(&mut *vcpu);
                }
                VmExit::MmioWrite { addr } => {
                    // Guest write to unmapped memory — silently ignore
                    warn!("  [VCPU {}] MMIO write at 0x{:08X} — ignoring", vcpu_id, addr);
                    // Rate-limit same as MmioRead.
                    std::thread::sleep(std::time::Duration::from_millis(1));
                    finish_mmio(&mut *vcpu);
                }
                VmExit::Shutdown => {
                    let report = self.collect_crash_report(
                        &*vcpu, vcpu_id, CrashContext::TripleFault,
                    );
                    self.dump_crash_report(&report);
                    // The guest's own fault: its exit list runs (TC_TRAP),
                    // on this vCPU with its starting segment state put back.
                    match self.end_by_fault(&mut *vcpu, vcpu_id, initial_esp, restart_sregs.as_ref(),
                                            callback_stack, TC_TRAP) {
                        Some(end) => return end,
                        None => continue,
                    }
                }
                VmExit::Other(e) => {
                    let report = self.collect_crash_report(
                        &*vcpu, vcpu_id,
                        CrashContext::UnhandledVmexit { description: e.clone() },
                    );
                    self.dump_crash_report(&report);
                    // An exit the guest caused that Warpine cannot handle
                    // (port I/O …): like a trap.
                    match self.end_by_fault(&mut *vcpu, vcpu_id, initial_esp, restart_sregs.as_ref(),
                                            callback_stack, TC_TRAP) {
                        Some(end) => return end,
                        None => continue,
                    }
                }
            }
        }
    }
}

/// Whether one more host frame (a call into the guest) may be pushed on a
/// thread with `callback_stack`. The frames are host memory that guest
/// code can nest without end (a window procedure sending itself a message
/// with `WinSendMsg`, somDispatch dispatching itself, a handler faulting
/// in a handler), so past `MAX_FRAME_NESTING` no further call is made
/// (security review 2026-12-08). Every push goes through [`push_frame`],
/// which makes this check.
fn frames_allow_a_call(callback_stack: &[CallbackFrame]) -> bool {
    callback_stack.len() < super::pm_hook::MAX_FRAME_NESTING
}

/// Push `frame` for a guest call about to be made, and say whether the
/// call may be made ([`frames_allow_a_call`]). The frame is pushed either
/// way, so that its return finishes the API as usual; when the answer is
/// false the caller sends the guest straight to the return trap with 0 in
/// EAX ([`skip_guest_call_unless`]) instead of into the procedure: the
/// call is skipped as if it had returned 0 (`WinSendMsg` returns 0, a
/// DLL's initialization fails, an exception handler continues the
/// search), the trap pops the frame at once, and the stack never holds
/// more than one frame past the limit.
#[must_use = "false: the guest call must be skipped"]
fn push_frame(callback_stack: &mut Vec<CallbackFrame>, frame: CallbackFrame) -> bool {
    let allowed = frames_allow_a_call(callback_stack);
    if !allowed {
        warn!("calls into the guest nested {} deep: a call skipped, as if it returned 0", callback_stack.len());
    }
    callback_stack.push(frame);
    allowed
}

/// Unless `made`, turn the guest call set up in `regs` into an immediate
/// return through `trap` (`CALLBACK_RET_TRAP`, or `XCPT_RET_TRAP` for a
/// handler) with result 0 (see [`push_frame`]).
fn skip_guest_call_unless(made: bool, regs: &mut super::vm_backend::GuestRegs, trap: u32) {
    if !made {
        regs.rip = u64::from(trap);
        regs.rax = 0;
    }
}

/// The red zone below a WE program's stack pointer (System V AMD64 psABI):
/// Warpine builds nothing there.
const WE_RED_ZONE: u64 = 128;

/// Where a call into Warpine at stack pointer `rsp` returns, and the
/// caller's stack pointer after the return: a 32-bit caller's 4-byte return
/// address, a WE caller's 8-byte one (ADR-0188).
pub(crate) fn caller_return(loader: &super::Loader, rsp: u64) -> (u64, u64) {
    if loader.is_we() {
        let ret = loader.we_lower(rsp).and_then(|at| loader.guest_read::<u64>(at)).unwrap_or(0);
        (ret, rsp + 8)
    } else {
        (u64::from(loader.guest_read::<u32>(rsp as u32).unwrap_or(0)), rsp + 4)
    }
}

/// The top of the frames built for calls a call into Warpine makes before
/// it returns (`saved_rsp` past its return address): its return
/// address's slot, 4 bytes below for a 32-bit caller, 8 for a WE one.
fn return_slot(loader: &super::Loader, saved_rsp: u64) -> u64 {
    saved_rsp - if loader.is_we() { 8 } else { 4 }
}

/// A WE call's stack pointer for `nargs` arguments below `top`: past the
/// red zone and the arguments beyond six, 16-byte aligned before the
/// 8-byte return address (System V AMD64 psABI).
fn we_call_sp(top: u64, nargs: usize) -> u64 {
    let extra = nargs.saturating_sub(6) as u64;
    ((top - WE_RED_ZONE - 8 * extra) & !0xF) - 8
}

/// The place for `len` bytes of data a guest call gets a pointer to, just
/// below `top` (the stack the call must leave alone): there for a 32-bit
/// program, below the red zone and 16-byte aligned for a WE one.
fn guest_data_below(loader: &super::Loader, top: u64, len: u64) -> u64 {
    if loader.is_we() { guest_data_below_we(top, len) } else { top - len }
}

/// [`guest_data_below`] for a WE program: below the red zone, 16-byte
/// aligned.
fn guest_data_below_we(top: u64, len: u64) -> u64 {
    (top - WE_RED_ZONE - len) & !0xF
}

/// A chain step's arguments as the call takes them: a WE program's message
/// parameters past 32 bits (`wide`) whole in arguments 2 and 3 (ADR-0188
/// addendum 5), unless one of them is the step's block; a 32-bit program's
/// the low halves `args` holds.
pub(crate) fn step_args(args: &[u32], wide: Option<[u64; 2]>, block_arg: usize, we: bool) -> Vec<u64> {
    let mut out: Vec<u64> = args.iter().map(|&a| u64::from(a)).collect();
    if let Some([mp1, mp2]) = wide && we && out.len() >= 4 && !(2..4).contains(&block_arg) {
        (out[2], out[3]) = (mp1, mp2);
    }
    out
}

/// A WE procedure's arguments of `raised`'s bits, the program's own
/// pointers that came lowered, raised back (`raise`, `Loader::we_raise`);
/// never the step's block (`block`, its argument when it has one), which
/// is Warpine's (round eight W3; code review: argument 0 was never raised).
pub(crate) fn raise_step_args(args: &mut [u64], raised: u8, block: Option<usize>, raise: impl Fn(u32) -> u64) {
    for (i, a) in args.iter_mut().enumerate().take(8) {
        if raised & (1 << i) != 0 && block != Some(i) { *a = raise(*a as u32); }
    }
}

/// Set up in `regs` a guest call of `target(args)` returning to `trap`,
/// its frame just below `top`: for a 32-bit procedure (`_System`) the
/// return address and the arguments there; for a WE one (ADR-0188) a
/// System V call: below the red zone, the stack 16-byte aligned before an
/// 8-byte return address, the arguments in RDI, RSI, RDX, RCX, R8 and R9
/// (the vCPU's upper registers) and past six on the stack.
fn set_up_guest_call<A: Copy + Into<u64>>(vcpu: &mut dyn VcpuBackend, loader: &super::Loader, regs: &mut super::vm_backend::GuestRegs,
                     top: u64, target: u32, args: &[A], trap: u32) {
    // A WE frame takes each argument whole (a message parameter past 32
    // bits, ADR-0188 addendum 2); a 32-bit one its low half.
    let args: Vec<u64> = args.iter().map(|&a| a.into()).collect();
    if loader.is_we() {
        let sp = we_call_sp(top, args.len());
        if let Some(at) = loader.we_lower(sp) {
            loader.write_out::<u64>(at, u64::from(trap));
            for (i, a) in args.iter().skip(6).enumerate() {
                loader.write_out::<u64>(at + 8 * (1 + i as u32), *a);
            }
        }
        let arg = |i: usize| args.get(i).copied().unwrap_or(0);
        (regs.rdi, regs.rsi, regs.rdx, regs.rcx) = (arg(0), arg(1), arg(2), arg(3));
        if args.len() > 4 && let Ok(mut upper) = vcpu.get_upper_regs() {
            (upper[0], upper[1]) = (arg(4), arg(5));
            let _ = vcpu.set_upper_regs(&upper);
        }
        regs.rsp = sp;
    } else {
        let sp = (top as u32).wrapping_sub(4 * (args.len() as u32 + 1));
        loader.write_out::<u32>(sp, trap);
        for (i, a) in args.iter().enumerate() {
            loader.write_out::<u32>(sp.wrapping_add(4 * (i as u32 + 1)), *a as u32);
        }
        regs.rsp = u64::from(sp);
    }
    regs.rip = u64::from(target);
}

/// [`set_up_guest_call`] for a call returning to `CALLBACK_RET_TRAP`,
/// made for the frame just pushed on `callback_stack`: the frame keeps the
/// procedure's CFA, the stack pointer just past the trap's slot (4 bytes
/// for a 32-bit call, 8 for a WE one), which `WrpQueryCallbackCaller` and
/// `WrpLeaveCallback` match exactly (ADR-0207 addendum 2026-12-18).
fn set_up_callback<A: Copy + Into<u64>>(vcpu: &mut dyn VcpuBackend, loader: &super::Loader, regs: &mut super::vm_backend::GuestRegs,
                                         callback_stack: &mut [CallbackFrame], top: u64, target: u32, args: &[A]) {
    set_up_guest_call(vcpu, loader, regs, top, target, args, CALLBACK_RET_TRAP);
    if let Some(frame) = callback_stack.last_mut() {
        frame.call_cfa = regs.rsp + if loader.is_we() { 8 } else { 4 };
    }
}

/// A created thread's host thread, waiting for its vCPU
/// (`Loader::spawn_guest_thread`).
pub(crate) struct ThreadLaunch(std::sync::mpsc::SyncSender<Box<dyn VcpuBackend>>);

impl ThreadLaunch {
    /// Let the thread run guest code on `vcpu`, once the thread table
    /// records it. Dropping the launch instead ends the host thread.
    pub(crate) fn run(self, vcpu: Box<dyn VcpuBackend>) {
        // The thread waits in `recv` until this send (or the drop): it
        // cannot have gone, and a channel of one never blocks the send.
        if self.0.send(vcpu).is_err() {
            error!("a created thread's host thread is gone before it ran");
        }
    }
}

/// Set up a guest call to an OS/2 exception handler.
///
/// Pushes a `FrameKind::ExceptionHandler` onto `callback_stack`, then adjusts
/// the vCPU registers to call `handler_addr` with the four standard OS/2
/// exception-handler arguments (cdecl/caller-cleanup convention):
///
/// ```text
/// [ESP+0]  XCPT_RET_TRAP       ← return address (an unwinder recognises it, ADR-0110)
/// [ESP+4]  pExceptionReport
/// [ESP+8]  pRegistrationRecord
/// [ESP+12] pContextRecord
/// [ESP+16] pDispatcherContext (0)
/// ```
#[must_use = "false: no handler can run, and the process must end"]
fn setup_exception_dispatch(
    vcpu: &mut dyn super::vm_backend::VcpuBackend,
    loader: &super::Loader,
    callback_stack: &mut Vec<CallbackFrame>,
    exc_dispatch: ApiResult,
) -> bool {
    let ApiResult::ExceptionDispatch {
        handler_addr, exc_report, reg_rec, ctx_record,
        saved, next_handler, guest_allocs,
    } = exc_dispatch else { return true };

    // Handlers are 32-bit code: after a fault in 16-bit code they run with
    // the flat selectors, on the same stack seen flat (ADR-0110 addendum).
    loader.enter_flat_for_handler(vcpu);
    let mut regs = vcpu.get_regs().unwrap();
    // The handler's five arguments go on the guest's stack: with no room
    // there no handler can run (as on OS/2), and the caller ends the
    // process.
    let Some(sp) = frame_fits(loader, regs.rsp, 20) else {
        warn!("the guest's stack at {:#x} has no room for an exception handler's call", regs.rsp);
        return false;
    };

    // Push the callback frame so we know what to do when the handler returns.
    let made = push_frame(callback_stack, CallbackFrame {
        call_cfa: u64::from(sp) + 4,
        saved_rip: saved.eip as u64,
        saved_rsp: saved.esp as u64,
        kind: FrameKind::ExceptionHandler {
            saved,
            next_handler,
            exc_report,
            ctx_record,
            guest_allocs,
        },
    });

    // Build the handler call on the guest stack: 5 × u32 = 20 bytes.
    regs.rsp = u64::from(sp);
    for (i, w) in [XCPT_RET_TRAP, exc_report, reg_rec, ctx_record, 0].into_iter().enumerate() {
        loader.write_out::<u32>(sp.wrapping_add((i as u32).wrapping_mul(4)), w); // the last: pDispCtx
    }
    regs.rip = handler_addr as u64;
    // Too deep: the handler is taken to return XCPT_CONTINUE_SEARCH (0).
    skip_guest_call_unless(made, &mut regs, XCPT_RET_TRAP);
    vcpu.set_regs(&regs).unwrap();
    true
}

/// Go on with `unwind` (ADR-0110): call its next handler with the
/// four exception-handler arguments under a `FrameKind::UnwindHandler`
/// frame, below the caller's stack; or, when it is done, free its records
/// and go on with the registers it resumes with.
fn drive_unwind(
    vcpu: &mut dyn super::vm_backend::VcpuBackend,
    loader: &super::Loader,
    vcpu_id: u32,
    callback_stack: &mut Vec<CallbackFrame>,
    mut unwind: Box<super::seh::Unwind>,
) {
    let mut regs = vcpu.get_regs().unwrap();
    let r = unwind.resume.clone();
    // The next handler's call goes below the stack the unwind resumes
    // with, which the guest gave: without room there, the unwind stops and
    // the guest resumes (security audit 2026-11-25).
    let step = loader.unwind_step(vcpu_id, &mut unwind)
        .filter(|_| frame_fits(loader, u64::from(r.esp), 20).is_some() || {
            warn!("no room below {:#x} for an unwind handler's call: the unwind stops", r.esp);
            false
        });
    match step {
        Some((handler, rec)) => {
            let (report, ctx) = (unwind.report, unwind.ctx);
            let sp = r.esp.wrapping_sub(20);
            let made = push_frame(callback_stack, CallbackFrame {
                call_cfa: u64::from(sp) + 4,
                saved_rip: r.eip as u64,
                saved_rsp: r.esp as u64,
                kind: FrameKind::UnwindHandler { unwind },
            });
            for (i, v) in [XCPT_RET_TRAP, report, rec, ctx, 0].into_iter().enumerate() {
                loader.write_out::<u32>(sp.wrapping_add((i as u32).wrapping_mul(4)), v);
            }
            regs.rsp = sp as u64;
            regs.rip = handler as u64;
            skip_guest_call_unless(made, &mut regs, XCPT_RET_TRAP);
        }
        None => {
            loader.free_exception_records(std::mem::take(&mut unwind.allocs));
            regs.rip = r.eip as u64;
            regs.rsp = r.esp as u64;
            regs.rax = r.eax as u64;
            regs.rbx = r.ebx as u64;
            regs.rcx = r.ecx as u64;
            regs.rdx = r.edx as u64;
            regs.rsi = r.esi as u64;
            regs.rdi = r.edi as u64;
            regs.rbp = r.ebp as u64;
            regs.rflags = super::ring::guest_eflags(r.eflags);
        }
    }
    vcpu.set_regs(&regs).unwrap();
}

/// Drive the modal dialog message loop for WinDlgBox / WinProcessDlg.
///
/// This function either:
/// * Dispatches the next message from `hmq` to its window's procedure —
///   `dlg_proc` for the dialog — (pushes a `FrameKind::DlgRunLoop` frame onto
///   `callback_stack`, sets guest IP to the procedure, then returns — caller
///   must `continue` the VMEXIT loop). Messages for built-in controls are
///   handled on the spot.
/// * Returns to the WinDlgBox/WinProcessDlg caller (`saved_rip`/`saved_rsp`)
///   with EAX = dialog result (sets registers and returns — caller should
///   NOT `continue` independently; `vcpu.set_regs` is already done).
///
/// Use `setup_dlg_dispatch_returns_to_caller` as a boolean:
/// The function sets `*dispatched = false` when returning to caller, and
/// `true` when dispatching a message.  Caller should `continue` iff `true`.
/// Bytes of a window-procedure call frame on the guest stack: the return
/// address and the four arguments (hwnd, msg, mp1, mp2); a 32-bit one's
/// (`set_up_guest_call` builds it).
#[cfg(test)]
const DLG_CALL_FRAME_BYTES: u64 = 20;

/// The lowest guest stack pointer below which the host builds frames: more
/// than the largest frame it puts there (an owner call's block,
/// `MAX_OWNER_BLOCK_BYTES` with its return address and arguments).
pub(crate) const MIN_GUEST_ESP: u64 = 0x2000;

/// Whether the guest's stack pointer `esp` leaves room for the host's
/// frames below it and its return address above it in guest memory.
/// Make KVM drop the TLB of a paged vCPU (ADR-0114): a CR3 that differs
/// only in its write-through bit makes KVM reload the vCPU's paging, and
/// its translations with it; the next flush toggles it back.
/// An error when it could not: the TLB may still hold what it held.
fn flush_tlb(vcpu: &mut dyn VcpuBackend) -> Result<(), String> {
    let mut sregs = vcpu.get_sregs()?;
    if sregs.cr0 & super::paging::CR0_PG == 0 {
        return Ok(());
    }
    sregs.cr3 ^= super::paging::CR3_PWT;
    vcpu.set_sregs(&sregs)
}

impl super::Loader {
    /// The thread goes on where it faulted, at `ctx`: its registers and
    /// its segments (16-bit code's; code review 2026-12-09, a guard
    /// page's default action resumed 16-bit code with the flat ones).
    fn resume_fault(&self, vcpu: &mut dyn VcpuBackend, ctx: &FaultContext) {
        let mut r = vcpu.get_regs().unwrap();
        resume_at(&mut r, ctx);
        vcpu.set_regs(&r).unwrap();
        self.load_context_segments(vcpu, ctx);
    }
}

/// Point `regs` at `ctx`: the thread goes on where it faulted, with the
/// registers it had there (EFLAGS as a program may set them).
fn resume_at(regs: &mut super::vm_backend::GuestRegs, ctx: &FaultContext) {
    regs.rip = u64::from(ctx.eip);
    regs.rsp = u64::from(ctx.esp);
    regs.rax = u64::from(ctx.eax);
    regs.rbx = u64::from(ctx.ebx);
    regs.rcx = u64::from(ctx.ecx);
    regs.rdx = u64::from(ctx.edx);
    regs.rsi = u64::from(ctx.esi);
    regs.rdi = u64::from(ctx.edi);
    regs.rbp = u64::from(ctx.ebp);
    regs.rflags = super::ring::guest_eflags(ctx.eflags);
}

/// The most bytes the host builds below a guest's stack pointer for one
/// API call: an owner-drawing call's structure (`MAX_OWNER_BLOCK_BYTES`)
/// with its five-word call, more than a call chain's or a dialog's.
const MAX_HOST_FRAME_BYTES: u32 = super::pm_owner::MAX_OWNER_BLOCK_BYTES + 32;
const _: () = assert!(MAX_HOST_FRAME_BYTES >= super::pm_hook::CHAIN_BLOCK_BYTES + 4 * (super::pm_hook::MAX_CHAIN_ARGS as u32 + 2));

/// The same for a WE program (code review 2026-12-12: its frames reached
/// about 1300 bytes below the stack pointer, past the 1056 checked): the
/// block below the red zone, 16-byte aligned (`guest_data_below`), then
/// the call below another red zone, aligned, with its 8-byte return
/// address and the arguments past six (`we_call_sp`).
const MAX_WE_HOST_FRAME_BYTES: u32 = super::pm_owner::MAX_OWNER_BLOCK_BYTES
    + 2 * (WE_RED_ZONE as u32 + 15) + 8 + 8 * (super::pm_hook::MAX_CHAIN_ARGS.saturating_sub(6) as u32);

/// The room a call into Warpine must leave below its stack pointer for the
/// frames Warpine builds there.
fn host_frame_bytes(we: bool) -> u32 {
    if we { MAX_WE_HOST_FRAME_BYTES } else { MAX_HOST_FRAME_BYTES }
}

pub(crate) fn guest_stack_ok(esp: u64) -> bool {
    (MIN_GUEST_ESP..=u64::from(GUEST_MEM_SIZE) - 16).contains(&esp)
}

/// Where a frame of `bytes` Warpine builds on the guest's stack goes, just
/// below `top`: its lowest address, when all of it may be written there
/// (`guest_slice_mut`: inside guest memory, not Warpine's protected memory,
/// not a shared block the process may not write). The guest chose its
/// stack pointer, so a frame need not fit (security audit 2026-11-25).
pub(crate) fn frame_fits(loader: &super::Loader, top: u64, bytes: u32) -> Option<u32> {
    let top = u32::try_from(top).ok()?;
    let sp = top.checked_sub(bytes)?;
    loader.guest_slice_mut(sp, bytes as usize).map(|_| sp)
}

/// The modal loop `modal` (`WinDlgBox`, `WinProcessDlg`, a message box):
/// takes messages and handles those for built-in windows until one is for
/// the program's procedure, or for the other parts, or the loop ends.
fn modal_loop_steps(
    vcpu: &mut dyn super::vm_backend::VcpuBackend,
    loader: &super::Loader,
    callback_stack: &mut Vec<CallbackFrame>,
    super::pm_hook::ModalRef { dlg_proc, hwnd_dlg, hmq }: super::pm_hook::ModalRef,
    saved_rip: u64,
    saved_rsp: u64,
) -> GoOn {
    use super::mutex_ext::MutexExt;

    // End the modal loop: return to the WinDlgBox / WinProcessDlg caller with
    // the dialog result (DID_CANCEL unless it was dismissed), after taking
    // the dialog off the screen and enabling its owner again.
    let finish = |vcpu: &mut dyn super::vm_backend::VcpuBackend, callback_stack: &mut Vec<CallbackFrame>| {
        finish_dlg_loop(vcpu, loader, callback_stack, hwnd_dlg, saved_rip, saved_rsp);
        GoOn::LoopEnded
    };

    let mq_arc = loader.shared.window_mgr.lock_or_recover().get_mq(hmq);
    let Some(mq_arc) = mq_arc else { return finish(vcpu, callback_stack) };

    let (cond, wait_lock) = {
        let mq = mq_arc.lock_or_recover();
        (Arc::clone(&mq.cond), Arc::clone(&mq.lock))
    };

    loop {
        // Check if the dialog has been dismissed by WinDismissDlg.
        // Dismissed, or destroyed (DID_CANCEL).
        let (ended, owner) = {
            let wm = loader.shared.window_mgr.lock_or_recover();
            (wm.get_window(hwnd_dlg).is_none_or(|w| w.dialog_dismissed), wm.queue_thread(hmq))
        };
        // A thread killed (DosKillThread) leaves its modal loop, which ends
        // the dialog as DID_CANCEL; the thread then ends at its next pass.
        let killed = owner.is_some_and(|v| loader.shared.threads.table.lock_or_recover().is_killed(tid_of_vcpu(v)));
        if ended || killed || loader.shutting_down() {
            if let Some(v) = owner { loader.shared.window_mgr.lock_or_recover().message_input.ask_again(v); }
            return finish(vcpu, callback_stack);
        }
        // The windows are told of a change of the focus before the next
        // message is read.
        if let Some(mut told) = owner.and_then(|v| loader.owed_chain(v, || super::pm_hook::ChainThen::Return(0))) {
            told.modal = Some(super::pm_hook::ModalRef { dlg_proc, hwnd_dlg, hmq });
            return GoOn::Chain(told);
        }
        // A signal for thread 1, or a request to end the process, is taken
        // between messages (ADR-0093): see `leave_dlg_loop_for_signal`.
        if owner.is_some_and(|v| loader.signal_waits_for(v)) {
            leave_dlg_loop_for_signal(vcpu, loader, callback_stack, dlg_proc, hwnd_dlg, hmq, saved_rip, saved_rsp);
            return GoOn::Guest;
        }

        // A message another program sent runs first, then the loop goes on
        // (pm_remote.rs).
        if let Some(sent) = loader.take_sent(hmq)
            && let ApiResult::CallChain(chain) = loader.run_sent(owner.unwrap_or(0), sent,
                super::pm_remote::AfterSent::ModalLoop { dlg_proc, hwnd_dlg, hmq }) {
            return GoOn::Chain(chain);
        }

        // One hidden until now is shown before the loop waits.
        if loader.shared.window_mgr.lock_or_recover().show_idle_dialog(hwnd_dlg, hmq) { continue; }

        // The next message in PM's order, as WinGetMsg takes it.
        let msg_opt = loader.shared.window_mgr.lock_or_recover().next_queued(hmq, true, |_, _| true);
        // A pointer event waits for its window's WM_HITTEST answer.
        if msg_opt.is_none()
            && let Some(ask) = loader.shared.window_mgr.lock_or_recover().take_hit_ask(hmq)
            && let ApiResult::CallChain(chain) = loader.hit_test_chain(owner.unwrap_or(0), ask,
                super::pm_remote::AfterSent::ModalLoop { dlg_proc, hwnd_dlg, hmq }) {
            return GoOn::Chain(chain);
        }
        // Input became messages sent to a window (im32.rs).
        if msg_opt.is_none() && loader.shared.window_mgr.lock_or_recover().has_sent(hmq) { continue; }
        // No message: a journal playback plays the next, as WinGetMsg's
        // does (round nine P1); the loop goes on after it.
        if msg_opt.is_none()
            && let Some(ApiResult::CallChain(chain)) = loader.modal_playback_chain(owner.unwrap_or(0), dlg_proc, hwnd_dlg, hmq) {
            return GoOn::Chain(chain);
        }

        // Then the message-input hooks' simulated input (pm_msginput.rs).
        if msg_opt.is_none()
            && let Some(ApiResult::CallChain(chain)) = loader.modal_message_input_chain(owner.unwrap_or(0), dlg_proc, hwnd_dlg, hmq) {
            return GoOn::Chain(chain);
        }

        if let Some(msg) = msg_opt {
            if let Some(v) = owner { loader.shared.window_mgr.lock_or_recover().message_input.ask_again(v); }
            // WM_QUIT ends the dialog loop with DID_CANCEL, and goes back
            // to the queue "so that the application main loop terminates in
            // the normal way" (the PM Reference, WinProcessDlg).
            if msg.msg == WM_QUIT {
                if let Some(v) = owner { loader.shared.window_mgr.lock_or_recover().post_thread_quit(v, (msg.mp1, msg.mp2)); }
                return finish(vcpu, callback_stack);
            }
            // Message interest (WinSetMsgInterest, pm_interest.rs), as
            // WinGetMsg takes it (round nine P1): a message of no interest
            // is dropped; one to be auto-dispatched goes to its window
            // without the message-filter hooks seeing it.
            {
                use super::pm_interest::{SMI_AUTODISPATCH, SMI_NOINTEREST};
                match loader.message_interest(&msg) {
                    SMI_NOINTEREST => continue,
                    SMI_AUTODISPATCH => {
                        if let Some(next) = dispatch_dlg_message(vcpu, loader, callback_stack, dlg_proc, hwnd_dlg, hmq, &msg,
                                                                 saved_rip, saved_rsp) {
                            return next;
                        }
                        continue;
                    }
                    _ => {}
                }
            }

            // Like WinGetMsg + WinCallMsgFilter + WinDispatchMsg:
            // accelerators are translated, the message-filter hooks see the
            // message (a chain; the loop goes on when they returned,
            // pm_hook.rs), and each message goes to its own window's
            // procedure.
            let mut msg = msg;
            loader.translate_queued_accelerator(&mut msg);
            let pqmsg = (saved_rsp - 4) as u32 - super::pm_hook::CHAIN_BLOCK_BYTES;
            if let Some(chain) = loader.modal_filter_chain(dlg_proc, hwnd_dlg, hmq, &msg, pqmsg) {
                return GoOn::Chain(chain);
            }
            if let Some(next) = dispatch_dlg_message(vcpu, loader, callback_stack, dlg_proc, hwnd_dlg, hmq, &msg,
                                                     saved_rip, saved_rsp) {
                return next;
            }
            continue;
        }

        // No message; block on the condvar for up to 100 ms.
        let guard = wait_lock.lock_or_recover();
        // One sent since the look above (as in WinGetMsg).
        if !mq_arc.lock_or_recover().sent.is_empty() { continue; }
        let _ = cond.wait_timeout(guard, std::time::Duration::from_millis(100)).unwrap();
    }
}

/// Leave the modal loop of dialog `hwnd_dlg` for the vCPU loop so that
/// thread 1 takes a signal (ADR-0093): as if a message's procedure had been
/// called and were about to return — the guest at `CALLBACK_RET_TRAP` on
/// the stack a message call would use, under a `FrameKind::DlgRunLoop`
/// frame. The vCPU loop delivers the signal with that point as its
/// context; when a handler continues, the trap pops the frame and the
/// loop goes on. A signal whose default action applies ends the process
/// there (its exit list runs) as anywhere else.
#[allow(clippy::too_many_arguments)]
fn leave_dlg_loop_for_signal(
    vcpu: &mut dyn super::vm_backend::VcpuBackend,
    loader: &super::Loader,
    callback_stack: &mut Vec<CallbackFrame>,
    dlg_proc: u32,
    hwnd_dlg: u32,
    hmq: u32,
    saved_rip: u64,
    saved_rsp: u64,
) {
    // No guest call is made: the guest goes to the trap either way.
    let _ = push_frame(callback_stack, CallbackFrame {
        call_cfa: 0,
        saved_rip,
        saved_rsp,
        kind: FrameKind::DlgRunLoop { dlg_proc, hwnd_dlg, hmq },
    });
    let mut regs = vcpu.get_regs().unwrap();
    let top = return_slot(loader, saved_rsp);
    set_up_guest_call(vcpu, loader, &mut regs, top, CALLBACK_RET_TRAP, &[0u32; 4], CALLBACK_RET_TRAP);
    vcpu.set_regs(&regs).unwrap();
}

/// Dispatch `msg`, taken by the modal loop of dialog `hwnd_dlg`, to its
/// window's procedure (the dialog procedure for the dialog, the owner's
/// window procedure for a repaint behind the dialog) under a
/// `FrameKind::DlgRunLoop` frame, or to the built-in controls: what the
/// thread goes on with, or `None` when the message was handled on the host
/// and the loop takes the next.
#[allow(clippy::too_many_arguments)]
fn dispatch_dlg_message(
    vcpu: &mut dyn super::vm_backend::VcpuBackend,
    loader: &super::Loader,
    callback_stack: &mut Vec<CallbackFrame>,
    dlg_proc: u32,
    hwnd_dlg: u32,
    hmq: u32,
    msg: &super::pm_types::OS2Message,
    saved_rip: u64,
    saved_rsp: u64,
) -> Option<GoOn> {
    use super::mutex_ext::MutexExt;
    // A frame not subclassed: its frame control, or the client it passes
    // the message to (round nine P2).
    let (wnd_proc, to) = loader.shared.window_mgr.lock_or_recover().message_route(msg.hwnd, msg.msg, msg.mp1);
    let routed = super::pm_types::OS2Message { hwnd: to, ..msg.clone() };
    let msg = &routed;
    if wnd_proc == 0 {
        if !(msg.msg == WM_PAINT && loader.repaint_control(msg.hwnd)) {
            // A posted pointer into the reservation area is in `wide`
            // alone (its low half is no address): the handler takes it
            // there, or fails it as no memory (ADR-0213 stage 5b).
            let [w1, w2] = msg.wide.unwrap_or([u64::from(msg.mp1), u64::from(msg.mp2)]);
            // As in a call of this thread, so a change to a subclassed
            // control goes through its subclass (round fifty-one; the
            // changes were made directly, and a radio group's lost).
            let owner = loader.shared.window_mgr.lock_or_recover().queue_thread(hmq);
            if let Some(v) = owner { super::interrupt::begin_call(tid_of_vcpu(v), false); }
            let result = loader.with_builtin_message(msg.hwnd, msg.msg, w1, w2, |mp1, mp2| loader.dispatch_builtin_control(msg.hwnd, msg.msg, mp1, mp2))
                .unwrap_or_else(|| loader.dispatch_builtin_control(msg.hwnd, msg.msg, msg.mp1, msg.mp2));
            // A message it sends on, as an unused key to the dialog's owner.
            let result = match (result, owner) {
                (ApiResult::Callback { wnd_proc, hwnd, msg, mp1, mp2 }, Some(v)) => {
                    let step = super::pm_hook::CallStep::send_whole(wnd_proc, hwnd, msg, mp1, mp2);
                    loader.start_chain(super::pm_hook::CallChain::new(v, vec![step], false, super::pm_hook::ChainThen::Return(0)))
                }
                (result, _) => result,
            };
            // What its focus changes owe, sent as at a call's end.
            let result = match owner { Some(v) => loader.send_owed(v, result, u64::from), None => result };
            super::interrupt::end_call();
            // A posted message's result goes nowhere.
            super::we_exec::drop_whole_result();
            // Its calls into the program are made; then the loop goes on.
            if let ApiResult::CallChain(mut chain) = result {
                chain.modal = Some(super::pm_hook::ModalRef { dlg_proc, hwnd_dlg, hmq });
                return Some(GoOn::Chain(chain));
            }
        }
        return modal_owner_calls(loader, (dlg_proc, hwnd_dlg, hmq));
    }

    // At the nesting limit the procedure cannot be called; skipping it
    // would leave the dialog undismissable, its loop dispatching for ever.
    if !frames_allow_a_call(callback_stack) {
        end_dlg_loop_too_deep(vcpu, loader, callback_stack, hwnd_dlg, saved_rip, saved_rsp);
        return Some(GoOn::Guest);
    }

    // Push the DlgRunLoop frame so the loop continues after the callback.
    let made = push_frame(callback_stack, CallbackFrame {
        call_cfa: 0,
        saved_rip,
        saved_rsp,
        kind: FrameKind::DlgRunLoop { dlg_proc, hwnd_dlg, hmq },
    });

    // Set up the guest stack for a standard WndProc call, always at
    // the same place: just below the WinDlgBox / WinProcessDlg
    // return address (`saved_rsp - 4`). The procedure's `ret`
    // leaves rsp 16 bytes below where its frame began, so building
    // the next call from the current rsp would sink the stack by 16
    // bytes for every message dispatched during the dialog.
    let mut regs = vcpu.get_regs().unwrap();
    let top = return_slot(loader, saved_rsp);
    let [mp1, mp2] = msg.wide.unwrap_or([u64::from(msg.mp1), u64::from(msg.mp2)]);
    set_up_callback(vcpu, loader, &mut regs, callback_stack, top, wnd_proc, &[u64::from(msg.hwnd), u64::from(msg.msg), mp1, mp2]);
    skip_guest_call_unless(made, &mut regs, CALLBACK_RET_TRAP);
    vcpu.set_regs(&regs).unwrap();
    Some(GoOn::Guest)
}

/// Owner drawing a built-in control queued while modal loop `modal`
/// (`(dlg_proc, hwnd_dlg, hmq)`) had its message runs now; the loop goes on
/// when it is done (`pm_owner.rs`). `None`: there is none.
fn modal_owner_calls(
    loader: &super::Loader,
    (dlg_proc, hwnd_dlg, hmq): (u32, u32, u32),
) -> Option<GoOn> {
    use super::mutex_ext::MutexExt;
    let then = super::pm_owner::OwnerThen::DlgLoop { dlg_proc, hwnd_dlg, hmq };
    loader.shared.window_mgr.lock_or_recover().owner_chain(hmq, then).map(GoOn::Owner)
}

/// End the modal loop of dialog `hwnd_dlg` with `DID_ERROR` (a message
/// box's `MBID_ERROR`) because calls into the guest are nested too deep
/// (`MAX_FRAME_NESTING`) for its procedure to be called: a loop that
/// skipped the procedure could never be dismissed. The registers are set (see [`finish_dlg_loop`]).
fn end_dlg_loop_too_deep(
    vcpu: &mut dyn super::vm_backend::VcpuBackend,
    loader: &super::Loader,
    callback_stack: &mut Vec<CallbackFrame>,
    hwnd_dlg: u32,
    saved_rip: u64,
    saved_rsp: u64,
) {
    let message_box = loader.shared.window_mgr.lock_or_recover().get_window(hwnd_dlg).is_some_and(|w| w.message_box);
    let error = if message_box { MBID_ERROR } else { DID_ERROR };
    warn!("calls into the guest nested {} deep: modal dialog {hwnd_dlg:#x} ended with {error:#x}", callback_stack.len());
    loader.dismiss_dialog(hwnd_dlg, error);
    finish_dlg_loop(vcpu, loader, callback_stack, hwnd_dlg, saved_rip, saved_rsp);
}

/// End a modal dialog loop and return to the WinDlgBox / WinProcessDlg
/// caller (`saved_rip` / `saved_rsp`) with the dialog result: the dialog
/// leaves the screen, its owner is enabled again, and for WinDlgBox it is
/// destroyed first — with `WM_DESTROY`, which may call the guest
/// (`continue_destroy`). The registers are set either way; the caller
/// `continue`s the VMEXIT loop.
fn finish_dlg_loop(
    vcpu: &mut dyn super::vm_backend::VcpuBackend,
    loader: &super::Loader,
    callback_stack: &mut Vec<CallbackFrame>,
    hwnd_dlg: u32,
    saved_rip: u64,
    saved_rsp: u64,
) {
    let (result, destroy, focus) = {
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        let (result, destroy) = wm.end_modal_dialog(hwnd_dlg);
        (result, destroy, wm.focus_hwnd())
    };
    loader.repaint_control(focus);
    // WinFileDlg / WinFontDlg return TRUE (their outcome is in lReturn).
    let result = loader.std_dialog_return(hwnd_dlg, result);
    let outcome = if destroy { loader.destroy_dialog(hwnd_dlg, result) } else { ApiResult::Normal(result) };
    match outcome {
        ApiResult::DestroyWindows { chain, hwnd, wnd_proc } => continue_destroy(
            vcpu, loader, callback_stack, chain, Some((hwnd, wnd_proc)), saved_rip, saved_rsp,
        ),
        other => {
            let result = match other { ApiResult::Normal(v) => v, _ => result };
            let mut regs = vcpu.get_regs().unwrap();
            regs.rip = saved_rip;
            regs.rsp = saved_rsp;
            regs.rax = result as u64;
            vcpu.set_regs(&regs).unwrap();
            tell_owed(vcpu, loader, callback_stack, saved_rip, saved_rsp);
        }
    }
}

/// The API call that returns to `saved_rip` / `saved_rsp` now, its result in
/// the registers: the windows are told first of what it changed
/// (`pm_place.rs`, `pm_focus.rs`).
fn tell_owed(
    vcpu: &mut dyn super::vm_backend::VcpuBackend,
    loader: &super::Loader,
    callback_stack: &mut Vec<CallbackFrame>,
    saved_rip: u64,
    saved_rsp: u64,
) {
    let Some(tid) = super::interrupt::own_vcpu() else { return };
    let result = vcpu.get_regs().map_or(0, |r| r.rax);
    if let Some(chain) = loader.owed_chain(tid, || super::pm_hook::ChainThen::ReturnWide(result)) {
        continue_call_chain(vcpu, loader, callback_stack, chain, saved_rip, saved_rsp);
    }
}

/// Go on with a window destruction (`pm_destroy.rs`): with `next` =
/// `Some((hwnd, wnd_proc))`, call `wnd_proc(hwnd, WM_DESTROY, 0, 0)` (or a
/// destroy-window hook, `DestroyChain::call_args`) under a
/// `FrameKind::DestroyWindows` frame that resumes the chain on return;
/// with `None` (the chain has ended and the windows are gone), return the
/// chain's result to the caller at `saved_rip` / `saved_rsp`. Every call
/// is built just below `saved_rsp`, so a long chain does not use up stack.
fn continue_destroy(
    vcpu: &mut dyn super::vm_backend::VcpuBackend,
    loader: &super::Loader,
    callback_stack: &mut Vec<CallbackFrame>,
    chain: Box<super::pm_destroy::DestroyChain>,
    next: Option<(u32, u32)>,
    saved_rip: u64,
    saved_rsp: u64,
) {
    let mut regs = vcpu.get_regs().unwrap();
    match next {
        Some((hwnd, wnd_proc)) => {
            // WM_DESTROY to the window procedure, or a destroy-window hook.
            let args = chain.call_args(hwnd);
            let made = push_frame(callback_stack, CallbackFrame {
                call_cfa: 0,
                saved_rip,
                saved_rsp,
                kind: FrameKind::DestroyWindows { chain },
            });
            set_up_callback(vcpu, loader, &mut regs, callback_stack, saved_rsp, wnd_proc, &args);
            skip_guest_call_unless(made, &mut regs, CALLBACK_RET_TRAP);
            vcpu.set_regs(&regs).unwrap();
        }
        None => {
            regs.rip = saved_rip;
            regs.rsp = saved_rsp;
            regs.rax = chain.result as u64;
            vcpu.set_regs(&regs).unwrap();
            tell_owed(vcpu, loader, callback_stack, saved_rip, saved_rsp);
        }
    }
}

/// Go on with an owner-draw chain (`pm_owner.rs`): send the next owner
/// call of the chain's queue under a `FrameKind::OwnerDraw` frame, its
/// structure and arguments just below `saved_rsp`; calls without a guest
/// procedure are finished at once. When none is left the chain ends with
/// its `then`: the API result back to `saved_rip` / `saved_rsp`, or the
/// modal dialog loop again.
fn owner_draw_steps(
    vcpu: &mut dyn super::vm_backend::VcpuBackend,
    loader: &super::Loader,
    callback_stack: &mut Vec<CallbackFrame>,
    chain: Box<super::pm_owner::OwnerChain>,
    saved_rip: u64,
    saved_rsp: u64,
) -> GoOn {
    use super::pm_owner::{OwnerCallKind, OwnerSetup, OwnerThen, MAX_OWNER_BLOCK_BYTES, OWNER_BLOCK_BYTES};
    loop {
        let next = loader.shared.window_mgr.lock_or_recover().next_call_of(&chain);
        let Some(call) = next else {
            loader.shared.window_mgr.lock_or_recover().owner_chain_ended(&chain);
            return match chain.then {
                OwnerThen::Return(result) => {
                    let mut regs = vcpu.get_regs().unwrap();
                    regs.rip = saved_rip;
                    regs.rsp = saved_rsp;
                    regs.rax = result as u64;
                    vcpu.set_regs(&regs).unwrap();
                    GoOn::Guest
                }
                OwnerThen::DlgLoop { dlg_proc, hwnd_dlg, hmq } => GoOn::Modal(super::pm_hook::ModalRef { dlg_proc, hwnd_dlg, hmq }),
                // (Parked just before the drawing: it is there.)
                OwnerThen::Parked { tid } => loader.unpark_chain(tid).map_or(GoOn::Guest, GoOn::Chain),
            };
        };
        match loader.owner_call_setup(&call) {
            OwnerSetup::Skip => loader.owner_call_finish(&call, 0, 0, &[]),
            OwnerSetup::Call { wnd_proc, owner, msg, mp1, mp2, block, hps } => {
                // The structure lies below the slot under saved_rsp, the
                // call's return address and arguments below it.
                // Room for the structure (more than the usual block for a
                // WM_FORMATFRAME's SWP array), 16-byte aligned.
                let room = (block.len() as u32 * 4).next_multiple_of(16).clamp(OWNER_BLOCK_BYTES, MAX_OWNER_BLOCK_BYTES);
                let block_at = guest_data_below(loader, return_slot(loader, saved_rsp), u64::from(room)) as u32;
                let block_len = block.len().min((room / 4) as usize) as u32;
                for (i, w) in block.iter().take(block_len as usize).enumerate() {
                    loader.write_out::<u32>(block_at.wrapping_add((i as u32).wrapping_mul(4)), *w);
                }
                // CM_PAINTBACKGROUND: mp1 → the OWNERBACKGROUND, mp2 0.
                let background = matches!(call.kind, OwnerCallKind::ContainerBackground);
                let mp2 = if block_len > 0 && !background { block_at } else { mp2 };
                // WM_FORMATFRAME: mp2 → the client RECTL at the block's
                // start, mp1 → the SWP array after it.
                let mp1 = match call.kind {
                    OwnerCallKind::FrameFormat { count: Some(_) } => block_at + super::pm_frame::FORMAT_RECTL_BYTES,
                    OwnerCallKind::ContainerBackground => block_at,
                    _ => mp1,
                };
                // An item's WM_CREATE: its control data's address whole.
                let mp1 = if matches!(call.kind, OwnerCallKind::DialogItem) && loader.is_we() { loader.dialog_item_ctl_data(call.control) }
                          else { u64::from(mp1) };
                // A container's OWNERITEM: hItem → the CNRDRAWITEMINFO
                // after it, an address below 4 GB (a WE program's hItem
                // is 8 bytes, its high half already 0; ADR-0214).
                let item_words = super::pm_owner::owner_item_words(loader.is_we()) as u32;
                if let OwnerCallKind::ContainerDrawItem { .. } = call.kind
                    && block_len >= item_words + 2 {
                    loader.write_out::<u32>(block_at.wrapping_add(super::pm_owner::OWNERITEM_HEAD_WORDS as u32 * 4), block_at + item_words * 4);
                }
                let made = push_frame(callback_stack, CallbackFrame {
                    call_cfa: 0,
                    saved_rip,
                    saved_rsp,
                    kind: FrameKind::OwnerDraw { chain, call, hps, block_at, block_len },
                });
                let mut regs = vcpu.get_regs().unwrap();
                set_up_callback(vcpu, loader, &mut regs, callback_stack, u64::from(block_at), wnd_proc, &[u64::from(owner), u64::from(msg), mp1, u64::from(mp2)]);
                skip_guest_call_unless(made, &mut regs, CALLBACK_RET_TRAP);
                vcpu.set_regs(&regs).unwrap();
                return GoOn::Guest;
            }
        }
    }
}

impl super::Loader {
    /// A WE hook returned from the 64-bit `QMSG` at `at64` made for the
    /// 32-bit one at `at32` (round nine W3): its fields back in that one,
    /// the message parameters' low halves; whole in the WE call's kept copy
    /// when `at32` is one, so the program gets them, or in the chain's own
    /// `QMSG` (a modal loop's).
    pub(crate) fn narrow_hook_qmsg(&self, chain: &mut super::pm_hook::CallChain, at64: u32, at32: u32) {
        use super::pm_hook::{qmsg_words_32, QMSG64_WORDS};
        let w64: [u32; QMSG64_WORDS] = std::array::from_fn(|i| self.guest_read::<u32>(at64.wrapping_add(4 * i as u32)).unwrap_or(0));
        for (i, w) in qmsg_words_32(w64).iter().enumerate() { self.write_out::<u32>(at32.wrapping_add(4 * i as u32), *w); }
        let whole = |lo: usize| u64::from(w64[lo]) | u64::from(w64[lo + 1]) << 32;
        super::we_convert::set_kept_qmsg_whole(&mut chain.we_kept, at32, [whole(2), whole(4)], w64[1]);
        if let Some((at, w)) = chain.qmsg_whole.as_mut() && *at == at32 { *w = [whole(2), whole(4)]; }
    }
}

/// What a program's thread goes on with once the host has done one part of
/// a call: with the next part, all at the same `saved_rip` / `saved_rsp`.
/// Returned rather than called, so that a thread to which another sends
/// thousands of messages for built-in windows, none of which enters the
/// program, uses no more of the host's stack than for one (ADR-0249).
enum GoOn {
    /// The registers are set: the program runs.
    Guest,
    /// A modal loop ended, the registers set to return to its caller.
    LoopEnded,
    Chain(Box<super::pm_hook::CallChain>),
    Owner(Box<super::pm_owner::OwnerChain>),
    Modal(super::pm_hook::ModalRef),
}

/// Go on with `next` until the program runs. FALSE when a modal loop ended.
fn go_on(
    vcpu: &mut dyn super::vm_backend::VcpuBackend,
    loader: &super::Loader,
    callback_stack: &mut Vec<CallbackFrame>,
    mut next: GoOn,
    saved_rip: u64,
    saved_rsp: u64,
) -> bool {
    loop {
        next = match next {
            GoOn::Guest => return true,
            GoOn::LoopEnded => return false,
            GoOn::Chain(chain) => call_chain_steps(vcpu, loader, callback_stack, chain, saved_rip, saved_rsp),
            GoOn::Owner(chain) => owner_draw_steps(vcpu, loader, callback_stack, chain, saved_rip, saved_rsp),
            GoOn::Modal(modal) => modal_loop_steps(vcpu, loader, callback_stack, modal, saved_rip, saved_rsp),
        };
    }
}

/// [`call_chain_steps`], and what follows until the program runs.
fn continue_call_chain(
    vcpu: &mut dyn super::vm_backend::VcpuBackend,
    loader: &super::Loader,
    callback_stack: &mut Vec<CallbackFrame>,
    chain: Box<super::pm_hook::CallChain>,
    saved_rip: u64,
    saved_rsp: u64,
) {
    go_on(vcpu, loader, callback_stack, GoOn::Chain(chain), saved_rip, saved_rsp);
}

/// [`owner_draw_steps`], and what follows until the program runs.
fn continue_owner_draw(
    vcpu: &mut dyn super::vm_backend::VcpuBackend,
    loader: &super::Loader,
    callback_stack: &mut Vec<CallbackFrame>,
    chain: Box<super::pm_owner::OwnerChain>,
    saved_rip: u64,
    saved_rsp: u64,
) {
    go_on(vcpu, loader, callback_stack, GoOn::Owner(chain), saved_rip, saved_rsp);
}

/// [`modal_loop_steps`], and what follows until the program runs. TRUE when
/// a guest call was set up, FALSE when the loop ended.
#[allow(clippy::too_many_arguments)]
fn setup_dlg_dispatch(
    vcpu: &mut dyn super::vm_backend::VcpuBackend,
    loader: &super::Loader,
    callback_stack: &mut Vec<CallbackFrame>,
    dlg_proc: u32,
    hwnd_dlg: u32,
    hmq: u32,
    saved_rip: u64,
    saved_rsp: u64,
) -> bool {
    let modal = super::pm_hook::ModalRef { dlg_proc, hwnd_dlg, hmq };
    go_on(vcpu, loader, callback_stack, GoOn::Modal(modal), saved_rip, saved_rsp)
}

/// `step`, a part of a chain of vCPU `vcpu_id` that Warpine does itself, as
/// a call of its thread: what it asks the program, records and waits for is
/// that thread's. (Between two calls no thread is known, and thread 1 had it.)
fn as_a_call<R>(vcpu_id: u32, step: impl FnOnce() -> R) -> R {
    super::interrupt::begin_call(tid_of_vcpu(vcpu_id), false);
    let result = step();
    super::interrupt::end_call();
    result
}

/// `chain`'s step sent a built-in window a message whose handling goes on
/// with calls of the program (`result`): first those, then the chain.
fn builtin_goes_on(loader: &super::Loader, chain: Box<super::pm_hook::CallChain>, hwnd: u32, result: ApiResult) -> GoOn {
    let tid = chain.tid;
    match loader.step_goes_on(chain, hwnd, result) {
        ApiResult::CallChain(inner) => GoOn::Chain(inner),
        // Never: what goes on is a chain.
        _ => loader.unpark_chain(tid).map_or(GoOn::Guest, GoOn::Chain),
    }
}

/// Go on with a chain of guest calls (`pm_hook.rs`): make its next call
/// under a `FrameKind::CallChain` frame — a structure the call passes just
/// below the API caller's stack (`saved_rsp`), the return address and the
/// arguments below it —, handle messages for built-in windows on the spot,
/// and once no call is left finish the chain: return its result to
/// `saved_rip` / `saved_rsp`, or run the PMWIN API again (its arguments are
/// still on the stack above the return address at `saved_rsp - 4`).
fn call_chain_steps(
    vcpu: &mut dyn super::vm_backend::VcpuBackend,
    loader: &super::Loader,
    callback_stack: &mut Vec<CallbackFrame>,
    mut chain: Box<super::pm_hook::CallChain>,
    saved_rip: u64,
    saved_rsp: u64,
) -> GoOn {
    use super::pm_hook::{qmsg_words_64, CallStep, ChainEnd, CHAIN_BLOCK_BYTES, MAX_CHAIN_ARGS, QMSG_WORDS};
    // A SOM call's chain goes on as the call: what it makes here is the
    // call's, until its result is back in the program's registers.
    let stand_ins = chain.stand_ins.clone();
    let _keeper = stand_ins.as_ref().map(super::we_alias::CallStandIns::enter);
    while let Some(step) = chain.steps.pop_front() {
        // A window's procedure runs on the thread the window belongs to
        // (pm_send.rs).
        let step = match step {
            CallStep::Focus(note) => match loader.focus_step(note) {
                Some(step) => step,
                None => continue,
            },
            CallStep::Place(note) => match loader.place_step(note) {
                Some(step) => step,
                None => continue,
            },
            CallStep::Notice(notice) => match loader.notice_step(notice) {
                Some(step) => step,
                None => continue,
            },
            step => step,
        };
        let step = match loader.step_elsewhere(chain.tid, step) {
            Ok(wait) => wait,
            Err(step) => step,
        };
        match step {
            CallStep::Await { send, window, stops } => {
                use super::pm_send::Awaited;
                match loader.await_own(chain.tid, send) {
                    Awaited::Answer(a) => {
                        if a.error != 0 { loader.shared.pm_errors.set_id(chain.tid, a.error); }
                        if a.taken {
                            chain.calling = window;
                            chain.block_back = a.block;
                            chain.returned_wide(a.wide, a.value, stops);
                        } else { chain.skipped(); }
                    }
                    Awaited::Run(sent) => {
                        let tid = chain.tid;
                        chain.steps.push_front(CallStep::Await { send, window, stops });
                        loader.park_chain(chain);
                        return match loader.run_sent(tid, sent, super::pm_remote::AfterSent::Chain) {
                            ApiResult::CallChain(inner) => GoOn::Chain(inner),
                            // Never: a sent message is a chain.
                            _ => loader.unpark_chain(tid).map_or(GoOn::Guest, GoOn::Chain),
                        };
                    }
                    // As a modal loop leaves for one (`leave_dlg_loop_for_signal`).
                    Awaited::Signal => {
                        chain.steps.push_front(CallStep::Await { send, window, stops });
                        chain.interrupted = true;
                        let _ = push_frame(callback_stack, CallbackFrame {
                            call_cfa: 0,
                            saved_rip,
                            saved_rsp,
                            kind: FrameKind::CallChain { chain, stops: false },
                        });
                        let mut regs = vcpu.get_regs().unwrap();
                        let top = return_slot(loader, saved_rsp);
                        set_up_guest_call(vcpu, loader, &mut regs, top, CALLBACK_RET_TRAP, &[0u32; 4], CALLBACK_RET_TRAP);
                        vcpu.set_regs(&regs).unwrap();
                        return GoOn::Guest;
                    }
                    Awaited::Stop => chain.steps.clear(),
                }
            }
            // Made a message above.
            CallStep::Focus(_) | CallStep::Place(_) | CallStep::Notice(_) => {}
            // Its window has no thread of its own to run it.
            CallStep::Message { hwnd, msg, .. } => debug!("call chain: message {msg:#x} for {hwnd:#x} belongs to no other thread"),
            CallStep::Builtin { hwnd, msg, mp1, mp2 } => {
                if !loader.shared.window_mgr.lock_or_recover().is_window(hwnd) {
                    continue; // destroyed by an earlier call (ADR-0191)
                }
                super::we_exec::drop_whole_result();
                match as_a_call(chain.tid, || loader.dispatch_builtin_at_once(hwnd, msg, mp1, mp2)) {
                    ApiResult::Normal(v) => chain.returned_wide(super::we_exec::take_whole_result(v), v, false),
                    other => return builtin_goes_on(loader, chain, hwnd, other),
                }
            }
            // The same with a pointer into the reservation area kept
            // whole for the handler (round thirty-four).
            CallStep::BuiltinWhole { hwnd, msg, mp1, mp2 } => {
                if !loader.shared.window_mgr.lock_or_recover().is_window(hwnd) {
                    continue;
                }
                super::we_exec::drop_whole_result();
                match as_a_call(chain.tid, || loader.with_builtin_message(hwnd, msg, mp1, mp2, |a, b| loader.dispatch_builtin_at_once(hwnd, msg, a, b))) {
                    // A value kept for the program comes back whole
                    // (ADR-0214).
                    Some(ApiResult::Normal(v)) => chain.returned_wide(super::we_exec::take_whole_result(v), v, false),
                    Some(other) => return builtin_goes_on(loader, chain, hwnd, other),
                    None => debug!("call chain: msg 0x{msg:X} for {hwnd} has pointers that are none"),
                }
            }
            CallStep::Guest { proc_addr, mut args, block, block_arg, stop_on_true, window, wide, raised, qmsg, whole, second } => {
                if window != 0 && !loader.shared.window_mgr.lock_or_recover().is_window(window) {
                    // Destroyed by an earlier call.
                    chain.skipped();
                    continue;
                }
                args.truncate(MAX_CHAIN_ARGS);
                // The call goes below the API caller's stack, which the
                // guest chose: a call that nests too deep, or whose frame
                // cannot be written there, is skipped as if it returned 0
                // rather than ending the process (security audit
                // 2026-11-25; somDispatch can dispatch itself, each level
                // a host frame).
                // A WE call's frame lies below the red zone (ADR-0188): the
                // room checked reaches that far.
                let below = if loader.is_we() { WE_RED_ZONE + 16 + 8 * args.len() as u64 } else { 4 * (args.len() as u64 + 1) };
                let frame = return_slot(loader, saved_rsp).checked_sub(u64::from(CHAIN_BLOCK_BYTES)).and_then(|top| {
                    let block_at = u32::try_from(guest_data_below(loader, top + u64::from(CHAIN_BLOCK_BYTES), u64::from(CHAIN_BLOCK_BYTES))).ok()?;
                    let sp = u32::try_from(u64::from(block_at).checked_sub(below)?).ok()?;
                    loader.guest_slice_mut(sp, (block_at + CHAIN_BLOCK_BYTES - sp) as usize).map(|_| block_at)
                });
                let Some(block_at) = frame.filter(|_| frames_allow_a_call(callback_stack)) else {
                    warn!("call chain: a call to {proc_addr:#x} skipped (nested {} deep, or no room for its frame below {saved_rsp:#x})",
                          callback_stack.len());
                    chain.returned(0, false);
                    continue;
                };
                let words = block.len().min((CHAIN_BLOCK_BYTES / 4) as usize);
                for (i, w) in block.iter().take(words).enumerate() {
                    loader.write_out::<u32>(block_at.wrapping_add((i as u32).wrapping_mul(4)), *w);
                }
                if words > 0 && block_arg < args.len() {
                    args[block_arg] = block_at;
                    if second != 0 && let Some(a) = args.get_mut(block_arg + 1) { *a = block_at + u32::from(second); }
                    if chain.keeps_blocks { chain.block_at = Some((block_at, words)); }
                }
                // A WE procedure's QMSG at 64 bits, in the block's place
                // (round nine W3); one it was given by address is narrowed
                // back when it returns.
                if loader.is_we() && let Some(q) = qmsg.map(usize::from).filter(|&q| q < args.len() && args[q] != 0) {
                    let at32 = args[q];
                    let w32: [u32; QMSG_WORDS] = std::array::from_fn(|i| loader.guest_read::<u32>(at32.wrapping_add(4 * i as u32)).unwrap_or(0));
                    let in_block = words > 0 && at32 == block_at;
                    let own = chain.qmsg_whole
                        .filter(|&(at, _)| at == at32 || (in_block && at == super::pm_hook::QMSG_WHOLE_IN_BLOCK))
                        .map(|(_, w)| w);
                    let w64 = qmsg_words_64(w32, super::we_convert::kept_qmsg_whole(&chain.we_kept, at32).or(own));
                    for (i, w) in w64.iter().enumerate() { loader.write_out::<u32>(block_at.wrapping_add(4 * i as u32), *w); }
                    if at32 != block_at { chain.qmsg_back = Some((block_at, at32)); }
                    args[q] = block_at;
                }
                chain.calling = window;
                // Checked above (`frames_allow_a_call`): the call is made.
                let _ = push_frame(callback_stack, CallbackFrame {
                    call_cfa: 0,
                    saved_rip,
                    saved_rsp,
                    kind: FrameKind::CallChain { chain, stops: stop_on_true },
                });
                let mut args = step_args(&args, wide, block_arg, loader.is_we());
                if loader.is_we() {
                    raise_step_args(&mut args, raised, (words > 0).then_some(block_arg), |v| loader.we_raise(v));
                    for (i, va) in whole { if let Some(a) = args.get_mut(usize::from(i)) { *a = va; } }
                }
                let mut regs = vcpu.get_regs().unwrap();
                set_up_callback(vcpu, loader, &mut regs, callback_stack, u64::from(block_at), proc_addr, &args);
                vcpu.set_regs(&regs).unwrap();
                return GoOn::Guest;
            }
        }
    }
    // What a sent message had the window's owner draw, before the answer.
    if chain.owner_calls {
        let tid = chain.tid;
        let drawing = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            wm.thread_queue(tid).and_then(|h| wm.owner_chain(h, super::pm_owner::OwnerThen::Parked { tid }))
        };
        if let Some(owner) = drawing {
            loader.park_chain(chain);
            return GoOn::Owner(owner);
        }
    }
    let end = loader.finish_chain(&chain);
    // The windows are told of a change of the focus before the call returns.
    if let Some(told) = loader.owed_after_chain(&chain, &end) { return GoOn::Chain(told); }
    let mut regs = vcpu.get_regs().unwrap();
    match end {
        ChainEnd::Return(v) => {
            regs.rip = saved_rip;
            regs.rsp = saved_rsp;
            regs.rax = loader.whole_result(&chain, v);
            // A WE program's start (ADR-0198): its DLLs initialized, the
            // entry point gets the registers it started with.
            if let (super::pm_hook::ChainThen::StartProcess, Some(a)) = (&chain.then, chain.we_args) {
                (regs.rdi, regs.rsi, regs.rdx, regs.rcx) = (a[0], a[1], a[2], a[3]);
            }
        }
        ChainEnd::Rerun(ordinal) => {
            // Back at the API thunk with the return address on top of the
            // stack: the call is made again. A WE caller's arguments were
            // in registers, which the calls changed: they are put back
            // (ADR-0188).
            regs.rip = MAGIC_API_BASE + (PMWIN_BASE + ordinal) as u64;
            regs.rsp = return_slot(loader, saved_rsp);
            if let Some(a) = chain.we_args {
                (regs.rdi, regs.rsi, regs.rdx, regs.rcx) = (a[0], a[1], a[2], a[3]);
                if let Ok(mut upper) = vcpu.get_upper_regs() {
                    (upper[0], upper[1]) = (a[4], a[5]);
                    let _ = vcpu.set_upper_regs(&upper);
                }
            }
        }
        ChainEnd::Exit(result) => {
            // Into DosExit(EXIT_PROCESS, result), as if the program had
            // called it from where the chain began.
            if loader.is_we() {
                let sp = saved_rsp - 8;
                if let Some(at) = loader.we_lower(sp) { loader.write_out::<u64>(at, saved_rip); }
                (regs.rdi, regs.rsi) = (u64::from(super::threads::EXIT_PROCESS), u64::from(result));
                regs.rsp = sp;
            } else {
                let sp = saved_rsp as u32 - 12;
                for (i, v) in [saved_rip as u32, super::threads::EXIT_PROCESS, result].into_iter().enumerate() {
                    loader.write_out::<u32>(sp.wrapping_add((i as u32).wrapping_mul(4)), v);
                }
                regs.rsp = sp as u64;
            }
            regs.rip = MAGIC_API_BASE + super::pm_hook::ORD_DOS_EXIT as u64;
        }
        // One more round of calls (a container sort's next comparison).
        ChainEnd::Next(next) => return GoOn::Chain(next),
        ChainEnd::ModalLoop { dlg_proc, hwnd_dlg, hmq, msg } => {
            // The message-filter hooks of a modal loop returned: dispatch
            // what they let through, then on with the loop.
            if let Some(msg) = msg
                && let Some(next) = dispatch_dlg_message(vcpu, loader, callback_stack, dlg_proc, hwnd_dlg, hmq, &msg,
                                                         saved_rip, saved_rsp)
            {
                return next;
            }
            // What the calls made a control ask of its owner.
            return modal_owner_calls(loader, (dlg_proc, hwnd_dlg, hmq))
                .unwrap_or(GoOn::Modal(super::pm_hook::ModalRef { dlg_proc, hwnd_dlg, hmq }));
        }
    }
    vcpu.set_regs(&regs).unwrap();
    GoOn::Guest
}

#[cfg(test)]
mod we_frame_tests {
    use super::*;

    /// A WE window procedure's call (ADR-0188): below the red zone, the
    /// stack 16-byte aligned before an 8-byte return address, the four
    /// arguments in RDI, RSI, RDX, RCX; a 32-bit one's `_System` frame
    /// as before; a WE caller's 8-byte return address read whole.
    #[test]
    fn a_we_window_procedure_gets_a_system_v_call() {
        use super::super::vm_backend::mock::MockVcpu;
        let l = super::super::Loader::new_mock();
        let mut vcpu = MockVcpu::new();
        let mut regs = vcpu.get_regs().unwrap();
        set_up_guest_call(&mut vcpu, &l, &mut regs, 0x0003_0000, 0x0001_2340, &[1u32, 2, 3, 4], CALLBACK_RET_TRAP);
        assert_eq!((regs.rsp, regs.rip), (0x0003_0000 - 20, 0x0001_2340), "32-bit: [trap][4 arguments]");
        assert_eq!(l.guest_read::<u32>(0x0003_0000 - 20 + 16), Some(4));
        l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
        let mut regs = vcpu.get_regs().unwrap();
        set_up_guest_call(&mut vcpu, &l, &mut regs, 0x0003_0000, 0x0001_2340, &[1u32, 2, 3, 4], CALLBACK_RET_TRAP);
        assert!(regs.rsp + 8 <= 0x0003_0000 - WE_RED_ZONE && (regs.rsp + 8).is_multiple_of(16), "{:#x}", regs.rsp);
        assert_eq!(l.guest_read::<u64>(regs.rsp as u32), Some(u64::from(CALLBACK_RET_TRAP)));
        assert_eq!((regs.rdi, regs.rsi, regs.rdx, regs.rcx), (1, 2, 3, 4));
        l.guest_write::<u64>(0x0004_0000, 0x0001_5555).unwrap();
        assert_eq!(caller_return(&l, 0x0004_0000), (0x0001_5555, 0x0004_0008));
    }

    /// ADR-0207 addendum 2026-12-18: a call set up for a callback frame
    /// leaves the frame its procedure's CFA, just past the trap's slot, at
    /// both widths, and `WrpQueryCallbackCaller` finds the frame by it.
    #[test]
    fn a_callback_frame_keeps_its_procedures_cfa() {
        use super::super::callback_leave::CallbackQuery;
        use super::super::vm_backend::mock::MockVcpu;
        let l = super::super::Loader::new_mock();
        let mut vcpu = MockVcpu::new();
        for we in [false, true] {
            l.shared.we_program.store(we, std::sync::atomic::Ordering::Relaxed);
            let mut stack = vec![CallbackFrame { call_cfa: 0, saved_rip: 0x0001_0000, saved_rsp: 0x0003_0004, kind: FrameKind::PmCallback }];
            let mut regs = vcpu.get_regs().unwrap();
            set_up_callback(&mut vcpu, &l, &mut regs, &mut stack, 0x0003_0000, 0x0001_2340, &[1u32, 2, 3, 4]);
            let cfa = regs.rsp + if we { 8 } else { 4 };
            assert_eq!(stack[0].call_cfa, cfa, "we {we}");
            let q = |cfa: u64| CallbackQuery::Caller { cfa: cfa as u32, peip: crate::loader::guest_ptr::GuestPtr::narrow(0x5000), pesp: crate::loader::guest_ptr::GuestPtr::narrow(0x5004) };
            assert_eq!(l.callback_query(&mut stack, q(cfa)), NO_ERROR);
            assert_eq!(l.guest_read::<u32>(0x5000), Some(0x0001_0000));
            assert_eq!(l.callback_query(&mut stack, q(cfa - 4)), ERROR_INVALID_PARAMETER, "only that CFA");
        }
    }
}

#[cfg(test)]
mod entry_tests {
    use super::*;

    #[test]
    fn exe_entry_stack_is_return_hmod_reserved_env_cmd() {
        let st = exe_entry_stack(0x2000_0000, 0x2000_0123);
        assert_eq!(st, [EXIT_TRAP_ADDR, EXE_MODULE_HANDLE, 0, 0x2000_0000, 0x2000_0123]);
        // Open Watcom's __OS2Main(hmod, reserved, env, cmd) after `jmp`:
        // env at [esp+12], cmd at [esp+16].
        assert_eq!(st[3], 0x2000_0000);
        assert_eq!(st[4], 0x2000_0123);
    }

    #[test]
    fn jmp_targets_are_relative_to_the_next_instruction() {
        assert_eq!(jmp_target(0x10000, &[0xE9, 0x10, 0, 0, 0]), Some(0x10015));
        assert_eq!(jmp_target(0x10000, &[0xE9, 0xFB, 0xFF, 0xFF, 0xFF]), Some(0x10000));
        assert_eq!(jmp_target(0x10000, &[0xEB, 0x10, 0, 0, 0]), None, "short jmp is not it");
        assert_eq!(jmp_target(0x10000, &[0xE9, 0x10]), None, "too short");
        assert_eq!(jmp_target(0xFFFF_FFF0, &[0xE9, 0x20, 0, 0, 0]), Some(0x15), "wraps, no overflow");
    }

    /// `__OS2Main` of the Open Watcom snapshot of March 2026 (`wdis` of
    /// clib3r.lib main2o32): arguments read one slot low.
    const SHIFTED: &[u8] = &[
        0x55, 0x89, 0xE5, 0x83, 0xEC, 0x08, 0xB8, 0x01, 0, 0, 0, 0xE8, 0, 0, 0, 0,
        0xA1, 0, 0, 0, 0, 0x83, 0xC0, 0x03, 0x24, 0xFC, 0x31, 0xD2, 0x2B, 0xE0, 0x89, 0xE6,
        0x8B, 0x1D, 0, 0, 0, 0, 0x89, 0xF0, 0xE8, 0, 0, 0, 0, 0xA1, 0, 0, 0, 0,
        0x89, 0x86, 0xFC, 0, 0, 0, 0x89, 0xF0, 0x8B, 0x4D, 0x0C, 0xE8, 0, 0, 0, 0,
        0x8B, 0x45, 0x10, 0x8B, 0x5D, 0x04, 0x50, 0x89, 0xF2, 0x8D, 0x45, 0xF8, 0xE8, 0, 0, 0, 0,
    ];
    /// The same after the fix (November 2026 snapshot): `[ebp+0x18]` …
    const FIXED: &[u8] = &[
        0x53, 0x51, 0x52, 0x56, 0x55, 0x89, 0xE5, 0x83, 0xEC, 0x08, 0xB8, 0x01, 0, 0, 0,
        0x8B, 0x4D, 0x20, 0xE8, 0, 0, 0, 0, 0x8B, 0x45, 0x24, 0x8B, 0x5D, 0x18, 0x50,
    ];

    #[test]
    fn the_broken_open_watcom_start_up_is_recognised() {
        assert!(is_shifted_ow_main(SHIFTED));
        assert!(!is_shifted_ow_main(FIXED));
        assert!(!is_shifted_ow_main(&SHIFTED[..20]), "argument loads not seen");
        assert!(!is_shifted_ow_main(&[]));
    }

    #[test]
    fn a_loader_checks_the_entry_jump() {
        let loader = super::super::Loader::new_mock();
        const ENTRY: u32 = 0x0001_0000;
        const MAIN: u32 = 0x0001_0100;
        let rel = (MAIN - (ENTRY + ENTRY_JMP_LEN as u32)).to_le_bytes();
        loader.guest_write_bytes(ENTRY, &[0xE9, rel[0], rel[1], rel[2], rel[3]]).unwrap();
        loader.guest_write_bytes(MAIN, SHIFTED).unwrap();
        assert!(loader.entry_misreads_stack(ENTRY));
        loader.guest_write_bytes(MAIN, FIXED).unwrap();
        assert!(!loader.entry_misreads_stack(ENTRY));
        assert!(!loader.entry_misreads_stack(MAIN), "no jmp at the entry point");
        assert!(!loader.entry_misreads_stack(u32::MAX - 2), "out of guest memory");
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    thread_local! {
        /// The host refuses this thread's next thread (`spawn_guest_thread`
        /// clears it when it refuses).
        pub(crate) static REFUSE_THREAD_SPAWN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    /// ADR-0188 addendum 5: a chain step's message parameters go whole to
    /// a WE program's procedure, the low halves to a 32-bit one; a step
    /// whose block is one of them keeps the block's address.
    #[test]
    fn a_steps_whole_message_parameters_reach_a_we_procedure() {
        const WIDE: u64 = 0x1_0000_0042;
        let args = [7, 0x100, WIDE as u32, 3];
        assert_eq!(super::step_args(&args, Some([WIDE, 3]), 0, true), vec![7, 0x100, WIDE, 3]);
        assert_eq!(super::step_args(&args, Some([WIDE, 3]), 0, false), vec![7, 0x100, 0x42, 3], "32-bit: low halves");
        assert_eq!(super::step_args(&args, None, 0, true), vec![7, 0x100, 0x42, 3]);
        assert_eq!(super::step_args(&args, Some([WIDE, 3]), 3, true), vec![7, 0x100, 0x42, 3], "the block's place kept");
    }

    /// A raised argument is given back through `raise`, argument 0 too
    /// (code review: it never was), but never the step's block.
    #[test]
    fn raised_arguments_are_raised_but_the_block() {
        let raise = |v: u32| 0x1_0000_0000 + u64::from(v);
        let mut args = vec![0x10, 0x20, 0x30];
        super::raise_step_args(&mut args, 0b011, None, raise);
        assert_eq!(args, vec![0x1_0000_0010, 0x1_0000_0020, 0x30], "argument 0 raised");
        let mut args = vec![0x10, 0x20, 0x30];
        super::raise_step_args(&mut args, 0b111, Some(1), raise);
        assert_eq!(args, vec![0x1_0000_0010, 0x20, 0x1_0000_0030], "the block left alone");
    }

    /// Code review 2026-12-12: the deepest frame Warpine builds below a
    /// WE program's stack pointer (an owner call's largest block, then the
    /// call) stays within the room the thunk checks, at every alignment.
    #[test]
    fn a_we_frame_stays_within_the_room_checked() {
        for misalign in 0..16u64 {
            let top = 0x0080_0000u64 + misalign;
            let data = super::guest_data_below_we(top, u64::from(super::super::pm_owner::MAX_OWNER_BLOCK_BYTES));
            let sp = super::we_call_sp(data, super::super::pm_hook::MAX_CHAIN_ARGS);
            assert!(top - sp <= u64::from(super::host_frame_bytes(true)), "{} bytes at {misalign}", top - sp);
            assert!(top - sp > u64::from(super::host_frame_bytes(false)), "deeper than the 32-bit bound");
        }
    }

    /// The host refusing a thread fails DosCreateThread
    /// with ERROR_MAX_THRDS_REACHED instead of a panic (security
    /// review 2026-12-08): the stack, TIB, page tables, the session's slot
    /// and the vCPU go back, and no thread is recorded.
    #[test]
    fn a_thread_the_host_refuses_fails_the_call_and_gives_everything_back() {
        use super::super::threads::FIRST_CREATED_TID;
        let loader = super::super::Loader::new_mock();
        let before = loader.shared.mem_mgr.lock_or_recover().next_free;
        let arena_before = loader.alloc_paging_block(0).unwrap();
        loader.free_paging_block(arena_before);
        REFUSE_THREAD_SPAWN.with(|r| r.set(true));
        let rc = loader.dos_create_thread(0, 0x7_0000, 0x1_0000, 0, 0, 0x2000);
        assert!(!REFUSE_THREAD_SPAWN.with(|r| r.replace(false)), "the call got as far as the host thread");
        assert_eq!(rc, ERROR_MAX_THRDS_REACHED);
        assert_eq!(loader.shared.mem_mgr.lock_or_recover().next_free, before, "stack and TIB freed");
        assert_eq!(loader.alloc_paging_block(0), Some(arena_before), "the paging block freed");
        let mut table = loader.shared.threads.table.lock_or_recover();
        assert!(!table.is_running(FIRST_CREATED_TID), "no thread recorded");
        assert_eq!(table.running_count(), 1);
        assert!(table.take_vcpu().is_ok(), "the vCPU is kept for the next thread");
    }

    use super::super::mutex_ext::MutexExt;
    use super::super::pm_types::OS2Message;
    use super::super::vm_backend::mock::MockVcpu;
    use super::super::vm_backend::VcpuBackend;

    /// Code review 2026-12-04: registers the debugger wrote while the vCPU
    /// was stopped are set on it before it resumes.
    #[test]
    fn registers_written_by_the_debugger_are_set_on_resume() {
        let loader = super::super::Loader::new_mock();
        let gdb = super::super::gdb_stub::GdbState::new();
        let mut vcpu = MockVcpu::new();
        let mut regs = vcpu.get_regs().unwrap();
        regs.rax = 0x1234;
        regs.rip = 0x10_0000;
        *gdb.pending_regs.lock().unwrap() = Some(regs);
        gdb.send_resume(super::super::gdb_stub::GdbResumeCmd::Continue);
        assert!(matches!(loader.gdb_wait_for_resume(&gdb, &mut vcpu), super::super::gdb_stub::GdbResumeCmd::Continue));
        let now = vcpu.get_regs().unwrap();
        assert_eq!((now.rax, now.rip), (0x1234, 0x10_0000));
        assert!(gdb.pending_regs.lock().unwrap().is_none(), "taken");
    }

    /// A thread runs paged on its own block (paging.rs), with CR0.WP and
    /// its TSS (ADR-0113).
    #[test]
    fn a_thread_runs_paged_on_its_own_block() {
        use super::super::paging::{CR0_PG, CR4_PAE, EFER_NXE};
        let loader = super::super::Loader::new_mock();
        let block = loader.alloc_paging_block(TIB_BASE).expect("a block");
        let mut vcpu = MockVcpu::new();
        loader.setup_vcpu_segments_32bit(&mut vcpu, TIB_BASE as u64, block);
        let s = vcpu.get_sregs().unwrap();
        assert_eq!(s.cr3, block as u64);
        assert_ne!(s.cr0 & CR0_PG, 0);
        assert_ne!(s.cr4 & CR4_PAE, 0, "PAE paging (ADR-0131)");
        assert_ne!(s.efer & EFER_NXE, 0, "execute-disable enabled");
        assert_ne!(s.cr0 & super::super::paging::CR0_WP, 0, "write protect: the thunks are read-only at ring 0 too");
        assert_eq!(s.cr0 & 1, 1, "protected mode");
        assert_eq!((s.tr.base, s.tr.limit, s.tr.selector), (u64::from(RING0_WINDOW), TSS_SIZE - 1, TSS_SEL),
                   "TR: the thread's TSS in its ring-0 window");
        assert_eq!((s.tr.type_, s.tr.present, s.tr.s), (11, 1, 0), "a present, busy 32-bit TSS");
    }

    /// The GDT's ring-0 descriptors and the TSS descriptor, and the IDT's
    /// gates: only the breakpoint gate is DPL 3, so API thunks work from
    /// ring 3 while a guest's other `INT n` faults (ADR-0113).
    #[test]
    fn the_gdt_has_ring0_descriptors_and_only_the_breakpoint_gate_is_dpl3() {
        let loader = super::super::Loader::new_mock();
        loader.setup_idt();
        let desc = |sel: u16| loader.system_read::<u64>(GDT_BASE + u32::from(sel)).unwrap();
        let access = |sel: u16| (desc(sel) >> 40) as u8;
        assert_eq!(access(KERNEL_CODE_SEL), 0x9B, "ring-0 code: present, DPL 0, execute/read");
        assert_eq!(access(KERNEL_DATA_SEL), 0x93, "ring-0 data: present, DPL 0, read/write");
        assert_eq!(access(TSS_SEL), 0x8B, "TSS: present, DPL 0, busy 32-bit");
        assert_eq!(loader.gdt_entry_base(TSS_SEL), RING0_WINDOW);
        assert_eq!(loader.gdt_entry_limit(TSS_SEL), TSS_SIZE - 1);
        assert_eq!(loader.gdt_entry_base(KERNEL_CODE_SEL), 0);
        for (sel, want) in [(0x08u16, 0xFBu8), (0x10, 0xF3), (0x18, 0xF3)] {
            assert_eq!(access(sel), want, "selector {sel:#x}: DPL 3, for ring 3");
        }
        for v in 0..32u32 {
            let attrs = loader.system_read::<u16>(IDT_BASE + v * 8 + 4).unwrap();
            let dpl = (attrs >> 13) & 3;
            assert_eq!(dpl, if v == 3 { 3 } else { 0 }, "gate {v}'s DPL");
            assert_eq!(attrs & 0x9F00, 0x8E00, "gate {v}: a present 32-bit interrupt gate");
        }
    }

    /// At ring 3 (ADR-0113) the descriptors programs use are DPL 3, the
    /// gates enter ring 0 through ring 0's code descriptor, and a paged
    /// thread starts with RPL-3 selectors.
    #[test]
    fn at_ring_3_program_descriptors_are_dpl3_and_gates_enter_ring_0() {
        let loader = super::super::Loader::new_mock();
        loader.setup_idt();
        let access = |sel: u32| (loader.system_read::<u64>(GDT_BASE + sel).unwrap() >> 40) as u8;
        for (sel, want) in [(0x08, 0xFB), (0x10, 0xF3), (0x18, 0xF3), (0x20, 0xF3), (0x28, 0xFB),
                            (TILED_CODE_START, 0xFB)] {
            assert_eq!(access(sel), want, "selector {sel:#x}: DPL 3");
        }
        assert_eq!(access(u32::from(KERNEL_CODE_SEL)), 0x9B, "ring 0's code stays DPL 0");
        assert_eq!(access(u32::from(LDT_SEL)), 0x82, "the LDT's descriptor: system, DPL 0");
        assert_eq!((loader.system_read::<u64>(LDT_BASE + 8).unwrap() >> 40) as u8, 0xF3, "LDT tiles: data, DPL 3");
        let ldtr = ldt_register();
        assert_eq!((ldtr.selector, ldtr.base, ldtr.limit), (LDT_SEL, u64::from(LDT_BASE), LDT_SIZE - 1));
        for v in 0..32u32 {
            let cs = loader.system_read::<u16>(IDT_BASE + v * 8 + 2).unwrap();
            assert_eq!(cs, KERNEL_CODE_SEL, "gate {v} enters ring 0");
        }
        let block = loader.alloc_paging_block(TIB_BASE).expect("a block");
        let mut vcpu = MockVcpu::new();
        loader.setup_vcpu_segments_32bit(&mut vcpu, TIB_BASE as u64, block);
        let s = vcpu.get_sregs().unwrap();
        assert_eq!((s.cs.selector, s.cs.dpl), (0x0B, 3));
        for seg in [&s.ds, &s.es, &s.gs, &s.ss] {
            assert_eq!((seg.selector, seg.dpl), (0x13, 3));
        }
        assert_eq!((s.fs.selector, s.fs.dpl), (0x1B, 3));
    }

    /// A chain call is skipped, as if it returned 0, when its frame has no
    /// room below the guest's stack or calls nest too deep (security audit
    /// 2026-11-25): the process goes on instead of the host panicking.
    #[test]
    fn a_chain_call_without_room_or_nested_too_deep_is_skipped() {
        use super::super::constants::DYNAMIC_ALLOC_BASE;
        use super::super::pm_hook::{CallChain, CallStep, ChainThen, MAX_FRAME_NESTING};
        let loader = super::super::Loader::new_mock();
        let chain = || Box::new(CallChain::new(0, vec![CallStep::hook(0x1_0000, vec![1, 2], false)], false, ChainThen::ReturnLast));
        let mut vcpu = MockVcpu::new();
        let mut stack = Vec::new();
        // Just above the paging arena (protected), and near address 0.
        for saved_rsp in [u64::from(DYNAMIC_ALLOC_BASE) + 8, 8] {
            continue_call_chain(&mut vcpu, &loader, &mut stack, chain(), 0x4242, saved_rsp);
            assert!(stack.is_empty(), "{saved_rsp:#x}: no frame pushed");
            let r = vcpu.get_regs().unwrap();
            assert_eq!((r.rip, r.rsp, r.rax), (0x4242, saved_rsp, 0), "{saved_rsp:#x}: back to the caller");
        }
        let ok_rsp = 0x8_0000u64;
        for _ in 0..MAX_FRAME_NESTING {
            stack.push(CallbackFrame { call_cfa: 0, saved_rip: 0, saved_rsp: 0, kind: FrameKind::CallChain {
                chain: Box::new(CallChain::new(0, Vec::new(), false, ChainThen::ReturnLast)), stops: false } });
        }
        continue_call_chain(&mut vcpu, &loader, &mut stack, chain(), 0x4242, ok_rsp);
        assert_eq!(stack.len(), MAX_FRAME_NESTING, "too deep: skipped");
        assert_eq!(vcpu.get_regs().unwrap().rip, 0x4242);
        stack.clear();
        continue_call_chain(&mut vcpu, &loader, &mut stack, chain(), 0x4242, ok_rsp);
        assert_eq!(stack.len(), 1, "with room: the call is made");
        assert_eq!(vcpu.get_regs().unwrap().rip, 0x1_0000);
    }

    /// A message a chain sends a frame asks the client, a part of that
    /// chain on its own thread, and the client's answer is the message's:
    /// thread 1's queue was asked, and another thread waited for ever.
    #[test]
    fn a_frame_in_a_chain_asks_its_client_on_the_chains_thread() {
        use super::super::constants::WM_UPDATEFRAME;
        use super::super::pm_hook::{CallChain, CallStep, ChainThen};
        const THERE: u32 = 5;
        let l = super::super::Loader::new_mock();
        let (frame, client, _, _) = super::super::pm_win::tests::window_with_entry(&l);
        {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let there = wm.create_mq(437);
            wm.tid_to_hmq.insert(THERE, there);
            for w in [frame, client] { wm.get_window_mut(w).unwrap().hmq = there; }
        }
        let asks = CallStep::Builtin { hwnd: frame, msg: WM_UPDATEFRAME, mp1: 0, mp2: 0 };
        let chain = Box::new(CallChain::new(THERE, vec![asks], false, ChainThen::ReturnLast));
        let (mut vcpu, mut stack) = (MockVcpu::new(), Vec::new());
        continue_call_chain(&mut vcpu, &l, &mut stack, chain, 0x4242, 0x8_0000);
        assert_eq!(vcpu.get_regs().unwrap().rip, 0x1234, "the client's procedure");
        let Some(CallbackFrame { kind: FrameKind::CallChain { mut chain, .. }, .. }) = stack.pop() else { panic!("its call") };
        assert_eq!(chain.tid, THERE);
        chain.returned(77, false);
        continue_call_chain(&mut vcpu, &l, &mut stack, chain, 0x4242, 0x8_0000);
        let r = vcpu.get_regs().unwrap();
        assert_eq!((stack.len(), r.rip, r.rax), (0, 0x4242, 77), "its answer is the chain's");
        assert!(super::super::interrupt::current_vcpu().is_none());
    }

    /// Round forty-six: what a SOM call's chain makes on the way (here
    /// the file name a program's somLocateClassFile returned from the
    /// reservation area) is the call's, goes on with the chain that
    /// follows, and is released when the program leaves that one.
    #[test]
    fn a_som_chains_stand_ins_go_on_with_it_and_end_with_it() {
        use super::super::constants::{NO_ERROR, PAG_COMMIT, PAG_READ, PAG_WRITE};
        use super::super::pm_hook::{CallChain, ChainThen};
        let l = super::super::Loader::new_mock();
        l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let mut va = 0u64;
        assert_eq!(l.ext_alloc_mem(0x1000, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { va = v; true }), NO_ERROR);
        let made = || l.shared.we_aliases.lock_or_recover().made();
        let mut chain = Box::new(CallChain::new(0, Vec::new(), false, ChainThen::SomFindInFile { mgr: 0, id: 0, major: 0, minor: 0 }));
        chain.returned_wide(va, va as u32, false);
        chain.stand_ins = Some(l.call_stand_ins());
        let (mut vcpu, mut stack) = (MockVcpu::new(), Vec::new());
        continue_call_chain(&mut vcpu, &l, &mut stack, chain, 0x4242, 0x8_0000);
        assert_eq!((stack.len(), made()), (1, 1), "somFindClsInFile is called with the name");
        l.let_go(stack.pop().unwrap());
        assert_eq!(made(), 0, "left by an exception");
    }

    /// Every host frame goes through one nesting check (security review
    /// 2026-12-08): at `MAX_FRAME_NESTING` frames a window procedure's
    /// call, an exception handler's and a `WM_DESTROY` are not made — the
    /// guest goes straight to the return trap with 0 in EAX, so the frame
    /// pops at once and the stack ends one past the limit.
    #[test]
    fn every_guest_call_stops_nesting_at_the_limit() {
        use super::super::pm_hook::MAX_FRAME_NESTING;
        let loader = super::super::Loader::new_mock();
        let ok_rsp = 0x8_0000u64;
        let full = || (0..MAX_FRAME_NESTING)
            .map(|_| CallbackFrame { call_cfa: 0, saved_rip: 0, saved_rsp: 0, kind: FrameKind::PmCallback })
            .collect::<Vec<_>>();

        // push_frame: below the limit the call is made, at it not.
        let mut stack = full();
        stack.pop();
        assert!(push_frame(&mut stack, CallbackFrame { call_cfa: 0, saved_rip: 0, saved_rsp: 0, kind: FrameKind::PmCallback }));
        assert!(!push_frame(&mut stack, CallbackFrame { call_cfa: 0, saved_rip: 0, saved_rsp: 0, kind: FrameKind::PmCallback }));
        assert_eq!(stack.len(), MAX_FRAME_NESTING + 1, "the frame is pushed either way");

        // An exception handler: taken as XCPT_CONTINUE_SEARCH (0).
        let dispatch = || ApiResult::ExceptionDispatch {
            handler_addr: 0x2_0000, exc_report: 0x7_0000, reg_rec: 0x7_0100, ctx_record: 0x7_0200,
            saved: Box::new(FaultContext { esp: ok_rsp as u32, eip: 0x4242, ..Default::default() }),
            next_handler: 0, guest_allocs: Vec::new(),
        };
        for (depth, expect_rip) in [(MAX_FRAME_NESTING - 1, 0x2_0000), (MAX_FRAME_NESTING, u64::from(XCPT_RET_TRAP))] {
            let mut stack = full();
            stack.truncate(depth);
            let mut vcpu = MockVcpu::new();
            let mut regs = vcpu.get_regs().unwrap();
            (regs.rsp, regs.rax) = (ok_rsp, 7);
            vcpu.set_regs(&regs).unwrap();
            assert!(setup_exception_dispatch(&mut vcpu, &loader, &mut stack, dispatch()));
            let r = vcpu.get_regs().unwrap();
            assert_eq!(r.rip, expect_rip, "{depth} deep");
            assert_eq!(stack.len(), depth + 1);
            if depth == MAX_FRAME_NESTING {
                assert_eq!(r.rax, 0, "the skipped handler returns 0");
            }
        }

        // A window procedure's WM_DESTROY.
        let mut stack = full();
        let mut vcpu = MockVcpu::new();
        let chain = Box::new(super::super::pm_destroy::DestroyChain::new(5, 1));
        continue_destroy(&mut vcpu, &loader, &mut stack, chain, Some((5, 0x3_0000)), 0x4242, ok_rsp);
        let r = vcpu.get_regs().unwrap();
        assert_eq!((r.rip, r.rax), (u64::from(CALLBACK_RET_TRAP), 0));
        assert_eq!(stack.len(), MAX_FRAME_NESTING + 1);
    }

    /// A TLB flush says whether it worked (security review 2026-12-08), so
    /// that a vCPU whose flush failed stays dirty and runs no guest code.
    #[test]
    fn a_failed_tlb_flush_is_reported() {
        let mut vcpu = MockVcpu::new();
        assert!(flush_tlb(&mut vcpu).is_ok(), "not paged: nothing to flush");
        let mut s = vcpu.get_sregs().unwrap();
        s.cr0 |= super::super::paging::CR0_PG;
        s.cr3 = 0x1000;
        vcpu.set_sregs(&s).unwrap();
        assert!(flush_tlb(&mut vcpu).is_ok());
        assert_eq!(vcpu.get_sregs().unwrap().cr3, 0x1000 ^ super::super::paging::CR3_PWT, "CR3 changed: KVM reloads");
        // A state KVM refuses (the mock refuses this one too).
        vcpu.sregs.ss = GuestSegment { limit: 0xFFFF_FFFF, g: 0, present: 1, s: 1, type_: 3, ..Default::default() };
        assert!(flush_tlb(&mut vcpu).is_err(), "the failure comes back");
    }

    /// A vCPU starts dirty: its paging is loaded anew before guest code
    /// runs, as its page table can have changed since it was set up.
    #[test]
    fn a_vcpu_reloads_its_paging_before_it_first_runs() {
        let loader = super::super::Loader::new_mock();
        let mut vcpu = vcpu_at(EXIT_TRAP_ADDR, 0);
        vcpu.sregs.cr0 |= super::super::paging::CR0_PG;
        vcpu.sregs.cr3 = 0x1000;
        loader.vcpu_loop(&mut *vcpu, MAIN_VCPU_ID, STACK_TOP, true);
        assert_eq!(vcpu.sregs.cr3, 0x1000 ^ super::super::paging::CR3_PWT);
    }

    /// Every message the modal loop dispatches is called at the same stack
    /// position: a procedure returning (which leaves rsp 16 bytes below its
    /// frame) does not make the next call sink lower.
    #[test]
    fn modal_loop_calls_do_not_sink_the_stack() {
        let loader = super::super::Loader::new_mock();
        let (hmq, dlg) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(0, hmq);
            wm.register_class("Dlg".into(), 0x1234, 0);
            let dlg = wm.create_window("Dlg".into(), 0, hmq);
            let mq = wm.get_mq(hmq).unwrap();
            for msg in [0x1000, 0x1001, 0x1002] {
                mq.lock_or_recover().messages.push_back(
                    OS2Message { hwnd: dlg, msg, mp1: 0, mp2: 0, time: 0, x: 0, y: 0, wide: None });
            }
            (hmq, dlg)
        };
        let mut vcpu = MockVcpu::new();
        let saved_rsp: u64 = 0x8_0000;
        vcpu.regs.rsp = saved_rsp - 4; // at the API's return address
        let mut stack = Vec::new();
        let mut sps = Vec::new();
        for _ in 0..3 {
            assert!(setup_dlg_dispatch(&mut vcpu, &loader, &mut stack, 0x1234, dlg, hmq, 0x4000, saved_rsp));
            let sp = vcpu.get_regs().unwrap().rsp;
            sps.push(sp);
            // The procedure returns: `ret` pops the return address.
            vcpu.regs.rsp = sp + 4;
            stack.pop();
        }
        assert_eq!(sps, vec![saved_rsp - 4 - DLG_CALL_FRAME_BYTES; 3]);
    }

    /// A modal loop at the nesting limit (review of c390ac8f, V1): the
    /// dialog procedure cannot be called, so the dialog ends at once with
    /// DID_ERROR, back at the WinDlgBox caller, instead of the loop
    /// dispatching for ever to a procedure it skips.
    #[test]
    fn a_modal_loop_too_deep_ends_with_did_error() {
        use super::super::pm_hook::MAX_FRAME_NESTING;
        let loader = super::super::Loader::new_mock();
        let (hmq, dlg) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(0, hmq);
            wm.register_class("Dlg".into(), 0x1234, 0);
            let dlg = wm.create_window("Dlg".into(), 0, hmq);
            wm.get_mq(hmq).unwrap().lock_or_recover().messages.push_back(
                OS2Message { hwnd: dlg, msg: 0x1000, mp1: 0, mp2: 0, time: 0, x: 0, y: 0, wide: None });
            (hmq, dlg)
        };
        let mut vcpu = MockVcpu::new();
        let saved_rsp: u64 = 0x8_0000;
        vcpu.regs.rsp = saved_rsp - 4;
        let mut stack: Vec<CallbackFrame> = (0..MAX_FRAME_NESTING)
            .map(|_| CallbackFrame { call_cfa: 0, saved_rip: 0, saved_rsp: 0, kind: FrameKind::PmCallback })
            .collect();
        assert!(setup_dlg_dispatch(&mut vcpu, &loader, &mut stack, 0x1234, dlg, hmq, 0x4000, saved_rsp),
            "the loop ended: the caller goes on");
        let r = vcpu.get_regs().unwrap();
        assert_eq!((r.rip, r.rsp, r.rax), (0x4000, saved_rsp, u64::from(DID_ERROR)), "back to the caller with DID_ERROR");
        assert_eq!(stack.len(), MAX_FRAME_NESTING, "no loop frame left behind");
        // With room, the same dialog's message goes to its procedure.
        let dlg2 = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let dlg2 = wm.create_window("Dlg".into(), 0, hmq);
            wm.get_mq(hmq).unwrap().lock_or_recover().messages.push_back(
                OS2Message { hwnd: dlg2, msg: 0x1000, mp1: 0, mp2: 0, time: 0, x: 0, y: 0, wide: None });
            dlg2
        };
        stack.clear();
        vcpu.regs.rsp = saved_rsp - 4;
        assert!(setup_dlg_dispatch(&mut vcpu, &loader, &mut stack, 0x1234, dlg2, hmq, 0x4000, saved_rsp));
        assert_eq!(vcpu.get_regs().unwrap().rip, 0x1234, "the procedure is called");
        assert_eq!(stack.len(), 1);
    }

    /// A signal for thread 1 waiting in a modal loop leaves the loop for
    /// the vCPU loop (ADR-0093): the guest at the callback trap under a
    /// loop frame, where the signal is dispatched to its handlers; a held
    /// signal, or one for a dialog of another thread, does not.
    #[test]
    fn a_signal_leaves_the_modal_loop_for_its_handlers() {
        use super::super::constants::{SIG_SETFOCUS, XCPT_SIGNAL_INTR};
        use super::super::signals::SignalAction;
        let loader = super::super::Loader::new_mock();
        let (hmq, dlg) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(MAIN_VCPU_ID, hmq);
            wm.register_class("Dlg".into(), 0x1234, 0);
            (hmq, wm.create_window("Dlg".into(), 0, hmq))
        };
        let mut vcpu = MockVcpu::new();
        vcpu.sregs.cs.db = 1;
        vcpu.sregs.ss.db = 1;
        let saved_rsp: u64 = 0x8_0000;
        vcpu.regs.rsp = saved_rsp - 4;
        loader.dos_set_signal_exception_focus(SIG_SETFOCUS, 0);
        loader.post_signal(XCPT_SIGNAL_INTR);
        let mut stack = Vec::new();
        assert!(setup_dlg_dispatch(&mut vcpu, &loader, &mut stack, 0x1234, dlg, hmq, 0x4000, saved_rsp));
        let regs = vcpu.get_regs().unwrap();
        assert_eq!((regs.rip, regs.rsp), (CALLBACK_RET_TRAP as u64, saved_rsp - 4 - DLG_CALL_FRAME_BYTES));
        assert!(matches!(stack.last(), Some(CallbackFrame { kind: FrameKind::DlgRunLoop { .. }, saved_rip: 0x4000, .. })));
        // The vCPU loop then gives the signal to the handlers (none here:
        // the default action, the end of the process).
        assert!(matches!(loader.signal_action(&vcpu, MAIN_VCPU_ID), SignalAction::EndProcess));
        // Now held: the loop stays (it waits for a message, then for the
        // dialog to end; here it is dismissed).
        loader.post_signal(XCPT_SIGNAL_INTR);
        assert!(!loader.signal_waits_for(MAIN_VCPU_ID), "held until acknowledged");
        assert!(!loader.signal_waits_for(2), "not thread 1");
    }

    /// An owner-draw chain calls the owner's procedure with the structure
    /// on the guest stack below the caller's, one call after the other, and
    /// then returns the API's result to the caller.
    #[test]
    fn owner_draw_calls_run_below_the_callers_stack_then_return_the_result() {
        use super::super::pm_owner::{OwnerCall, OwnerCallKind, OwnerChain, OwnerThen, OWNER_BLOCK_BYTES};
        let loader = super::super::Loader::new_mock();
        let (hmq, client, buttons) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(0, hmq);
            wm.register_class("App".into(), 0x5000, 0);
            let client = wm.create_window("App".into(), 0, hmq);
            let mut buttons = Vec::new();
            for id in [1, 2] {
                let b = wm.create_window("WC_BUTTON".into(), client, hmq);
                let w = wm.get_window_mut(b).unwrap();
                (w.id, w.owner, w.style, w.cx, w.cy) = (id, client, BS_USERBUTTON, 40, 20);
                wm.queue_owner_call(OwnerCall { control: b, kind: OwnerCallKind::UserButton });
                buttons.push(b);
            }
            assert!(wm.begin_owner_chain(hmq));
            (hmq, client, buttons)
        };
        let mut vcpu = MockVcpu::new();
        let saved_rsp: u64 = 0x8_0000;
        let mut stack = Vec::new();
        let chain = Box::new(OwnerChain { hmq, then: OwnerThen::Return(77), items_only: false });
        continue_owner_draw(&mut vcpu, &loader, &mut stack, chain, 0x4000, saved_rsp);
        for &button in &buttons {
            let regs = vcpu.get_regs().unwrap();
            assert_eq!(regs.rip, 0x5000, "the owner's window procedure");
            let sp = regs.rsp as u32;
            let block = saved_rsp as u32 - 4 - OWNER_BLOCK_BYTES;
            assert_eq!(sp, block - 20);
            let arg = |o: u32| loader.guest_read::<u32>(sp + o).unwrap();
            assert_eq!((arg(0), arg(4), arg(8)), (CALLBACK_RET_TRAP, client, WM_CONTROL));
            assert_eq!(arg(12) >> 16, BN_PAINT);
            assert_eq!(arg(16), block, "mp2 = the USERBUTTON");
            assert_eq!(loader.guest_read::<u32>(block).unwrap(), button);
            // The procedure returns.
            let Some(CallbackFrame { kind: FrameKind::OwnerDraw { chain, call, hps, .. }, saved_rip, saved_rsp, .. }) = stack.pop()
            else { panic!("an owner-draw frame") };
            loader.owner_call_finish(&call, hps, 0, &[]);
            continue_owner_draw(&mut vcpu, &loader, &mut stack, chain, saved_rip, saved_rsp);
        }
        let regs = vcpu.get_regs().unwrap();
        assert_eq!((regs.rip, regs.rsp, regs.rax), (0x4000, saved_rsp, 77));
        assert!(stack.is_empty());
        assert!(!loader.shared.window_mgr.lock_or_recover().owner_drawing.contains(&hmq), "the chain ended");
    }

    /// A WE caller of a chain ending `ReturnLast` (a send to another
    /// thread's window) gets the window procedure's whole 64-bit MRESULT
    /// (code review 2026-12-14: it was cut to its low half); a 32-bit
    /// caller gets the low half.
    #[test]
    fn a_we_callers_chain_returns_the_procedures_whole_result() {
        use super::super::pm_hook::{CallChain, CallStep, ChainThen};
        for (we, want) in [(true, 0xFFFF_FFFF_FFFF_FFFFu64), (false, 0xFFFF_FFFF)] {
            let loader = super::super::Loader::new_mock();
            loader.shared.we_program.store(we, std::sync::atomic::Ordering::Relaxed);
            let mut vcpu = MockVcpu::new();
            let mut stack = Vec::new();
            let mut chain = Box::new(CallChain::new(0, vec![CallStep::hook(0x7000, vec![1, 2, 3, 4], false)], false, ChainThen::ReturnLast));
            chain.steps.clear();
            chain.returned_wide(u64::MAX, u32::MAX, false);
            continue_call_chain(&mut vcpu, &loader, &mut stack, chain, 0x4000, 0x8_0000);
            let regs = vcpu.get_regs().unwrap();
            assert_eq!((regs.rip, regs.rax), (0x4000, want), "WE: {we}");
        }
    }

    /// Round nine W1: a chain ending with the WE caller's own pointer gives
    /// it back raised, and a WE procedure's result past 32 bits is taken
    /// lowered when it points into the high-memory window.
    #[test]
    fn a_we_chain_gives_its_pointers_back_raised() {
        use super::super::constants::{WE_HIGH_BASE, WE_POOL_BASE};
        use super::super::pm_hook::{CallChain, ChainThen};
        use std::sync::atomic::Ordering;
        let loader = super::super::Loader::new_mock();
        loader.shared.we_program.store(true, Ordering::Relaxed);
        loader.shared.we_pool.store(true, Ordering::Release);
        let mut vcpu = MockVcpu::new();
        let mut stack = Vec::new();
        let chain = Box::new(CallChain::new(0, Vec::new(), false, ChainThen::ReturnRaised(WE_POOL_BASE + 0x40)));
        continue_call_chain(&mut vcpu, &loader, &mut stack, chain, 0x4000, 0x8_0000);
        assert_eq!(vcpu.get_regs().unwrap().rax, WE_HIGH_BASE + 0x40, "raised");
        let chain = Box::new(CallChain::new(0, Vec::new(), false, ChainThen::ReturnRaised(7)));
        continue_call_chain(&mut vcpu, &loader, &mut stack, chain, 0x4000, 0x8_0000);
        assert_eq!(vcpu.get_regs().unwrap().rax, 7, "not a pool address: as it is");
        // Round nine W2: a remote send's whole result, at both widths.
        let chain = Box::new(CallChain::new(0, Vec::new(), false, ChainThen::ReturnWide(0x9_8765_4321)));
        continue_call_chain(&mut vcpu, &loader, &mut stack, chain, 0x4000, 0x8_0000);
        assert_eq!(vcpu.get_regs().unwrap().rax, 0x9_8765_4321, "whole to a WE caller");
        loader.shared.we_program.store(false, Ordering::Relaxed);
        let chain = Box::new(CallChain::new(0, Vec::new(), false, ChainThen::ReturnWide(0x9_8765_4321)));
        continue_call_chain(&mut vcpu, &loader, &mut stack, chain, 0x4000, 0x8_0000);
        assert_eq!(vcpu.get_regs().unwrap().rax, 0x8765_4321, "its low half to a 32-bit one");
        loader.shared.we_program.store(true, Ordering::Relaxed);
        assert_eq!(loader.we_narrow(WE_HIGH_BASE + 0x40), WE_POOL_BASE + 0x40, "lowered");
        assert_eq!(loader.we_narrow(7), 7);
        assert_eq!(loader.we_narrow(u64::MAX), u32::MAX, "-1 keeps its low half");
    }

    /// A WE filter given its QMSG as the step's block (the tracking
    /// loop's, round nine follow-ups): the message's whole parameters,
    /// kept with the chain, in the 64-bit layout written in the block's
    /// place.
    #[test]
    fn a_we_filter_gets_a_blocks_qmsg_with_its_whole_parameters() {
        use super::super::pm_hook::{CallChain, CallStep, ChainThen, QMSG_WHOLE_IN_BLOCK};
        use std::sync::atomic::Ordering;
        let loader = super::super::Loader::new_mock();
        loader.shared.we_program.store(true, Ordering::Relaxed);
        let mut vcpu = MockVcpu::new();
        let mut stack = Vec::new();
        let qmsg = vec![9, 0x1001, 0x2345_6789, 0x42, 500, 10, 20, 0];
        let step = CallStep::Guest { proc_addr: 0x7000, args: vec![1, 0, 8], block: qmsg, block_arg: 1,
                                     stop_on_true: true, window: 0, wide: None, raised: 0, qmsg: Some(1), whole: Vec::new(), second: 0 };
        let mut chain = Box::new(CallChain::new(0, vec![step], true, ChainThen::ReturnStopped));
        chain.qmsg_whole = Some((QMSG_WHOLE_IN_BLOCK, [0x1_2345_6789, 0x7_0000_0042]));
        continue_call_chain(&mut vcpu, &loader, &mut stack, chain, 0x4000, 0x8_0000);
        let regs = vcpu.get_regs().unwrap();
        assert_eq!((regs.rip, regs.rdi, regs.rdx), (0x7000, 1, 8));
        let at64 = regs.rsi as u32;
        let w: Vec<u32> = (0..10).map(|i| loader.guest_read::<u32>(at64 + 4 * i).unwrap()).collect();
        assert_eq!(w, [9, 0x1001, 0x2345_6789, 1, 0x42, 7, 500, 10, 20, 0], "both parameters whole");
        let Some(CallbackFrame { kind: FrameKind::CallChain { chain, .. }, .. }) = stack.pop() else { panic!() };
        assert_eq!(chain.qmsg_back, None, "the block is the QMSG: nothing to narrow into");
        // Without whole parameters (a 32-bit program's message): the low halves.
        let step = CallStep::Guest { proc_addr: 0x7000, args: vec![1, 0, 8], block: vec![9, 0x1001, 5, 6, 0, 0, 0, 0],
                                     block_arg: 1, stop_on_true: true, window: 0, wide: None, raised: 0, qmsg: Some(1), whole: Vec::new(), second: 0 };
        let chain = Box::new(CallChain::new(0, vec![step], true, ChainThen::ReturnStopped));
        continue_call_chain(&mut vcpu, &loader, &mut stack, chain, 0x4000, 0x8_0000);
        let at64 = vcpu.get_regs().unwrap().rsi as u32;
        let w: Vec<u32> = (2..6).map(|i| loader.guest_read::<u32>(at64 + 4 * i).unwrap()).collect();
        assert_eq!(w, [5, 0, 6, 0]);
    }

    /// Round nine W3: a WE hook given a 32-bit QMSG gets a 64-bit copy below
    /// the stack in its place, and what it changes there comes back into
    /// the 32-bit one when it returns.
    #[test]
    fn a_we_hook_gets_its_qmsg_at_64_bits_and_its_changes_come_back() {
        use super::super::pm_hook::{CallChain, CallStep, ChainThen};
        use std::sync::atomic::Ordering;
        let loader = super::super::Loader::new_mock();
        loader.shared.we_program.store(true, Ordering::Relaxed);
        let mut vcpu = MockVcpu::new();
        let mut stack = Vec::new();
        let at32 = 0x3000u32;
        for (i, w) in [9u32, 0x1001, 0x2345_6789, 0x42, 500, 10, 20, 0].into_iter().enumerate() {
            loader.guest_write::<u32>(at32 + 4 * i as u32, w).unwrap();
        }
        let steps = vec![CallStep::hook_qmsg(0x7000, vec![1, at32, 3], 1, true)];
        let mut chain = Box::new(CallChain::new(0, steps, true, ChainThen::ReturnStopped));
        // The chain's own QMSG's whole parameters (a modal loop's; round
        // nine W3 review): the hook gets them, and its changes are kept.
        chain.qmsg_whole = Some((at32, [0x1_2345_6789, 0x42]));
        continue_call_chain(&mut vcpu, &loader, &mut stack, chain, 0x4000, 0x8_0000);
        let regs = vcpu.get_regs().unwrap();
        assert_eq!((regs.rip, regs.rdi, regs.rdx), (0x7000, 1, 3));
        let at64 = regs.rsi as u32;
        assert_ne!(at64, at32, "a copy of its own");
        let rd = |a: u32| loader.guest_read::<u32>(a).unwrap();
        let w: Vec<u32> = (0..10).map(|i| rd(at64 + 4 * i)).collect();
        assert_eq!(w, [9, 0x1001, 0x2345_6789, 1, 0x42, 0, 500, 10, 20, 0], "the 40-byte QMSG, mp1 whole");
        // The hook changes the message and mp1, as an input hook may.
        loader.guest_write::<u32>(at64 + 4, 0x1002).unwrap();
        loader.guest_write::<u64>(at64 + 8, 0x5_0000_0007).unwrap();
        let Some(CallbackFrame { kind: FrameKind::CallChain { mut chain, stops }, saved_rip, saved_rsp, call_cfa }) = stack.pop()
        else { panic!("a call-chain frame") };
        // The hook's CFA, past its 8-byte return address (ADR-0207
        // addendum 2026-12-18).
        assert_eq!(call_cfa, regs.rsp + 8, "the frame keeps its procedure's CFA");
        // As the return trap does.
        let (a64, a32) = chain.qmsg_back.take().expect("narrowed back on return");
        assert_eq!((a64, a32), (at64, at32));
        loader.narrow_hook_qmsg(&mut chain, a64, a32);
        assert_eq!(chain.qmsg_whole, Some((at32, [0x5_0000_0007, 0x42])), "the hook's whole mp1 kept");
        chain.returned(0, stops);
        continue_call_chain(&mut vcpu, &loader, &mut stack, chain, saved_rip, saved_rsp);
        let w: Vec<u32> = (0..8).map(|i| rd(at32 + 4 * i)).collect();
        assert_eq!(w, [9, 0x1002, 7, 0x42, 500, 10, 20, 0], "the 32-bit QMSG changed, mp1's low half");
        // A 32-bit program's hook gets the QMSG where it is.
        loader.shared.we_program.store(false, Ordering::Relaxed);
        let steps = vec![CallStep::hook_qmsg(0x7000, vec![1, at32, 3], 1, true)];
        let chain = Box::new(CallChain::new(0, steps, true, ChainThen::ReturnStopped));
        continue_call_chain(&mut vcpu, &loader, &mut stack, chain, 0x4000, 0x8_0000);
        let Some(CallbackFrame { kind: FrameKind::CallChain { chain, .. }, .. }) = stack.pop() else { panic!() };
        assert_eq!(chain.qmsg_back, None);
        let sp = vcpu.get_regs().unwrap().rsp as u32;
        assert_eq!(rd(sp + 8), at32, "argument 1 as it was");
    }

    /// A call chain makes its calls just below the caller's stack, the
    /// structure a call passes above its arguments; a TRUE result of a
    /// stopping call skips the rest, and a call to be made again is, from the API thunk with the caller's return address on
    /// top of the stack.
    #[test]
    fn call_chain_calls_hooks_below_the_callers_stack_then_reruns_or_returns() {
        use super::super::pm_hook::{CallChain, CallStep, ChainThen, CHAIN_BLOCK_BYTES, ORD_WIN_SEND_MSG};
        let loader = super::super::Loader::new_mock();
        let saved_rsp: u64 = 0x8_0000;
        let mut vcpu = MockVcpu::new();
        let mut stack = Vec::new();
        let steps = vec![
            CallStep::hook_with_block(0x7000, vec![1, 0, 3], vec![10, 11, 12], 1, false),
            CallStep::hook(0x7100, vec![4], true),
            CallStep::hook(0x7200, vec![5], true),
        ];
        let chain = Box::new(CallChain::new(0, steps, true, ChainThen::Again { ordinal: ORD_WIN_SEND_MSG }));
        continue_call_chain(&mut vcpu, &loader, &mut stack, chain, 0x4000, saved_rsp);
        let block = saved_rsp as u32 - 4 - CHAIN_BLOCK_BYTES;
        let regs = vcpu.get_regs().unwrap();
        assert_eq!((regs.rip, regs.rsp as u32), (0x7000, block - 16));
        let rd = |a: u32| loader.guest_read::<u32>(a).unwrap();
        assert_eq!([rd(block - 16), rd(block - 12), rd(block - 8), rd(block - 4)],
                   [CALLBACK_RET_TRAP, 1, block, 3], "the block's address replaces argument 1");
        assert_eq!([rd(block), rd(block + 4), rd(block + 8)], [10, 11, 12]);
        // Each call returns; the second one returns TRUE.
        for result in [0, 1] {
            let Some(CallbackFrame { kind: FrameKind::CallChain { mut chain, stops }, saved_rip, saved_rsp, .. }) = stack.pop()
            else { panic!("a call-chain frame") };
            chain.returned(result, stops);
            continue_call_chain(&mut vcpu, &loader, &mut stack, chain, saved_rip, saved_rsp);
        }
        assert!(stack.is_empty(), "the third hook is not called");
        let regs = vcpu.get_regs().unwrap();
        assert_eq!((regs.rip, regs.rsp), (MAGIC_API_BASE + (PMWIN_BASE + ORD_WIN_SEND_MSG) as u64, saved_rsp - 4));
        assert!(!loader.shared.window_mgr.lock_or_recover().hooks.in_hook(0));
        // A chain that returns a value.
        let chain = Box::new(CallChain::new(0, vec![], false, ChainThen::Return(1)));
        continue_call_chain(&mut vcpu, &loader, &mut stack, chain, 0x4000, saved_rsp);
        let regs = vcpu.get_regs().unwrap();
        assert_eq!((regs.rip, regs.rsp, regs.rax), (0x4000, saved_rsp, 1));
    }

    /// ADR-0249: a thread waiting for an answer, or in a modal loop, that is
    /// sent thousands of messages for its built-in windows runs them in a
    /// loop: each one took more of the host's stack.
    #[test]
    fn a_flood_of_sent_messages_uses_no_more_stack() {
        use super::super::pm_hook::CallStep;
        const FLOOD: usize = 20_000;
        const SENDER: u32 = 5;
        let loader = super::super::Loader::new_mock();
        let (hmq, list, far, dlg) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(0, hmq);
            let other = wm.create_mq(437);
            wm.tid_to_hmq.insert(SENDER, other);
            let list = wm.create_window("WC_LISTBOX".into(), HWND_DESKTOP, hmq);
            (hmq, list, wm.create_window("WC_LISTBOX".into(), HWND_DESKTOP, other), wm.create_window("WC_FRAME".into(), HWND_DESKTOP, hmq))
        };
        let flood = || for _ in 0..FLOOD {
            let step = CallStep::Message { hwnd: list, msg: LM_QUERYITEMCOUNT, mp1: 0, mp2: 0 };
            assert!(matches!(loader.step_elsewhere(SENDER, step), Ok(CallStep::Await { .. })));
        };
        let left = || loader.shared.window_mgr.lock_or_recover().get_mq(hmq).unwrap().lock_or_recover().sent.len();
        // While this thread waits for the other's answer.
        flood();
        let ApiResult::CallChain(chain) = loader.win_send_msg(0, far, LM_QUERYITEMCOUNT, 0, 0) else { panic!("a send to the other thread") };
        let (mut vcpu, mut stack) = (MockVcpu::new(), Vec::new());
        std::thread::scope(|s| {
            s.spawn(|| {
                while left() > 0 { std::thread::sleep(std::time::Duration::from_millis(1)); }
                let ApiResult::CallChain(run) = loader.win_wait_msg(SENDER, 0, 0) else { panic!("its message") };
                loader.finish_chain(&run);
            });
            continue_call_chain(&mut vcpu, &loader, &mut stack, chain, 0x4000, 0x8_0000);
        });
        assert_eq!((left(), stack.len(), vcpu.get_regs().unwrap().rip), (0, 0, 0x4000));
        // In a dialog's modal loop, which ends as the last one ran.
        flood();
        std::thread::scope(|s| {
            s.spawn(|| {
                while left() > 0 { std::thread::sleep(std::time::Duration::from_millis(1)); }
                loader.dismiss_dialog(dlg, 7);
            });
            assert!(!setup_dlg_dispatch(&mut vcpu, &loader, &mut stack, 0, dlg, hmq, 0x4000, 0x8_0000));
        });
        assert_eq!((stack.len(), vcpu.get_regs().unwrap().rax), (0, 7));
    }

    /// The modal loop calls the message-filter hooks with each message in
    /// a QMSG below the caller's stack (MSGF_DIALOGBOX, MSGF_MESSAGEBOX for
    /// a message box); TRUE swallows it, FALSE dispatches what the hook left
    /// in the QMSG.
    #[test]
    fn modal_loop_calls_message_filter_hooks() {
        use super::super::pm_hook::{CHAIN_BLOCK_BYTES, HK_MSGFILTER, HMQ_CURRENT, MSGF_DIALOGBOX, MSGF_MESSAGEBOX};
        let loader = super::super::Loader::new_mock();
        let (hmq, dlg) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(0, hmq);
            wm.register_class("Dlg".into(), 0x1234, 0);
            let dlg = wm.create_window("Dlg".into(), 0, hmq);
            let mq = wm.get_mq(hmq).unwrap();
            for msg in [0x1000, 0x1001] {
                mq.lock_or_recover().messages.push_back(
                    OS2Message { hwnd: dlg, msg, mp1: 7, mp2: 8, time: 0, x: 0, y: 0, wide: None });
            }
            (hmq, dlg)
        };
        assert!(matches!(loader.win_set_hook(0, HMQ_CURRENT, HK_MSGFILTER, 0x7000), ApiResult::Normal(1)));
        let mut vcpu = MockVcpu::new();
        let saved_rsp: u64 = 0x8_0000;
        let qmsg = saved_rsp as u32 - 4 - CHAIN_BLOCK_BYTES;
        let rd = |a: u32| loader.guest_read::<u32>(a).unwrap();
        let mut stack = Vec::new();
        let filter_return = |vcpu: &mut MockVcpu, stack: &mut Vec<CallbackFrame>, result: u32| {
            let Some(CallbackFrame { kind: FrameKind::CallChain { mut chain, stops }, saved_rip, saved_rsp, .. }) = stack.pop()
            else { panic!("a call-chain frame") };
            chain.returned(result, stops);
            continue_call_chain(vcpu, &loader, stack, chain, saved_rip, saved_rsp);
        };
        // The first message: the hook sees it and swallows it.
        assert!(setup_dlg_dispatch(&mut vcpu, &loader, &mut stack, 0x1234, dlg, hmq, 0x4000, saved_rsp));
        let sp = vcpu.get_regs().unwrap().rsp as u32;
        assert_eq!(vcpu.get_regs().unwrap().rip, 0x7000);
        assert_eq!([rd(sp + 4), rd(sp + 8), rd(sp + 12)], [MOCK_HAB, qmsg, MSGF_DIALOGBOX]);
        assert_eq!([rd(qmsg), rd(qmsg + 4), rd(qmsg + 8)], [dlg, 0x1000, 7]);
        filter_return(&mut vcpu, &mut stack, 1);
        // The loop goes on with the second message, which the hook changes
        // and lets through: the dialog procedure gets the changed message.
        assert_eq!(vcpu.get_regs().unwrap().rip, 0x7000);
        assert_eq!(rd(qmsg + 4), 0x1001);
        loader.guest_write::<u32>(qmsg.wrapping_add(8), 99).unwrap();
        filter_return(&mut vcpu, &mut stack, 0);
        let regs = vcpu.get_regs().unwrap();
        assert_eq!(regs.rip, 0x1234, "the dialog procedure");
        let sp = regs.rsp as u32;
        assert_eq!([rd(sp + 4), rd(sp + 8), rd(sp + 12)], [dlg, 0x1001, 99]);
        assert!(matches!(stack.pop(), Some(CallbackFrame { kind: FrameKind::DlgRunLoop { .. }, .. })));
        assert!(!loader.shared.window_mgr.lock_or_recover().hooks.in_hook(0));
        // A message box passes MSGF_MESSAGEBOX.
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            wm.get_window_mut(dlg).unwrap().message_box = true;
            wm.get_mq(hmq).unwrap().lock_or_recover().messages.push_back(
                OS2Message { hwnd: dlg, msg: 0x1002, mp1: 0, mp2: 0, time: 0, x: 0, y: 0, wide: None });
        }
        assert!(setup_dlg_dispatch(&mut vcpu, &loader, &mut stack, 0x1234, dlg, hmq, 0x4000, saved_rsp));
        let sp = vcpu.get_regs().unwrap().rsp as u32;
        assert_eq!(rd(sp + 12), MSGF_MESSAGEBOX);
    }

    /// A key a dialog without a procedure of the program (a message box)
    /// does not use goes to its owner's procedure, then the loop goes on.
    #[test]
    fn an_unused_key_reaches_the_owner_of_a_message_box() {
        let loader = super::super::Loader::new_mock();
        let (hmq, dlg, owner) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(0, hmq);
            wm.register_class("App".into(), 0x1234, 0);
            let owner = wm.create_window("App".into(), 0, hmq);
            let dlg = wm.create_window(super::super::pm_types::WindowManager::DIALOG_CLASS.into(), 0, hmq);
            wm.get_window_mut(dlg).unwrap().owner = owner;
            // (The second keeps a loop that loses the key from waiting.)
            for (hwnd, msg) in [(dlg, WM_CHAR), (owner, WM_USER)] {
                wm.get_mq(hmq).unwrap().lock_or_recover().messages.push_back(
                    OS2Message { hwnd, msg, mp1: 0x0002, mp2: 0x3B00, time: 0, x: 0, y: 0, wide: None });
            }
            (hmq, dlg, owner)
        };
        let mut vcpu = MockVcpu::new();
        let mut stack = Vec::new();
        assert!(setup_dlg_dispatch(&mut vcpu, &loader, &mut stack, 0, dlg, hmq, 0x4000, 0x8_0000));
        let regs = vcpu.get_regs().unwrap();
        assert_eq!(regs.rip, 0x1234, "the owner's procedure");
        let rd = |a: u32| loader.guest_read::<u32>(a).unwrap();
        let sp = regs.rsp as u32;
        assert_eq!([rd(sp + 4), rd(sp + 8), rd(sp + 12), rd(sp + 16)], [owner, WM_CHAR, 0x0002, 0x3B00]);
        let Some(CallbackFrame { kind: FrameKind::CallChain { chain, .. }, .. }) = stack.pop() else { panic!("a call-chain frame") };
        assert!(chain.modal.is_some(), "on with the loop");
    }

    /// Round nine P1: the modal loop reads its queue as WinGetMsg does. A
    /// message of no interest (WinSetMsgInterest) is dropped and the next
    /// reaches the dialog procedure; with nothing queued, a journal
    /// playback hook is asked for the next message, and once it answered
    /// the loop goes on, asking it again past the message it played.
    #[test]
    fn modal_loop_takes_message_interest_and_journal_playback() {
        use super::super::pm_hook::{HK_JOURNALPLAYBACK, QMSG_MSG};
        use super::super::pm_interest::{InterestTarget, SMI_NOINTEREST};
        let loader = super::super::Loader::new_mock();
        let (hmq, dlg) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(0, hmq);
            wm.register_class("Dlg".into(), 0x1234, 0);
            let dlg = wm.create_window("Dlg".into(), 0, hmq);
            assert!(wm.msg_interest.set(&InterestTarget::Window(dlg), 0x1000, SMI_NOINTEREST));
            let mq = wm.get_mq(hmq).unwrap();
            for msg in [0x1000, 0x1001] {
                mq.lock_or_recover().messages.push_back(
                    OS2Message { hwnd: dlg, msg, mp1: 7, mp2: 8, time: 0, x: 0, y: 0, wide: None });
            }
            (hmq, dlg)
        };
        let mut vcpu = MockVcpu::new();
        let saved_rsp: u64 = 0x8_0000;
        let rd = |a: u32| loader.guest_read::<u32>(a).unwrap();
        let mut stack = Vec::new();
        assert!(setup_dlg_dispatch(&mut vcpu, &loader, &mut stack, 0x1234, dlg, hmq, 0x4000, saved_rsp));
        let regs = vcpu.get_regs().unwrap();
        assert_eq!(regs.rip, 0x1234, "the dialog procedure");
        assert_eq!(rd(regs.rsp as u32 + 8), 0x1001, "0x1000, of no interest, was dropped");
        stack.clear();

        // An empty queue and a playback hook: the loop asks it.
        assert!(loader.shared.window_mgr.lock_or_recover().hooks.set(0, HK_JOURNALPLAYBACK, 0x7400));
        let mut vcpu = MockVcpu::new();
        assert!(setup_dlg_dispatch(&mut vcpu, &loader, &mut stack, 0x1234, dlg, hmq, 0x4000, saved_rsp));
        let regs = vcpu.get_regs().unwrap();
        assert_eq!(regs.rip, 0x7400, "the playback hook");
        let sp = regs.rsp as u32;
        let buf = rd(sp + 12);
        assert_eq!([rd(sp + 4), rd(sp + 8)], [MOCK_HAB, 0], "asked for the current message");
        // It answers a message due now: the loop goes on and, finding
        // nothing to dispatch, asks again, first skipping past it.
        loader.guest_write::<u32>(buf + QMSG_MSG, WM_PAINT).unwrap();
        let Some(CallbackFrame { kind: FrameKind::CallChain { mut chain, stops }, saved_rip, saved_rsp: rsp, .. }) = stack.pop()
        else { panic!("a call-chain frame") };
        chain.returned(0, stops);
        continue_call_chain(&mut vcpu, &loader, &mut stack, chain, saved_rip, rsp);
        let regs = vcpu.get_regs().unwrap();
        assert_eq!(regs.rip, 0x7400, "asked again");
        let sp = regs.rsp as u32;
        assert_eq!([rd(sp + 4), rd(sp + 8), rd(sp + 12)], [MOCK_HAB, 1, 0], "skipping past the message played");
    }

    // ── Thread ends ──────────────────────────────────────────────────────

    use super::super::threads::{ThreadMemory, WaitOutcome, FIRST_CREATED_TID};

    const STACK_TOP: u32 = 0x8_0000;

    /// A mock vCPU stopped at `rip` (an INT 3 trap) with `rax`, the stack at
    /// `STACK_TOP`.
    fn vcpu_at(rip: u32, rax: u32) -> Box<MockVcpu> {
        let mut vcpu = MockVcpu::new();
        vcpu.regs.rip = rip as u64;
        vcpu.regs.rax = rax as u64;
        vcpu.regs.rsp = STACK_TOP as u64;
        vcpu.push_exit(VmExit::Debug(crate::loader::vm_backend::BP_VECTOR));
        Box::new(vcpu)
    }

    /// A mock vCPU calling `DosExit(action, result)`.
    fn vcpu_calling_dos_exit(loader: &super::super::Loader, action: u32, result: u32) -> Box<MockVcpu> {
        const DOS_EXIT: u32 = 234;
        for (i, v) in [0x1234u32, action, result].into_iter().enumerate() {
            loader.guest_write::<u32>(STACK_TOP + 4 * i as u32, v).unwrap();
        }
        vcpu_at(MAGIC_API_BASE as u32 + DOS_EXIT, 0)
    }

    /// An API called with a stack pointer next to Warpine's protected
    /// memory, where the host could not build its frames, ends the process
    /// as a fault does, before the API runs, and never panics the host
    /// (security audit 2026-11-25); frame_fits says so.
    #[test]
    fn an_api_call_without_room_below_the_stack_ends_the_process() {
        use super::super::constants::DYNAMIC_ALLOC_BASE;
        const DOS_EXIT: u32 = 234;
        let loader = super::super::Loader::new_mock();
        let esp = DYNAMIC_ALLOC_BASE + 8; // the paging arena ends just below
        for (i, v) in [0x1234u32, 1, 42].into_iter().enumerate() {
            loader.guest_write::<u32>(esp + 4 * i as u32, v).unwrap();
        }
        assert_eq!(frame_fits(&loader, u64::from(esp), MAX_HOST_FRAME_BYTES), None);
        assert_eq!(frame_fits(&loader, u64::from(STACK_TOP), 20), Some(STACK_TOP - 20));
        assert_eq!(frame_fits(&loader, 8, 20), None, "below address 0");
        let mut vcpu = vcpu_at(MAGIC_API_BASE as u32 + DOS_EXIT, 0);
        vcpu.regs.rsp = u64::from(esp);
        loader.run_vcpu(vcpu, MAIN_VCPU_ID, 0);
        assert!(loader.shutting_down());
        assert_ne!(loader.shared.exit_code.load(Ordering::Relaxed), 42, "DosExit did not run");
    }

    fn start_thread(loader: &super::super::Loader, tid: u32) {
        loader.shared.threads.table.lock_or_recover().start(tid, ThreadMemory { stack: 0, tib: 0, paging: 0 });
    }

    #[test]
    fn a_returning_thread_ends_alone() {
        let loader = super::super::Loader::new_mock();
        start_thread(&loader, FIRST_CREATED_TID);
        loader.run_vcpu(vcpu_at(EXIT_TRAP_ADDR, 7), FIRST_CREATED_TID, 0);
        assert!(!loader.shutting_down(), "the main thread still runs");
        let mut table = loader.shared.threads.table.lock_or_recover();
        assert_eq!(table.wait(MAIN_TID, FIRST_CREATED_TID), WaitOutcome::Ended(FIRST_CREATED_TID));
        assert!(table.take_vcpu().is_ok(), "the vCPU is kept for the next thread");
    }

    #[test]
    fn the_guest_stack_bound_covers_every_host_frame() {
        let largest = u64::from(super::super::pm_owner::MAX_OWNER_BLOCK_BYTES) + 4 + 20;
        assert!(MIN_GUEST_ESP > largest);
        assert!(MIN_GUEST_ESP > u64::from(super::super::pm_hook::CHAIN_BLOCK_BYTES) + 4 + DLG_CALL_FRAME_BYTES);
        assert!(!guest_stack_ok(0) && !guest_stack_ok(MIN_GUEST_ESP - 1) && guest_stack_ok(MIN_GUEST_ESP));
        assert!(guest_stack_ok(u64::from(GUEST_MEM_SIZE) - 16) && !guest_stack_ok(u64::from(GUEST_MEM_SIZE)));
    }

    /// An API call made with a stack pointer too low for the host's frames
    /// ends the process as a fault does; the host does not panic.
    #[test]
    fn an_api_call_with_no_stack_room_ends_the_process() {
        let loader = super::super::Loader::new_mock();
        start_thread(&loader, FIRST_CREATED_TID);
        let mut vcpu = vcpu_calling_dos_exit(&loader, EXIT_THREAD, 3);
        vcpu.regs.rsp = 0x40;
        loader.run_vcpu(vcpu, FIRST_CREATED_TID, 0);
        assert!(loader.shutting_down(), "the process ends");
        assert_eq!(loader.shared.exit_code.load(Ordering::Relaxed), 1, "as an exception ends it");
        loader.wait_for_process_end();
    }

    #[test]
    fn dos_exit_thread_ends_only_the_caller() {
        let loader = super::super::Loader::new_mock();
        start_thread(&loader, FIRST_CREATED_TID);
        loader.run_vcpu(vcpu_calling_dos_exit(&loader, EXIT_THREAD, 3), FIRST_CREATED_TID, 0);
        assert!(!loader.shutting_down());
        assert!(!loader.shared.threads.table.lock_or_recover().is_running(FIRST_CREATED_TID));
    }

    #[test]
    fn the_last_thread_ending_ends_the_process_with_its_code() {
        let loader = super::super::Loader::new_mock();
        start_thread(&loader, FIRST_CREATED_TID);
        // Thread 1 ends first with EXIT_THREAD; the process lives on.
        loader.run_vcpu(vcpu_calling_dos_exit(&loader, EXIT_THREAD, 1), MAIN_VCPU_ID, 0);
        assert!(!loader.shutting_down());
        loader.run_vcpu(vcpu_calling_dos_exit(&loader, EXIT_THREAD, 9), FIRST_CREATED_TID, 0);
        assert!(loader.shutting_down());
        assert_eq!(loader.shared.exit_code.load(Ordering::Relaxed), 9);
        loader.wait_for_process_end();
    }

    #[test]
    fn dos_exit_process_ends_everything_and_the_first_code_wins() {
        let loader = super::super::Loader::new_mock();
        start_thread(&loader, FIRST_CREATED_TID);
        loader.run_vcpu(vcpu_calling_dos_exit(&loader, EXIT_PROCESS, 4), FIRST_CREATED_TID, 0);
        assert!(loader.shutting_down());
        assert_eq!(loader.shared.exit_code.load(Ordering::Relaxed), 4);
        // Another thread ending afterwards does not change the code.
        loader.run_vcpu(vcpu_calling_dos_exit(&loader, EXIT_THREAD, 8), MAIN_VCPU_ID, 0);
        assert_eq!(loader.shared.exit_code.load(Ordering::Relaxed), 4);
    }

    #[test]
    fn the_main_thread_returning_ends_the_process() {
        let loader = super::super::Loader::new_mock();
        start_thread(&loader, FIRST_CREATED_TID);
        loader.run_vcpu(vcpu_at(EXIT_TRAP_ADDR, 5), MAIN_VCPU_ID, 0);
        assert!(loader.shutting_down());
        assert_eq!(loader.shared.exit_code.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn a_killed_thread_ends_at_its_next_exit() {
        let loader = super::super::Loader::new_mock();
        start_thread(&loader, FIRST_CREATED_TID);
        assert_eq!(loader.dos_kill_thread(MAIN_VCPU_ID, FIRST_CREATED_TID), NO_ERROR);
        // The mock would halt (ending the process) if the thread ran on.
        loader.run_vcpu(Box::new(MockVcpu::new()), FIRST_CREATED_TID, 0);
        assert!(!loader.shutting_down());
        assert_eq!(loader.dos_kill_thread(MAIN_VCPU_ID, FIRST_CREATED_TID), ERROR_INVALID_THREADID);
        assert_eq!(loader.dos_kill_thread(MAIN_VCPU_ID, MAIN_VCPU_ID + 1), ERROR_INVALID_THREADID,
                   "a thread cannot kill itself");
    }

    #[test]
    fn a_thread_ending_destroys_its_message_queue() {
        let loader = super::super::Loader::new_mock();
        start_thread(&loader, FIRST_CREATED_TID);
        let hmq = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(FIRST_CREATED_TID, hmq);
            hmq
        };
        loader.run_vcpu(vcpu_at(EXIT_TRAP_ADDR, 0), FIRST_CREATED_TID, 0);
        let wm = loader.shared.window_mgr.lock_or_recover();
        assert!(wm.get_mq(hmq).is_none());
        assert_eq!(wm.thread_queue(FIRST_CREATED_TID), None);
    }

    #[test]
    fn dos_wait_thread_reports_ended_threads() {
        let loader = super::super::Loader::new_mock();
        const PTID: u32 = 0x7_0000;
        start_thread(&loader, FIRST_CREATED_TID);
        start_thread(&loader, FIRST_CREATED_TID + 1);
        loader.guest_write::<u32>(PTID, FIRST_CREATED_TID).unwrap();
        assert_eq!(loader.dos_wait_thread(MAIN_VCPU_ID, PTID, DCWW_NOWAIT_OPT), ERROR_THREAD_NOT_TERMINATED);
        assert_eq!(loader.dos_wait_thread(MAIN_VCPU_ID, PTID, 7), ERROR_INVALID_PARAMETER);
        loader.run_vcpu(vcpu_at(EXIT_TRAP_ADDR, 0), FIRST_CREATED_TID, 0);
        assert_eq!(loader.dos_wait_thread(MAIN_VCPU_ID, PTID, DCWW_WAIT_OPT), NO_ERROR);
        assert_eq!(loader.guest_read::<u32>(PTID), Some(FIRST_CREATED_TID));
        // Reported once.
        assert_eq!(loader.dos_wait_thread(MAIN_VCPU_ID, PTID, DCWW_WAIT_OPT), ERROR_INVALID_THREADID);
        // Any thread: the other one, once it ends.
        let other = std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(20));
                loader.run_vcpu(vcpu_at(EXIT_TRAP_ADDR, 0), FIRST_CREATED_TID + 1, 0);
            });
            loader.guest_write::<u32>(PTID, 0).unwrap();
            loader.dos_wait_thread(MAIN_VCPU_ID, PTID, DCWW_WAIT_OPT)
        });
        assert_eq!(other, NO_ERROR);
        assert_eq!(loader.guest_read::<u32>(PTID), Some(FIRST_CREATED_TID + 1));
        // Thread 1 and the caller itself cannot be waited for.
        loader.guest_write::<u32>(PTID, MAIN_TID).unwrap();
        assert_eq!(loader.dos_wait_thread(FIRST_CREATED_TID, PTID, DCWW_WAIT_OPT), ERROR_INVALID_THREADID);
    }

    #[test]
    fn dos_create_thread_sets_up_tib_and_frees_it_at_the_end() {
        let loader = super::super::Loader::new_mock();
        const PTID: u32 = 0x7_0000;
        // The mock vCPU halts at once: the thread ends (with the process).
        assert_eq!(loader.dos_create_thread(MAIN_VCPU_ID, PTID, 0x1_0000, 0x55, CREATE_READY, 0x2000), NO_ERROR);
        let tid = loader.guest_read::<u32>(PTID).unwrap();
        assert_eq!(tid, FIRST_CREATED_TID);
        loader.wait_for_process_end();
        // Wait until the thread's end is recorded.
        let mut tries = 0;
        while loader.shared.threads.table.lock_or_recover().is_running(tid) && tries < 200 {
            std::thread::sleep(std::time::Duration::from_millis(5));
            tries += 1;
        }
        let mut table = loader.shared.threads.table.lock_or_recover();
        assert!(!table.is_running(tid));
        assert!(table.take_vcpu().is_ok(), "the vCPU went back to the table");
        assert_eq!(table.next_tid(), Some(FIRST_CREATED_TID + 1));
    }

    /// A stack is whole pages; one the program has no room for is refused.
    #[test]
    fn a_stack_is_rounded_up_to_pages() {
        let loader = super::super::Loader::new_mock();
        let create = |cb| loader.dos_create_thread(MAIN_VCPU_ID, 0x7_0000, 0x1_0000, 0, CREATE_SUSPENDED, cb);
        assert_eq!(create(1), NO_ERROR);
        let tid = loader.guest_read::<u32>(0x7_0000).unwrap();
        let tib = loader.shared.threads.table.lock_or_recover().information_blocks().find(|&(t, _)| t == tid).unwrap().1;
        let limits = [TIB_PSTACK_OFFSET, TIB_PSTACKLIMIT_OFFSET].map(|at| loader.guest_read::<u32>(tib + at).unwrap());
        assert_eq!((limits[1] - limits[0], limits[1] % PAGE_SIZE), (PAGE_SIZE, 0));
        assert_eq!([create(u32::MAX), create(0x7FFF_F000)], [ERROR_NOT_ENOUGH_MEMORY; 2]);
    }

    const DCWW_WAIT_OPT: u32 = super::super::threads::DCWW_WAIT;
    const DCWW_NOWAIT_OPT: u32 = super::super::threads::DCWW_NOWAIT;
    const EXIT_THREAD: u32 = super::super::threads::EXIT_THREAD;
    const EXIT_PROCESS: u32 = super::super::threads::EXIT_PROCESS;

    // ── Exit lists ───────────────────────────────────────────────────────

    const DOS_EXIT_API: u32 = MAGIC_API_BASE as u32 + 234;
    const ROUTINE_A: u32 = 0x1_0000;
    const ROUTINE_B: u32 = 0x1_0100;
    const ROUTINE_C: u32 = 0x1_0200;

    fn add_routine(loader: &super::super::Loader, order: u32, pfn: u32) {
        let r = loader.dos_exit_list(MAIN_VCPU_ID, EXLST_ADD | order << 8, pfn);
        assert!(matches!(r, ApiResult::Normal(NO_ERROR)), "{r:?}");
    }

    fn exit_list_len(loader: &super::super::Loader) -> usize {
        loader.shared.threads.exit_list.lock_or_recover().len()
    }

    /// The vCPU is at a routine: `pfn(tc)` from the initial stack.
    fn assert_routine(loader: &super::super::Loader, vcpu: &MockVcpu, pfn: u32, tc: u32) {
        assert_eq!(vcpu.regs.rip, pfn as u64);
        assert_eq!(vcpu.regs.rsp, (STACK_TOP - 8) as u64, "the stack starts over");
        assert_eq!(loader.guest_read::<u32>(STACK_TOP - 8), Some(EXIT_TRAP_ADDR));
        assert_eq!(loader.guest_read::<u32>(STACK_TOP - 4), Some(tc));
    }

    #[test]
    fn exit_list_routines_run_in_order_then_the_process_ends() {
        let loader = super::super::Loader::new_mock();
        add_routine(&loader, 0x20, ROUTINE_A);
        add_routine(&loader, 0x10, ROUTINE_B);
        add_routine(&loader, 0x20, ROUTINE_C);
        let mut vcpu = MockVcpu::new();
        vcpu.regs.rsp = STACK_TOP as u64;
        let mut frames = Vec::new();
        let start = loader.begin_exit_list(&mut vcpu, MAIN_VCPU_ID, 7, TC_EXIT, STACK_TOP, &mut frames);
        assert_eq!(start, ExitListStart::Running);
        assert!(!loader.shutting_down(), "the exit-list thread goes on");
        assert!(loader.runs_exit_list(MAIN_VCPU_ID));
        assert!(loader.stopped_by_exit_list(FIRST_CREATED_TID));
        // For the program they have ended.
        start_thread(&loader, FIRST_CREATED_TID);
        const PRTYS_THREAD: u32 = 2;
        assert_eq!([FIRST_CREATED_TID, MAIN_TID].map(|tid| loader.dos_set_priority(MAIN_VCPU_ID, PRTYS_THREAD, 0, 0, tid)), [ERROR_INVALID_THREADID, NO_ERROR]);
        // Other host threads give up their waits.
        assert!(std::thread::scope(|s| s.spawn(|| loader.shutting_down()).join().unwrap()));
        for pfn in [ROUTINE_B, ROUTINE_C, ROUTINE_A] {
            assert_routine(&loader, &vcpu, pfn, TC_EXIT);
            // Another thread cannot end the routine; DosExitList(EXLST_EXIT) on it does.
            assert!(matches!(loader.dos_exit_list(FIRST_CREATED_TID, EXLST_EXIT, 0),
                             ApiResult::Normal(ERROR_INVALID_FUNCTION)));
            assert!(matches!(loader.dos_exit_list(MAIN_VCPU_ID, EXLST_EXIT, 0), ApiResult::ExitListNext));
            assert!(!loader.shutting_down() || pfn == ROUTINE_A);
            let more = loader.next_exit_routine(&mut vcpu);
            assert_eq!(more, pfn != ROUTINE_A);
        }
        assert!(loader.shutting_down());
        assert_eq!(loader.shared.exit_code.load(Ordering::Relaxed), 7);
        // It never runs again.
        add_routine(&loader, 0, ROUTINE_A);
        assert_eq!(loader.begin_exit_list(&mut vcpu, MAIN_VCPU_ID, 0, TC_EXIT, STACK_TOP, &mut frames),
                   ExitListStart::NotStarted);
    }

    #[test]
    fn exlst_exit_outside_exit_list_processing_fails() {
        let loader = super::super::Loader::new_mock();
        assert!(matches!(loader.dos_exit_list(MAIN_VCPU_ID, EXLST_EXIT, 0),
                         ApiResult::Normal(ERROR_INVALID_FUNCTION)));
        assert!(matches!(loader.dos_exit_list(MAIN_VCPU_ID, 0x1_0001, ROUTINE_A),
                         ApiResult::Normal(ERROR_INVALID_DATA)));
    }

    #[test]
    fn dos_exit_process_runs_the_exit_list_before_the_process_ends() {
        let loader = super::super::Loader::new_mock();
        start_thread(&loader, FIRST_CREATED_TID);
        // A routine that returns (EXIT_TRAP) and one calling DosExit: each
        // ends like DosExitList(EXLST_EXIT).
        add_routine(&loader, 1, EXIT_TRAP_ADDR);
        add_routine(&loader, 2, DOS_EXIT_API);
        let mut vcpu = vcpu_calling_dos_exit(&loader, EXIT_PROCESS, 4);
        vcpu.push_exit(VmExit::Debug(crate::loader::vm_backend::BP_VECTOR));
        vcpu.push_exit(VmExit::Debug(crate::loader::vm_backend::BP_VECTOR));
        loader.run_vcpu(vcpu, MAIN_VCPU_ID, 0);
        assert!(loader.shutting_down());
        assert_eq!(loader.shared.exit_code.load(Ordering::Relaxed), 4,
                   "both routines ran, the list ended the process (a halt would leave 0)");
        assert_eq!(exit_list_len(&loader), 0);
    }

    /// DosExit(EXIT_PROCESS) on another thread hands the exit list to
    /// thread 1 (exitlist_thread.exe covers the hand-over itself); not on
    /// thread 1, with an empty list or once thread 1 has ended.
    #[test]
    fn only_another_thread_with_routines_hands_the_exit_list_to_thread_1() {
        let loader = super::super::Loader::new_mock();
        start_thread(&loader, FIRST_CREATED_TID);
        assert!(!loader.exit_on_thread_1(FIRST_CREATED_TID, 4), "an empty list");
        add_routine(&loader, 0, ROUTINE_A);
        assert!(!loader.exit_on_thread_1(MAIN_VCPU_ID, 4), "thread 1 runs the list itself");
        loader.run_vcpu(vcpu_calling_dos_exit(&loader, EXIT_THREAD, 1), MAIN_VCPU_ID, 0);
        assert!(!loader.exit_on_thread_1(FIRST_CREATED_TID, 4), "thread 1 has ended");
        assert!(!loader.shared.threads.signals.lock_or_recover().termination_pending());
    }

    #[test]
    fn thread_1_ending_last_runs_the_exit_list() {
        let loader = super::super::Loader::new_mock();
        add_routine(&loader, 0, EXIT_TRAP_ADDR);
        let mut vcpu = vcpu_calling_dos_exit(&loader, EXIT_THREAD, 6);
        vcpu.push_exit(VmExit::Debug(crate::loader::vm_backend::BP_VECTOR));
        loader.run_vcpu(vcpu, MAIN_VCPU_ID, 0);
        assert!(loader.shutting_down());
        assert_eq!(loader.shared.exit_code.load(Ordering::Relaxed), 6);
        assert_eq!(exit_list_len(&loader), 0);
    }

    #[test]
    fn thread_1_returning_runs_the_exit_list() {
        let loader = super::super::Loader::new_mock();
        add_routine(&loader, 0, EXIT_TRAP_ADDR);
        let mut vcpu = vcpu_at(EXIT_TRAP_ADDR, 5);
        vcpu.push_exit(VmExit::Debug(crate::loader::vm_backend::BP_VECTOR));
        loader.run_vcpu(vcpu, MAIN_VCPU_ID, 0);
        assert!(loader.shutting_down());
        assert_eq!(loader.shared.exit_code.load(Ordering::Relaxed), 0);
        assert_eq!(exit_list_len(&loader), 0);
    }

    #[test]
    fn no_exit_list_once_thread_1_has_ended() {
        let loader = super::super::Loader::new_mock();
        start_thread(&loader, FIRST_CREATED_TID);
        add_routine(&loader, 0, ROUTINE_A);
        loader.run_vcpu(vcpu_calling_dos_exit(&loader, EXIT_THREAD, 1), MAIN_VCPU_ID, 0);
        assert!(!loader.shutting_down());
        loader.run_vcpu(vcpu_calling_dos_exit(&loader, EXIT_PROCESS, 2), FIRST_CREATED_TID, 0);
        assert!(loader.shutting_down());
        assert_eq!(loader.shared.exit_code.load(Ordering::Relaxed), 2);
        assert_eq!(exit_list_len(&loader), 1, "the routine never ran");
    }

    #[test]
    fn other_threads_stop_while_the_exit_list_runs() {
        let loader = super::super::Loader::new_mock();
        start_thread(&loader, FIRST_CREATED_TID);
        add_routine(&loader, 0, ROUTINE_A);
        assert!(loader.claim_exit_list(MAIN_VCPU_ID, 0, TC_EXIT, STACK_TOP));
        // Thread 2 would otherwise run (and halt the process).
        loader.run_vcpu(vcpu_at(EXIT_TRAP_ADDR, 0), FIRST_CREATED_TID, 0);
        assert!(!loader.shared.exit_requested.load(Ordering::Relaxed), "the process goes on");
        assert!(!loader.shared.threads.table.lock_or_recover().is_running(FIRST_CREATED_TID));
        // Thread 2 asking for the process end meanwhile changes nothing.
        loader.end_process(9);
        assert!(!loader.shared.exit_requested.load(Ordering::Relaxed));
    }

    // ── Kicks, suspension, signals ──────────────────────────────────────

    #[test]
    fn an_interrupted_exit_resumes_the_guest_untouched() {
        let loader = super::super::Loader::new_mock();
        start_thread(&loader, FIRST_CREATED_TID);
        let mut vcpu = MockVcpu::new();
        vcpu.regs.rip = EXIT_TRAP_ADDR as u64;
        vcpu.regs.rax = 7;
        vcpu.regs.rsp = STACK_TOP as u64;
        vcpu.push_exit(VmExit::Interrupted);
        vcpu.push_exit(VmExit::Interrupted);
        vcpu.push_exit(VmExit::Debug(crate::loader::vm_backend::BP_VECTOR));
        loader.run_vcpu(Box::new(vcpu), FIRST_CREATED_TID, 0);
        // The thread went on to its own end with its registers intact.
        let mut table = loader.shared.threads.table.lock_or_recover();
        assert_eq!(table.wait(MAIN_TID, FIRST_CREATED_TID), WaitOutcome::Ended(FIRST_CREATED_TID));
        drop(table);
        assert!(!loader.shutting_down());
    }

    #[test]
    fn killing_a_thread_kicks_it_out_of_the_guest() {
        let loader = super::super::Loader::new_mock();
        start_thread(&loader, FIRST_CREATED_TID);
        let vcpu = vcpu_at(0x1_0000, 0);
        let kick = vcpu.kick.clone();
        loader.shared.threads.table.lock_or_recover().set_kicker(FIRST_CREATED_TID, kick.clone());
        assert_eq!(loader.dos_kill_thread(MAIN_VCPU_ID, FIRST_CREATED_TID), NO_ERROR);
        assert_eq!(kick.kicks.load(Ordering::SeqCst), 1);
        // The kicked vCPU leaves the guest and the thread ends.
        loader.run_vcpu(vcpu, FIRST_CREATED_TID, 0);
        assert!(!loader.shared.threads.table.lock_or_recover().is_running(FIRST_CREATED_TID));
    }

    #[test]
    fn a_critical_section_and_the_process_end_kick_the_other_threads() {
        let loader = super::super::Loader::new_mock();
        start_thread(&loader, FIRST_CREATED_TID);
        let (main, other) = (MockVcpu::new(), MockVcpu::new());
        {
            let mut table = loader.shared.threads.table.lock_or_recover();
            table.set_kicker(MAIN_TID, main.kick.clone());
            table.set_kicker(FIRST_CREATED_TID, other.kick.clone());
        }
        assert_eq!(loader.dos_enter_crit_sec(MAIN_VCPU_ID), NO_ERROR);
        assert_eq!(main.kick.kicks.load(Ordering::SeqCst), 0, "not the owner");
        assert_eq!(other.kick.kicks.load(Ordering::SeqCst), 1);
        loader.dos_exit_crit_sec(MAIN_VCPU_ID);
        loader.request_process_exit(0);
        assert_eq!(main.kick.kicks.load(Ordering::SeqCst), 1);
        assert_eq!(other.kick.kicks.load(Ordering::SeqCst), 2);
        // A thread that ended is no longer kicked.
        loader.shared.threads.table.lock_or_recover().end(FIRST_CREATED_TID);
        loader.request_process_exit(0);
        assert_eq!(other.kick.kicks.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_suspended_thread_waits_until_resumed() {
        let loader = super::super::Loader::new_mock();
        start_thread(&loader, FIRST_CREATED_TID);
        let vcpu = vcpu_at(EXIT_TRAP_ADDR, 4);
        let kick = vcpu.kick.clone();
        loader.shared.threads.table.lock_or_recover().set_kicker(FIRST_CREATED_TID, kick.clone());
        assert_eq!(loader.dos_suspend_thread(MAIN_VCPU_ID, FIRST_CREATED_TID), NO_ERROR);
        assert_eq!(loader.dos_suspend_thread(MAIN_VCPU_ID, FIRST_CREATED_TID), NO_ERROR);
        assert_eq!(kick.kicks.load(Ordering::SeqCst), 2);
        // Killed while suspended: it ends only once resumed.
        assert_eq!(loader.dos_kill_thread(MAIN_VCPU_ID, FIRST_CREATED_TID), NO_ERROR);
        std::thread::scope(|s| {
            let runner = s.spawn(|| loader.run_vcpu(vcpu, FIRST_CREATED_TID, 0));
            std::thread::sleep(std::time::Duration::from_millis(60));
            assert!(loader.shared.threads.table.lock_or_recover().is_running(FIRST_CREATED_TID));
            assert_eq!(loader.dos_resume_thread(FIRST_CREATED_TID), NO_ERROR);
            std::thread::sleep(std::time::Duration::from_millis(60));
            assert!(loader.shared.threads.table.lock_or_recover().is_running(FIRST_CREATED_TID),
                    "suspended twice: still waiting");
            assert_eq!(loader.dos_resume_thread(FIRST_CREATED_TID), NO_ERROR);
            runner.join().unwrap();
        });
        assert!(!loader.shared.threads.table.lock_or_recover().is_running(FIRST_CREATED_TID));
        assert_eq!(loader.dos_resume_thread(FIRST_CREATED_TID), ERROR_INVALID_THREADID);
    }

    #[test]
    fn a_suspended_thread_stops_when_the_process_ends() {
        let loader = super::super::Loader::new_mock();
        start_thread(&loader, FIRST_CREATED_TID);
        loader.dos_suspend_thread(MAIN_VCPU_ID, FIRST_CREATED_TID);
        std::thread::scope(|s| {
            let runner = s.spawn(|| loader.run_vcpu(vcpu_at(0x1_0000, 0), FIRST_CREATED_TID, 0));
            std::thread::sleep(std::time::Duration::from_millis(30));
            loader.request_process_exit(3);
            runner.join().unwrap();
        });
        assert_eq!(loader.shared.exit_code.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn suspend_and_resume_errors() {
        let loader = super::super::Loader::new_mock();
        start_thread(&loader, FIRST_CREATED_TID);
        assert_eq!(loader.dos_suspend_thread(MAIN_VCPU_ID, MAIN_TID), ERROR_INVALID_THREADID, "itself");
        assert_eq!(loader.dos_suspend_thread(MAIN_VCPU_ID, 99), ERROR_INVALID_THREADID);
        assert_eq!(loader.dos_resume_thread(FIRST_CREATED_TID), ERROR_NOT_FROZEN);
        assert_eq!(loader.dos_resume_thread(99), ERROR_INVALID_THREADID);
        // Thread 1 can be suspended by another thread.
        assert_eq!(loader.dos_suspend_thread(FIRST_CREATED_TID, MAIN_TID), NO_ERROR);
        assert_eq!(loader.dos_resume_thread(MAIN_TID), NO_ERROR);
        assert_eq!(loader.dos_resume_thread(MAIN_TID), ERROR_NOT_FROZEN);
    }

    #[test]
    fn dos_create_thread_can_start_suspended() {
        let loader = super::super::Loader::new_mock();
        const PTID: u32 = 0x7_0000;
        // The mock vCPU halts (ending the process) as soon as it runs.
        assert_eq!(loader.dos_create_thread(MAIN_VCPU_ID, PTID, 0x1_0000, 0,
                                            CREATE_SUSPENDED | STACK_COMMITTED, 0x2000), NO_ERROR);
        let tid = loader.guest_read::<u32>(PTID).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(60));
        assert!(!loader.shutting_down(), "the thread has not run");
        assert_eq!(loader.shared.threads.table.lock_or_recover().suspend_count(tid), 1);
        assert_eq!(loader.dos_resume_thread(tid), NO_ERROR);
        loader.wait_for_process_end();
    }

    #[test]
    fn a_signal_calls_thread_1s_handler_on_its_stack() {
        let loader = super::super::Loader::new_mock();
        // Handler = the exit trap, so that the "call" ends the thread.
        let rec = 0x6000u32;
        loader.guest_write::<u32>(rec, XCPT_CHAIN_END).unwrap();
        loader.guest_write::<u32>(rec.wrapping_add(4), EXIT_TRAP_ADDR).unwrap();
        loader.guest_write::<u32>(TIB_BASE + TIB_EXCHAIN_OFFSET, rec).unwrap();
        loader.dos_set_signal_exception_focus(SIG_SETFOCUS, 0);
        assert_eq!(loader.dos_send_signal_exception(PROCESS_ID, XCPT_SIGNAL_INTR), NO_ERROR);
        let mut vcpu = vcpu_at(0x1_0000, 0);
        vcpu.sregs.cs.db = 1;
        vcpu.sregs.ss.db = 1;
        loader.run_vcpu(vcpu, MAIN_VCPU_ID, 0);
        let sp = STACK_TOP - 20;
        assert_eq!(loader.guest_read::<u32>(sp), Some(XCPT_RET_TRAP), "a handler returns to XCPT_RET_TRAP (ADR-0110)");
        let report = loader.guest_read::<u32>(sp.wrapping_add(4)).unwrap();
        assert_eq!(loader.guest_read::<u32>(report.wrapping_add(ERR_NUM)), Some(XCPT_SIGNAL));
        assert_eq!(loader.guest_read::<u32>(report.wrapping_add(ERR_PARAMS)), Some(XCPT_SIGNAL_INTR));
        let ctx = loader.guest_read::<u32>(sp.wrapping_add(12)).unwrap();
        assert_eq!(loader.guest_read::<u32>(ctx.wrapping_add(CTX_EIP)), Some(0x1_0000));
        assert_eq!(loader.guest_read::<u32>(ctx.wrapping_add(CTX_ESP)), Some(STACK_TOP));
    }

    #[test]
    fn an_unwanted_signal_ends_the_process_through_its_exit_list() {
        let loader = super::super::Loader::new_mock();
        // No focus: Ctrl+C ends the process (its default action).
        loader.post_signal(XCPT_SIGNAL_INTR);
        let mut vcpu = vcpu_at(0x1_0000, 0);
        vcpu.sregs.cs.db = 1;
        vcpu.sregs.ss.db = 1;
        loader.run_vcpu(vcpu, MAIN_VCPU_ID, 0);
        assert!(loader.shared.exit_requested.load(Ordering::Relaxed));
        assert_eq!(loader.shared.exit_code.load(Ordering::Relaxed), SIGNAL_EXIT_CODE as i32);
        assert_eq!(loader.shared.end().tc, TC_KILLPROCESS, "its parent hears why (the review of round 6b)");
    }
}
