// SPDX-License-Identifier: GPL-3.0-or-later
//
//! The PMWIN calls whose handlers take pointers at the program's width
//! (ADR-0213 stage 5a, round twenty-three).
//!
//! A PM handler reads its arguments as a 32-bit caller's stack slots.
//! For the calls here, the arguments of the mask are pointers the handler
//! takes as [`GuestPtr`](super::guest_ptr::GuestPtr)s
//! (`we_exec::pointer`): a WE program's pointer that is not below 4 GB or
//! in the pool's window reaches the handler whole, and each access
//! happens when the handler makes it, at the program's address. So such a
//! call makes no copy, and one that runs the program before it returns
//! (a window procedure) needs none kept.
//!
//! A pointer not in a call's mask is one the handler does not take that
//! way yet: a message parameter, a structure laid out otherwise at 64
//! bits (`STRUCT_CALLS`). Those stay with their own paths.

/// Each converted PMWIN call with its pointer arguments taken whole
/// (bit i: argument i).
pub(crate) static PM_WHOLE: &[(&str, u16)] = &[
    ("WinAddAtom", 0b10),
    ("WinBeginPaint", 0b100),
    ("WinCalcFrameRect", 0b10),
    ("WinCompareStrings", 0b11000),
    ("WinCopyAccelTable", 0b10),
    ("WinCopyRect", 0b110),
    ("WinCpTranslateString", 0b100100),
    ("WinCreateAccelTable", 0b10),
    ("WinCreateCursor", 0b1000000),
    ("WinCreateDlg", 0b11000),
    ("WinCreateFrameControls", 0b110),
    ("WinCreateMenu", 0b10),
    ("WinCreatePointerIndirect", 0b10),
    ("WinCreateStdWindow", 0b100011100),
    ("WinCreateWindow", 0b1_1000_0000_0110),
    ("WinDdeInitiate", 0b1110),
    ("WinDdePostMsg", 0b1000),
    ("WinDdeRespond", 0b11100),
    ("WinDrawBitmap", 0b1100),
    ("WinDrawBorder", 0b10),
    ("WinDlgBox", 0b100000),
    ("WinDrawText", 0b1100),
    ("WinEqualRect", 0b110),
    ("WinFillRect", 0b10),
    ("WinFindAtom", 0b10),
    ("WinFreeErrorInfo", 0b1),
    ("WinGetMaxPosition", 0b10),
    ("WinGetMinPosition", 0b110),
    ("WinInflateRect", 0b10),
    ("WinIntersectRect", 0b1110),
    ("WinInvalidateRect", 0b10),
    ("WinInvertRect", 0b10),
    ("WinIsRectEmpty", 0b10),
    ("WinLoadDlg", 0b100000),
    ("WinLoadLibrary", 0b10),
    ("WinLoadMessage", 0b10000),
    ("WinLoadProcedure", 0b100),
    ("WinLoadString", 0b10000),
    ("WinMakePoints", 0b10),
    ("WinMakeRect", 0b10),
    ("WinMapDlgPoints", 0b10),
    ("WinMapWindowPoints", 0b100),
    ("WinMessageBox", 0b1100),
    ("WinMessageBox2", 0b101100),
    ("WinMultWindowFromIDs", 0b10),
    ("WinNextChar", 0b1000),
    ("WinOffsetRect", 0b10),
    ("WinPrevChar", 0b11000),
    ("WinPtInRect", 0b110),
    ("WinQueryAtomName", 0b100),
    ("WinQueryClassInfo", 0b10),
    ("WinQueryClassName", 0b100),
    ("WinQueryClipbrdFmtInfo", 0b100),
    ("WinQueryCpList", 0b100),
    ("WinQueryCursorInfo", 0b10),
    ("WinQueryDlgItemShort", 0b100),
    ("WinQueryDlgItemText", 0b1000),
    ("WinQueryMsgPos", 0b10),
    ("WinQueryPointerInfo", 0b10),
    ("WinQueryPointerPos", 0b10),
    ("WinQueryPresParam", 0b101000),
    ("WinQueryQueueInfo", 0b10),
    ("WinQueryUpdateRect", 0b10),
    ("WinQueryWindowPos", 0b10),
    ("WinQueryWindowProcess", 0b110),
    ("WinQueryWindowRect", 0b10),
    ("WinQueryWindowText", 0b100),
    ("WinRealizePalette", 0b100),
    ("WinRegisterClass", 0b10),
    ("WinRegisterUserDatatype", 0b1000),
    ("WinScrollWindow", 0b1011000),
    ("WinSetClassMsgInterest", 0b10),
    ("WinSetDlgItemText", 0b100),
    ("WinSetKeyboardStateTable", 0b10),
    ("WinSetMsgMode", 0b10),
    ("WinSetMultWindowPos", 0b10),
    ("WinSetPresParam", 0b1000),
    ("WinSetRect", 0b10),
    ("WinSetRectEmpty", 0b10),
    ("WinSetSysColors", 0b100000),
    ("WinSetWindowPtr", 0b100),
    ("WinSetWindowText", 0b10),
    ("WinSubstituteStrings", 0b1010),
    ("WinSubtractRect", 0b1110),
    ("WinTrackRect", 0b100),
    ("WinUnionRect", 0b1110),
    ("WinUpper", 0b1000),
    ("WinValidateRect", 0b10),
    ("WinWaitMuxWaitSem", 0b100),
    ("WinWindowFromPoint", 0b10),
];

/// PMWIN's calls whose message parameters go whole wherever they point
/// (stage 5b): to the program's own procedures as they are, and to
/// Warpine's own handling of a message with a pointer into the
/// reservation area kept for the handler (`we_exec::message_pointer`).
pub(crate) const WHOLE_MPARAMS: &[&str] = &[
    "WinBroadcastMsg", "WinDefDlgProc", "WinDefWindowProc", "WinPostMsg", "WinPostQueueMsg", "WinSendDlgItemMsg", "WinSendMsg",
];

/// The pointer arguments of `module`'s call `name` that its handler takes
/// whole; 0 for a call not converted.
pub(crate) fn whole(module: &str, name: &str) -> u16 {
    let table = match module {
        "PMWIN" => PM_WHOLE,
        "PMGPI" => super::we_sized::WHOLE,
        _ => return 0,
    };
    table.iter().find(|c| c.0 == name).map_or(0, |c| c.1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::we_calls::WE_CALLS;

    /// Every entry is a PMWIN row a WE program may call, once, and its
    /// mask names pointers of that row that are no message parameters.
    #[test]
    fn whole_pointers_are_pointers_of_pmwin_rows() {
        for (i, (name, mask)) in PM_WHOLE.iter().enumerate() {
            assert!(PM_WHOLE[..i].iter().all(|c| c.0 != *name), "{name} twice");
            let row = WE_CALLS.iter().find(|c| c.module == "PMWIN" && c.name == *name).unwrap_or_else(|| panic!("{name} is no PMWIN row"));
            assert!(*mask != 0 && mask & !row.pointers == 0, "{name}: {mask:#b} outside its pointers {:#b}", row.pointers);
            assert_eq!(mask & row.mparams, 0, "{name}: a message parameter");
        }
        assert_eq!(whole("PMGPI", "WinSetRect"), 0);
        assert_eq!(whole("PMWIN", "WinSetRect"), 0b10);
    }

    /// No string of a PMWIN call is left to the copies but those of the
    /// calls named here with why: each takes a structure or message
    /// parameters besides, whose paths are round twenty-four's.
    #[test]
    fn pmwin_strings_are_taken_whole() {
        let left: Vec<&str> = WE_CALLS.iter().filter(|c| c.module == "PMWIN" && c.strings & !whole("PMWIN", c.name) != 0).map(|c| c.name).collect();
        assert_eq!(left, STRINGS_LEFT, "a PMWIN call's string no handler takes where it is");
    }

    const STRINGS_LEFT: &[&str] = &[];
}
