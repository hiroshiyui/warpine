// SPDX-License-Identifier: GPL-3.0-or-later
//
//! 16-bit VIO, KBD and MOU calls for NE programs.
//!
//! These were 16-bit APIs on OS/2 too: a 32-bit program reached them
//! through thunks, with the same structures (USHORT fields, 16:16 pointers
//! made flat by the thunk). Warpine's dispatchers (`viocalls.rs`,
//! `kbdcalls.rs`, `moucalls.rs`) read a 32-bit caller's arguments as
//! Pascal stack slots; a 16-bit call's arguments are widened into the same
//! slots — a word zero-extended, a doubleword as is, a far pointer made
//! flat — and the same code runs.
//!
//! `SIGNATURES` gives each call's arguments, left to right: `w` a word
//! (USHORT, HVIO, HKBD, HMOU), `d` a doubleword (ULONG), `p` a far pointer.
//! It was generated from the prototypes in Open Watcom's 16-bit `bsesub.h`
//! (`h/os21x`) for the calls the dispatchers handle, matched by name to
//! `doc/os2_ordinals.md`'s `VIO16…` / `KBD16…` / `MOU16…` ordinals.

use super::constants::*;
use super::ne_file16::NeArgs;

/// The subsystem of a 16-bit call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sub { Vio, Kbd, Mou }

impl Sub {
    /// The subsystem and its ordinal of Warpine's flat 16-bit ordinal.
    pub fn of(ordinal: u32) -> Option<(Sub, u16)> {
        let sub = |base: u32| ordinal.checked_sub(base).filter(|o| *o < 1024).map(|o| o as u16);
        if let Some(o) = sub(VIOCALLS_BASE) { return Some((Sub::Vio, o)); }
        if let Some(o) = sub(KBDCALLS_BASE) { return Some((Sub::Kbd, o)); }
        sub(MOUCALLS_BASE).map(|o| (Sub::Mou, o))
    }
}

/// Each call's arguments, left to right (see the module comment).
pub const SIGNATURES: &[(Sub, u16, &str)] = &[
    (Sub::Kbd, 1, "pw"), // KbdSetCustXt
    (Sub::Kbd, 3, "dpw"), // KbdGetCp
    (Sub::Kbd, 4, "pww"), // KbdCharIn
    (Sub::Kbd, 5, "www"), // KbdSetCp
    (Sub::Kbd, 7, "w"), // KbdSynch
    (Sub::Kbd, 8, "ppd"), // KbdRegister
    (Sub::Kbd, 9, "ppww"), // KbdStringIn
    (Sub::Kbd, 10, "pw"), // KbdGetStatus
    (Sub::Kbd, 11, "pw"), // KbdSetStatus
    (Sub::Kbd, 12, "ww"), // KbdGetFocus
    (Sub::Kbd, 13, "w"), // KbdFlushBuffer
    (Sub::Kbd, 14, "pw"), // KbdXlate
    (Sub::Kbd, 17, "w"), // KbdClose
    (Sub::Kbd, 18, "w"), // KbdFreeFocus
    (Sub::Kbd, 20, ""), // KbdDeRegister
    (Sub::Kbd, 21, ""), // KbdSetFgnd
    (Sub::Kbd, 22, "pw"), // KbdPeek
    (Sub::Kbd, 23, "p"), // KbdOpen
    (Sub::Kbd, 24, "pw"), // KbdGetHWId
    (Sub::Kbd, 25, "pw"), // KbdSetHWID
    (Sub::Mou, 1, "ppw"), // MouGetPtrShape
    (Sub::Mou, 2, "ppw"), // MouSetPtrShape
    (Sub::Mou, 3, "pw"), // MouGetNumMickeys
    (Sub::Mou, 4, "pw"), // MouGetHotKey
    (Sub::Mou, 6, "pw"), // MouGetScaleFact
    (Sub::Mou, 7, "w"), // MouFlushQue
    (Sub::Mou, 8, "pw"), // MouGetNumButtons
    (Sub::Mou, 9, "w"), // MouClose
    (Sub::Mou, 10, "pw"), // MouSetHotKey
    (Sub::Mou, 11, "pw"), // MouSetScaleFact
    (Sub::Mou, 13, "pw"), // MouGetNumQueEl
    (Sub::Mou, 14, ""), // MouDeRegister
    (Sub::Mou, 15, "pw"), // MouGetEventMask
    (Sub::Mou, 16, "pw"), // MouSetEventMask
    (Sub::Mou, 17, "pp"), // MouOpen
    (Sub::Mou, 18, "pw"), // MouRemovePtr
    (Sub::Mou, 19, "pw"), // MouGetPtrPos
    (Sub::Mou, 20, "ppw"), // MouReadEventQue
    (Sub::Mou, 21, "pw"), // MouSetPtrPos
    (Sub::Mou, 22, "pw"), // MouGetDevStatus
    (Sub::Mou, 23, "w"), // MouSynch
    (Sub::Mou, 24, "ppd"), // MouRegister
    (Sub::Mou, 25, "pw"), // MouSetDevStatus
    (Sub::Mou, 26, "w"), // MouDrawPtr
    (Sub::Mou, 27, "p"), // MouInitReal
    (Sub::Mou, 29, "pw"), // MouGetThreshold
    (Sub::Mou, 30, "pw"), // MouSetThreshold
    (Sub::Vio, 1, "w"), // VioEndPopUp
    (Sub::Vio, 3, "pw"), // VioGetAnsi
    (Sub::Vio, 5, "ww"), // VioSetAnsi
    (Sub::Vio, 6, ""), // VioDeRegister
    (Sub::Vio, 7, "wwwwwpw"), // VioScrollUp
    (Sub::Vio, 8, "w"), // VioPrtSc
    (Sub::Vio, 9, "ppw"), // VioGetCurPos
    (Sub::Vio, 10, "pwwww"), // VioWrtCellStr
    (Sub::Vio, 11, "pw"), // VioPopUp
    (Sub::Vio, 12, "wwwwwpw"), // VioScrollRt
    (Sub::Vio, 13, "pwwww"), // VioWrtCharStr
    (Sub::Vio, 2, "pw"), // VioGetPhysBuf
    (Sub::Vio, 15, "www"), // VioSetCurPos
    (Sub::Vio, 18, "w"), // VioScrUnLock
    (Sub::Vio, 19, "pww"), // VioWrtTTY
    (Sub::Vio, 21, "pw"), // VioGetMode
    (Sub::Vio, 22, "pw"), // VioSetMode
    (Sub::Vio, 23, "wpw"), // VioScrLock
    (Sub::Vio, 24, "ppwww"), // VioReadCellStr
    (Sub::Vio, 25, "wpw"), // VioSavRedrawWait
    (Sub::Vio, 26, "pwwww"), // VioWrtNAttr
    (Sub::Vio, 27, "pw"), // VioGetCurType
    (Sub::Vio, 28, "www"), // VioSavRedrawUndo
    (Sub::Vio, 30, "ppwww"), // VioReadCharStr
    (Sub::Vio, 31, "ppw"), // VioGetBuf
    (Sub::Vio, 32, "pw"), // VioSetCurType
    (Sub::Vio, 35, "www"), // VioModeUndo
    (Sub::Vio, 37, "wpw"), // VioModeWait
    (Sub::Vio, 40, "wpw"), // VioGetCp
    (Sub::Vio, 42, "www"), // VioSetCp
    (Sub::Vio, 43, "www"), // VioShowBuf
    (Sub::Vio, 44, "wwwwwpw"), // VioScrollLf
    (Sub::Vio, 45, "ppdd"), // VioRegister
    (Sub::Vio, 46, "wpw"), // VioGetConfig
    (Sub::Vio, 47, "wwwwwpw"), // VioScrollDn
    (Sub::Vio, 48, "pwwwpw"), // VioWrtCharStrAtt
    (Sub::Vio, 49, "pw"), // VioGetState
    (Sub::Vio, 29, "pw"), // VioGetFont
    (Sub::Vio, 33, "pw"), // VioSetFont
    (Sub::Vio, 50, "w"), // VioPrtScToggle
    (Sub::Vio, 51, "pw"), // VioSetState
    (Sub::Vio, 52, "pwwww"), // VioWrtNCell
    (Sub::Vio, 53, "pwwww"), // VioWrtNChar
    (Sub::Vio, 55, "dw"), // VioAssociate
    (Sub::Vio, 56, "pwwwww"), // VioCreatePS
    (Sub::Vio, 58, "ppw"), // VioGetDeviceCellSize
    (Sub::Vio, 59, "ppw"), // VioGetOrg
    (Sub::Vio, 61, "w"), // VioDestroyPS
    (Sub::Vio, 63, "www"), // VioSetOrg
    (Sub::Vio, 65, "www"), // VioSetDeviceCellSize
    (Sub::Vio, 66, "wwww"), // VioShowPS
    (Sub::Vio, 70, "ppddd"), // VioGlobalReg
    (Sub::Vio, 75, "pwww"), // VioCheckCharType
];

/// The signature of `sub`'s call `ord`.
pub fn signature(sub: Sub, ord: u16) -> Option<&'static str> {
    SIGNATURES.iter().find(|(s, o, _)| *s == sub && *o == ord).map(|(_, _, sig)| *sig)
}

/// The bytes a signature's arguments take on the 16-bit stack.
pub fn arg_bytes(sig: &str) -> u16 {
    sig.bytes().map(|b| if b == b'w' { 2 } else { 4 }).sum()
}

impl super::Loader {
    /// Run 16-bit VIO / KBD / MOU call `ordinal` (Warpine's flat ordinal);
    /// `None` when it is none of the calls in `SIGNATURES`.
    pub(crate) fn ne_sub_call(&self, vcpu_id: u32, ordinal: u32, a: &NeArgs) -> Option<u32> {
        let (sub, ord) = Sub::of(ordinal)?;
        signature(sub, ord)?;
        // The registration calls (ne_register16.rs).
        if let Some(rc) = self.ne_register_call(vcpu_id, sub, ord, a) { return Some(rc); }
        self.ne_sub_base(vcpu_id, sub, ord, a)
    }

    /// Run 16-bit VIO / KBD / MOU call `ord` of `sub` with Warpine's own
    /// subsystem (the base subsystem); `None` when it is not in
    /// `SIGNATURES`.
    pub(crate) fn ne_sub_base(&self, vcpu_id: u32, sub: Sub, ord: u16, a: &NeArgs) -> Option<u32> {
        let sig = signature(sub, ord)?;
        // The arguments widened, last first: slot k is at offset 4 + 4 k.
        let mut slots = Vec::with_capacity(sig.len());
        let mut off = 0u32;
        for kind in sig.bytes().rev() {
            slots.push(match kind {
                b'w' => u32::from(a.w(off)),
                b'd' => a.d(off),
                _ => a.far(off),
            });
            off += if kind == b'w' { 2 } else { 4 };
        }
        let read = |o: u64| -> u32 {
            o.checked_sub(4).map(|i| (i / 4) as usize).and_then(|i| slots.get(i)).copied().unwrap_or(0)
        };
        Some(match sub {
            Sub::Vio => self.viocalls_with(vcpu_id, u32::from(ord), &read),
            Sub::Kbd => self.kbdcalls_with(u32::from(ord), &read),
            Sub::Mou => self.moucalls_with(u32::from(ord), &read),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signatures_are_well_formed_and_sized() {
        for (sub, ord, sig) in SIGNATURES {
            assert!(sig.bytes().all(|b| b"wdp".contains(&b)), "{sub:?} {ord}: {sig}");
        }
        assert_eq!(signature(Sub::Vio, 19), Some("pww"), "VioWrtTTY(PCH, USHORT, HVIO)");
        assert_eq!(arg_bytes("pww"), 8);
        assert_eq!(signature(Sub::Kbd, 3), Some("dpw"), "KbdGetCp(ULONG, PUSHORT, HKBD)");
        assert_eq!(arg_bytes("dpw"), 10);
        assert_eq!(Sub::of(VIOCALLS_BASE + 19), Some((Sub::Vio, 19)));
        assert_eq!(Sub::of(KBDCALLS_BASE + 4), Some((Sub::Kbd, 4)));
        assert_eq!(Sub::of(MOUCALLS_BASE + 7), Some((Sub::Mou, 7)));
        assert_eq!(Sub::of(5), None, "DOSCALLS");
        // The mouse hot key and threshold, VioCheckCharType.
        for (sub, ord, sig) in [(Sub::Mou, 4, "pw"), (Sub::Mou, 10, "pw"), (Sub::Mou, 29, "pw"), (Sub::Mou, 30, "pw"), (Sub::Vio, 75, "pwww")] {
            assert_eq!(signature(sub, ord), Some(sig), "{sub:?} {ord}");
        }
    }

    /// A 16-bit call's arguments become the 32-bit slots the dispatcher
    /// reads: VioSetCurPos(row, col, hvio) moves the cursor.
    #[test]
    fn widened_arguments_reach_the_shared_dispatcher() {
        let l = super::super::Loader::new_mock();
        let base = 0x5000;
        // Pascal: row pushed first, hvio last (nearest the top).
        for (off, v) in [(0u32, 0u16), (2, 7), (4, 3)] {
            l.guest_write::<u16>(base + off, v).unwrap();
        }
        let a = NeArgs { loader: &l, base };
        assert_eq!(l.ne_sub_call(0, VIOCALLS_BASE + 15, &a), Some(NO_ERROR), "VioSetCurPos");
        let (p_row, p_col) = (0x6000u16, 0x6002u16);
        let (r, c) = (p_row.to_le_bytes(), p_col.to_le_bytes());
        // VioGetCurPos(pRow, pCol, hvio): flat addresses as far pointers
        // with selector 0's base (0) — the test writes them as offset:0.
        l.guest_write_bytes(base.wrapping_add(0x100), &[0, 0, c[0], c[1], 0, 0, r[0], r[1], 0, 0]).unwrap();
        let a = NeArgs { loader: &l, base: base + 0x100 };
        assert_eq!(l.ne_sub_call(0, VIOCALLS_BASE + 9, &a), Some(NO_ERROR));
        assert_eq!((l.guest_read::<u16>(u32::from(p_row)), l.guest_read::<u16>(u32::from(p_col))), (Some(3), Some(7)));
        assert_eq!(l.ne_sub_call(0, VIOCALLS_BASE + 999, &a), None, "not a known call");
    }
}
