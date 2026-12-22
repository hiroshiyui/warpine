// SPDX-License-Identifier: GPL-3.0-or-later

use super::constants::*;
use super::vm_backend::VcpuBackend;
use log::{debug, warn};

/// The offset in the 16-bit thunk tile of a built-in module's 16-bit entry
/// point `ordinal` (`None`: not a module with 16-bit entry points here, or
/// an ordinal past the module's thunks — code review 2026-12-08: it reached
/// the next module's, another call).
pub(crate) fn thunk_offset_16(module: &str, ordinal: u16) -> Option<u16> {
    /// The thunks of a module with a full range.
    const MODULE_ORDINALS: u32 = 1024;
    // Module names in any case, as OS/2's (bitwiseworks' LIBCN0.DLL
    // imports its 16-bit calls from `doscalls`).
    let (base, ordinals) = match module.to_ascii_uppercase().as_str() {
        "DOSCALLS" => (0, QUECALLS_BASE),
        // In the DOSCALLS range, past its 16-bit ordinals (ne_que16.rs).
        "QUECALLS" => (QUECALLS_BASE, QUECALLS_16),
        "VIOCALLS" => (VIOCALLS_BASE, MODULE_ORDINALS),
        "KBDCALLS" => (KBDCALLS_BASE, MODULE_ORDINALS),
        "MOUCALLS" => (MOUCALLS_BASE, MODULE_ORDINALS),
        "SESMGR" => (SESMGR_BASE, MODULE_ORDINALS),
        "NLS" => (NLS_BASE, MODULE_ORDINALS),
        "MSG" => (MSG_BASE, MODULE_ORDINALS),
        "PMSHAPI" => (PMSHAPI16_BASE, PMSHAPI_16),
        "OS2SM" => (OS2SM16_BASE, OS2SM_16),
        _ => return None,
    };
    if ordinal == 0 || u32::from(ordinal) >= ordinals { return None; }
    u16::try_from(base + u32::from(ordinal)).ok()
}

impl super::Loader {
    /// The 16-bit thunk tile in a 32-bit process (ADR-0134 addendum): INT 3s
    /// behind an LDT code descriptor, executable and read-only, so that a
    /// Far16 call into a 16-bit API (`far16_target`) reaches the 16-bit
    /// dispatcher. Not when `objects` (base, size) overlap it: then such a
    /// call faults, and the Far16 bypass in `vcpu.rs` skips it.
    pub(crate) fn setup_far16_tile(&self, objects: &[(u32, u32)]) -> bool {
        let (lo, hi) = (NE_THUNK_BASE, NE_THUNK_BASE + TILE_SIZE);
        if objects.iter().any(|&(b, s)| b < hi && lo < b.saturating_add(s)) {
            warn!("the program's objects cover the 16-bit thunk tile: Far16 calls are skipped");
            self.shared.far16_tile_declined.store(true, std::sync::atomic::Ordering::Relaxed);
            return false;
        }
        if self.guest_write_bytes(NE_THUNK_BASE, &vec![0xCC; TILE_SIZE as usize]).is_none() {
            return false;
        }
        self.set_ldt_tile(NE_THUNK_BASE, 0xFFFF, true);
        self.protect_objects(&[(NE_THUNK_BASE, TILE_SIZE, super::vmem::LX_OBJECT_EXEC)]);
        true
    }

    /// Handle a 16-bit NE API call. Ordinal includes module base offset.
    pub(crate) fn handle_ne_api_call(&self, vcpu: &mut dyn VcpuBackend, vcpu_id: u32, ordinal: u16) -> u32 {
        let regs = vcpu.get_regs().unwrap();
        let sregs = vcpu.get_sregs().unwrap();
        let ss_base = sregs.ss.base as u32;
        let sp = regs.rsp as u16;
        // Stack after CALL FAR: [ret_IP:16] [ret_CS:16] [args...]
        // Args start at SP+4 (Pascal: pushed left-to-right, last arg closest to return addr)
        // Guest-chosen bases: wrapping, and every read goes through the
        // bounded accessors.
        let arg_base = ss_base.wrapping_add(sp as u32).wrapping_add(4);

        // Read a 16-bit word from the argument area
        let read_arg16 = |off: u32| -> u16 {
            self.guest_read::<u16>(arg_base.wrapping_add(off)).unwrap_or(0)
        };
        // Read a far pointer (offset:segment) and convert to flat address
        let read_far_ptr = |off: u32| -> u32 {
            let ptr_off = read_arg16(off) as u32;
            let ptr_seg = read_arg16(off + 2);
            self.gdt_entry_base(ptr_seg).wrapping_add(ptr_off)
        };

        // Dispatch based on module base + ordinal
        // 16-bit DOSCALLS ordinals (0..4095)
        let args = super::ne_file16::NeArgs { loader: self, base: arg_base };
        let que = (ordinal as u32).wrapping_sub(QUECALLS_BASE);
        if que < QUECALLS_16 {
            // QUECALLS (ne_que16.rs).
            self.ne_queue_call(que, &args).unwrap_or(0)
        } else if (ordinal as u32) < KBDCALLS_BASE
            && let Some(rc) = self.ne_file_call(ordinal, &args) {
            rc
        } else if (ordinal as u32) < KBDCALLS_BASE
            && let Some(rc) = self.ne_cp_call(ordinal, &args) {
            rc
        } else if (ordinal as u32) < KBDCALLS_BASE
            && let Some(rc) = self.ne_proc_call(vcpu_id, ordinal, &args) {
            rc
        } else if (ordinal as u32) < KBDCALLS_BASE
            && let Some(rc) = self.ne_sem_call(vcpu_id, ordinal, &args) {
            rc
        } else if (ordinal as u32) < KBDCALLS_BASE
            && let Some(rc) = self.ne_signal_call(ordinal, &args) {
            rc
        } else if (ordinal as u32) < KBDCALLS_BASE
            && let Some(rc) = self.ne_fileinfo_call(ordinal, &args) {
            rc
        } else if (ordinal as u32) < KBDCALLS_BASE
            && let Some(rc) = self.ne_ea_call(ordinal, &args) {
            rc
        } else if (ordinal as u32) < KBDCALLS_BASE
            && let Some(rc) = self.ne_misc_call(ordinal, &args) {
            rc
        } else if (ordinal as u32) < KBDCALLS_BASE {
            match ordinal {
                // DosWrite(hf:16, pBuf:far, cbBuf:16, pcbWritten:far) — Pascal
                // Pushed: hf, pBuf(seg:off), cbBuf, pcbWritten(seg:off)
                // Stack (after ret): [pcbWritten_off:16] [pcbWritten_seg:16] [cbBuf:16] [pBuf_off:16] [pBuf_seg:16] [hf:16]
                138 => {
                    let pcb_written = read_far_ptr(0);
                    let cb_buf = read_arg16(4);
                    let p_buf = read_far_ptr(6);
                    let hf = read_arg16(10);
                    debug!("  16-bit DosWrite(hf={}, buf=0x{:08X}, cb={}, pcb=0x{:08X})",
                        hf, p_buf, cb_buf, pcb_written);
                    let Some(data) = self.guest_read_buffer(p_buf, cb_buf as usize) else {
                        return ERROR_INVALID_PARAMETER;
                    };
                    // The count is checked before anything is written
                    // (ADR-0193 rule 6).
                    if pcb_written != 0 && !self.guest_output_ok(pcb_written, 2) { return ERROR_INVALID_PARAMETER; }
                    match self.write_handle(hf as u32, &data) {
                        Ok(actual) => {
                            if pcb_written != 0 {
                                self.write_out::<u16>(pcb_written, actual as u16);
                            }
                            0
                        }
                        Err(rc) => rc,
                    }
                }
                // DosGetInfoSeg(pGlobalSeg:far, pLocalSeg:far) — ordinal 8
                // Pascal: the last argument (pLocalSeg) is nearest the top.
                8 => {
                    let p_local = read_far_ptr(0);
                    let p_global = read_far_ptr(4);
                    self.dos_get_info_seg(vcpu_id, p_global, p_local)
                }
                // DosAllocSeg(Size, pSel:far, Flags) — ordinal 34 (Pascal:
                // Flags nearest the top).
                34 => self.dos_alloc_seg16(read_arg16(6), read_far_ptr(2), read_arg16(0)),
                // DosAllocShrSeg(Size, pszName:far, pSel:far) — 35.
                35 => self.dos_alloc_shr_seg16(read_arg16(8), read_far_ptr(4), read_far_ptr(0)),
                // DosGetShrSeg(pszName:far, pSel:far) — 36.
                36 => self.dos_get_shr_seg16(read_far_ptr(4), read_far_ptr(0)),
                // DosGiveSeg(Sel, Pid, pRecipientSel:far) — 37.
                37 => self.dos_give_seg16(read_arg16(6), read_arg16(4), read_far_ptr(0)),
                // DosGetSeg(Sel) — 121.
                121 => self.dos_get_seg16(read_arg16(0)),
                // DosReallocSeg(Size, Sel) — 38.
                38 => self.dos_realloc_seg16(read_arg16(2), read_arg16(0)),
                // DosFreeSeg(Sel) — 39.
                39 => self.dos_free_seg16(read_arg16(0)),
                // DosAllocHuge(NumSeg, Size, pSel:far, MaxNumSeg, Flags) — 40.
                40 => self.dos_alloc_huge16(read_arg16(10), read_arg16(8), read_far_ptr(4), read_arg16(2), read_arg16(0)),
                // DosReallocHuge(NumSeg, Size, Sel) — 42.
                42 => self.dos_realloc_huge16(read_arg16(4), read_arg16(2), read_arg16(0)),
                // DosLockSeg(Sel) / DosUnlockSeg(Sel) — 122 / 123.
                122 | 123 => self.dos_lock_seg16(read_arg16(0)),
                // DosSizeSeg(Sel, pSize:far) — 126.
                126 => self.dos_size_seg16(read_arg16(4), read_far_ptr(0)),
                // DosQHandType(hf, pType:far, pFlags:far) — 77: as
                // DosQueryHType, in USHORTs.
                77 => {
                    let (p_flags, p_type, hf) = (read_far_ptr(0), read_far_ptr(4), read_arg16(8));
                    let out_ok = |p: u32| p == 0 || self.guest_output_ok(p, 2);
                    match self.handle_type(u32::from(hf)) {
                        None => ERROR_INVALID_HANDLE,
                        Some(_) if !out_ok(p_type) || !out_ok(p_flags) => ERROR_INVALID_PARAMETER,
                        Some((t, a)) => {
                            if p_type != 0 { self.write_out::<u16>(p_type, t as u16); }
                            if p_flags != 0 { self.write_out::<u16>(p_flags, a as u16); }
                            0
                        }
                    }
                }
                // DosGetCp(Length, pCpList:far, pDataLength:far) — 130: the
                // process's codepage, as DosQueryCp, in USHORTs.
                130 => {
                    let (p_len, p_list, length) = (read_far_ptr(0), read_far_ptr(4), read_arg16(8));
                    let cp = self.shared.active_codepage.load(std::sync::atomic::Ordering::Relaxed) as u16;
                    let list = p_list != 0 && length >= 2;
                    if (list && !self.guest_output_ok(p_list, 2)) || (p_len != 0 && !self.guest_output_ok(p_len, 2)) {
                        return ERROR_INVALID_PARAMETER;
                    }
                    if list { self.write_out::<u16>(p_list, cp); }
                    if p_len != 0 { self.write_out::<u16>(p_len, 2); }
                    0
                }
                // DosGetHugeShift(pShift:far) — ordinal 41: the selectors of
                // a huge block are (1 << shift) apart; Warpine's tiles are
                // consecutive GDT entries, 8 apart.
                41 => {
                    let p = read_far_ptr(0);
                    if p == 0 || self.guest_write::<u16>(p, HUGE_SHIFT_16).is_none() { ERROR_INVALID_PARAMETER } else { 0 }
                }
                // DosGetMachineMode(pMode:far) — ordinal 49: 1, OS/2 mode.
                49 => {
                    let p = read_far_ptr(0);
                    if p == 0 || self.guest_write::<u8>(p, MACHINE_MODE_OS2).is_none() { ERROR_INVALID_PARAMETER } else { 0 }
                }
                // DosGetVersion(pVersion:far) — ordinal 92: the minor
                // version in the low byte, the major in the high byte, as
                // DosQuerySysInfo reports them (20.45).
                92 => {
                    let p = read_far_ptr(0);
                    let v = ((OS2_VERSION_MAJOR << 8) | OS2_VERSION_MINOR) as u16;
                    if p == 0 || self.guest_write::<u16>(p, v).is_none() { ERROR_INVALID_PARAMETER } else { 0 }
                }
                // DosGetPID — ordinal 92
                // DosGetPID(pPidInfo:far) — ordinal 94: PIDINFO { pid, tid,
                // pidParent } (USHORTs).
                94 => {
                    let p = read_far_ptr(0);
                    let info = [self.shared.process_id() as u16, super::threads::tid_of_vcpu(vcpu_id) as u16,
                                self.shared.parent_process_id() as u16];
                    let bytes: Vec<u8> = info.iter().flat_map(|v| v.to_le_bytes()).collect();
                    if p == 0 || self.guest_write_bytes(p, &bytes).is_none() { ERROR_INVALID_PARAMETER } else { 0 }
                }
                // DosGetEnv — ordinal 91
                91 => {
                    // Returns environment selector and command line offset
                    // Pascal: DosGetEnv(pEnvSel:far, pCmdOffset:far)
                    let p_cmd_offset = read_far_ptr(0);
                    let p_env_sel = read_far_ptr(4);
                    debug!("  16-bit DosGetEnv(pEnvSel=0x{:08X}, pCmdOffset=0x{:08X})", p_env_sel, p_cmd_offset);
                    let (sel, offset) = self.environment16();
                    let written = p_env_sel != 0 && p_cmd_offset != 0
                        && self.guest_write::<u16>(p_env_sel, sel).is_some()
                        && self.guest_write::<u16>(p_cmd_offset, offset).is_some();
                    // ERROR_INVALID_ACCESS for an output it cannot write
                    // (EDM/2's DosGetEnv lists 0 and 12).
                    if written { 0 } else { ERROR_INVALID_ACCESS }
                }
                _ => {
                    warn!("  [VCPU {}] Unimplemented 16-bit DOSCALLS ordinal {}", vcpu_id, ordinal);
                    0
                }
            }
        } else if (ordinal as u32).wrapping_sub(PMSHAPI16_BASE) < PMSHAPI_16 {
            // PMSHAPI (ne_shell16.rs).
            self.ne_shell_call(vcpu_id, ordinal as u32 - PMSHAPI16_BASE, &args).unwrap_or(0)
        } else if (ordinal as u32).wrapping_sub(OS2SM16_BASE) < OS2SM_16 {
            // OS2SM, 1.x's switch list: its calls are PMSHAPI's.
            super::ne_shell16::os2sm_ordinal(ordinal as u32 - OS2SM16_BASE)
                .and_then(|o| self.ne_shell_call(vcpu_id, o, &args)).unwrap_or(0)
        } else if let Some(rc) = self.ne_sub_call(vcpu_id, u32::from(ordinal), &args) {
            // VIOCALLS / KBDCALLS / MOUCALLS (ne_sub16.rs).
            rc
        } else if (ordinal as u32) >= NLS_BASE && (ordinal as u32) < NLS_BASE + 1024 {
            let nls_ord = (ordinal as u32) - NLS_BASE;
            if let Some(rc) = self.ne_nls_call(nls_ord, &args) { return rc; }
            match nls_ord {
                // DosGetDBCSEv(Length, pCountry:far, pBuf:far) — NLS 4: the
                // 16-bit COUNTRYCODE is two USHORTs (country, codepage; 0:
                // the process's).
                4 => {
                    let p_buf = read_far_ptr(0);
                    let p_country = read_far_ptr(4);
                    let length = read_arg16(8);
                    let given = if p_country != 0 { self.guest_read::<u16>(p_country.wrapping_add(2)).unwrap_or(0) } else { 0 };
                    let cp = if given != 0 { u32::from(given) } else { self.shared.active_codepage.load(std::sync::atomic::Ordering::Relaxed) };
                    if p_buf == 0 { ERROR_INVALID_PARAMETER } else { self.dbcs_env_for(u32::from(length), cp, p_buf) }
                }
                _ => {
                    warn!("  [VCPU {}] Unimplemented 16-bit NLS ordinal {}", vcpu_id, nls_ord);
                    0
                }
            }
        } else {
            warn!("  [VCPU {}] Unimplemented 16-bit API: {}.{}", vcpu_id,
                super::api_trace::module_for_ordinal(u32::from(ordinal)), ordinal);
            0
        }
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
    /// segments reloaded (a call may have resized their segment).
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
        regs.rsp = u64::from(sp.wrapping_add(4).wrapping_add(self.ne_api_arg_bytes(ordinal)));
        regs.rip = u64::from(ret_ip);
        let _ = vcpu.set_regs(&regs);
        // CS becomes the return code segment, whole from its descriptor
        // (every field, so that VM entry finds a consistent segment on any
        // CPU); the data segment registers come back reloaded, as OS/2's
        // call path restores them (DosReallocSeg on DGROUP).
        let Ok(mut sregs) = vcpu.get_sregs() else { return };
        if let Some(cs) = self.user_code_segment(ret_cs_sel) { sregs.cs = cs; }
        for seg in [&mut sregs.ds, &mut sregs.es, &mut sregs.ss] {
            if let Some(fresh) = self.gdt_segment(seg.selector) { *seg = fresh; }
        }
        let _ = vcpu.set_sregs(&sregs);
    }

    /// Return the number of argument bytes for Pascal callee cleanup of a 16-bit API.
    pub(crate) fn ne_api_arg_bytes(&self, ordinal: u16) -> u16 {
        let que_ord = (ordinal as u32).wrapping_sub(QUECALLS_BASE);
        if que_ord < QUECALLS_16 {
            // QUECALLS (ne_que16.rs).
            match que_ord {
                1 => 26,         // DosReadQueue: 2 + 4 + 4 + 4 + 2 + 2 + 4 + 4
                2 | 3 => 2,      // DosPurgeQueue / DosCloseQueue: HQUEUE
                4 => 6,          // DosQueryQueue: 2 + 4
                5 => 28,         // DosPeekQueue: 2 + 4 + 4 + 4 + 4 + 2 + 4 + 4
                6 => 12,         // DosWriteQueue: 2 + 2 + 2 + 4 + 2
                7 => 12,         // DosOpenQueue: 4 + 4 + 4
                8 => 10,         // DosCreateQueue: 4 + 2 + 4
                _ => 0,
            }
        } else if (ordinal as u32) < KBDCALLS_BASE {
            match ordinal {
                8 => 8,    // DosGetInfoSeg: 4 + 4
                34 => 8,   // DosAllocSeg: Size + pSel:far + Flags
                35 => 10,  // DosAllocShrSeg: Size + pszName:far + pSel:far
                36 => 8,   // DosGetShrSeg: pszName:far + pSel:far
                37 => 8,   // DosGiveSeg: Sel + Pid + pRecipientSel:far
                121 => 2,  // DosGetSeg: Sel
                38 => 4,   // DosReallocSeg: Size + Sel
                39 => 2,   // DosFreeSeg: Sel
                40 => 12,  // DosAllocHuge: NumSeg + Size + pSel:far + MaxNumSeg + Flags
                42 => 6,   // DosReallocHuge: NumSeg + Size + Sel
                122 | 123 => 2, // DosLockSeg / DosUnlockSeg: Sel
                126 => 6,  // DosSizeSeg: Sel + pSize:far
                57 => 8,   // DosChDir: PSZ + ULONG (ne_file16.rs)
                58 => 12,  // DosChgFilePtr: HFILE + LONG + USHORT + PULONG
                59 => 2,   // DosClose: HFILE
                60 => 8,   // DosDelete: PSZ + ULONG
                63 => 2,   // DosFindClose: HDIR
                64 => 24,  // DosFindFirst: PSZ + PHDIR + USHORT + PFILEFINDBUF + USHORT + PUSHORT + ULONG
                65 => 12,  // DosFindNext: HDIR + PFILEFINDBUF + USHORT + PUSHORT
                66 => 8,   // DosMkDir: PSZ + ULONG
                67 => 12,  // DosMove: PSZ + PSZ + ULONG
                68 => 6,   // DosNewSize: HFILE + ULONG
                70 => 26,  // DosOpen: PSZ + PHFILE + PUSHORT + ULONG + 3 USHORT + ULONG
                71 => 10,  // DosQCurDir: USHORT + PBYTE + PUSHORT
                72 => 8,   // DosQCurDisk: PUSHORT + PULONG
                74 => 10,  // DosQFileInfo: HFILE + USHORT + PBYTE + USHORT
                75 => 12,  // DosQFileMode: PSZ + PUSHORT + ULONG
                80 => 8,   // DosRmDir: PSZ + ULONG
                81 => 2,   // DosSelectDisk: USHORT
                137 => 12, // DosRead: HFILE + PVOID + USHORT + PUSHORT
                77 => 10,  // DosQHandType: hf + pType:far + pFlags:far
                130 => 10, // DosGetCp: Length + pCpList:far + pDataLength:far
                41 => 4,   // DosGetHugeShift: pShift:far
                49 => 4,   // DosGetMachineMode: pMode:far
                91 => 8,   // DosGetEnv: pEnvSel:far + pCmdOffset:far
                92 => 4,   // DosGetVersion: pVersion:far
                94 => 4,   // DosGetPID: pPidInfo:far
                138 => 12, // DosWrite: 2 + 4 + 2 + 4
                // ne_proc16.rs
                2 => 14,         // DosCwait: 2 + 2 + 4 + 4 + 2
                3 | 6 => 0,      // DosEnterCritSec / DosExitCritSec
                9 => 8,          // DosGetPrty: 2 + 4 + 2
                10 => 4,         // DosKillProcess: 2 + 2
                11 => 8,         // DosSetPrty: 2 + 2 + 2 + 2
                26 | 27 => 2,    // DosResumeThread / DosSuspendThread: TID
                28 | 33 => 4,    // DosSetDateTime / DosGetDateTime: PDATETIME
                32 => 4,         // DosSleep: ULONG
                50 => 4,         // DosBeep: 2 + 2
                120 => 2,        // DosError: USHORT
                127 => 4,        // DosMemAvail: PULONG
                139 => 14,       // DosErrClass: 2 + 4 + 4 + 4
                144 => 24,       // DosExecPgm: 4 + 2 + 2 + 4 + 4 + 4 + 4
                156 => 6,        // DosGetPPID: 2 + 4
                166 => 8,        // DosQSysInfo: 2 + 4 + 2
                // sem16.rs
                143 | 141 | 23 => 4,      // DosSemSet / DosSemClear / DosCloseSem: HSEM
                142 | 574 | 20 | 140 => 8, // DosSemWait / DosPMSemWait / DosSemSetWait / DosSemRequest: HSEM + LONG
                22 | 575 => 12,          // DosMuxSemWait / DosPMMuxSemWait: 4 + 4 + LONG
                24 => 10,                // DosCreateSem: 2 + 4 + 4
                25 => 8,                 // DosOpenSem: 4 + 4
                161 => 8,                // DosFSRamSemRequest: 4 + LONG
                162 => 4,                // DosFSRamSemClear: 4
                29 | 30 => 12,           // DosTimerAsync / DosTimerStart: ULONG + HSEM + 4
                31 => 2,                 // DosTimerStop: HTIMER
                // ne_signal16.rs
                14 => 16,                // DosSetSigHandler: 4 + 4 + 4 + 2 + 2
                15 => 8,                 // DosFlagProcess: 2 + 2 + 2 + 2
                // ne_fileinfo16.rs
                61 | 73 => 6,            // DosDupHandle / DosQFHandState: HFILE + far pointer
                56 | 85 | 86 => 2,       // DosBufReset / DosSetMaxFH / DosSetVerify
                82 => 4,                 // DosSetFHandState: 2 + 2
                78 => 4,                 // DosQVerify: PUSHORT
                76 | 97 => 10,           // DosQFSInfo / DosSetFSInfo: 2 + 2 + 4 + 2
                98 => 16,                // DosQPathInfo: 4 + 2 + 4 + 2 + 4
                104 => 18,               // DosSetPathInfo: 4 + 2 + 4 + 2 + 2 + 4
                83 | 84 | 62 | 16 => 10, // DosSetFileInfo / DosSetFileMode / DosFileLocks / DosMakePipe
                201 => 14,               // DosCopy: 4 + 4 + 2 + 4
                191 | 151 => 16,         // DosEditName / DosSearchPath: 2 + 4 + 4 + 4 + 2
                152 => 8,                // DosScanEnv: 4 + 4
                // ne_ea16.rs
                95 => 30,                // DosOpen2: 4 + 4 + 4 + 4 + 2 + 2 + 2 + 4 + 4
                185 => 12,               // DosMkDir2: 4 + 4 + 4
                184 => 26,               // DosFindFirst2: 4 + 4 + 2 + 4 + 2 + 4 + 2 + 4
                204 => 30,               // DosEnumAttribute: 2 + 4 + 4 + 4 + 4 + 4 + 4 + 4
                // ne_misc16.rs
                149 | 150 => 20,         // DosReadAsync / DosWriteAsync: 2 + 4 + 4 + 4 + 2 + 4
                146 | 148 => 6,          // DosSubSet / DosSubFree: 2 + 2 + 2
                147 => 8,                // DosSubAlloc: 2 + 4 + 2
                186 => 12,               // DosFileIO: 2 + 4 + 2 + 4
                53 => 14,                // DosDevIOCtl: 4 + 4 + 2 + 2 + 2
                99 => 18,                // DosDevIOCtl2: 4 + 2 + 4 + 2 + 2 + 2 + 2
                52 => 8,                 // DosDevConfig: 4 + 2 + 2
                129 => 14,               // DosPhysicalDisk: 2 + 4 + 2 + 4 + 2
                182 | 181 => 20,         // DosQFSAttach / DosFSAttach
                183 => 34,               // DosFSCtl
                89 => 10,                // DosSetVec: 2 + 4 + 4
                160 => 2,                // DosR2StackRealloc: USHORT
                153 | 164 => 4,          // DosSetCp / DosSetProcCp: 2 + 2 (ne_que16.rs)
                _ => 0,    // Unknown
            }
        } else if (ordinal as u32).wrapping_sub(OS2SM16_BASE) < OS2SM_16 {
            // OS2SM: as PMSHAPI's call.
            super::ne_shell16::os2sm_ordinal(ordinal as u32 - OS2SM16_BASE)
                .map_or(0, |o| self.ne_api_arg_bytes((PMSHAPI16_BASE + o) as u16))
        } else if (ordinal as u32).wrapping_sub(PMSHAPI16_BASE) < PMSHAPI_16 {
            let shell_ord = ordinal as u32 - PMSHAPI16_BASE;
            // PMSHAPI (ne_shell16.rs).
            match shell_ord {
                2 | 32 => 14,            // WinQueryProfileInt / PrfQueryProfileInt
                3 => 22,                 // WinQueryProfileString: 4 + 4 + 4 + 4 + 4 + 2
                4 | 5 | 34 | 35 => 16,   // the write-string and size calls: 4 × 4
                6 | 36 | 37 => 20,       // WinQueryProfileData, PrfQueryProfileData / WriteProfileData
                7 => 18,                 // WinWriteProfileData: 4 + 4 + 4 + 4 + 2
                33 => 24,                // PrfQueryProfileString: 6 × 4
                38 | 42 | 43 | 46 | 49 | 56 => 8, // two 32-bit or far arguments
                39 | 48 | 68 | 69 => 4,  // one
                57 => 6,                 // WinQuerySwitchHandle: 4 + 2
                67 => 10,                // WinQuerySwitchList: 4 + 4 + 2
                _ => 0,
            }
        } else if let Some(sig) = super::ne_sub16::Sub::of(u32::from(ordinal))
            .and_then(|(sub, o)| super::ne_sub16::signature(sub, o)) {
            // VIOCALLS / KBDCALLS / MOUCALLS: their signatures (ne_sub16.rs).
            super::ne_sub16::arg_bytes(sig)
        } else if (ordinal as u32) >= NLS_BASE && (ordinal as u32) < NLS_BASE + 1024 {
            let nls_ord = ordinal as u32 - NLS_BASE;
            match nls_ord {
                4 => 10,  // DosGetDBCSEv: Length + pCountry:far + pBuf:far
                1 => 10,      // DosCaseMap: 2 + 4 + 4 (ne_que16.rs)
                2 | 3 => 14,  // DosGetCollate / DosGetCtryInfo: 2 + 4 + 4 + 4
                _ => 0,
            }
        } else {
            0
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

    /// ne_api_arg_bytes must return the correct Pascal callee-cleanup byte counts
    /// for all ordinals exercised by ne_hello.exe.
    #[test]
    fn ne_api_arg_bytes_known_ordinals() {
        let loader = Loader::new_mock();
        assert_eq!(loader.ne_api_arg_bytes(138), 12, "DosWrite: hf(2)+pBuf(4)+cb(2)+pcb(4)");
        // Open Watcom's import library: 41 DosGetHugeShift, 49
        // DosGetMachineMode, 91 DosGetEnv, 92 DosGetVersion, 94 DosGetPID.
        assert_eq!(loader.ne_api_arg_bytes(41),  4,  "DosGetHugeShift");
        assert_eq!(loader.ne_api_arg_bytes(49),  4,  "DosGetMachineMode");
        assert_eq!(loader.ne_api_arg_bytes(91),  8,  "DosGetEnv");
        assert_eq!(loader.ne_api_arg_bytes(92),  4,  "DosGetVersion");
        assert_eq!(loader.ne_api_arg_bytes(94),  4,  "DosGetPID");
        // VioWrtTTY at VIOCALLS_BASE+19
        let vio_ord = (VIOCALLS_BASE + 19) as u16;
        assert_eq!(loader.ne_api_arg_bytes(vio_ord), 8,
            "VioWrtTTY: hvio(2)+cbStr(2)+pszStr_off(2)+pszStr_seg(2)");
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
    fn ne_vio_wrt_tty_writes_to_screen() {
        use super::super::vm_backend::mock::MockVcpu;
        use super::super::vm_backend::{GuestSegment, GuestSregs, GuestRegs};

        let loader = Loader::new_mock();
        // Write test string into guest memory at flat 0x3000.
        let msg = b"Hi!";
        for (i, &b) in msg.iter().enumerate() {
            loader.guest_write::<u8>(0x3000 + i as u32, b).unwrap();
        }
        // Set up the full GDT so gdt_entry_base works.
        loader.setup_idt();

        // Build mock call frame at SS_base=0, SP=0x200.
        // Stack after CALL FAR: [ret_IP:2][ret_CS:2][hvio:2][cbStr:2][str_off:2][str_seg:2]
        let sp: u32 = 0x200;
        loader.guest_write::<u16>(sp, 0x0050u16).unwrap();      // ret IP
        loader.guest_write::<u16>(sp.wrapping_add(2), 0x00B0u16).unwrap();  // ret CS
        loader.guest_write::<u16>(sp.wrapping_add(4), 0u16).unwrap();       // hvio
        loader.guest_write::<u16>(sp.wrapping_add(6), 3u16).unwrap();       // cbStr = 3
        // String is at flat 0x3000; tile 0, selector 0x30, offset 0x3000
        loader.guest_write::<u16>(sp.wrapping_add(8), 0x3000u16).unwrap();  // pszStr offset
        loader.guest_write::<u16>(sp.wrapping_add(10), 0x0030u16).unwrap(); // pszStr segment (tile 0)

        let mut vcpu = MockVcpu::new();
        vcpu.regs = GuestRegs { rsp: 0x200, ..Default::default() };
        vcpu.sregs = GuestSregs {
            ss: GuestSegment {
                base: 0, limit: 0xFFFF, selector: 0x30,
                type_: 3, present: 1, dpl: 0, db: 0, s: 1, l: 0, g: 0, avl: 0, unusable: 0,
            },
            ..Default::default()
        };

        let vio_ord = (VIOCALLS_BASE + 19) as u16;
        loader.handle_ne_api_call(&mut vcpu, 0, vio_ord);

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
