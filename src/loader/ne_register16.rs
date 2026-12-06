// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Registered VIO / KBD / MOU subsystems of 16-bit programs (ADR-0137):
//! `VioRegister` / `VioDeRegister`, `KbdRegister` / `KbdDeRegister`,
//! `MouRegister` / `MouDeRegister` route the calls their masks name to a
//! replacement routine in a 16-bit DLL; `VioGlobalReg` is refused.
//!
//! A routed call reaches the replacement routine as the reference pages
//! describe the VIO and mouse routers (EDM/2's `VioRegister`,
//! `MouRegister`): the program's frame (its arguments and far return
//! address) stays, and four values are pushed on it — the function's index
//! (a word), a near pointer (a word), the caller's DS (a word) and a far
//! return address into the router — before a far call to the routine. The
//! routine returns with the stack as it got it; AX = 0 returns 0 to the
//! program, AX = -1 runs Warpine's own call (the base subsystem) and
//! returns its result, any other AX is returned as the call's error. The
//! router's return address is `REGISTER_RETURN` in the thunk tile.
//!
//! Warpine's own (unverified, ADR-0137): the near pointer is 0 (Warpine's
//! router has no near code); a keyboard routine is called as the VIO and
//! mouse ones are, its index the function's bit in the mask (the KBD page
//! describes neither); the calls a replacement routine makes itself, on
//! its thread, go to the base subsystem; a registration is the process's
//! (OS/2: the session's), and loads its module as `DosLoadModule` does;
//! a module that cannot load is that error, an entry it lacks
//! `ERROR_PROC_NOT_FOUND`; only the calls Warpine's 16-bit dispatcher has
//! (`ne_sub16.rs`) are routed; 32-bit programs' registrations are not
//! routed.

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::ne_file16::NeArgs;
use super::ne_sub16::Sub;
use super::vm_backend::VcpuBackend;
use std::cell::{Cell, RefCell};

/// The router's return spot in the thunk tile.
pub(crate) const REGISTER_RETURN: u16 = 4092;

pub(crate) const ERROR_VIO_INVALID_MASK: u32 = 349;
pub(crate) const ERROR_VIO_INVALID_ASCIIZ: u32 = 403;
pub(crate) const ERROR_VIO_DEREGISTER: u32 = 404;
pub(crate) const ERROR_VIO_REGISTER: u32 = 426;
pub(crate) const ERROR_KBD_INVALID_ASCIIZ: u32 = 408;
pub(crate) const ERROR_KBD_INVALID_MASK: u32 = 409;
pub(crate) const ERROR_KBD_REGISTER: u32 = 410;
pub(crate) const ERROR_KBD_DEREGISTER: u32 = 411;
const ERROR_PROC_NOT_FOUND: u32 = 127;
/// The longest module and entry names, NUL included.
const MODULE_NAME_MAX: u32 = 9;
const ENTRY_NAME_MAX: u32 = 33;
/// `VioRegister`'s second mask: bits 0–8.
const VIO_MASK2: u32 = 0x1FF;
/// `KbdRegister`'s mask: bits 0–14.
const KBD_MASK: u32 = 0x7FFF;
/// The return value that passes a call on to the base subsystem.
const PASS_ON: u16 = 0xFFFF;

/// VIOCALLS ordinal → (mask, bit, index), from the `VioRegister` page's
/// tables (mask 0 is FunctionMask1, 1 is FunctionMask2).
const VIO_ROUTES: [(u16, u8, u8, u16); 41] = [
    (9, 0, 0, 3),    // VioGetCurPos
    (27, 0, 1, 4),   // VioGetCurType
    (21, 0, 2, 5),   // VioGetMode
    (31, 0, 3, 1),   // VioGetBuf
    (2, 0, 4, 0),    // VioGetPhysBuf
    (15, 0, 5, 6),   // VioSetCurPos
    (32, 0, 6, 7),   // VioSetCurType
    (22, 0, 7, 8),   // VioSetMode
    (43, 0, 8, 2),   // VioShowBuf
    (30, 0, 9, 9),   // VioReadCharStr
    (24, 0, 10, 10), // VioReadCellStr
    (53, 0, 11, 11), // VioWrtNChar
    (26, 0, 12, 12), // VioWrtNAttr
    (52, 0, 13, 13), // VioWrtNCell
    (19, 0, 14, 17), // VioWrtTTY
    (13, 0, 15, 14), // VioWrtCharStr
    (48, 0, 16, 15), // VioWrtCharStrAtt
    (10, 0, 17, 16), // VioWrtCellStr
    (7, 0, 18, 18),  // VioScrollUp
    (47, 0, 19, 19), // VioScrollDn
    (44, 0, 20, 20), // VioScrollLf
    (12, 0, 21, 21), // VioScrollRt
    (5, 0, 22, 22),  // VioSetAnsi
    (3, 0, 23, 23),  // VioGetAnsi
    (8, 0, 24, 24),  // VioPrtSc
    (23, 0, 25, 25), // VioScrLock
    (18, 0, 26, 26), // VioScrUnLock
    (25, 0, 27, 27), // VioSavRedrawWait
    (28, 0, 28, 28), // VioSavRedrawUndo
    (11, 0, 29, 29), // VioPopUp
    (1, 0, 30, 30),  // VioEndPopUp
    (50, 0, 31, 31), // VioPrtScToggle
    (37, 1, 0, 32),  // VioModeWait
    (35, 1, 1, 33),  // VioModeUndo
    (29, 1, 2, 34),  // VioGetFont
    (46, 1, 3, 35),  // VioGetConfig
    (42, 1, 4, 36),  // VioSetCp
    (40, 1, 5, 37),  // VioGetCp
    (33, 1, 6, 38),  // VioSetFont
    (49, 1, 7, 39),  // VioGetState
    (51, 1, 8, 40),  // VioSetState
];

/// KBDCALLS ordinal → bit (`KbdRegister`'s mask).
const KBD_ROUTES: [(u16, u8); 15] = [
    (4, 0),   // KbdCharIn
    (22, 1),  // KbdPeek
    (13, 2),  // KbdFlushBuffer
    (10, 3),  // KbdGetStatus
    (11, 4),  // KbdSetStatus
    (9, 5),   // KbdStringIn
    (23, 6),  // KbdOpen
    (17, 7),  // KbdClose
    (12, 8),  // KbdGetFocus
    (18, 9),  // KbdFreeFocus
    (3, 10),  // KbdGetCp
    (5, 11),  // KbdSetCp
    (14, 12), // KbdXlate
    (1, 13),  // KbdSetCustXt
    (24, 14), // KbdGetHWId
];

/// MOUCALLS ordinal → function code (`MouRegister`'s table; its bit).
const MOU_ROUTES: [(u16, u8); 21] = [
    (8, 0x00),  // MouGetNumButtons
    (3, 0x01),  // MouGetNumMickeys
    (22, 0x02), // MouGetDevStatus
    (13, 0x03), // MouGetNumQueEl
    (20, 0x04), // MouReadEventQue
    (6, 0x05),  // MouGetScaleFact
    (15, 0x06), // MouGetEventMask
    (11, 0x07), // MouSetScaleFact
    (16, 0x08), // MouSetEventMask
    (4, 0x09),  // MouGetHotKey
    (10, 0x0A), // MouSetHotKey
    (17, 0x0B), // MouOpen
    (9, 0x0C),  // MouClose
    (1, 0x0D),  // MouGetPtrShape
    (2, 0x0E),  // MouSetPtrShape
    (26, 0x0F), // MouDrawPtr
    (18, 0x10), // MouRemovePtr
    (19, 0x11), // MouGetPtrPos
    (21, 0x12), // MouSetPtrPos
    (27, 0x13), // MouInitReal
    (7, 0x14),  // MouFlushQue
];

/// Where a subsystem's call `ord` is in the registration masks: (mask,
/// bit, index), `None` for a call that cannot be registered.
pub(crate) fn route_of(sub: Sub, ord: u16) -> Option<(usize, u8, u16)> {
    match sub {
        Sub::Vio => VIO_ROUTES.iter().find(|r| r.0 == ord).map(|r| (usize::from(r.1), r.2, r.3)),
        Sub::Kbd => KBD_ROUTES.iter().find(|r| r.0 == ord).map(|r| (0, r.1, u16::from(r.1))),
        Sub::Mou => MOU_ROUTES.iter().find(|r| r.0 == ord).map(|r| (0, r.1, u16::from(r.1))),
    }
}

/// A registered subsystem: its routine and masks.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Registration16 {
    entry: (u16, u16),
    masks: [u32; 2],
}

impl Registration16 {
    fn covers(&self, mask: usize, bit: u8) -> bool {
        self.masks[mask] & (1 << bit) != 0
    }
}

/// The process's registered subsystems (VIO, KBD, MOU).
#[derive(Debug, Default)]
pub(crate) struct Reg16State {
    subs: [Option<Registration16>; 3],
}

fn slot(sub: Sub) -> usize {
    match sub { Sub::Vio => 0, Sub::Kbd => 1, Sub::Mou => 2 }
}

thread_local! {
    /// Routed calls whose replacement routine runs on this thread.
    static ROUTED: RefCell<Vec<(u16, Option<super::ne_signal16::Saved>)>> = const { RefCell::new(Vec::new()) };
    /// This thread's 16-bit stack (a tile; 0: none yet), for 16-bit code
    /// a 32-bit thread calls (ADR-0137 addendum).
    static STACK16: Cell<u32> = const { Cell::new(0) };
    /// The next call at the thunk is the base subsystem's (passed on).
    static BYPASS: Cell<bool> = const { Cell::new(false) };
}

impl super::Loader {
    /// The registration calls of a 16-bit program; `None` for other calls.
    pub(crate) fn ne_register_call(&self, vcpu_id: u32, sub: Sub, ord: u16, a: &NeArgs) -> Option<u32> {
        // (module, entry, mask1, mask2) by each call's arguments.
        let args = match (sub, ord) {
            (Sub::Vio, 45) => (a.far(12), a.far(8), a.d(4), a.d(0)),
            (Sub::Kbd, 8) | (Sub::Mou, 24) => (a.far(8), a.far(4), a.d(0), 0),
            _ => (0, 0, 0, 0),
        };
        self.register_call(sub, ord, args, &|| self.ne_sub_base(vcpu_id, sub, ord, a))
    }

    /// A 32-bit program's `MouRegister` / `MouDeRegister` (ADR-0137
    /// addendum): the mouse manager's check, then the routine; its Pascal
    /// arguments on the stack above the return address. `None` for other
    /// calls (`VioRegister` and `KbdRegister` are in their dispatchers).
    pub(crate) fn register_call32(&self, vcpu: &dyn VcpuBackend, ordinal: u32) -> Option<u32> {
        let (sub, ord) = Sub::of(ordinal)?;
        if !matches!((sub, ord), (Sub::Mou, 24 | 14)) { return None; }
        let esp = vcpu.get_regs().ok()?.rsp as u32;
        let read = |o: u64| self.guest_read::<u32>(esp.wrapping_add(o as u32)).unwrap_or(0);
        let args = if ord == 24 { (read(12), read(8), read(4), 0) } else { (0, 0, 0, 0) };
        self.register_call(sub, ord, args, &|| Some(self.moucalls_with(u32::from(ord), &read)))
    }

    /// A registration call with its (module, entry, mask1, mask2); `base`
    /// runs the mouse manager's own check (`MouRegister`, `MouDeRegister`).
    pub(crate) fn register_call(&self, sub: Sub, ord: u16, (module, entry, m1, m2): (u32, u32, u32, u32), base: &dyn Fn() -> Option<u32>) -> Option<u32> {
        let rc = match (sub, ord) {
            // VioRegister(PSZ module, PSZ entry, ULONG mask1, ULONG mask2)
            (Sub::Vio, 45) => {
                if !self.fits16(module, MODULE_NAME_MAX) || !self.fits16(entry, ENTRY_NAME_MAX) {
                    ERROR_VIO_INVALID_ASCIIZ
                } else if (m1 == 0 && m2 == 0) || m2 & !VIO_MASK2 != 0 {
                    ERROR_VIO_INVALID_MASK
                } else if self.shared.reg16.lock_or_recover().subs[0].is_some() {
                    ERROR_VIO_REGISTER
                } else {
                    self.register16(Sub::Vio, module, entry, [m1, m2])
                }
            }
            // VioDeRegister()
            (Sub::Vio, 6) => if self.shared.reg16.lock_or_recover().subs[0].take().is_some() { NO_ERROR } else { ERROR_VIO_DEREGISTER },
            // VioGlobalReg(…): only during system initialization.
            (Sub::Vio, 70) => ERROR_VIO_REGISTER,
            // KbdRegister(PSZ module, PSZ entry, ULONG mask)
            (Sub::Kbd, 8) => {
                if !self.fits16(module, MODULE_NAME_MAX) || !self.fits16(entry, ENTRY_NAME_MAX) {
                    ERROR_KBD_INVALID_ASCIIZ
                } else if m1 == 0 || m1 & !KBD_MASK != 0 {
                    ERROR_KBD_INVALID_MASK
                } else if self.shared.reg16.lock_or_recover().subs[1].is_some() {
                    ERROR_KBD_REGISTER
                } else {
                    self.register16(Sub::Kbd, module, entry, [m1, 0])
                }
            }
            // KbdDeRegister()
            (Sub::Kbd, 20) => if self.shared.reg16.lock_or_recover().subs[1].take().is_some() { NO_ERROR } else { ERROR_KBD_DEREGISTER },
            // MouRegister: the mouse manager checks it (moucalls.rs), then
            // the routine is found.
            (Sub::Mou, 24) => {
                let rc = base()?;
                if rc != NO_ERROR { return Some(rc); }
                let rc = self.register16(Sub::Mou, module, entry, [m1, 0]);
                if rc != NO_ERROR { let _ = self.shared.mou_mgr.lock_or_recover().deregister(); }
                rc
            }
            // MouDeRegister
            (Sub::Mou, 14) => {
                let rc = base()?;
                self.shared.reg16.lock_or_recover().subs[2] = None;
                rc
            }
            _ => return None,
        };
        Some(rc)
    }

    /// Whether the string at `p` ends (NUL included) within `max` bytes.
    fn fits16(&self, p: u32, max: u32) -> bool {
        p != 0 && (0..max).any(|i| self.guest_read::<u8>(p.wrapping_add(i)) == Some(0))
    }

    /// Record `sub`'s replacement routine `entry` of `module` (loaded as a
    /// 16-bit DLL of the program's own).
    fn register16(&self, sub: Sub, module: u32, entry: u32, masks: [u32; 2]) -> u32 {
        let (module, entry) = (self.read_guest_string(module), self.read_guest_string(entry));
        let hmod = match self.load_ne_dll16(&module, true) {
            Ok(h) => h,
            Err((rc, _)) => return rc,
        };
        let far = self.shared.ne_modules.lock_or_recover().by_handle.get(&hmod)
            .and_then(|m| m.entry(None, Some(&entry)));
        let Some(far) = far else { return ERROR_PROC_NOT_FOUND };
        self.shared.reg16.lock_or_recover().subs[slot(sub)] = Some(Registration16 {
            entry: ((far >> 16) as u16, far as u16), masks,
        });
        NO_ERROR
    }

    /// Route 16-bit call `ordinal` (at its thunk) to a registered
    /// replacement routine: true when the routine was called.
    pub(crate) fn route16(&self, vcpu: &mut dyn VcpuBackend, ordinal: u16) -> bool {
        if BYPASS.with(|b| b.replace(false)) { return false; }
        if ROUTED.with(|r| !r.borrow().is_empty()) { return false; }
        let Some((sub, ord)) = Sub::of(u32::from(ordinal)) else { return false };
        let Some((mask, bit, index)) = route_of(sub, ord) else { return false };
        let Some(reg) = self.shared.reg16.lock_or_recover().subs[slot(sub)] else { return false };
        if !reg.covers(mask, bit) { return false; }
        let Ok(sregs) = vcpu.get_sregs() else { return false };
        // Lowest first: the router's return address, the caller's DS, the
        // near pointer, the index.
        const NEAR_POINTER: u16 = 0;
        if !self.call16(vcpu, reg.entry, &[REGISTER_RETURN, NE_THUNK_SELECTOR, sregs.ds.selector, NEAR_POINTER, index]) {
            return false;
        }
        ROUTED.with(|r| r.borrow_mut().push((ordinal, None)));
        true
    }

    /// A replacement routine returned to the router (its frame's DS, near
    /// pointer and index on top of the stack): the call ends with its AX,
    /// or goes on to the base subsystem.
    pub(crate) fn routed_return16(&self, vcpu: &mut dyn VcpuBackend) {
        let Some((ordinal, saved32)) = ROUTED.with(|r| r.borrow_mut().pop()) else { return };
        let (Ok(mut regs), Ok(mut sregs)) = (vcpu.get_regs(), vcpu.get_sregs()) else { return };
        // A 32-bit program's call: its registers back, at the API thunk.
        if let Some(saved) = saved32 {
            let ax = regs.rax as u16;
            self.restore16(vcpu, &saved);
            if ax == PASS_ON {
                BYPASS.with(|b| b.set(true));
            } else {
                self.return32(vcpu, u32::from(ordinal), u32::from(ax));
            }
            return;
        }
        let sp = regs.rsp as u16;
        let caller_ds = self.guest_read::<u16>((sregs.ss.base as u32).wrapping_add(u32::from(sp))).unwrap_or(0);
        regs.rsp = u64::from(sp.wrapping_add(6));
        if let Some(ds) = self.user_data_segment(caller_ds, false) { sregs.ds = ds; }
        let ax = regs.rax as u16;
        if ax == PASS_ON {
            // Back at the call's thunk, which runs the base subsystem.
            BYPASS.with(|b| b.set(true));
            regs.rip = u64::from(ordinal);
            if let Some(cs) = self.gdt_segment(NE_THUNK_SELECTOR) { sregs.cs = cs; }
            let _ = vcpu.set_regs(&regs);
            let _ = vcpu.set_sregs(&sregs);
        } else {
            let _ = vcpu.set_regs(&regs);
            let _ = vcpu.set_sregs(&sregs);
            self.return16(vcpu, ordinal, u32::from(ax));
        }
    }

    /// Route 32-bit VIO / KBD / MOU call `ordinal` (at its API thunk) to a
    /// registered 16-bit routine (ADR-0137 addendum): the thread's
    /// registers kept, its Pascal arguments made a 16-bit frame (words,
    /// doublewords, flat pointers as 16:16 by tiling) on its 16-bit stack.
    pub(crate) fn route32(&self, vcpu: &mut dyn VcpuBackend, ordinal: u32) -> bool {
        if BYPASS.with(|b| b.replace(false)) { return false; }
        if ROUTED.with(|r| !r.borrow().is_empty()) { return false; }
        let Some((sub, ord)) = Sub::of(ordinal) else { return false };
        let Some(sig) = super::ne_sub16::signature(sub, ord) else { return false };
        let Some((mask, bit, index)) = route_of(sub, ord) else { return false };
        let Some(reg) = self.shared.reg16.lock_or_recover().subs[slot(sub)] else { return false };
        if !reg.covers(mask, bit) { return false; }
        let Some(saved) = self.capture16(vcpu) else { return false };
        let Ok(regs) = vcpu.get_regs() else { return false };
        let esp = regs.rsp as u32;
        // The 16-bit arguments, lowest first: the last argument is nearest
        // the return address in both conventions.
        let mut words: Vec<u16> = Vec::new();
        for (k, kind) in sig.bytes().rev().enumerate() {
            let v = self.guest_read::<u32>(esp.wrapping_add(4 + 4 * k as u32)).unwrap_or(0);
            match kind {
                b'w' => words.push(v as u16),
                b'd' => words.extend([v as u16, (v >> 16) as u16]),
                _ => {
                    let far = if v == 0 { 0 } else { (u32::from(ldt_selector(v)) << 16) | (v & 0xFFFF) };
                    words.extend([far as u16, (far >> 16) as u16]);
                }
            }
        }
        const NEAR_POINTER: u16 = 0;
        let ds = vcpu.get_sregs().map(|s| s.ds.selector).unwrap_or(0);
        // The router's return, the caller's DS, the near pointer, the
        // index, then a caller's return address (the program's is 32-bit:
        // the router's spot again) and the arguments.
        let mut frame = vec![REGISTER_RETURN, NE_THUNK_SELECTOR, ds, NEAR_POINTER, index, REGISTER_RETURN, NE_THUNK_SELECTOR];
        frame.extend(words);
        if !self.enter_stack16(vcpu) || !self.call16(vcpu, reg.entry, &frame) {
            self.restore16(vcpu, &saved);
            return false;
        }
        ROUTED.with(|r| r.borrow_mut().push((ordinal as u16, Some(saved))));
        true
    }

    /// Put a 32-bit thread on its 16-bit stack (a tile of its own, made at
    /// first use; kept for the thread's life), SP at its top; a 16-bit
    /// thread stays on its stack.
    pub(crate) fn enter_stack16(&self, vcpu: &mut dyn VcpuBackend) -> bool {
        let (Ok(mut regs), Ok(mut sregs)) = (vcpu.get_regs(), vcpu.get_sregs()) else { return false };
        if sregs.ss.db == 0 { return true; }
        let mut base = STACK16.with(Cell::get);
        if base == 0 {
            let Some(b) = self.shared.mem_mgr.lock_or_recover().alloc_tile_aligned(TILE_SIZE) else { return false };
            if self.guest_write_bytes(b, &vec![0u8; TILE_SIZE as usize]).is_none() { return false; }
            self.set_ldt_tile(b, 0xFFFF, false);
            STACK16.with(|s| s.set(b));
            base = b;
        }
        let Some(ss) = self.gdt_segment(ldt_selector(base)) else { return false };
        const STACK16_TOP: u64 = 0xFFF0;
        regs.rsp = STACK16_TOP;
        sregs.ss = ss;
        vcpu.set_regs(&regs).is_ok() && vcpu.set_sregs(&sregs).is_ok()
    }

    /// End 32-bit VIO / KBD / MOU call `ordinal` with `result`: EAX, the
    /// return address and the Pascal arguments popped.
    pub(crate) fn return32(&self, vcpu: &mut dyn VcpuBackend, ordinal: u32, result: u32) {
        let Ok(mut regs) = vcpu.get_regs() else { return };
        regs.rax = u64::from(result);
        regs.rip = u64::from(self.guest_read::<u32>(regs.rsp as u32).unwrap_or(0));
        regs.rsp += 4 + self.pascal_pop32(ordinal);
        let _ = vcpu.set_regs(&regs);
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
        // one (ne_shell16.rs); DX is not kept across a call anyway.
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tables_follow_the_reference() {
        assert_eq!(route_of(Sub::Vio, 19), Some((0, 14, 17)), "VioWrtTTY: mask 1 bit 14, index 17");
        assert_eq!(route_of(Sub::Vio, 51), Some((1, 8, 40)), "VioSetState: mask 2 bit 8, index 40");
        assert_eq!(route_of(Sub::Kbd, 10), Some((0, 3, 3)), "KbdGetStatus: bit 3");
        assert_eq!(route_of(Sub::Mou, 8), Some((0, 0, 0)), "MouGetNumButtons: code 00H");
        assert_eq!(route_of(Sub::Mou, 7), Some((0, 0x14, 0x14)), "MouFlushQue: code 14H");
        assert_eq!(route_of(Sub::Vio, 45), None, "VioRegister is not routed");
        // Every routed call is one the 16-bit dispatcher has.
        for (sub, ords) in [(Sub::Vio, VIO_ROUTES.map(|r| r.0).to_vec()), (Sub::Kbd, KBD_ROUTES.map(|r| r.0).to_vec()), (Sub::Mou, MOU_ROUTES.map(|r| r.0).to_vec())] {
            for o in ords {
                assert!(super::super::ne_sub16::signature(sub, o).is_some(), "{sub:?} {o}");
            }
        }
        // Indexes and bits are each used once.
        let mut idx: Vec<u16> = VIO_ROUTES.iter().map(|r| r.3).collect();
        idx.sort_unstable();
        idx.dedup();
        assert_eq!(idx.len(), VIO_ROUTES.len());
    }

    #[test]
    fn a_32_bit_call_pops_its_pascal_arguments() {
        let l = super::super::Loader::new_mock();
        assert_eq!(l.pascal_pop32(VIOCALLS_BASE + 45), 16, "VioRegister: 4 + 4 + 4 + 4");
        assert_eq!(l.pascal_pop32(VIOCALLS_BASE + 70), 20, "VioGlobalReg");
        assert_eq!(l.pascal_pop32(KBDCALLS_BASE + 8), 12, "KbdRegister");
        assert_eq!(l.pascal_pop32(MOUCALLS_BASE + 24), 12, "MouRegister");
        assert_eq!(l.pascal_pop32(VIOCALLS_BASE + 19), 12, "VioWrtTTY");
        assert_eq!(l.pascal_pop32(300), 0, "DosAllocMem: _System, the caller pops");
    }

    #[test]
    fn the_return_spot_is_free() {
        let l = super::super::Loader::new_mock();
        assert_eq!(l.ne_api_arg_bytes(REGISTER_RETURN), 0);
        assert!(Sub::of(u32::from(REGISTER_RETURN)).is_none());
        assert_ne!(REGISTER_RETURN, super::super::ne_dll16::DLL_INIT_RETURN);
    }

    #[test]
    fn registration_checks_names_masks_and_doubles() {
        let l = super::super::Loader::new_mock();
        let args = |words: &[u16]| {
            for (i, w) in words.iter().enumerate() { l.guest_write::<u16>(0x9000 + 2 * i as u32, *w); }
            NeArgs { loader: &l, base: 0x9000 }
        };
        // VioRegister(module, entry, 0, 0): a null name.
        let a = args(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(l.ne_register_call(0, Sub::Vio, 45, &a), Some(ERROR_VIO_INVALID_ASCIIZ));
        assert_eq!(l.ne_register_call(0, Sub::Vio, 6, &a), Some(ERROR_VIO_DEREGISTER));
        assert_eq!(l.ne_register_call(0, Sub::Kbd, 20, &a), Some(ERROR_KBD_DEREGISTER));
        assert_eq!(l.ne_register_call(0, Sub::Vio, 70, &a), Some(ERROR_VIO_REGISTER), "VioGlobalReg");
        assert_eq!(l.ne_register_call(0, Sub::Vio, 19, &a), None, "VioWrtTTY is no registration call");
    }
}
