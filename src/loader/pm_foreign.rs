// SPDX-License-Identifier: GPL-3.0-or-later
//
// What another program's message may ask of a window Warpine handles itself
// (ADR-0249, decision 7).
//
// A pointer in a message names memory of the program that sent it. The PM
// Reference (WinSendMsg): "the receiving process may not have read/write
// access to the memory referenced by the pointer. If the receiving process
// is expected to update that memory, this must be done using shared memory."
// A window procedure of the program's own gets such a value as it is. A
// built-in control would follow it, into whatever this program has at that
// address, so it takes only pointers into the shared arena, which lies at
// the same address in every program. A message whose structure holds more
// pointers, or that names a procedure, is not taken at all.

use super::constants::*;
use super::help_instance::{HMQW_VIEWPORT, asked_for};
use super::im32::WM_IMECONTROL;
use super::mutex_ext::MutexExt;
use super::pm_asked::WM_QUERYCONVERTPOS;
use super::pm_container as cnr;
use super::pm_dragfiles::DM_FILERENDERED;
use super::pm_frame::WM_QUERYBORDERSIZE;
use super::pm_hook::CallStep;
use super::pm_notebook as book;
use super::pm_paint_style::WM_ERASEBACKGROUND;
use super::pm_place::WM_WINDOWPOSCHANGED;
use super::pm_types::WindowManager;
use super::shared_arena::in_arena;
use super::we_exec::is_wide;

/// What the parameters of a message to a built-in window are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Params {
    /// Numbers and handles, but for those of the mask (bit 0: mp1, bit 1:
    /// mp2), which point to memory without further pointers.
    Pointers(u8),
    /// A procedure, or a structure with pointers of its own.
    Refused,
}

const MP1: u8 = 0b01;
const MP2: u8 = 0b10;

/// The parameters of `msg` to a window of `class` (`mp1` and `mp2`, for those
/// where one says what the other is), by the PM Reference's message pages. The controls'
/// numbers overlap from 0x353 on.
fn params(class: &str, msg: u32, mp1: u64, mp2: u64) -> Params {
    use Params::{Pointers, Refused};
    if class == book::CLASS_NOTEBOOK {
        return match msg {
            WM_SETWINDOWPARAMS | WM_QUERYWINDOWPARAMS | book::BKM_QUERYTABTEXT | book::BKM_QUERYSTATUSLINETEXT
            | book::BKM_QUERYPAGEINFO | book::BKM_SETPAGEINFO => Refused,
            book::BKM_CALCPAGERECT => Pointers(MP1),
            book::BKM_SETTABTEXT | book::BKM_SETSTATUSLINETEXT | WM_ERASEBACKGROUND => Pointers(MP2),
            _ => Pointers(0),
        };
    }
    match msg {
        WM_SETWINDOWPARAMS | WM_QUERYWINDOWPARAMS | MLM_SEARCH => Refused,
        // Records and fields allocated are the container's program's memory.
        cnr::CM_ALLOCRECORD | cnr::CM_ALLOCDETAILFIELDINFO
        | cnr::CM_FILTER | cnr::CM_SORTRECORD | cnr::CM_SETCNRINFO | cnr::CM_INSERTRECORD | cnr::CM_INSERTRECORDARRAY
        | cnr::CM_INSERTDETAILFIELDINFO | cnr::CM_SEARCHSTRING | cnr::CM_OPENEDIT | cnr::CM_QUERYGRIDINFO
        | cnr::CM_SETGRIDINFO => Refused,
        // Its table has pointers of its own, and is kept.
        HM_CREATE_HELP_TABLE => Refused,
        CSM_SETBITMAPDATA | SPBM_SETARRAY | LM_INSERTMULTITEMS | WM_TRANSLATEACCEL => Refused,
        // A text item's VSTEXT.
        VM_QUERYITEM if mp2 != 0 => Refused,
        WM_FORMATFRAME | MLM_EXPORT | SPBM_QUERYLIMITS | CSM_QUERYRANGE | CSM_QUERYINCREMENT
        | cnr::CM_QUERYRECORDRECT => Pointers(MP1 | MP2),
        WM_CALCFRAMERECT | WM_MINMAXFRAME | WM_QUERYBORDERSIZE | WM_WINDOWPOSCHANGED | WM_QUERYCONVERTPOS
        | HM_SET_HELP_WINDOW_TITLE | HM_SET_HELP_LIBRARY_NAME | HM_SET_COVERPAGE_SIZE | DM_FILERENDERED | cnr::CM_QUERYRECORDINFO | MLM_SETFORMATRECT | MLM_QUERYFORMATRECT | MLM_SETIMPORTEXPORT | MLM_IMPORT
        | MLM_INSERT | MLM_QUERYSELTEXT | MLM_QUERYFONT | MLM_SETFONT | SPBM_QUERYVALUE | CSM_QUERYVALUE
        | CSM_QUERYRADIUS | cnr::CM_ERASERECORD | cnr::CM_FREERECORD | cnr::CM_FREEDETAILFIELDINFO
        | cnr::CM_INVALIDATERECORD | cnr::CM_REMOVERECORD | cnr::CM_REMOVEDETAILFIELDINFO | cnr::CM_QUERYCNRINFO
        | cnr::CM_QUERYVIEWPORTRECT | cnr::CM_MOVETREE | cnr::CM_QUERYDRAGIMAGE | cnr::CM_SNAPTOGRID => Pointers(MP1),
        WM_QUERYTRACKINFO | WM_IMECONTROL | WM_ERASEBACKGROUND | LM_INSERTITEM | LM_SETITEMTEXT | LM_QUERYITEMTEXT | LM_SEARCHSTRING
        | MM_QUERYITEM | MM_SETITEM | MM_QUERYITEMTEXT | MM_SETITEMTEXT | MM_QUERYITEMRECT | MLM_QUERYIMPORTEXPORT
        | cnr::CM_QUERYRECORDFROMRECT | SLM_QUERYSCALETEXT
        | SLM_SETSCALETEXT | VM_SETITEM => Pointers(MP2),
        MM_INSERTITEM => Pointers(MP1 | MP2),
        // The panel looked for.
        HM_QUERY if asked_for(mp1 as u32) == HMQW_VIEWPORT => Pointers(MP2),
        // A panel's name, not its number.
        HM_DISPLAY_HELP if mp2 == u64::from(HM_PANELNAME) => Pointers(MP1),
        _ => Pointers(0),
    }
}

/// Which parameters of `msg` to built-in window `hwnd` are pointers, all of
/// them into shared memory; None when one is not, or the message is not
/// taken.
fn pointers_taken(wm: &WindowManager, hwnd: u32, msg: u32, mp1: u64, mp2: u64) -> Option<u8> {
    let class = wm.get_window(hwnd).map_or("", |w| w.class_name.as_str());
    let shared = |v: u64| v == 0 || u32::try_from(v).is_ok_and(in_arena);
    match params(class, msg, mp1, mp2) {
        Params::Pointers(of) if (of & MP1 == 0 || shared(mp1)) && (of & MP2 == 0 || shared(mp2)) => Some(of),
        _ => {
            tracing::warn!("message {msg:#x} of another program to window {hwnd}: its pointers mean nothing here");
            None
        }
    }
}

/// Whether message `msg` another program posts to window `hwnd` is taken: a
/// window with a procedure gets any.
pub(super) fn post_taken(wm: &WindowManager, hwnd: u32, msg: u32, mp1: u64, mp2: u64) -> bool {
    wm.get_window(hwnd).is_none_or(|w| w.pfn_wp != 0) || pointers_taken(wm, hwnd, msg, mp1, mp2).is_some()
}

impl super::Loader {
    /// Message `msg` another program sent to built-in window `hwnd`, as the
    /// step that handles it; None when it is not taken (module comment),
    /// which answers it with 0.
    pub(super) fn foreign_step(&self, hwnd: u32, msg: u32, mp1: u64, mp2: u64) -> Option<CallStep> {
        let pointers = pointers_taken(&self.shared.window_mgr.lock_or_recover(), hwnd, msg, mp1, mp2)?;
        let values = self.value_mparams(hwnd, msg, mp1, mp2);
        for (bit, v) in [(MP1, mp1), (MP2, mp2)] {
            if pointers & bit == 0 && is_wide(v) && values & bit == 0 {
                tracing::warn!("message {msg:#x} of another program to window {hwnd}: parameter {v:#x} is too wide");
                return None;
            }
        }
        Some(if is_wide(mp1) || is_wide(mp2) { CallStep::BuiltinWhole { hwnd, msg, mp1, mp2 } }
             else { CallStep::Builtin { hwnd, msg, mp1: mp1 as u32, mp2: mp2 as u32 } })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::Loader;

    #[test]
    fn another_programs_pointers_count_only_in_shared_memory() {
        let l = Loader::new_mock();
        let list = l.shared.window_mgr.lock_or_recover().create_window(crate::loader::pm_controls::CLASS_LISTBOX.into(), 0, 0);
        let shared = u64::from(SHARED_ARENA_BASE) + 0x1000;
        let step = |msg, mp1, mp2| l.foreign_step(list, msg, mp1, mp2);
        assert_eq!(step(LM_QUERYITEMTEXT, 1, shared),
                   Some(CallStep::Builtin { hwnd: list, msg: LM_QUERYITEMTEXT, mp1: 1, mp2: shared as u32 }));
        assert!(step(LM_SEARCHSTRING, 1, 0).is_some(), "NULL is the control's to refuse");
        // Private memory, at both widths; the pool's low half would be an
        // address of this program.
        for private in [0x20_0000, 0x1_0000_0000 + shared, WE_EXT_BASE + 0x1000] {
            assert_eq!(step(LM_QUERYITEMTEXT, 1, private), None, "{private:#x}");
            assert_eq!(step(MLM_EXPORT, private, shared), None, "{private:#x}");
        }
        // Numbers are numbers, wide only where the control keeps them.
        assert!(step(LM_SELECTITEM, 0x20_0000, 1).is_some());
        assert_eq!(step(LM_SELECTITEM, 0x1_0000_0001, 1), None);
        let whole = 0x1234_5678_9ABCu64;
        assert_eq!(step(LM_SETITEMHANDLE, 0, whole), Some(CallStep::BuiltinWhole { hwnd: list, msg: LM_SETITEMHANDLE, mp1: 0, mp2: whole }));
        // Procedures, and pointers in structures.
        assert!(step(VM_QUERYITEM, 1, 0).is_some(), "a bitmap item's");
        for msg in [VM_QUERYITEM, SPBM_SETARRAY, WM_TRANSLATEACCEL, cnr::CM_SORTRECORD, cnr::CM_FILTER, cnr::CM_QUERYGRIDINFO, cnr::CM_ALLOCRECORD, WM_SETWINDOWPARAMS] {
            assert_eq!(step(msg, shared, shared), None, "{msg:#x}");
        }
        // A notebook's numbers are others: BKM_INSERTPAGE is CM_QUERYGRIDINFO.
        let nb = l.shared.window_mgr.lock_or_recover().create_window(book::CLASS_NOTEBOOK.into(), 0, 0);
        assert!(l.foreign_step(nb, book::BKM_INSERTPAGE, 0, 1).is_some());
        assert_eq!(l.foreign_step(nb, book::BKM_QUERYTABTEXT, 1, shared), None);
        // Those the built-in windows answer since: a rectangle, a border and
        // a text were written and read wherever the message said.
        for msg in [WM_QUERYCONVERTPOS, WM_QUERYBORDERSIZE, WM_WINDOWPOSCHANGED, HM_SET_HELP_WINDOW_TITLE,
                    HM_SET_HELP_LIBRARY_NAME, HM_SET_COVERPAGE_SIZE, DM_FILERENDERED, cnr::CM_QUERYRECORDINFO] {
            assert_eq!(step(msg, 0x20_0000, 0), None, "{msg:#x}");
            assert!(step(msg, shared, 0).is_some(), "{msg:#x}");
        }
        assert_eq!(step(WM_IMECONTROL, 0, 0x20_0000), None);
        assert_eq!(step(HM_CREATE_HELP_TABLE, shared, 0), None);
        let viewport = u64::from(HMQW_VIEWPORT) << 16;
        assert_eq!(step(HM_QUERY, viewport | 1, 0x20_0000), None);
        assert!(step(HM_QUERY, (u64::from(HMQW_VIEWPORT) + 1) << 16, 0x20_0000).is_some(), "a window's handle");
        assert!(step(HM_DISPLAY_HELP, 0x20_0000, 0).is_some());
        assert_eq!(step(HM_DISPLAY_HELP, 0x20_0000, u64::from(HM_PANELNAME)), None);
    }
}
