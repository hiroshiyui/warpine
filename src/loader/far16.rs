// SPDX-License-Identifier: GPL-3.0-or-later
//
//! The 16-bit calls of 32-bit programs (ADR-0134, ADR-0220).
//!
//! A 32-bit program reaches a 16-bit OS/2 API through its compiler's Far16
//! thunk: it switches to a 16-bit stack and code tile and calls far to the
//! entry point, an INT 3 in Warpine's 16-bit thunk tile
//! ([`thunk_offset_16`]). [`super::Loader::handle_far16_call`] runs the
//! call and `return16` ends it.
//!
//! Provided are the calls 32-bit programs are known to make: `DosGetInfoSeg`,
//! `DosGetVersion` and `DosGetPID` here, `DosSetSigHandler` and
//! `DosFlagProcess` in `far16_signal.rs`, VIO, KBD and MOU in
//! `far16_sub.rs`. Any other ends the program with a report naming it.

use super::constants::*;
use super::vm_backend::VcpuBackend;
use log::warn;

/// The built-in modules with 16-bit entry points: each one's offsets in the
/// 16-bit thunk tile start at its base, below the count of its ordinals.
/// They include modules none of whose calls Warpine provides any more
/// (ADR-0220), so that such a call is reported by its name.
const MODULES_16: [(&str, u32, u32); 10] = [
    ("DOSCALLS", 0, QUECALLS_BASE),
    ("QUECALLS", QUECALLS_BASE, QUECALLS_16),
    ("VIOCALLS", VIOCALLS_BASE, MODULE_ORDINALS),
    ("KBDCALLS", KBDCALLS_BASE, MODULE_ORDINALS),
    ("MOUCALLS", MOUCALLS_BASE, MODULE_ORDINALS),
    ("SESMGR", SESMGR_BASE, MODULE_ORDINALS),
    ("NLS", NLS_BASE, MODULE_ORDINALS),
    ("MSG", MSG_BASE, MODULE_ORDINALS),
    ("PMSHAPI", PMSHAPI16_BASE, PMSHAPI_16),
    ("OS2SM", OS2SM16_BASE, OS2SM_16),
];
/// The thunks of a module with a full range.
const MODULE_ORDINALS: u32 = 1024;

/// The offset in the 16-bit thunk tile of a built-in module's 16-bit entry
/// point `ordinal` (`None`: not a module with 16-bit entry points here, or
/// an ordinal past the module's thunks — code review 2026-12-08: it reached
/// the next module's, another call).
pub(crate) fn thunk_offset_16(module: &str, ordinal: u16) -> Option<u16> {
    // Module names in any case, as OS/2's (bitwiseworks' LIBCN0.DLL
    // imports its 16-bit calls from `doscalls`).
    let (_, base, ordinals) = MODULES_16.iter().find(|(name, ..)| name.eq_ignore_ascii_case(module))?;
    if ordinal == 0 || u32::from(ordinal) >= *ordinals { return None; }
    u16::try_from(base + u32::from(ordinal)).ok()
}

/// The 16-bit entry point at `offset` of the thunk tile, as `MODULE.N`.
pub(crate) fn entry_name_16(offset: u16) -> String {
    let at = u32::from(offset);
    MODULES_16.iter().find(|(_, base, ordinals)| (base + 1..base + ordinals).contains(&at))
        .map_or_else(|| format!("offset 0x{offset:04X} of the 16-bit entry points"),
                     |(module, base, _)| format!("{module}.{}", at - base))
}

/// The arguments of a 16-bit Pascal call at `base` (just above the return
/// address): words, doublewords, and far pointers made flat.
pub(crate) struct Far16Args<'a> {
    pub(crate) loader: &'a super::Loader,
    pub(crate) base: u32,
}

impl Far16Args<'_> {
    pub(crate) fn w(&self, off: u32) -> u16 { self.loader.guest_read::<u16>(self.base.wrapping_add(off)).unwrap_or(0) }
    pub(crate) fn d(&self, off: u32) -> u32 { self.loader.guest_read::<u32>(self.base.wrapping_add(off)).unwrap_or(0) }
    /// A far pointer (offset, then selector); 0:0 is 0.
    pub(crate) fn far(&self, off: u32) -> u32 {
        let (o, s) = (u32::from(self.w(off)), self.w(off + 2));
        if s == 0 && o == 0 { 0 } else { self.loader.gdt_entry_base(s).wrapping_add(o) }
    }
}

impl super::Loader {
    /// The 16-bit thunk tile in a 32-bit process (ADR-0134 addendum): INT 3s
    /// behind an LDT code descriptor, executable and read-only, so that a
    /// Far16 call into a 16-bit API (`far16_target`) reaches the 16-bit
    /// dispatcher. Not when `objects` (base, size) overlap it: then such a
    /// call faults, and the Far16 bypass in `vcpu.rs` skips it.
    pub(crate) fn setup_far16_tile(&self, objects: &[(u32, u32)]) -> bool {
        let (lo, hi) = (FAR16_THUNK_BASE, FAR16_THUNK_BASE + TILE_SIZE);
        if objects.iter().any(|&(b, s)| b < hi && lo < b.saturating_add(s)) {
            warn!("the program's objects cover the 16-bit thunk tile: Far16 calls are skipped");
            self.shared.far16_tile_declined.store(true, std::sync::atomic::Ordering::Relaxed);
            return false;
        }
        if self.guest_write_bytes(FAR16_THUNK_BASE, &vec![0xCC; TILE_SIZE as usize]).is_none() {
            return false;
        }
        self.set_ldt_tile(FAR16_THUNK_BASE, 0xFFFF, true);
        self.protect_objects(&[(FAR16_THUNK_BASE, TILE_SIZE, super::vmem::LX_OBJECT_EXEC)]);
        true
    }

    /// Run the 16-bit call at offset `ordinal` of the thunk tile; `None`
    /// when Warpine does not provide it: only the calls 32-bit programs are
    /// known to make are left (ADR-0220).
    pub(crate) fn handle_far16_call(&self, vcpu: &mut dyn VcpuBackend, vcpu_id: u32, ordinal: u16) -> Option<u32> {
        let (regs, sregs) = (vcpu.get_regs().ok()?, vcpu.get_sregs().ok()?);
        // The stack after CALL FAR: the return IP and CS, then the arguments
        // (Pascal: pushed left to right, the last one nearest the return
        // address). Guest-chosen bases: wrapping, and every read goes
        // through the bounded accessors.
        let base = (sregs.ss.base as u32).wrapping_add(u32::from(regs.rsp as u16)).wrapping_add(4);
        let args = Far16Args { loader: self, base };
        self.far16_doscall(vcpu_id, ordinal, &args)
            .or_else(|| self.far16_signal_call(ordinal, &args))
            .or_else(|| self.far16_sub_call(vcpu_id, u32::from(ordinal), &args))
    }

    /// The information calls of DOSCALLS: `DosGetInfoSeg` (8),
    /// `DosGetVersion` (92) and `DosGetPID` (94).
    fn far16_doscall(&self, vcpu_id: u32, ordinal: u16, a: &Far16Args) -> Option<u32> {
        let written = |p: u32, bytes: &[u8]| {
            if p == 0 || self.guest_write_bytes(p, bytes).is_none() { ERROR_INVALID_PARAMETER } else { NO_ERROR }
        };
        Some(match ordinal {
            // DosGetInfoSeg(pGlobalSeg:far, pLocalSeg:far)
            8 => self.dos_get_info_seg(vcpu_id, a.far(4), a.far(0)),
            // DosGetVersion(pVersion:far): the minor version in the low
            // byte, the major in the high byte, as DosQuerySysInfo reports
            // them (20.45).
            92 => written(a.far(0), &(((OS2_VERSION_MAJOR << 8) | OS2_VERSION_MINOR) as u16).to_le_bytes()),
            // DosGetPID(pPidInfo:far): PIDINFO { pid, tid, pidParent }
            // (USHORTs).
            94 => {
                let info = [self.shared.process_id() as u16, super::threads::tid_of_vcpu(vcpu_id) as u16,
                            self.shared.parent_process_id() as u16];
                written(a.far(0), &info.map(u16::to_le_bytes).concat())
            }
            _ => return None,
        })
    }

    /// The bytes of arguments a 32-bit call `ordinal` pops itself (Pascal:
    /// VIOCALLS, KBDCALLS, MOUCALLS, MSG); 0 for the others.
    pub(crate) fn pascal_pop32(&self, ordinal: u32) -> u64 {
        if (VIOCALLS_BASE..SESMGR_BASE).contains(&ordinal) {
            self.viocalls_arg_bytes(ordinal - VIOCALLS_BASE)
        } else if (KBDCALLS_BASE..VIOCALLS_BASE).contains(&ordinal) {
            self.kbdcalls_arg_bytes(ordinal - KBDCALLS_BASE)
        } else if (MOUCALLS_BASE..PMSHAPI_BASE).contains(&ordinal) {
            self.moucalls_arg_bytes(ordinal - MOUCALLS_BASE)
        } else if (MSG_BASE..MDM_BASE).contains(&ordinal) {
            super::msgcalls::msg_callee_pop(ordinal - MSG_BASE)
        } else {
            0
        }
    }

    /// End 16-bit call `ordinal` with `result`: AX (DX the high word), the
    /// far return address and the Pascal arguments popped, the data
    /// segments reloaded from their descriptors.
    pub(crate) fn return16(&self, vcpu: &mut dyn VcpuBackend, ordinal: u16, result: u32) {
        let Ok(mut regs) = vcpu.get_regs() else { return };
        regs.rax = u64::from(result);
        // A 32-bit result's high word in DX (DX:AX), as 16-bit code reads
        // one; DX is not kept across a call anyway.
        regs.rdx = (regs.rdx & !0xFFFF) | u64::from(result >> 16);
        let Ok(sregs) = vcpu.get_sregs() else { return };
        let ss_base = sregs.ss.base as u32;
        let sp = regs.rsp as u16;
        let ret_ip = self.guest_read::<u16>(ss_base.wrapping_add(u32::from(sp))).unwrap_or(0);
        let ret_cs_sel = self.guest_read::<u16>(ss_base.wrapping_add(u32::from(sp)).wrapping_add(2)).unwrap_or(0);
        // The far return address and, Pascal, the arguments.
        regs.rsp = u64::from(sp.wrapping_add(4).wrapping_add(self.far16_arg_bytes(ordinal)));
        regs.rip = u64::from(ret_ip);
        let _ = vcpu.set_regs(&regs);
        // CS becomes the return code segment, whole from its descriptor
        // (every field, so that VM entry finds a consistent segment on any
        // CPU); the data segment registers come back reloaded.
        let Ok(mut sregs) = vcpu.get_sregs() else { return };
        if let Some(cs) = self.user_code_segment(ret_cs_sel) { sregs.cs = cs; }
        for seg in [&mut sregs.ds, &mut sregs.es, &mut sregs.ss] {
            if let Some(fresh) = self.gdt_segment(seg.selector) { *seg = fresh; }
        }
        let _ = vcpu.set_sregs(&sregs);
    }

    /// The argument bytes a 16-bit call pops (Pascal); 0 for a call Warpine
    /// does not provide, which never returns.
    pub(crate) fn far16_arg_bytes(&self, ordinal: u16) -> u16 {
        if let Some((sub, o)) = super::far16_sub::Sub::of(u32::from(ordinal)) {
            return super::far16_sub::signature(sub, o).map_or(0, super::far16_sub::arg_bytes);
        }
        match ordinal {
            8 => 8,   // DosGetInfoSeg: 4 + 4
            14 => 16, // DosSetSigHandler: 4 + 4 + 4 + 2 + 2
            15 => 8,  // DosFlagProcess: 2 + 2 + 2 + 2
            92 => 4,  // DosGetVersion
            94 => 4,  // DosGetPID
            _ => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Loader, MutexExt};
    use super::super::constants::*;

    #[test]
    fn a_32_bit_call_pops_its_pascal_arguments() {
        let l = Loader::new_mock();
        assert_eq!(l.pascal_pop32(VIOCALLS_BASE + 45), 16, "VioRegister: 4 + 4 + 4 + 4");
        assert_eq!(l.pascal_pop32(VIOCALLS_BASE + 70), 20, "VioGlobalReg");
        assert_eq!(l.pascal_pop32(KBDCALLS_BASE + 8), 12, "KbdRegister");
        assert_eq!(l.pascal_pop32(MOUCALLS_BASE + 24), 12, "MouRegister");
        assert_eq!(l.pascal_pop32(VIOCALLS_BASE + 19), 12, "VioWrtTTY");
        assert_eq!(l.pascal_pop32(300), 0, "DosAllocMem: _System, the caller pops");
    }

    #[test]
    fn a_16_bit_call_pops_its_arguments() {
        let l = Loader::new_mock();
        for (ordinal, bytes) in [(8, 8), (14, 16), (15, 8), (92, 4), (94, 4)] {
            assert_eq!(l.far16_arg_bytes(ordinal), bytes, "DOSCALLS.{ordinal}");
        }
        assert_eq!(l.far16_arg_bytes((VIOCALLS_BASE + 19) as u16), 8, "VioWrtTTY: PCH, USHORT, HVIO");
    }

    /// A vCPU at a 16-bit call: SS:SP at 0:0x1200, the return address there
    /// and `args` above it.
    fn at_a_call(l: &Loader, args: &[u16]) -> super::super::vm_backend::mock::MockVcpu {
        use super::super::vm_backend::{GuestRegs, GuestSegment, GuestSregs};
        for (i, w) in args.iter().enumerate() {
            l.guest_write::<u16>(0x1204 + 2 * i as u32, *w).unwrap();
        }
        let mut vcpu = super::super::vm_backend::mock::MockVcpu::new();
        vcpu.regs = GuestRegs { rsp: 0x1200, ..Default::default() };
        vcpu.sregs = GuestSregs {
            ss: GuestSegment { limit: 0xFFFF, selector: 0x30, type_: 3, present: 1, s: 1, ..Default::default() },
            ..Default::default()
        };
        vcpu
    }

    /// The calls 32-bit programs make are answered; one that only 16-bit
    /// programs made is not, and is named for the report (ADR-0220).
    #[test]
    fn only_the_calls_of_32_bit_programs_are_left() {
        let l = Loader::new_mock();
        let mut vcpu = at_a_call(&l, &[0x3000, 0]);
        assert_eq!(l.handle_far16_call(&mut vcpu, 0, 92), Some(NO_ERROR));
        assert_eq!(l.guest_read::<u16>(0x3000), Some(((OS2_VERSION_MAJOR << 8) | OS2_VERSION_MINOR) as u16));
        assert_eq!(l.handle_far16_call(&mut vcpu, 0, 94), Some(NO_ERROR));
        assert_eq!(l.guest_read::<u16>(0x3000), Some(l.shared.process_id() as u16));
        assert_eq!(l.guest_read::<u16>(0x3002), Some(1), "thread 1");
        let mut vcpu = at_a_call(&l, &[0, 0]);
        assert_eq!(l.handle_far16_call(&mut vcpu, 0, 92), Some(ERROR_INVALID_PARAMETER), "no place for the answer");
        for (module, ordinal) in [("DOSCALLS", 138), ("DOSCALLS", 49), ("QUECALLS", 6), ("NLS", 4), ("PMSHAPI", 38),
                                  ("OS2SM", 1), ("SESMGR", 17), ("MSG", 5), ("VIOCALLS", 999), ("DOSCALLS", 1023)] {
            let at = super::thunk_offset_16(module, ordinal).expect(module);
            assert_eq!(l.handle_far16_call(&mut vcpu, 0, at), None, "{module}.{ordinal}");
            assert_eq!(super::entry_name_16(at), format!("{module}.{ordinal}"));
        }
        assert_eq!(super::entry_name_16(0xFFFF), "offset 0xFFFF of the 16-bit entry points");
    }

    /// thunk_offset_16 must map each known module to the correct thunk offset.
    #[test]
    fn thunk_offsets_of_imports() {
        // DOSCALLS base = 0: ordinal N maps to thunk offset N
        assert_eq!(super::thunk_offset_16("DOSCALLS", 5), Some(5));
        assert_eq!(super::thunk_offset_16("DOSCALLS", 138), Some(138));
        // VIOCALLS base: ordinal 19 maps to VIOCALLS_BASE + 19
        let expected = VIOCALLS_BASE as u16 + 19;
        assert_eq!(super::thunk_offset_16("VIOCALLS", 19), Some(expected));
        // Module names in any case (bitwiseworks' LIBCN0.DLL: `doscalls`).
        assert_eq!(super::thunk_offset_16("doscalls", 14), super::thunk_offset_16("DOSCALLS", 14));
        assert_eq!(super::thunk_offset_16("VioCalls", 19), Some(expected));
        // Code review 2026-12-08: an ordinal past a module's thunks is none
        // of its entry points, not the next module's.
        assert_eq!(super::thunk_offset_16("DOSCALLS", QUECALLS_BASE as u16 + 1), None);
        assert_eq!(super::thunk_offset_16("QUECALLS", QUECALLS_16 as u16), None);
        assert_eq!(super::thunk_offset_16("PMSHAPI", PMSHAPI_16 as u16 + 2), None);
        assert_eq!(super::thunk_offset_16("VIOCALLS", 1024 + 19), None);
        assert_eq!(super::thunk_offset_16("DOSCALLS", 0), None);
    }

    /// VioWrtTTY dispatch: a call to ordinal VIOCALLS_BASE+19 writes to the console
    /// screen buffer.
    #[test]
    fn vio_wrt_tty_writes_to_the_screen() {
        let loader = Loader::new_mock();
        loader.guest_write_bytes(0x3000, b"Hi!").unwrap();
        loader.setup_idt();
        // hvio, cbStr, then the string's far pointer (tile 0).
        let mut vcpu = at_a_call(&loader, &[0, 3, 0x3000, 0x0030]);
        assert_eq!(loader.handle_far16_call(&mut vcpu, 0, (VIOCALLS_BASE + 19) as u16), Some(NO_ERROR));

        // The VioManager screen buffer should contain 'H', 'i', '!'
        let console = loader.shared.console_mgr.lock_or_recover();
        assert_eq!(console.buffer[0].0, 'H', "buffer[0]='H'");
        assert_eq!(console.buffer[1].0, 'i', "buffer[1]='i'");
        assert_eq!(console.buffer[2].0, '!', "buffer[2]='!'");
    }

    /// A built-in module's 16-bit entry point is its offset in the thunk
    /// tile; MOUCALLS is one of them.
    #[test]
    fn sixteen_bit_entry_points_have_thunk_offsets() {
        assert_eq!(super::thunk_offset_16("DOSCALLS", 8), Some(8));
        assert_eq!(super::thunk_offset_16("VIOCALLS", 9), Some((VIOCALLS_BASE + 9) as u16));
        assert_eq!(super::thunk_offset_16("MOUCALLS", 7), Some((MOUCALLS_BASE + 7) as u16));
        assert_eq!(super::thunk_offset_16("PMWIN", 1), None, "no 16-bit entry points here");
    }

}
