// SPDX-License-Identifier: GPL-3.0-or-later
//
//! 16-bit threads: OS/2 1.x's `DosCreateThread` (DOSCALLS 145) for NE
//! programs, and `DosExit(EXIT_THREAD)` ending one of them.
//!
//! After Open Watcom's 16-bit `bsedos.h` (`DosCreateThread(PFNTHREAD,
//! PTID, PBYTE)`) and EDM/2's page for it: the new thread starts at the far
//! address `pfn` with SS:SP the far pointer `pbStack` (the top of a stack
//! the program allocated) and the caller's DS; `*ptid` is its thread ID.
//! It runs on a vCPU of its own like a 32-bit thread (`dos_create_thread`):
//! a TIB and a paging block of Warpine's, the program's stack.
//!
//! Warpine's own (unverified): below `pbStack` Warpine puts a far return
//! address into the `DosExit` thunk with the arguments `EXIT_THREAD, 0`,
//! so a thread function that returns ends its thread (the reference says
//! a thread ends by `DosExit`); `ES` is the caller's DS too; a stack
//! selector or code selector that names no segment, or a stack pointer
//! with no room for that frame, is `ERROR_INVALID_PARAMETER`.

use log::debug;

use super::constants::*;
use super::mutex_ext::MutexExt;

/// `DosExit`'s 16-bit ordinal.
pub(crate) const DOS16_EXIT: u16 = 5;
/// `DosExit`'s `fTerminate` that ends only the calling thread.
pub(crate) const EXIT_THREAD_16: u16 = 0;
/// The frame below a new thread's stack top: the far return address into
/// the `DosExit` thunk, then that call's own far return address (unused)
/// and its arguments (exit code 0, `EXIT_THREAD`).
const EXIT_FRAME: u16 = 12;

/// The frame's words, lowest address first.
fn exit_frame() -> [u16; 6] {
    [DOS16_EXIT, NE_THUNK_SELECTOR, 0, 0, 0, EXIT_THREAD_16]
}

impl super::Loader {
    /// DosCreateThread (16-bit DOSCALLS 145).
    pub(crate) fn dos_create_thread16(&self, vcpu_id: u32, ds_sel: u16, (pfn_sel, pfn_off): (u16, u16),
                                      p_tid: u32, (ss_sel, sp): (u16, u16)) -> u32 {
        use super::threads::ThreadMemory;
        let (Some(cs), Some(ss), Some(ds)) = (self.user_code_segment(pfn_sel), self.user_data_segment(ss_sel, true),
                                              self.user_data_segment(ds_sel, false)) else {
            return ERROR_INVALID_PARAMETER;
        };
        if sp < EXIT_FRAME { return ERROR_INVALID_PARAMETER; }
        let new_sp = sp - EXIT_FRAME;
        let frame: Vec<u8> = exit_frame().iter().flat_map(|w| w.to_le_bytes()).collect();
        if self.guest_write_bytes((ss.base as u32).wrapping_add(u32::from(new_sp)), &frame).is_none() {
            return ERROR_INVALID_PARAMETER;
        }
        let Some(tib) = self.shared.mem_mgr.lock_or_recover().alloc(THREAD_TIB_SIZE) else { return ERROR_NOT_ENOUGH_MEMORY };
        self.shared.mem_mgr.lock_or_recover().keep_from_program(tib);
        let Some(paging) = self.alloc_paging_block(tib) else {
            self.shared.mem_mgr.lock_or_recover().free(tib);
            return ERROR_MAX_THRDS_REACHED;
        };
        let free_memory = || self.release_thread_memory(0, tib, paging);
        let (tid, mut vcpu) = {
            let mut table = self.shared.threads.table.lock_or_recover();
            let Some(tid) = table.next_tid() else { drop(table); free_memory(); return ERROR_MAX_THRDS_REACHED };
            let vcpu = match table.take_vcpu() {
                Ok(v) => Ok(v),
                Err(kvm_id) => self.vm.create_vcpu(kvm_id),
            };
            match vcpu {
                Ok(v) => (tid, v),
                Err(_) => { drop(table); free_memory(); return ERROR_MAX_THRDS_REACHED }
            }
        };
        debug!("  [VCPU {vcpu_id}] 16-bit thread {tid} at {pfn_sel:04X}:{pfn_off:04X}, stack {ss_sel:04X}:{sp:04X}");
        let tib2 = tib + TIB2_FROM_TIB;
        let tib_ok = self.guest_write_bytes(tib, &[0u8; THREAD_TIB_SIZE as usize]).is_some()
            && self.guest_write::<u32>(tib.wrapping_add(TIB_EXCHAIN_OFFSET), XCPT_CHAIN_END).is_some()
            && self.guest_write::<u32>(tib.wrapping_add(TIB_PTIB2_OFFSET), tib2).is_some()
            && self.guest_write::<u32>(tib.wrapping_add(TIB_ORDINAL_OFFSET), tid).is_some()
            && self.guest_write::<u32>(tib.wrapping_add(TIB_SELF_OFFSET), tib).is_some()
            && self.guest_write::<u32>(tib.wrapping_add(TIB_PIB_OFFSET), PIB_BASE).is_some()
            && self.guest_write::<u32>(tib2.wrapping_add(TIB2_TID_OFFSET), tid).is_some();
        // The 32-bit thread setup (paging, TSS, GDT / IDT, FPU), then the
        // 16-bit segments.
        self.setup_vcpu_segments_32bit(&mut *vcpu, u64::from(tib), paging);
        let segments_ok = vcpu.get_sregs().is_ok_and(|mut sregs| {
            sregs.cs = cs;
            sregs.ss = ss;
            sregs.ds = ds.clone();
            sregs.es = ds;
            vcpu.set_sregs(&sregs).is_ok()
        });
        let regs = super::vm_backend::GuestRegs {
            rip: u64::from(pfn_off), rsp: u64::from(new_sp), rflags: 2, ..Default::default()
        };
        if !tib_ok || !segments_ok || vcpu.set_regs(&regs).is_err()
            || self.shared.thread_slots.lock_or_recover().acquire_thread().is_err() {
            self.shared.threads.table.lock_or_recover().put_vcpu(vcpu);
            free_memory();
            return ERROR_MAX_THRDS_REACHED;
        }
        // The host thread, before the table records the thread: the host
        // may refuse one (security review 2026-12-08).
        let launch = match self.spawn_guest_thread(tid, tib) {
            Ok(launch) => launch,
            Err(e) => {
                log::warn!("  [VCPU {vcpu_id}] DosCreateThread: the host refused a thread: {e}");
                self.shared.threads.table.lock_or_recover().put_vcpu(vcpu);
                self.shared.thread_slots.lock_or_recover().release_thread();
                free_memory();
                return ERROR_MAX_THRDS_REACHED;
            }
        };
        self.shared.threads.table.lock_or_recover().start(tid, ThreadMemory { stack: 0, tib, paging });
        if p_tid != 0 { let _ = self.guest_write::<u16>(p_tid, tid as u16); }
        launch.run(vcpu);
        NO_ERROR
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Returning from the thread function pops the thunk's address; the
    /// DosExit thunk then finds its own return address and EXIT_THREAD, 0.
    #[test]
    fn a_returning_thread_function_calls_dos_exit_thread() {
        let f = exit_frame();
        assert_eq!((f[0], f[1]), (DOS16_EXIT, NE_THUNK_SELECTOR), "RETF into the DosExit thunk");
        assert_eq!((f[4], f[5]), (0, EXIT_THREAD_16), "exit code (last argument, nearest), then fTerminate");
        assert_eq!(EXIT_FRAME as usize, 2 * f.len());
        assert_eq!(super::super::ne_exec::thunk_offset_16("DOSCALLS", DOS16_EXIT), Some(DOS16_EXIT));
    }

    #[test]
    fn bad_selectors_and_stacks_are_refused() {
        let l = super::super::Loader::new_mock();
        l.set_ldt_tile(0x0003_0000, 0xFFFF, false);
        let sel = ldt_selector(0x0003_0000);
        assert_eq!(l.dos_create_thread16(0, sel, (0, 0), 0, (sel, 0x100)), ERROR_INVALID_PARAMETER, "no code segment");
        assert_eq!(l.dos_create_thread16(0, sel, (sel, 0), 0, (sel, 4)), ERROR_INVALID_PARAMETER, "no room for the frame");
    }

    /// The host refusing the thread fails the call (security review
    /// 2026-12-08): no panic, the TIB and the vCPU back, nothing recorded.
    #[test]
    fn a_thread_the_host_refuses_fails_the_call() {
        use super::super::vcpu::tests::REFUSE_THREAD_SPAWN;
        let l = super::super::Loader::new_mock();
        l.set_ldt_tile(0x0003_0000, 0xFFFF, false);
        l.set_ldt_tile(0x0004_0000, 0xFFFF, true);
        let (data, code) = (ldt_selector(0x0003_0000), ldt_selector(0x0004_0000));
        let before = l.shared.mem_mgr.lock_or_recover().next_free;
        REFUSE_THREAD_SPAWN.with(|r| r.set(true));
        let rc = l.dos_create_thread16(0, data, (code, 0), 0, (data, 0x100));
        assert!(!REFUSE_THREAD_SPAWN.with(|r| r.replace(false)), "the call got as far as the host thread");
        assert_eq!(rc, ERROR_MAX_THRDS_REACHED);
        assert_eq!(l.shared.mem_mgr.lock_or_recover().next_free, before, "the TIB freed");
        let mut table = l.shared.threads.table.lock_or_recover();
        assert_eq!(table.running_count(), 1, "no thread recorded");
        assert!(table.take_vcpu().is_ok(), "the vCPU kept");
    }
}
