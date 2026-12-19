// SPDX-License-Identifier: GPL-3.0-or-later
//
// Running WE programs (ADR-0180): Warpine's 64-bit format (ADR-0179) in
// long mode at ring 3, its memory below 4 GB, calling Warpine through the
// same INT 3 thunks as 32-bit programs with System V arguments.
//
// What it does: console programs with threads (DosCreateThread, the
// parameter in RDI), the 64-bit TIB and PIB, exit lists, the calls in
// `WE_CALLS` (a pointer refused above 4 GB, a read-and-written place
// refused with a high half) and the structures `STRUCT_CALLS` converts
// from their 64-bit layouts; the CPU a program declares (its extension's
// psABI level, `kvm_backend::WeCpu`), execute protection; a CPU exception
// reaches Warpine through WE's 64-bit IDT, goes to the program's
// exception handlers (`we_xcpt.rs`) and, when none takes it, ends the
// program as a trap, its exit list run. Its console is the terminal or a
// VIO window of its own (`DosRead` / `DosWrite`). Not yet (`doc/TODOs.md`,
// "WE"): callbacks; PM, VIO, KBD and MOU calls.

use std::sync::atomic::Ordering;

use tracing::{debug, warn};

use super::api_registry;
use super::mutex_ext::MutexExt;
use super::constants::*;
use super::threads::ThreadEnd;
use super::vm_backend::VcpuBackend;
use super::ApiResult;
pub use super::we_args::{ArgError, REGISTER_ARGS, we_args};
pub(crate) use super::we_args::{is_canonical, lower_address, resource_mark};
use super::we_args::{narrow_values_fit, registry_args, som_special_args, MAX_ARGS};

/// What a WE program's exception is to Warpine (`Loader::we_fault_kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WeFault {
    /// Settled: the program goes on where it faulted.
    Settled,
    /// A guard page, its guard now gone: `XCPT_GUARD_PAGE_VIOLATION`,
    /// which with no handler goes on where it faulted.
    Guard { write: bool, addr: u64 },
    /// The stack's bottom pages, committed now: `XCPT_UNABLE_TO_GROW_STACK`.
    StackExhausted,
    /// Anything else: the exception for its vector.
    Other,
}

/// The return address a call pushes: 8 bytes.
const RETURN_ADDRESS_BYTES: u64 = 8;
/// The exception vectors the IDT holds (`setup_idt`'s stubs).
const EXCEPTION_VECTORS: u32 = 32;
/// A long-mode IDT gate's size.
const GATE_BYTES: u32 = 16;
/// Each exception stub's size (`setup_idt`: `push 0` when the CPU pushes
/// no error code, `push vector`, `int3`; the same bytes in 64-bit mode).
const STUB_BYTES: u32 = 16;
/// A 64-bit interrupt gate at DPL 0, present.
const INTERRUPT_GATE_64: u64 = 0x8E;
/// A 64-bit code descriptor's flags (granularity, long mode): `make_gdt_entry`'s high nibble.
const CODE64_FLAGS: u8 = 0xA0;
/// Ring 0's code descriptor's access byte: present, DPL 0, execute/read.
const KERNEL_CODE_ACCESS: u8 = 0x9B;
/// The words of a WE exception's frame on the ring-0 stack, 8 bytes each:
/// the stub's vector and error code (or 0), then RIP, CS, RFLAGS, RSP and
/// SS as the CPU pushed them.
const FRAME_WORDS: usize = 7;

/// WE's 64-bit TIB and PIB (ADR-0180 point 5): written beside Warpine's
/// 32-bit ones, which stay its records, from them; the TIB `WE_TIB_OFFSET`
/// past the thread's 32-bit TIB (its TIB2, the same in both models, shared),
/// the PIB `WE_PIB_OFFSET` past the 32-bit PIB. The members' offsets
/// follow from the psABI's rules (pointers 8 bytes, ULONG 4, natural
/// alignment), as the SDK's own `TIB` and `PIB` lay out for x86-64.
pub const WE_TIB_OFFSET: u32 = 0x80;
pub const WE_PIB_OFFSET: u32 = 0x40;
pub(crate) mod we_tib {
    pub const PEXCHAIN: u32 = 0x00;
    pub const PSTACK: u32 = 0x08;
    pub const PSTACKLIMIT: u32 = 0x10;
    pub const PTIB2: u32 = 0x18;
    pub const VERSION: u32 = 0x20;
    pub const ORDINAL: u32 = 0x24;
}
mod we_pib {
    pub const PID: u32 = 0x00;
    pub const PPID: u32 = 0x04;
    pub const HMTE: u32 = 0x08;
    pub const PCHCMD: u32 = 0x10;
    pub const PCHENV: u32 = 0x18;
    pub const STATUS: u32 = 0x20;
    pub const TYPE: u32 = 0x24;
}
/// The 32-bit TIB's members (`tib_pstack` … `tib_ordinal`) and PIB's, by
/// their offsets there.
const TIB32_PSTACK: u32 = 0x04;
const TIB32_PSTACKLIMIT: u32 = 0x08;
const TIB32_VERSION: u32 = 0x10;
const TIB32_ORDINAL: u32 = 0x14;
const PIB32_HMTE: u32 = 0x08;
const PIB32_STATUS: u32 = 0x14;
const PIB32_TYPE: u32 = 0x18;

/// A long-mode interrupt gate to `handler` through code selector
/// `selector`, as its two 8-byte halves (Intel SDM Vol. 3A, 6.14.1): offset
/// 15:0, the selector, IST 0, the type and attributes, offset 31:16; then
/// offset 63:32 and a reserved half.
pub fn long_mode_gate(handler: u64, selector: u16) -> [u64; 2] {
    let low = (handler & 0xFFFF) | (u64::from(selector) << 16) | (INTERRUPT_GATE_64 << 40) | (((handler >> 16) & 0xFFFF) << 48);
    [low, handler >> 32]
}

/// A WE thread's code and data segments at ring 3 (from `template`, a
/// segment state to fill): 64-bit code, flat data.
pub(crate) fn user_segments(template: &super::vm_backend::GuestSegment) -> (super::vm_backend::GuestSegment, super::vm_backend::GuestSegment) {
    use super::ring::{user_selector, USER_RING};
    const CODE_TYPE: u8 = 11; // execute/read, accessed
    const DATA_TYPE: u8 = 3; // read/write, accessed
    let mut cs = template.clone();
    cs.base = 0; cs.limit = 0xFFFF_FFFF; cs.g = 1; cs.present = 1; cs.s = 1; cs.type_ = CODE_TYPE;
    cs.l = 1; cs.db = 0; // 64-bit code
    cs.selector = user_selector(0x08); cs.dpl = USER_RING;
    let mut ds = cs.clone();
    ds.type_ = DATA_TYPE; ds.l = 0; ds.db = 1; ds.selector = user_selector(0x10);
    (cs, ds)
}

/// A member of a structure a WE call converts (`STRUCT_CALLS`): its
/// offsets in the 64-bit layout (`at64`) and the 32-bit one the handlers
/// read (`at32`).
#[derive(Debug, Clone, Copy)]
enum Member {
    /// A pointer: 8 bytes, below 4 GB, becoming 4.
    Pointer { at64: u32, at32: u32 },
    /// A pointer or a resource's mark, `MAKELONG(id, 0xFFFF)` (`HELPINIT`'s
    /// help table): the mark becomes its 32 bits, also when 64-bit code
    /// sign-extended it (`MAKELONG` is a signed `LONG`); anything else as a
    /// `Pointer`.
    PointerOrResource { at64: u32, at32: u32 },
    /// Bytes laid out alike: copied as they are, both ways.
    Bytes { at64: u32, at32: u32, len: u32 },
    /// The structure's own `ULONG` length (`PROGDETAILS.Length`, which a
    /// handler checks): narrowed to the 32-bit end of the members the
    /// 64-bit length covers whole (`narrow_length`), never written back.
    Length { at64: u32, at32: u32 },
    /// The same as a `USHORT` (`VIOMODEINFO.cb`).
    Length16 { at64: u32, at32: u32 },
    /// A message parameter (`MPARAM`, ADR-0188 addendum 2): the handler
    /// gets its low half (and it whole through `qmsg_mparams`); it comes
    /// back zero-extended, or whole as `note_qmsg_mparams` gives it.
    Mparam { at64: u32, at32: u32 },
    /// A 64-bit value the call only writes (a window procedure
    /// `WinQueryClassInfo` gives, the `MPARAM`s `WinGetMsg` fills): not
    /// read, so whatever the program left there is never refused; it
    /// comes back zero-extended.
    Out64 { at64: u32, at32: u32 },
}

impl Member {
    /// Its offsets and lengths: `(at64, at32, len64, len32)`.
    fn extent(self) -> (u32, u32, u32, u32) {
        match self {
            Member::Pointer { at64, at32 } | Member::PointerOrResource { at64, at32 } => (at64, at32, 8, 4),
            Member::Bytes { at64, at32, len } => (at64, at32, len, len),
            Member::Length { at64, at32 } => (at64, at32, 4, 4),
            Member::Length16 { at64, at32 } => (at64, at32, 2, 2),
            Member::Mparam { at64, at32 } | Member::Out64 { at64, at32 } => (at64, at32, 8, 4),
        }
    }
}

/// A 64-bit structure's length `len64` as the 32-bit layout's: the end of
/// the last 32-bit member whose 64-bit member lies within it (so a
/// program giving the whole 64-bit size gives the whole 32-bit one).
fn narrow_length(layout: &Layout, len64: u32) -> u32 {
    layout.members.iter().map(|m| m.extent())
        .filter(|&(at64, _, l64, _)| at64 + l64 <= len64)
        .map(|(_, at32, _, l32)| at32 + l32).max().unwrap_or(0)
}

/// A structure laid out otherwise in 64-bit code (ADR-0180 addendum,
/// robustness part 11; Warpine's own, from the SDK's headers as GCC lays
/// them out under `__x86_64__`, held to them by
/// `we_layouts_match_the_sdk_headers`): its sizes and members, every byte
/// of the 32-bit layout covered.
#[derive(Debug)]
pub struct Layout {
    size64: u32,
    size32: u32,
    members: &'static [Member],
}

/// `EAOP2`: two list pointers and the error offset (the lists themselves
/// are laid out alike).
static EAOP2: Layout = Layout { size64: 24, size32: 12, members: &[
    Member::Pointer { at64: 0, at32: 0 }, Member::Pointer { at64: 8, at32: 4 },
    Member::Bytes { at64: 16, at32: 8, len: 4 },
] };
/// `FILELOCKL`: two `LONGLONG`s, alike in both (marked only for its 64-bit
/// members).
static FILELOCKL: Layout = Layout { size64: 16, size32: 16, members: &[
    Member::Bytes { at64: 0, at32: 0, len: 16 },
] };
/// `PRFPROFILE` (packed in the SDK): two counts and two string pointers.
static PRFPROFILE: Layout = Layout { size64: 24, size32: 16, members: &[
    Member::Bytes { at64: 0, at32: 0, len: 4 }, Member::Pointer { at64: 4, at32: 4 },
    Member::Bytes { at64: 12, at32: 8, len: 4 }, Member::Pointer { at64: 16, at32: 12 },
] };
/// `LISTIO` (packed): the handle, command and offset, the buffer pointer,
/// then the counts, results and reserved words.
static LISTIO: Layout = Layout { size64: 56, size32: 52, members: &[
    Member::Bytes { at64: 0, at32: 0, len: 12 }, Member::Pointer { at64: 12, at32: 12 },
    Member::Bytes { at64: 20, at32: 16, len: 36 },
] };
/// `LISTIOL` (packed): as `LISTIO` with a `LONGLONG` offset.
static LISTIOL: Layout = Layout { size64: 60, size32: 56, members: &[
    Member::Bytes { at64: 0, at32: 0, len: 16 }, Member::Pointer { at64: 16, at32: 16 },
    Member::Bytes { at64: 24, at32: 20, len: 36 },
] };

/// `PROGDETAILS` (`pmshl.h`, 4-byte packed): its length, the `PROGTYPE`
/// (two `ULONG`s), six string pointers, then `swpInitial` (an `SWP`, laid
/// out alike).
static PROGDETAILS: Layout = Layout { size64: 96, size32: 72, members: &[
    Member::Length { at64: 0, at32: 0 }, Member::Bytes { at64: 4, at32: 4, len: 8 },
    Member::Pointer { at64: 12, at32: 12 }, Member::Pointer { at64: 20, at32: 16 }, Member::Pointer { at64: 28, at32: 20 },
    Member::Pointer { at64: 36, at32: 24 }, Member::Pointer { at64: 44, at32: 28 }, Member::Pointer { at64: 52, at32: 32 },
    Member::Bytes { at64: 60, at32: 36, len: 36 },
] };
/// `PROGTITLE` (4-byte packed): the program's handle, its `PROGTYPE`, its
/// title pointer.
/// Converted by no call since the program list's queries write their own
/// at the program's width (`pmshapi.rs`, round nine follow-ups); kept for
/// the layout test, which holds `pmshapi`'s sizes to it.
#[cfg(test)]
static PROGTITLE: Layout = Layout { size64: 20, size32: 16, members: &[
    Member::Bytes { at64: 0, at32: 0, len: 12 }, Member::Pointer { at64: 12, at32: 12 },
] };

/// One `PSZ` of an array of them: `DevOpenDC`'s `PDEVOPENDATA` and
/// `SplQmOpen`'s `PQMOPENDATA` (a `DEVOPENSTRUC`'s fields, as many as the
/// call's count names, so no field past them is read; round eight W1).
static PSZ_ITEM: Layout = Layout { size64: 8, size32: 4, members: &[Member::Pointer { at64: 0, at32: 0 }] };
/// One `PSZ` of a table of them the call reads as many as its count
/// names: `DrgDragFiles`' files, types and target names (round nine W4).
static PSZ_LIST: Layout = Layout { size64: 8, size32: 4, members: &[Member::Pointer { at64: 0, at32: 0 }] };
/// `POLYGON` (`os2/pm.h`, 4-byte packed): its point count, then the
/// points' pointer.
static POLYGON: Layout = Layout { size64: 12, size32: 8, members: &[
    Member::Bytes { at64: 0, at32: 0, len: 4 }, Member::Pointer { at64: 4, at32: 4 },
] };

/// `VIOMODEINFO` (`os2/sub.h`, 2-byte packed): its length `cb`, the mode's
/// fields, then `ext_data_addr` (ADR-0180 addendum part 17).
static VIOMODEINFO: Layout = Layout { size64: 38, size32: 34, members: &[
    Member::Length16 { at64: 0, at32: 0 }, Member::Bytes { at64: 2, at32: 2, len: 28 }, Member::Pointer { at64: 30, at32: 30 },
] };
/// `VIOPHYSBUF`: the buffer's address, its length, a selector (and the
/// padding after it).
static VIOPHYSBUF: Layout = Layout { size64: 16, size32: 12, members: &[
    Member::Pointer { at64: 0, at32: 0 }, Member::Bytes { at64: 8, at32: 4, len: 8 },
] };

/// A 32-bit copy of a WE call's structure (`we_struct_call`), kept with
/// the call's chain while the program's code it calls runs (round nine
/// W3), released by [`super::Loader::we_release_kept`].
#[derive(Debug, Clone)]
pub(crate) struct WeKept {
    layout: &'static Layout,
    /// The program's structure (lowered) and the copy.
    at: u32,
    copy: u32,
    /// How many structures.
    n: u32,
    /// Whether the program gets it back.
    back: bool,
    /// A `QMSG`'s message parameters whole, as the handler wrote them.
    whole: Option<[u64; 2]>,
    /// The message they were written with: a copy whose message changed
    /// since (an accelerator's translation) keeps its own parameters
    /// (round nine W3 review).
    whole_msg: u32,
}

/// The whole message parameters of `kept`'s `QMSG` copy at `copy`, if
/// the handler or a hook wrote them (round nine W3).
pub(crate) fn kept_qmsg_whole(kept: &[WeKept], copy: u32) -> Option<[u64; 2]> {
    kept.iter().find(|k| k.copy == copy && std::ptr::eq(k.layout, &QMSG)).and_then(|k| k.whole)
}

/// A hook left `kept`'s `QMSG` copy at `copy` with these whole message
/// parameters (their low halves written into it).
pub(crate) fn set_kept_qmsg_whole(kept: &mut [WeKept], copy: u32, whole: [u64; 2], msg: u32) {
    if let Some(k) = kept.iter_mut().find(|k| k.copy == copy && std::ptr::eq(k.layout, &QMSG)) {
        (k.whole, k.whole_msg) = (Some(whole), msg);
    }
}

impl PartialEq for WeKept {
    fn eq(&self, o: &Self) -> bool {
        std::ptr::eq(self.layout, o.layout) && (self.at, self.copy, self.n, self.back, self.whole, self.whole_msg) == (o.at, o.copy, o.n, o.back, o.whole, o.whole_msg)
    }
}

/// `QMSG` (`os2/pm.h`): the window and message, `mp1` and `mp2` (64-bit
/// `MPARAM`s, ADR-0188 and its addendum 2), the time, the pointer's
/// position and a reserved word, laid out alike.
static QMSG: Layout = Layout { size64: 40, size32: 32, members: &[
    Member::Bytes { at64: 0, at32: 0, len: 8 }, Member::Mparam { at64: 8, at32: 8 }, Member::Mparam { at64: 16, at32: 12 },
    Member::Bytes { at64: 24, at32: 16, len: 16 },
] };
/// Where a 64-bit `QMSG`'s `mp1` lies (`mp2` follows it).
const QMSG_MP1_64: u32 = 8;

/// `CLASSINFO` (`os2/pm.h`, 4-byte packed) as `WinQueryClassInfo` fills
/// it: the class style, the window procedure (code, below 4 GB; written
/// back zero-extended) and the window words' size.
static CLASSINFO: Layout = Layout { size64: 16, size32: 12, members: &[
    Member::Bytes { at64: 0, at32: 0, len: 4 }, Member::Out64 { at64: 4, at32: 4 }, Member::Bytes { at64: 12, at32: 8, len: 4 },
] };

/// `FILEDLG` (`os2/pmstddlg.h`, 2-byte packed; round six W2): its size
/// and flags, `lReturn` / `lSRC`, seven pointers (the title, OK button,
/// dialog procedure, initial type and its list, initial drive and its
/// list), `hMod` and `szFullFile`, the file list's pointer, then its count,
/// the dialog's id, position and `sEAType`.
static FILEDLG: Layout = Layout { size64: 360, size32: 328, members: &[
    Member::Bytes { at64: 0, at32: 0, len: 20 },
    Member::Pointer { at64: 20, at32: 20 }, Member::Pointer { at64: 28, at32: 24 }, Member::Pointer { at64: 36, at32: 28 },
    Member::Pointer { at64: 44, at32: 32 }, Member::Pointer { at64: 52, at32: 36 }, Member::Pointer { at64: 60, at32: 40 },
    Member::Pointer { at64: 68, at32: 44 },
    Member::Bytes { at64: 76, at32: 48, len: 264 },
    Member::Pointer { at64: 340, at32: 312 },
    Member::Bytes { at64: 348, at32: 316, len: 12 },
] };
/// Where a 64-bit `FILEDLG`'s `papszFQFilename` lies.
const FILEDLG_FQ_FILENAME_64: u32 = 340;

/// `FONTDLG` (`os2/pmstddlg.h`, 2-byte packed; round six W2): its size
/// and presentation spaces, five pointers (the title, preview text, point
/// size list, dialog procedure, family name), then the rest alike.
static FONTDLG: Layout = Layout { size64: 188, size32: 168, members: &[
    Member::Bytes { at64: 0, at32: 0, len: 12 },
    Member::Pointer { at64: 12, at32: 12 }, Member::Pointer { at64: 20, at32: 16 }, Member::Pointer { at64: 28, at32: 20 },
    Member::Pointer { at64: 36, at32: 24 }, Member::Pointer { at64: 44, at32: 28 },
    Member::Bytes { at64: 52, at32: 32, len: 136 },
] };

/// `HELPINIT` (`os2/pmhelp.h`, 2-byte packed; round six W2): its length,
/// the return code, the tutorial's name, the help table (a pointer, or a
/// resource's `MAKELONG(id, 0xFFFF)`, kept as its 32 bits even
/// sign-extended), the modules'
/// and ids' words, the window's title, `fShowPanelId`, the libraries.
static HELPINIT: Layout = Layout { size64: 60, size32: 44, members: &[
    Member::Length { at64: 0, at32: 0 }, Member::Bytes { at64: 4, at32: 4, len: 4 },
    Member::Pointer { at64: 8, at32: 8 }, Member::PointerOrResource { at64: 16, at32: 12 },
    Member::Bytes { at64: 24, at32: 16, len: 16 }, Member::Pointer { at64: 40, at32: 32 },
    Member::Bytes { at64: 48, at32: 36, len: 4 }, Member::Pointer { at64: 52, at32: 40 },
] };

/// A structure argument the handler reads at its 64-bit layout itself
/// (round six W2: a standard dialog keeps its structure past the call,
/// `Loader::we_narrow_copy`; a help table's entries, `helpmgr.rs`): its
/// pointer is lowered, nothing converted.
static WIDE: Layout = Layout { size64: 0, size32: 0, members: &[] };

/// The structures the standard dialogs keep in a 32-bit copy while they
/// run, widened back at each commit (round six W2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WideStruct { FileDlg, FontDlg }

impl WideStruct {
    fn layout(self) -> &'static Layout {
        match self { WideStruct::FileDlg => &FILEDLG, WideStruct::FontDlg => &FONTDLG }
    }

    /// Its 64-bit size.
    pub(crate) fn size64(self) -> u32 { self.layout().size64 }
}

/// The structures this table converts, by name, for the layout test.
#[cfg(test)]
static LAYOUTS: &[(&str, &Layout)] = &[("EAOP2", &EAOP2), ("FILELOCKL", &FILELOCKL), ("PRFPROFILE", &PRFPROFILE),
                                       ("LISTIO", &LISTIO), ("LISTIOL", &LISTIOL), ("PROGDETAILS", &PROGDETAILS),
                                       ("PROGTITLE", &PROGTITLE), ("VIOMODEINFO", &VIOMODEINFO), ("VIOPHYSBUF", &VIOPHYSBUF), ("QMSG", &QMSG),
                                       ("CLASSINFO", &CLASSINFO), ("FILEDLG", &FILEDLG), ("FONTDLG", &FONTDLG), ("HELPINIT", &HELPINIT),
                                       ("POLYGON", &POLYGON)];

/// A structure argument of a call: argument `arg` points at one (or, with
/// `count`, as many as that argument says) laid out as `layout`; `back`:
/// the call writes into it, so its members but the pointers are copied
/// back after; `levels`: only when argument `.0` (an information level)
/// is one of `.1` (a buffer that is an `EAOP2` at those levels alone).
#[derive(Debug)]
struct StructArg {
    arg: usize,
    layout: &'static Layout,
    count: Option<usize>,
    back: bool,
    levels: Option<(usize, &'static [u32])>,
}

/// The calls whose structures WE programs pass laid out for 64-bit code
/// (ADR-0180 addendum, robustness part 11): converted into a 32-bit copy
/// in a Warpine allocation for the handler, as `TABLE_CALLS` converts a
/// table, where the generated table allowed them only NULL.
static STRUCT_CALLS: &[(&str, &str, &[StructArg])] = &[
    ("DOSCALLS", "DosOpen", &[StructArg { arg: 7, layout: &EAOP2, count: None, back: true, levels: None }]),
    ("DOSCALLS", "DosProtectOpen", &[StructArg { arg: 7, layout: &EAOP2, count: None, back: true, levels: None }]),
    ("DOSCALLS", "DosCreateDir", &[StructArg { arg: 1, layout: &EAOP2, count: None, back: true, levels: None }]),
    ("DOSCALLS", "DosSetFileLocksL", &[StructArg { arg: 1, layout: &FILELOCKL, count: None, back: false, levels: None },
                                       StructArg { arg: 2, layout: &FILELOCKL, count: None, back: false, levels: None }]),
    ("DOSCALLS", "DosProtectSetFileLocksL", &[StructArg { arg: 1, layout: &FILELOCKL, count: None, back: false, levels: None },
                                              StructArg { arg: 2, layout: &FILELOCKL, count: None, back: false, levels: None }]),
    ("DOSCALLS", "DosCancelLockRequestL", &[StructArg { arg: 1, layout: &FILELOCKL, count: None, back: false, levels: None }]),
    ("DOSCALLS", "DosListIO", &[StructArg { arg: 2, layout: &LISTIO, count: Some(1), back: true, levels: None }]),
    ("DOSCALLS", "DosListIOL", &[StructArg { arg: 2, layout: &LISTIOL, count: Some(1), back: true, levels: None }]),
    ("PMSHAPI", "PrfQueryProfile", &[StructArg { arg: 1, layout: &PRFPROFILE, count: None, back: true, levels: None }]),
    ("PMSHAPI", "PrfReset", &[StructArg { arg: 1, layout: &PRFPROFILE, count: None, back: false, levels: None }]),
    // The program list's and WinStartApp's PROGDETAILS (ADR-0180 addendum
    // part 15); the program list is empty, so nothing is written back.
    ("PMSHAPI", "PrfAddProgram", &[StructArg { arg: 1, layout: &PROGDETAILS, count: None, back: false, levels: None }]),
    ("PMSHAPI", "PrfChangeProgram", &[StructArg { arg: 2, layout: &PROGDETAILS, count: None, back: false, levels: None }]),
    // The queries write their structures with the strings after them into
    // the program's own buffer, at its width (round nine follow-ups).
    ("PMSHAPI", "PrfQueryDefinition", &[StructArg { arg: 2, layout: &WIDE, count: None, back: false, levels: None }]),
    ("PMSHAPI", "PrfQueryProgramTitles", &[StructArg { arg: 2, layout: &WIDE, count: None, back: false, levels: None }]),
    ("PMSHAPI", "WinStartApp", &[StructArg { arg: 1, layout: &PROGDETAILS, count: None, back: false, levels: None }]),
    // VIO's (ADR-0180 addendum part 17), its arguments in WE's order (the
    // Pascal slots': the handle first).
    ("VIOCALLS", "VioGetMode", &[StructArg { arg: 1, layout: &VIOMODEINFO, count: None, back: true, levels: None }]),
    ("VIOCALLS", "VioSetMode", &[StructArg { arg: 1, layout: &VIOMODEINFO, count: None, back: false, levels: None }]),
    ("VIOCALLS", "VioGetPhysBuf", &[StructArg { arg: 1, layout: &VIOPHYSBUF, count: None, back: true, levels: None }]),
    // PM's message queue (ADR-0188): QMSG with 64-bit MPARAMs.
    ("PMWIN", "WinGetMsg", &[StructArg { arg: 1, layout: &QMSG, count: None, back: true, levels: None }]),
    ("PMWIN", "WinPeekMsg", &[StructArg { arg: 1, layout: &QMSG, count: None, back: true, levels: None }]),
    ("PMWIN", "WinDispatchMsg", &[StructArg { arg: 1, layout: &QMSG, count: None, back: false, levels: None }]),
    ("PMWIN", "WinQueryClassInfo", &[StructArg { arg: 2, layout: &CLASSINFO, count: None, back: true, levels: None }]),
    // A printer's open data (round eight W1, ADR-0202).
    ("PMGPI", "DevOpenDC", &[StructArg { arg: 4, layout: &PSZ_ITEM, count: Some(3), back: false, levels: None }]),
    ("PMSPL", "SplQmOpen", &[StructArg { arg: 2, layout: &PSZ_ITEM, count: Some(1), back: false, levels: None }]),
    ("PMGPI", "GpiPolygons", &[StructArg { arg: 2, layout: &POLYGON, count: Some(1), back: false, levels: None }]),
    // The other calls taking a QMSG, and the help manager's and standard
    // dialogs' structures (round six W2).
    ("PMWIN", "WinTranslateAccel", &[StructArg { arg: 3, layout: &QMSG, count: None, back: true, levels: None }]),
    ("PMWIN", "WinGetDlgMsg", &[StructArg { arg: 1, layout: &QMSG, count: None, back: true, levels: None }]),
    ("PMWIN", "WinCallMsgFilter", &[StructArg { arg: 1, layout: &QMSG, count: None, back: false, levels: None }]),
    ("HELPMGR", "WinCreateHelpInstance", &[StructArg { arg: 1, layout: &HELPINIT, count: None, back: true, levels: None }]),
    ("HELPMGR", "WinCreateHelpTable", &[StructArg { arg: 1, layout: &WIDE, count: None, back: false, levels: None }]),
    ("PMCTLS", "WinFileDlg", &[StructArg { arg: 2, layout: &WIDE, count: None, back: false, levels: None }]),
    // Round nine W4: Warpine allocates a WE program's DRAGTRANSFERs at its
    // width, and writes WinEnumObjectClasses' chain at it; DrgDragFiles'
    // tables of names converted, as many as its count.
    ("PMDRAG", "DrgFreeDragtransfer", &[StructArg { arg: 0, layout: &WIDE, count: None, back: false, levels: None }]),
    ("PMDRAG", "DrgPostTransferMsg", &[StructArg { arg: 2, layout: &WIDE, count: None, back: false, levels: None }]),
    ("PMWP", "WinEnumObjectClasses", &[StructArg { arg: 0, layout: &WIDE, count: None, back: false, levels: None }]),
    ("PMDRAG", "DrgDragFiles", &[StructArg { arg: 1, layout: &PSZ_LIST, count: Some(4), back: false, levels: None },
                                 StructArg { arg: 2, layout: &PSZ_LIST, count: Some(4), back: false, levels: None },
                                 StructArg { arg: 3, layout: &PSZ_LIST, count: Some(4), back: false, levels: None }]),
    ("PMCTLS", "WinFreeFileDlgList", &[StructArg { arg: 0, layout: &WIDE, count: None, back: false, levels: None }]),
    ("PMCTLS", "WinFontDlg", &[StructArg { arg: 2, layout: &WIDE, count: None, back: false, levels: None }]),
    // The information calls whose buffer is an EAOP2 at one level (else
    // data laid out alike): FIL_QUERYEASFROMLIST to query, FIL_QUERYEASIZE
    // (level 2) to set.
    ("DOSCALLS", "DosQueryPathInfo", &[StructArg { arg: 2, layout: &EAOP2, count: None, back: true, levels: Some((1, &[FIL_QUERYEASFROMLIST, FIL_QUERYEASFROMLISTL])) }]),
    ("DOSCALLS", "DosQueryFileInfo", &[StructArg { arg: 2, layout: &EAOP2, count: None, back: true, levels: Some((1, &[FIL_QUERYEASFROMLIST, FIL_QUERYEASFROMLISTL])) }]),
    ("DOSCALLS", "DosSetPathInfo", &[StructArg { arg: 2, layout: &EAOP2, count: None, back: true, levels: Some((1, &[FIL_QUERYEASIZE])) }]),
    ("DOSCALLS", "DosSetFileInfo", &[StructArg { arg: 2, layout: &EAOP2, count: None, back: true, levels: Some((1, &[FIL_QUERYEASIZE])) }]),
];

/// The whole message parameters of the WE PM call this thread is making
/// (ADR-0188 addendum 2). The PM handlers read their arguments as a
/// 32-bit caller's stack slots; an `MPARAM` reaches them as its low half,
/// and `mparam` gives it whole. Set only while the call's handler runs,
/// which never runs guest code: a call into the program is an
/// `ApiResult` the handler returns.
#[derive(Clone, Copy, Default)]
struct WideMparams {
    /// Argument i whole, for the bits of `set`.
    args: [u64; MAX_ARGS],
    set: u16,
    /// A `QMSG`'s `mp1` / `mp2` whole: the one `WinDispatchMsg` was given,
    /// or the one `WinGetMsg` / `WinPeekMsg` wrote (`note_qmsg_mparams`).
    qmsg: Option<[u64; 2]>,
}

thread_local! {
    static WIDE_MPARAMS: std::cell::Cell<WideMparams> = std::cell::Cell::new(WideMparams::default());
}

/// Argument `k` of the PM call being made, a message parameter whose low
/// half is `low`: whole when a WE program passed it, else `low`.
pub(crate) fn mparam(k: usize, low: u32) -> u64 {
    let w = WIDE_MPARAMS.with(|c| c.get());
    if k < MAX_ARGS && w.set & (1 << k) != 0 && w.args[k] as u32 == low { w.args[k] } else { u64::from(low) }
}

/// The `QMSG` `WinDispatchMsg` was given, whose `mp1` / `mp2` read as
/// `low`: its message parameters whole when a WE program gave it.
pub(crate) fn qmsg_mparams(low: [u32; 2]) -> [u64; 2] {
    match WIDE_MPARAMS.with(|c| c.get()).qmsg {
        Some(w) if [w[0] as u32, w[1] as u32] == low => w,
        _ => low.map(u64::from),
    }
}

/// `WinGetMsg` / `WinPeekMsg` wrote a `QMSG` whose message parameters are
/// `wide` whole (a message a WE program posted to itself): the call
/// boundary writes them into the program's 64-bit `QMSG`.
pub(crate) fn note_qmsg_mparams(wide: [u64; 2]) {
    WIDE_MPARAMS.with(|c| c.set(WideMparams { qmsg: Some(wide), ..c.get() }));
}

/// Tests: argument `k` of the next PM call given whole as `v`, as a WE
/// program's call boundary does.
#[cfg(test)]
pub(crate) fn pass_whole_mparam(k: usize, v: u64) {
    WIDE_MPARAMS.with(|c| {
        let mut w = c.get();
        w.args[k] = v;
        w.set |= 1 << k;
        c.set(w);
    });
}

/// The modules whose calls take their marked strings and buffers past
/// 4 GB (`WeCall::strings`, `WeCall::buffers`) through copies below it
/// (ADR-0210 stage 6, its first slice): their handlers are done when they
/// return, so the copies can be written back and freed then.
const BOUNCE_MODULES: &[&str] = &["DOSCALLS"];
/// The longest string past 4 GB a call takes (with its NUL): a path or a
/// name, well inside it.
const BOUNCE_STRING_MAX: usize = 0x1_0000;
/// The largest buffer past 4 GB a call takes through a copy; a larger one
/// is refused as before (`DosRead` / `DosWrite`, native calls, move theirs
/// in chunks).
const BOUNCE_BUFFER_MAX: u32 = 0x10_0000;

/// A call's strings and buffers past 4 GB, copied into blocks of
/// Warpine's below it for its handler (ADR-0210 stage 6): each one's
/// address in the program, its copy's, its length and whether the call may
/// write it. The copies are freed when this goes.
pub(crate) struct Bounced<'a> {
    loader: &'a super::Loader,
    copies: Vec<Copied>,
}

/// One copy below 4 GB: the program's address, the copy's, its length and
/// whether the call may write it.
type Copied = (u64, u32, u32, bool);

impl Bounced<'_> {
    /// The program's address whose copy is at `copy`, if it is one (a
    /// call that returns its destination, `inet_ntop`).
    fn raised(&self, copy: u32) -> Option<u64> {
        self.copies.iter().find(|c| c.1 == copy).map(|c| c.0)
    }

    /// The copy of the program's address `va`, if it has one.
    fn lower(&self, va: u64) -> Option<u32> {
        self.copies.iter().find(|c| c.0 == va).map(|c| c.1)
    }

    /// Copy what the call wrote back to the program's memory; false when a
    /// page there could not be written (freed by another thread meanwhile).
    fn write_back(&self) -> bool {
        self.copies.iter().filter(|c| c.3).all(|&(va, copy, len, _)| {
            self.loader.guest_read_bytes(copy, len as usize).and_then(|data| self.loader.we_write_bytes(va, &data)).is_some()
        })
    }
}

impl Drop for Bounced<'_> {
    fn drop(&mut self) {
        let mut mem = self.loader.shared.mem_mgr.lock_or_recover();
        for &(_, copy, _, _) in &self.copies { mem.free(copy); }
    }
}

/// The strings and buffers past 4 GB a thread's PM calls were given,
/// copied below it (ADR-0210 stage 6, the PM modules): each call's stack
/// pointer with its copies (the program's address, the copy's, its length,
/// whether the call may write it). A PM call may run the program before it
/// returns (a window procedure, itself making calls), so its copies stay
/// until the thread's stack pointer is above the call's: then it has
/// returned, and what it wrote goes back to the program's memory.
#[derive(Default)]
pub(crate) struct KeptCopies(Vec<(u64, Vec<Copied>)>);

impl KeptCopies {
    /// The copies of the calls that have returned with the stack pointer
    /// at `rsp`, taken out: those made from below it, and with `at_too`
    /// (a new call made from `rsp`) those made from it.
    fn returned(&mut self, rsp: u64, at_too: bool) -> Vec<Copied> {
        let mut out = Vec::new();
        self.0.retain(|(at, copies)| {
            if *at > rsp || (*at == rsp && !at_too) { return true; }
            out.extend(copies.iter().copied());
            false
        });
        out
    }

    /// How many calls' copies are kept.
    #[cfg(test)]
    fn len(&self) -> usize { self.0.len() }
}

/// The PMWIN calls whose marked pointers besides strings are copied too:
/// each a single record of its type's size (a `RECTL`, a `POINTL`, an
/// `SWP`, a `ULONG`'s place) or a buffer with its length. The rows mark an
/// array's pointer the same way (`WinMapWindowPoints`' points, with their
/// count elsewhere), and a copy of one element would cut it short, so a
/// call is named here once its pointers are known to be single. PMGPI's
/// are mostly arrays of points and are not here yet.
const PM_RECORD_CALLS: &[&str] = &[
    "WinBeginPaint", "WinCalcFrameRect", "WinCopyRect", "WinCreateCursor", "WinCreateStdWindow", "WinDrawBitmap",
    "WinDrawBorder", "WinDrawText", "WinEqualRect", "WinFillRect", "WinGetMaxPosition", "WinGetMinPosition",
    "WinInflateRect", "WinIntersectRect", "WinInvalidateRect", "WinInvertRect", "WinIsRectEmpty", "WinMakeRect",
    "WinOffsetRect", "WinPtInRect", "WinQueryCursorInfo", "WinQueryDlgItemShort", "WinQueryMsgPos",
    "WinQueryPointerInfo", "WinQueryPointerPos", "WinQueryPresParam", "WinQueryUpdateRect", "WinQueryWindowPos",
    "WinQueryWindowProcess", "WinQueryWindowRect", "WinRealizePalette", "WinScrollWindow", "WinSetPresParam",
    "WinSetRect", "WinSetRectEmpty", "WinSubtractRect", "WinTrackRect", "WinUnionRect", "WinValidateRect",
    "WinWindowFromPoint",
];

thread_local! {
    static KEPT_COPIES: std::cell::RefCell<KeptCopies> = std::cell::RefCell::new(KeptCopies::default());
}

/// Whether the thread has copies of a PM call to settle
/// ([`super::Loader::we_settle_returned`]).
pub(crate) fn has_kept_copies() -> bool {
    KEPT_COPIES.with(|k| !k.borrow().0.is_empty())
}

/// Whether a message parameter is past 32 bits.
pub(crate) fn is_wide(v: u64) -> bool {
    v > u64::from(u32::MAX)
}

/// The SOM calls WE programs make that the generated table cannot
/// describe (ADR-0189): `somInitMIClass`, whose parents' sequence comes
/// by value (on the stack in System V, the registry's three words), and
/// the procedures of methods without an implementation, which take
/// nothing.
const SOM_SPECIAL_CALLS: &[&str] = &["WrpSOMClass_somInitMIClass", "WrpSomMethodError", "WrpSomMethodNotImplemented"];

/// Structures one argument converts, at most (`DosListIO`'s entries).
const MAX_STRUCTS: u32 = 1024;
/// DEVOPENSTRUC's fields (`pszLogAddress` … `pszQueueProcParams`): the most
/// `PSZ`s a `DevOpenDC` / `SplQmOpen` open data is read for.
const DEVOPENSTRUC_FIELDS: u32 = 9;

/// The structure arguments of call `module.name`, if it has any.
fn struct_args(module: &str, name: &str) -> &'static [StructArg] {
    STRUCT_CALLS.iter().find(|(m, n, _)| *m == module && *n == name).map_or(&[], |(_, _, a)| a)
}

/// `n` structures of `layout` at `at` (64-bit) as the 32-bit layout's
/// bytes, each pointer as `lower` gives it (ADR-0187); `None` for one that
/// cannot be read or a pointer `lower` refuses.
fn narrow(read: &dyn Fn(u32, usize) -> Option<Vec<u8>>, lower: &dyn Fn(u64) -> Option<u32>, layout: &Layout, at: u32, n: u32) -> Option<Vec<u8>> {
    let all = read(at, (layout.size64 as usize).checked_mul(n as usize)?)?;
    let mut out = vec![0u8; layout.size32 as usize * n as usize];
    for (from, to) in all.chunks_exact(layout.size64 as usize).zip(out.chunks_exact_mut(layout.size32 as usize)) {
        for m in layout.members {
            match *m {
                Member::Pointer { at64, at32 } => {
                    let p = u64::from_le_bytes(from[at64 as usize..at64 as usize + 8].try_into().ok()?);
                    to[at32 as usize..at32 as usize + 4].copy_from_slice(&(if p == 0 { 0 } else { lower(p)? }).to_le_bytes());
                }
                Member::PointerOrResource { at64, at32 } => {
                    let p = u64::from_le_bytes(from[at64 as usize..at64 as usize + 8].try_into().ok()?);
                    let v = match resource_mark(p) {
                        Some(mark) => mark,
                        None if p == 0 => 0,
                        None => lower(p)?,
                    };
                    to[at32 as usize..at32 as usize + 4].copy_from_slice(&v.to_le_bytes());
                }
                Member::Bytes { at64, at32, len } => {
                    to[at32 as usize..(at32 + len) as usize].copy_from_slice(&from[at64 as usize..(at64 + len) as usize]);
                }
                Member::Length { at64, at32 } => {
                    let len64 = u32::from_le_bytes(from[at64 as usize..at64 as usize + 4].try_into().ok()?);
                    to[at32 as usize..at32 as usize + 4].copy_from_slice(&narrow_length(layout, len64).to_le_bytes());
                }
                Member::Length16 { at64, at32 } => {
                    let len64 = u16::from_le_bytes(from[at64 as usize..at64 as usize + 2].try_into().ok()?);
                    let len32 = narrow_length(layout, u32::from(len64)) as u16;
                    to[at32 as usize..at32 as usize + 2].copy_from_slice(&len32.to_le_bytes());
                }
                Member::Mparam { at64, at32 } => {
                    to[at32 as usize..at32 as usize + 4].copy_from_slice(&from[at64 as usize..at64 as usize + 4]);
                }
                Member::Out64 { .. } => {}
            }
        }
    }
    Some(out)
}

/// The 32-bit structures `narrow32` copied back over the 64-bit ones
/// `wide`: their members but the pointers.
fn widen_back(layout: &Layout, wide: &mut [u8], narrow32: &[u8]) {
    for (to, from) in wide.chunks_exact_mut(layout.size64 as usize).zip(narrow32.chunks_exact(layout.size32 as usize)) {
        for m in layout.members {
            match *m {
                Member::Bytes { at64, at32, len } => {
                    to[at64 as usize..(at64 + len) as usize].copy_from_slice(&from[at32 as usize..(at32 + len) as usize]);
                }
                Member::Mparam { at64, at32 } | Member::Out64 { at64, at32 } => {
                    let v = u32::from_le_bytes(from[at32 as usize..at32 as usize + 4].try_into().expect("4 bytes"));
                    to[at64 as usize..at64 as usize + 8].copy_from_slice(&u64::from(v).to_le_bytes());
                }
                _ => {}
            }
        }
    }
}

/// The calls whose 8-byte places (`pointer_outs`) are read as well as
/// written, by argument mask, and which of them hold pointers: UCONV's
/// conversions take the buffers' places (pointers, arguments 1 and 3) and
/// the counts left (2, 4, 5) in and give them back moved on. A pointer
/// there is lowered as an argument is (ADR-0187) and raised after the
/// call; a count's upper half must be 0. The other calls' places are only
/// written, so whatever they held is cleared.
const INOUT_PLACES: &[(&str, u16, u16)] = &[("UniUconvToUcs", 0b11_1110, 0b1010), ("UniUconvFromUcs", 0b11_1110, 0b1010)];

/// A WE exception's frame (`FRAME_WORDS`), as the crash report shows it:
/// the vector, error code, RIP, CS and RFLAGS (below 4 GB, so 32-bit).
pub fn exception_context(frame: [u64; FRAME_WORDS]) -> super::crash_dump::CrashContext {
    let [vector, error_code, rip, cs, rflags, rsp, _ss] = frame;
    // A fault above 4 GB (a jump there): the 64-bit values, not cut.
    if rip > u64::from(u32::MAX) {
        return super::crash_dump::CrashContext::UnhandledVmexit {
            description: format!("CPU exception #{vector} at RIP {rip:#018x} (RSP {rsp:#018x}, RFLAGS {rflags:#x}, error code {error_code:#x})"),
        };
    }
    super::crash_dump::CrashContext::GuestException {
        vector: vector as u32, error_code: error_code as u32, fault_eip: rip as u32,
        fault_cs: cs as u32, fault_eflags: rflags as u32,
    }
}

/// A call WE programs may make (ADR-0180 point 4), as `gen_api
/// gen-we-calls` writes them into `we_calls.rs` from the SDK headers: the
/// registry's name; which of its arguments are pointers (bit i: argument
/// i), checked whole; which point to pointers, whose 8-byte places' upper
/// halves are cleared before the call (the handler writes the low half);
/// which point to data laid out otherwise in 64-bit code, NULL only. The
/// others are 32-bit values, whose registers' upper halves the psABI
/// leaves undefined, truncated.
pub(crate) struct WeCall {
    pub module: &'static str,
    pub name: &'static str,
    /// Its flat ordinal (`os2api.def`'s, the module's base added).
    pub ordinal: u32,
    /// The prototype's argument count (the registry's `argc` serves the
    /// trace only, and is not always the handler's).
    pub args: u8,
    pub pointers: u16,
    pub null_only: u16,
    pub pointer_outs: u16,
    /// 64-bit values that must fit in 32 bits, never lowered: window and
    /// dialog procedures (ADR-0188).
    pub narrow_values: u16,
    /// Message parameters (`MPARAM`): never lowered; the PM handlers take
    /// them whole (`mparam`, ADR-0188 addendum 2).
    pub mparams: u16,
    /// Strings the call only reads (`PCSZ`): past 4 GB, copied below it
    /// for the call (ADR-0210 stage 6, the generated buffer marks).
    pub strings: u16,
    /// Buffers with their lengths (by their names, `pInfoBuf` / `cbInfoBuf`):
    /// the buffer's argument, its length's, whether the call may write it.
    pub buffers: &'static [(u8, u8, bool)],
    /// Pointers to data of a size the type gives (`PULONG`, a plain
    /// structure): the argument, the size, whether the call may write it.
    pub fixed: &'static [(u8, u32, bool)],
    /// Pointers to arrays of a type laid out alike at both widths: the
    /// argument, how its length is told, the element's size, whether the
    /// call may write it (round fourteen W1).
    pub arrays: &'static [(u8, WeCount, u32, bool)],
    /// How the call's result reaches the program in RAX.
    pub result: WeResult,
    /// What the call answers when its arguments are refused.
    pub refused: WeRefused,
}

/// How an array argument's length is told (`gen_api`'s `ARRAY_PARAMS`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WeCount {
    /// One element.
    One,
    /// Argument i is the number of elements.
    Count(u8),
    /// Argument i is the length in bytes.
    Bytes(u8),
    /// Argument i points to the number of elements (a `ULONG`).
    Through(u8),
    /// Two strings, one after the other (`DosExecPgm`'s arguments).
    Pair,
    /// Strings up to an empty one (`DosExecPgm`'s environment).
    List,
}

/// What a WE call answers when its arguments cannot be passed (a pointer
/// above the window, a value past 32 bits; ADR-0188 addendum 7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WeRefused {
    /// `ERROR_INVALID_PARAMETER`: the call returns an error code (an
    /// `APIRET`, `SPLERR`), or its module has no error of its own to set.
    Code,
    /// A PM call's failure: 0 (FALSE, NULLHANDLE, `GPI_ERROR`) with
    /// `PMERR_INVALID_PARAMETERS` as the thread's PM error, as a 32-bit
    /// program's call fails; 87 would read as a handle or TRUE.
    PmFailure,
}

/// How a WE call's 32-bit result reaches the program's RAX.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WeResult {
    /// Zero-extended: an `APIRET`, a handle, an unsigned value.
    Plain,
    /// Sign-extended: a signed `long`, `int` or `short` (ADR-0189: SOM's
    /// `long` results are 64-bit in WE).
    Signed,
    /// A data pointer: raised to the high-memory window when it lies in
    /// the pool (ADR-0187), as `WinQueryWindowPtr` gives back what
    /// `WinSetWindowPtr` kept.
    Pointer,
}

impl WeResult {
    /// RAX for result `v`.
    fn rax(self, loader: &super::Loader, v: u32) -> u64 {
        match self {
            WeResult::Plain => u64::from(v),
            WeResult::Signed => v as i32 as i64 as u64,
            WeResult::Pointer => loader.we_raise(v),
        }
    }
}

use super::we_calls::{PM_FAILURE_MODULES, WE_CALLS};

/// A message call whose first arguments are a table of string pointers and
/// its count (ADR-0180 addendum): in a WE program the table's entries are 8
/// bytes, so Warpine checks each below 4 GB and hands the handler a 4-byte
/// copy. Their other pointers as `WeCall`'s (bit per argument).
struct TableCall {
    module: &'static str,
    name: &'static str,
    args: u8,
    pointers: u16,
    table: usize,
    count: usize,
}

static TABLE_CALLS: &[TableCall] = &[
    // DosInsertMessage(PCHAR *pTable, ULONG cTable, PCSZ pszMsg, ULONG cbMsg,
    //                  PCHAR pBuf, ULONG cbBuf, PULONG pcbMsg)
    TableCall { module: "MSG", name: "DosInsertMessage", args: 7, pointers: 0b101_0101, table: 0, count: 1 },
    // DosGetMessage as its import takes it (MSG.6, the SDK's msgstub.c): the
    // bound message segment first, then PCHAR *pTable, ULONG cTable, PCHAR
    // pBuf, ULONG cbBuf, ULONG msgnumber, PCSZ pszFile, PULONG pcbMsg.
    TableCall { module: "MSG", name: "DosGetMessage", args: 8, pointers: 0b1100_1011, table: 1, count: 2 },
];
/// The most entries a message table holds (`%1` … `%9`).
const MAX_TABLE_ENTRIES: u32 = 9;
/// Why a WE call was refused before its handler ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refusal {
    /// An argument or a structure it points to cannot be passed.
    Arguments,
    /// No memory for a structure's 32-bit copy.
    NoMemory,
}

/// The WE call made at thunk `ordinal`: its registry entry and the table's
/// row, or None for a call WE programs cannot make yet.
fn we_call(ordinal: u32) -> Option<(&'static api_registry::ApiEntry, &'static WeCall)> {
    let entry = api_registry::find(ordinal)?;
    WE_CALLS.iter().find(|c| c.module == entry.module && c.name == entry.name).map(|c| (entry, c))
}

/// A VIO, KBD or MOU call from a WE program (ADR-0180 addendum, part
/// 17): its module, its ordinal within the module and the table's row.
fn we_subsystem(ordinal: u32) -> Option<(&'static str, u32, &'static WeCall)> {
    let (module, base) = if (KBDCALLS_BASE..VIOCALLS_BASE).contains(&ordinal) {
        ("KBDCALLS", KBDCALLS_BASE)
    } else if (VIOCALLS_BASE..SESMGR_BASE).contains(&ordinal) {
        ("VIOCALLS", VIOCALLS_BASE)
    } else if (MOUCALLS_BASE..PMSHAPI_BASE).contains(&ordinal) {
        ("MOUCALLS", MOUCALLS_BASE)
    } else {
        return None;
    };
    WE_CALLS.iter().find(|c| c.ordinal == ordinal && c.module == module).map(|c| (module, ordinal - base, c))
}

/// A PMWIN or PMGPI call from a WE program (ADR-0188): its module, its
/// ordinal within the module and the table's row.
fn we_pm(ordinal: u32) -> Option<(&'static str, u32, &'static WeCall)> {
    let (module, base) = if (PMWIN_BASE..PMGPI_BASE).contains(&ordinal) {
        ("PMWIN", PMWIN_BASE)
    } else if (PMGPI_BASE..KBDCALLS_BASE).contains(&ordinal) {
        ("PMGPI", PMGPI_BASE)
    } else {
        return None;
    };
    WE_CALLS.iter().find(|c| c.ordinal == ordinal && c.module == module).map(|c| (module, ordinal - base, c))
}

/// Registry calls whose MPARAMs are lowered as a built-in window's
/// handling lowers them (`Loader::builtin_mparam`), not refused past 32
/// bits: the built-in classes' window procedure, which a WE subclass
/// passes its messages on to (round thirteen's review).
const LOWERED_MPARAM_CALLS: &[(&str, &str)] = &[("WARPINE", "WrpBuiltinWindowProc")];

/// The calls taking WE's own 64-bit exception records (`we_xcpt.rs`).
const EXCEPTION_CALLS: &[&str] = &["DosSetExceptionHandler", "DosUnsetExceptionHandler", "DosRaiseException", "DosUnwindException"];

/// The memory calls, which take an address in the reservation area whole
/// ([`super::Loader::we_memory_call`]) and are registry calls otherwise.
const MEMORY_CALLS: &[&str] = &["DosAllocMem", "DosFreeMem", "DosSetMem", "DosQueryMem"];

/// How a WE program's call reaches its handler (ADR-0213 addendum
/// 2026-12-19): one route a call, decided by [`route`] alone, which the
/// dispatch follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Route {
    /// TCPIP64's sockets, through its own table (`tcpip64.rs`).
    Socket,
    /// [`EXCEPTION_CALLS`]: WE's own records.
    Exception,
    /// [`MEMORY_CALLS`].
    Memory,
    /// WARPINE.6 at a WE program's start.
    StartProcess,
    /// [`SOM_SPECIAL_CALLS`]: arguments the generated table cannot describe.
    SomSpecial,
    /// `DosGetInfoBlocks`: the 64-bit TIB and PIB.
    InfoBlocks,
    /// `DosExitList`: a 64-bit routine.
    ExitList,
    /// `DosCreateThread`: a WE thread, its parameter whole.
    CreateThread,
    /// [`TABLE_CALLS`]: a table of 8-byte string pointers.
    Table,
    /// PMWIN's and PMGPI's sub-dispatchers.
    Pm,
    /// VIOCALLS, KBDCALLS and MOUCALLS.
    Subsystem,
    /// `we_native::WE_NATIVE`: 64-bit pointers whole (ADR-0213).
    Native,
    /// A registry call through its generated row.
    Registry,
    /// No call a WE program can make.
    Unavailable,
}

/// The route of the call at `ordinal`, in the order the routes take
/// precedence.
pub(crate) fn route(ordinal: u32) -> Route {
    if ordinal.checked_sub(TCPIP64_BASE).and_then(super::tcpip64::call).is_some() { return Route::Socket; }
    let entry = api_registry::find(ordinal);
    let named = |module: &str, names: &[&str]| entry.is_some_and(|e| e.module == module && names.contains(&e.name));
    if named("DOSCALLS", EXCEPTION_CALLS) { return Route::Exception; }
    if ordinal == WARPINE_BASE + WRP_START_PROCESS { return Route::StartProcess; }
    let table = entry.is_some_and(|e| TABLE_CALLS.iter().any(|t| t.module == e.module && t.name == e.name));
    match we_call(ordinal) {
        None if named("SOM", SOM_SPECIAL_CALLS) => Route::SomSpecial,
        None if named("DOSCALLS", &["DosGetInfoBlocks"]) => Route::InfoBlocks,
        None if named("DOSCALLS", &["DosExitList"]) => Route::ExitList,
        None if named("DOSCALLS", &["DosCreateThread"]) => Route::CreateThread,
        _ if table => Route::Table,
        None if we_pm(ordinal).is_some() => Route::Pm,
        None if we_subsystem(ordinal).is_some() => Route::Subsystem,
        None => Route::Unavailable,
        Some(_) if named("DOSCALLS", MEMORY_CALLS) => Route::Memory,
        Some((e, _)) if super::we_native::find(e.module, e.name).is_some() => Route::Native,
        Some(_) => Route::Registry,
    }
}

/// What a call's pointers take of a program's memory past 4 GB, in the
/// reservation area (ADR-0213 addendum 2026-12-19). Below 4 GB and in the
/// pool's window every call takes them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Reach {
    /// No pointer among its arguments.
    Values,
    /// Every pointer, where it is: a native call, or a memory call (whose
    /// address in the area is taken whole; `DosAllocMem` without
    /// `OBJ_ANY` or `WRP_OBJ_AREA` is a registry call, its place below
    /// 4 GB or in the window).
    Whole,
    /// Every pointer, through copies below 4 GB of the lengths its row's
    /// marks give.
    Copied,
    /// Some pointers through copies; the others are refused there.
    Partly,
    /// None: a pointer there is refused.
    Window,
}

/// How many of `WE_CALLS`' rows reach how far (a test holds the rows to
/// it): the measure ADR-0213's stages bring down.
#[cfg(test)]
const REACH_COUNTS: &[(Reach, usize)] = &[(Reach::Values, 327), (Reach::Whole, 15), (Reach::Copied, 115), (Reach::Partly, 32), (Reach::Window, 509)];

/// How far `row`'s call reaches ([`Reach`]), from its [`route`] and its
/// marks as [`super::Loader::we_bounce_in`] uses them.
pub(crate) fn reach(row: &WeCall) -> Reach {
    let route = route(row.ordinal);
    let args = |marks: &mut dyn Iterator<Item = u8>| marks.fold(0u16, |m, k| m | (1 << k));
    let records = args(&mut row.buffers.iter().map(|b| b.0)) | args(&mut row.fixed.iter().map(|f| f.0))
        | args(&mut row.arrays.iter().map(|a| a.0));
    let copied = match route {
        Route::Registry if BOUNCE_MODULES.contains(&row.module) => row.strings | records,
        Route::Pm if PM_RECORD_CALLS.contains(&row.name) => row.strings | records,
        Route::Pm => row.strings,
        _ => 0,
    };
    // A pointer's place (`pointer_outs`) is raised after the call, not copied.
    let copied = copied & row.pointers & !row.pointer_outs;
    // A converted structure (`STRUCT_CALLS`) is lowered, never copied: its
    // call does not take every pointer there, whatever its marks say.
    let structs = !struct_args(row.module, row.name).is_empty();
    if row.pointers | row.null_only | row.mparams == 0 { Reach::Values }
    else if matches!(route, Route::Native | Route::Memory) { Reach::Whole }
    else if row.pointers != 0 && copied == row.pointers && row.mparams == 0 && !structs { Reach::Copied }
    else if copied != 0 { Reach::Partly }
    else { Reach::Window }
}

/// What the run loop does after a WE call.
pub(crate) enum WeCallEnd {
    /// The program goes on.
    Continue,
    /// The thread (or the process) ends.
    End(ThreadEnd),
    /// `DosExit(EXIT_PROCESS)` with this result code: the run loop starts
    /// the exit list, as for a 32-bit program.
    ExitProcess(u32),
    /// `DosExitList(EXLST_EXIT)` from an exit-list routine: the next one.
    ExitListNext,
    /// A call that calls the program back (a window procedure, a hook, a
    /// dialog's loop; ADR-0188): `vcpu.rs` makes the calls as for a 32-bit
    /// program, with WE's frames.
    Result(ApiResult),
    /// An exception nobody handled (`DosRaiseException`'s): the process
    /// ends after its exit list, whose routines get this termination code.
    Unhandled(u32),
}

impl super::Loader {
    /// Whether this process runs a WE program (ADR-0180).
    /// A subsystem call (VIO, KBD, MOU) with a WE program's arguments
    /// `args`: in the order of `os2/sub.h`'s reversed prototypes, which is
    /// the Pascal stack slots' (slot 4 the last documented argument, the
    /// first of `args`), so the sub-dispatchers read them as a 32-bit
    /// caller's stack (ADR-0180 addendum, part 17).
    fn we_subsystem_call(&self, vcpu_id: u32, module: &str, ordinal: u32, args: [u32; MAX_ARGS]) -> u32 {
        let slot = |off: u64| -> u32 {
            let k = (off / 4) as usize;
            if !off.is_multiple_of(4) || k == 0 || k > MAX_ARGS { 0 } else { args[k - 1] }
        };
        match module {
            "VIOCALLS" => self.viocalls_with(vcpu_id, ordinal, &slot),
            "KBDCALLS" => self.kbdcalls_with(ordinal, &slot),
            _ => self.moucalls_with(ordinal, &slot),
        }
    }

    /// A WE program's address as the guest address Warpine reaches it at
    /// (ADR-0187): one below 4 GB as it is, but not the pool's own
    /// addresses, which the program has no mapping of; one in the
    /// high-memory window (`WE_HIGH_BASE` and up, the pool's allocatable
    /// part) the pool's; None for any other.
    /// What a registry call's 8-byte places hold for the handler, planned
    /// before any is written (code review 2026-12-12): each in/out place
    /// (`inout`, its pointers `inout_pointers`) its value lowered (a
    /// pointer, ADR-0187) or narrowed (a count), each output-only pointer
    /// place (`pointer_outs`) its upper half cleared with the low half kept;
    /// `None`, nothing written, when any value cannot be or a place is not
    /// writable.
    fn we_place_writes(&self, args: &[u32], inout: u16, inout_pointers: u16, pointer_outs: u16) -> Option<Vec<(u32, u64)>> {
        let mut writes = Vec::new();
        for (i, &place) in args.iter().enumerate() {
            if place == 0 { continue; }
            let bit = 1u16 << i;
            if inout & bit != 0 {
                let lowered = match self.guest_read::<u64>(place)? {
                    0 => 0,
                    v if inout_pointers & bit != 0 => self.we_lower(v)?,
                    v => u32::try_from(v).ok()?,
                };
                if !self.guest_output_ok(place, 8) { return None; }
                writes.push((place, u64::from(lowered)));
            } else if pointer_outs & bit != 0 {
                // A pointer's place is 8 bytes: its upper half cleared, the
                // handler writes the low one.
                let low = self.guest_read::<u32>(place)?;
                if !self.guest_output_ok(place, 8) { return None; }
                writes.push((place, u64::from(low)));
            }
        }
        Some(writes)
    }

    pub(crate) fn we_lower(&self, va: u64) -> Option<u32> {
        self.we_lower_phys(va).and_then(|gpa| u32::try_from(gpa).ok())
    }

    /// [`Self::we_lower`] at 64 bits (ADR-0203 stage 3): the guest-physical
    /// address the call boundary reads and writes the program's memory at
    /// (`guest_read_phys` …); the handlers' `u32` arguments come from
    /// `we_lower`, which refuses an address past 4 GB.
    pub(crate) fn we_lower_phys(&self, va: u64) -> Option<super::guest_mem::GuestPhys> {
        lower_address(self.shared.we_pool.load(Ordering::Acquire), va).map(super::guest_mem::GuestPhys::from)
    }

    /// Read `len` bytes at a WE program's address `va`: below 4 GB or in
    /// the pool's window as lowered, in the region past 4 GB page by page
    /// through its entries (ADR-0210 stage 3).
    pub(crate) fn we_read_bytes(&self, va: u64, len: usize) -> Option<Vec<u8>> {
        match self.ext_offset(va) {
            Some(off) => self.ext_read_bytes(off, len),
            None => self.guest_read_bytes_phys(self.we_lower_phys(va)?, len),
        }
    }

    /// Write `data` at a WE program's address `va` (see [`Self::we_read_bytes`]).
    #[must_use = "a failed write must fail the call"]
    pub(crate) fn we_write_bytes(&self, va: u64, data: &[u8]) -> Option<()> {
        match self.ext_offset(va) {
            Some(off) => self.ext_write_bytes(off, data),
            None => self.guest_write_bytes_phys(self.we_lower_phys(va)?, data),
        }
    }

    pub(crate) fn we_read_u32(&self, va: u64) -> Option<u32> {
        self.we_read_bytes(va, 4).map(|b| u32::from_le_bytes(b[..4].try_into().expect("4 bytes")))
    }

    pub(crate) fn we_read_u64(&self, va: u64) -> Option<u64> {
        self.we_read_bytes(va, 8).map(|b| u64::from_le_bytes(b[..8].try_into().expect("8 bytes")))
    }

    #[must_use = "a failed write must fail the call"]
    pub(crate) fn we_write_u32(&self, va: u64, v: u32) -> Option<()> {
        self.we_write_bytes(va, &v.to_le_bytes())
    }

    #[must_use = "a failed write must fail the call"]
    pub(crate) fn we_write_u64(&self, va: u64, v: u64) -> Option<()> {
        self.we_write_bytes(va, &v.to_le_bytes())
    }

    /// The `i`th stack argument of a WE call (past its 8-byte return
    /// address) at `rsp`, read at 64 bits.
    /// Copy a call's strings and buffers that lie past 4 GB (`call`'s
    /// marks; arguments of `skip` left alone, taken whole) into blocks of
    /// Warpine's below it (ADR-0210 stage 6). A string longer than
    /// [`BOUNCE_STRING_MAX`], a buffer larger than [`BOUNCE_BUFFER_MAX`],
    /// or one whose pages cannot be read, refuses the argument, as a pointer
    /// past 4 GB was refused before.
    fn we_bounce_in(&self, call: &WeCall, argc: usize, registers: [u64; REGISTER_ARGS], stack: &impl Fn(usize) -> Option<u64>, skip: u16,
                    records: bool) -> Result<Bounced<'_>, ArgError> {
        let mut out = Bounced { loader: self, copies: Vec::new() };
        let arg = |k: usize| if k < REGISTER_ARGS { Some(registers[k]) } else { stack(k - REGISTER_ARGS) };
        let past = |k: usize| arg(k).filter(|&v| skip & (1 << k) == 0 && self.ext_offset(v).is_some());
        let keep = |out: &mut Bounced<'_>, k: usize, va: u64, data: &[u8], write: bool| -> Result<(), ArgError> {
            // One address given twice (`DosQueryMuxWaitSem(h, p, p, …)`):
            // its copy serves both when it holds the longer one, which a
            // later mark's would not (the call would read or write past
            // what is copied back), so that refuses the argument.
            if let Some(c) = out.copies.iter_mut().find(|c| c.0 == va) {
                if (c.2 as usize) < data.len() { return Err(ArgError::PointerAbove4Gb(k)); }
                c.3 |= write;
                return Ok(());
            }
            let len = u32::try_from(data.len()).map_err(|_| ArgError::PointerAbove4Gb(k))?;
            let copy = self.alloc_for_warpine(len.max(1)).ok_or(ArgError::PointerAbove4Gb(k))?;
            out.copies.push((va, copy, len, write));
            self.guest_write_bytes(copy, data).ok_or(ArgError::PointerAbove4Gb(k))
        };
        for k in (0..argc.min(MAX_ARGS)).filter(|k| call.strings & (1 << k) != 0) {
            let Some(va) = past(k) else { continue };
            let text = self.we_read_string(va, BOUNCE_STRING_MAX).ok_or(ArgError::PointerAbove4Gb(k))?;
            keep(&mut out, k, va, &text, false)?;
        }
        // The strings alone for a call whose other marks are not known to
        // be single records (`PM_RECORD_CALLS`).
        let buffers = if records { call.buffers } else { &[] };
        let fixed = if records { call.fixed } else { &[] };
        for &(b, l, write) in buffers {
            let (b, l) = (usize::from(b), usize::from(l));
            if b >= argc.min(MAX_ARGS) || l >= argc.min(MAX_ARGS) { continue; }
            let Some(va) = past(b) else { continue };
            let len = arg(l).map(|v| v as u32).filter(|&n| n <= BOUNCE_BUFFER_MAX).ok_or(ArgError::PointerAbove4Gb(b))?;
            let data = self.we_read_bytes(va, len as usize).ok_or(ArgError::PointerAbove4Gb(b))?;
            keep(&mut out, b, va, &data, write)?;
        }
        for &(k, size, write) in fixed {
            let k = usize::from(k);
            if k >= argc.min(MAX_ARGS) || size > BOUNCE_BUFFER_MAX { continue; }
            let Some(va) = past(k) else { continue };
            let data = self.we_read_bytes(va, size as usize).ok_or(ArgError::PointerAbove4Gb(k))?;
            keep(&mut out, k, va, &data, write)?;
        }
        // Arrays (round fourteen W1): their length's elements whole, at
        // most BOUNCE_BUFFER_MAX bytes; a length that cannot be read, or is
        // longer, refuses the argument.
        let arrays = if records { call.arrays } else { &[] };
        for &(k, count, size, write) in arrays {
            let k = usize::from(k);
            if k >= argc.min(MAX_ARGS) { continue; }
            let Some(va) = past(k) else { continue };
            let refused = ArgError::PointerAbove4Gb(k);
            let value = |l: u8| -> Result<u32, ArgError> {
                let l = usize::from(l);
                if l >= argc.min(MAX_ARGS) { return Err(refused); }
                // Its low 32 bits, as the handler is given them (a ULONG's
                // register may hold anything above them).
                arg(l).map(|v| v as u32).ok_or(refused)
            };
            let len = match count {
                WeCount::One => Some(size),
                WeCount::Count(l) => value(l)?.checked_mul(size),
                WeCount::Bytes(l) => Some(value(l)?),
                WeCount::Through(l) => {
                    let at = arg(usize::from(l)).filter(|_| usize::from(l) < argc.min(MAX_ARGS)).ok_or(refused)?;
                    // From its copy when it has one (past 4 GB too, the
                    // count's own mark), which the handler reads.
                    let n = match out.lower(at) {
                        Some(copy) => self.guest_read::<u32>(copy),
                        None => self.we_read_u32(at),
                    };
                    n.ok_or(refused)?.checked_mul(size)
                }
                WeCount::Pair | WeCount::List => {
                    let text = self.we_read_strings(va, count == WeCount::Pair).ok_or(refused)?;
                    keep(&mut out, k, va, &text, write)?;
                    continue;
                }
            };
            let len = len.filter(|&n| n <= BOUNCE_BUFFER_MAX).ok_or(refused)?;
            let data = self.we_read_bytes(va, len as usize).ok_or(refused)?;
            keep(&mut out, k, va, &data, write)?;
        }
        Ok(out)
    }

    /// Settle the PM calls of this thread that have returned by the time
    /// its stack pointer is `rsp` (`at_too`: a new call is made from
    /// there): what they wrote into their copies goes to the program's
    /// memory, and the copies are freed. `vcpu.rs` calls it before the
    /// thread runs guest code while [`has_kept_copies`].
    pub(crate) fn we_settle_returned(&self, rsp: u64, at_too: bool) {
        let done = KEPT_COPIES.with(|k| k.borrow_mut().returned(rsp, at_too));
        if done.is_empty() { return; }
        for &(va, copy, len, _) in done.iter().filter(|c| c.3) {
            // A page freed by another thread meanwhile is not written.
            let written = self.guest_read_bytes(copy, len as usize).and_then(|data| self.we_write_bytes(va, &data));
            if written.is_none() { warn!("a PM call's buffer at {va:#x} could not be written back"); }
        }
        let mut mem = self.shared.mem_mgr.lock_or_recover();
        for (_, copy, _, _) in done { mem.free(copy); }
    }

    /// A PM call's strings and buffers past 4 GB (the row's marks;
    /// arguments of `skip` left alone): the thread's calls that have
    /// returned are settled, and this call's copies are made and kept
    /// ([`KeptCopies`]). Each address in the program with its copy's; one
    /// that cannot be read, or is too long, refuses the argument.
    fn we_keep_copies(&self, call: &WeCall, registers: [u64; REGISTER_ARGS], stack: &impl Fn(usize) -> Option<u64>, skip: u16, rsp: u64)
                      -> Result<Vec<(u64, u32)>, ArgError> {
        self.we_settle_returned(rsp, true);
        let records = PM_RECORD_CALLS.contains(&call.name);
        let mut bounced = self.we_bounce_in(call, usize::from(call.args), registers, stack, skip, records)?;
        let copies = std::mem::take(&mut bounced.copies);
        let pairs = copies.iter().map(|c| (c.0, c.1)).collect();
        if !copies.is_empty() { KEPT_COPIES.with(|k| k.borrow_mut().0.push((rsp, copies))); }
        Ok(pairs)
    }

    /// A TCPIP64 call's pointers past 4 GB: the ones `tcpip64::bounces`
    /// names, whole, and a data buffer (`send`, `recv`, `sendto`,
    /// `recvfrom`: argument 1, its length argument 2), copied into a block
    /// of Warpine's below it, the registers named after the copy (ADR-0210
    /// stage 6). At most [`BOUNCE_BUFFER_MAX`] bytes a call: a longer
    /// buffer moves that much, as a socket may move less than asked
    /// anyway. A buffer that cannot be read is left in place, for the
    /// call to refuse (`EFAULT`).
    fn we_bounce_socket(&self, name: &str, registers: &mut [u64; REGISTER_ARGS]) -> Bounced<'_> {
        let mut out = Bounced { loader: self, copies: Vec::new() };
        // The other pointers of the call, whole (`tcpip64::bounces`):
        // their lengths from the arguments as the program passed them.
        let passed = *registers;
        for &(k, len, write) in super::tcpip64::bounces(name) {
            let va = passed[k];
            if self.ext_offset(va).is_none() { continue; }
            let data = match len {
                super::tcpip64::BounceLen::Text => self.we_read_string(va, BOUNCE_STRING_MAX),
                _ => super::tcpip64::bounce_len(len, &passed, |at| {
                    self.we_read_bytes(at, 4).and_then(|b| Some(u32::from_le_bytes(b.get(..4)?.try_into().ok()?)))
                }).filter(|&n| n <= BOUNCE_BUFFER_MAX).and_then(|n| self.we_read_bytes(va, n as usize)),
            };
            let Some(data) = data else { continue };
            let Some(copy) = self.alloc_for_warpine((data.len() as u32).max(1)) else { continue };
            out.copies.push((va, copy, data.len() as u32, write));
            if self.guest_write_bytes(copy, &data).is_some() { registers[k] = u64::from(copy); }
        }
        let write = match name {
            "send" | "sendto" => false,
            "recv" | "recvfrom" => true,
            _ => return out,
        };
        let va = registers[1];
        if self.ext_offset(va).is_none() { return out; }
        let len = registers[2].min(u64::from(BOUNCE_BUFFER_MAX)) as u32;
        let Some(data) = self.we_read_bytes(va, len as usize) else { return out };
        let Some(copy) = self.alloc_for_warpine(len.max(1)) else { return out };
        out.copies.push((va, copy, len, write));
        if self.guest_write_bytes(copy, &data).is_some() {
            registers[1] = u64::from(copy);
            registers[2] = u64::from(len);
        }
        out
    }

    /// The string at a WE program's address `va`, with its NUL, read a page
    /// at a time; None without a NUL in `max` bytes or past a page the
    /// program cannot read.
    fn we_read_string(&self, va: u64, max: usize) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        let mut at = va;
        while out.len() < max {
            let n = (((at | u64::from(PAGE_SIZE - 1)) + 1 - at) as usize).min(max - out.len());
            let piece = self.we_read_bytes(at, n)?;
            if let Some(end) = piece.iter().position(|&c| c == 0) {
                out.extend_from_slice(&piece[..=end]);
                return Some(out);
            }
            out.extend_from_slice(&piece);
            at = at.checked_add(n as u64)?;
        }
        None
    }

    /// A list of strings at `va`, with their NULs: two (`pair`), else up
    /// to an empty one (an environment, its first string empty for none);
    /// at most [`BOUNCE_BUFFER_MAX`] bytes, else `None`.
    fn we_read_strings(&self, va: u64, pair: bool) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        let mut strings = 0;
        loop {
            let at = va.checked_add(out.len() as u64)?;
            let left = (BOUNCE_BUFFER_MAX as usize).checked_sub(out.len())?;
            let one = self.we_read_string(at, left.min(BOUNCE_STRING_MAX))?;
            let empty = one.len() == 1;
            out.extend_from_slice(&one);
            strings += 1;
            if if pair { strings == 2 } else { empty } { return Some(out); }
        }
    }

    fn we_stack_arg(&self, rsp: u64, i: usize) -> Option<u64> {
        let at = rsp.checked_add(RETURN_ADDRESS_BYTES.checked_mul(1 + i as u64)?)?;
        self.we_read_u64(at)
    }

    /// A message parameter for Warpine's own handling of a message (a
    /// built-in control's, a frame's, `WinDefWindowProc`'s), which reads
    /// 32 bits (ADR-0188 addendum 2): as it is when it fits; past 32 bits,
    /// a pointer into the high-memory window, lowered (ADR-0187), as no
    /// built-in message takes a wider integer; None for any other.
    pub(crate) fn builtin_mparam(&self, v: u64) -> Option<u32> {
        u32::try_from(v).ok().or_else(|| self.we_lower(v))
    }

    /// A WE procedure's 64-bit result as Warpine takes it (round nine W1):
    /// a value below 4 GB as it is, a pointer into the high-memory window
    /// lowered (`we_lower`), anything else its low half, as before.
    pub(crate) fn we_narrow(&self, rax: u64) -> u32 {
        u32::try_from(rax).ok().or_else(|| self.we_lower(rax)).unwrap_or(rax as u32)
    }

    /// The other way: a pool address as the window's, any other as it is.
    pub(crate) fn we_raise(&self, gpa: u32) -> u64 {
        if self.shared.we_pool.load(Ordering::Acquire) && (WE_POOL_BASE..WE_POOL_ALLOC_END).contains(&gpa) {
            WE_HIGH_BASE + u64::from(gpa - WE_POOL_BASE)
        } else {
            u64::from(gpa)
        }
    }

    pub(crate) fn is_we(&self) -> bool {
        self.shared.we_program.load(Ordering::Relaxed)
    }

    /// Long mode for a WE thread (ADR-0180): 64-bit code at ring 3, the
    /// thread's tables under its PML4 (`cr3`), FS at its TIB as in 32-bit.
    /// The code selector's descriptor is 64-bit in a WE process
    /// (`setup_we_descriptors`); the IDT holds 16-byte gates.
    pub(crate) fn setup_vcpu_segments_64bit(&self, vcpu: &mut dyn VcpuBackend, tib_base: u64, cr3: u32) {
        use super::ring::user_selector;
        const EFER_LME: u64 = 1 << 8;
        const EFER_LMA: u64 = 1 << 10;
        const CR0_PE: u64 = 1 << 0;
        const CR0_NE: u64 = 1 << 5;
        const CR0_EM: u64 = 1 << 2;
        const CR0_TS: u64 = 1 << 3;
        const CR4_OSFXSR: u64 = 1 << 9;
        const CR4_OSXMMEXCPT: u64 = 1 << 10;
        const CR4_OSXSAVE: u64 = 1 << 18;
        // The instruction sets the host can give (AVX's state through
        // XSAVE among them), before CR4 names XSAVE (ADR-0180 addendum,
        // robustness part 2).
        let xcr0 = vcpu.enable_we_cpu().unwrap_or_else(|e| {
            warn!("a WE vCPU keeps the baseline CPU: {e}");
            0
        });
        let mut sregs = vcpu.get_sregs().expect("WE: the vCPU's special registers");
        let (cs, ds) = user_segments(&sregs.cs);
        sregs.cs = cs;
        sregs.ds = ds.clone(); sregs.es = ds.clone(); sregs.gs = ds.clone(); sregs.ss = ds.clone();
        // The thread's 64-bit TIB through the FS window, as 32-bit threads
        // see theirs.
        let mut fs = ds;
        fs.base = u64::from(FS_WINDOW) + (tib_base & 0xFFF) + u64::from(WE_TIB_OFFSET);
        fs.limit = 0xFFF; fs.g = 0; fs.selector = user_selector(0x18);
        sregs.fs = fs;
        sregs.cr0 = ((sregs.cr0 | CR0_PE | CR0_NE) & !CR0_EM & !CR0_TS) | super::paging::CR0_PG | super::paging::CR0_WP;
        sregs.cr4 |= CR4_OSFXSR | CR4_OSXMMEXCPT | super::paging::CR4_PAE;
        if xcr0 != 0 { sregs.cr4 |= CR4_OSXSAVE; }
        sregs.cr3 = u64::from(cr3);
        sregs.efer |= EFER_LME | EFER_LMA | super::paging::EFER_NXE;
        sregs.tr = super::vcpu::task_register();
        sregs.ldt = super::vcpu::ldt_register();
        sregs.gdt_base = u64::from(GDT_BASE);
        sregs.gdt_limit = GDT_SIZE - 1;
        sregs.idt_base = u64::from(IDT_BASE);
        sregs.idt_limit = EXCEPTION_VECTORS * GATE_BYTES - 1;
        vcpu.set_sregs(&sregs).expect("WE: long mode refused by the hypervisor");
        if xcr0 != 0 && let Err(e) = vcpu.set_xcr0(xcr0) {
            warn!("a WE vCPU's XCR0 was refused: {e}");
        }
    }

    /// WE's descriptors and IDT (ADR-0180 addendum), once a process: the
    /// user and ring-0 code descriptors become 64-bit (a WE process runs no
    /// 32-bit code), and the IDT's gates 16-byte ones to the same stubs.
    fn setup_we_descriptors(&self) {
        use super::ring::{access_byte, USER_RING};
        const USER_CODE: u32 = 0x08;
        let user = Self::make_gdt_entry(0, 0xFFFFF, access_byte(USER_RING, true), CODE64_FLAGS);
        let kernel = Self::make_gdt_entry(0, 0xFFFFF, KERNEL_CODE_ACCESS, CODE64_FLAGS);
        self.system_write::<u64>(GDT_BASE + USER_CODE, user).expect("WE: the GDT");
        self.system_write::<u64>(GDT_BASE + u32::from(KERNEL_CODE_SEL), kernel).expect("WE: the GDT");
        for vector in 0..EXCEPTION_VECTORS {
            let gate = long_mode_gate(u64::from(IDT_HANDLER_BASE + vector * STUB_BYTES), KERNEL_CODE_SEL);
            let at = IDT_BASE + vector * GATE_BYTES;
            self.system_write::<u64>(at, gate[0]).expect("WE: the IDT");
            self.system_write::<u64>(at + 8, gate[1]).expect("WE: the IDT");
        }
    }

    /// Write a WE thread's 64-bit TIB and the process's 64-bit PIB from the
    /// 32-bit ones (the thread's TIB at `tib`): where they are, or None when
    /// they cannot be written.
    pub(crate) fn write_we_info_blocks(&self, tib: u32) -> Option<(u32, u32)> {
        let read = |at: u32| self.guest_read::<u32>(at).unwrap_or(0);
        let we_tib = tib.checked_add(WE_TIB_OFFSET)?;
        let we_pib = PIB_BASE + WE_PIB_OFFSET;
        let wide = |at: u32, v: u32| self.guest_write::<u64>(at, u64::from(v));
        let narrow = |at: u32, v: u32| self.guest_write::<u32>(at, v);
        // No registration records in WE (ADR-0109 addendum): its place, NULL.
        wide(we_tib + we_tib::PEXCHAIN, 0)?;
        wide(we_tib + we_tib::PSTACK, read(tib + TIB32_PSTACK))?;
        wide(we_tib + we_tib::PSTACKLIMIT, read(tib + TIB32_PSTACKLIMIT))?;
        wide(we_tib + we_tib::PTIB2, read(tib + TIB_PTIB2_OFFSET))?;
        narrow(we_tib + we_tib::VERSION, read(tib + TIB32_VERSION))?;
        narrow(we_tib + we_tib::ORDINAL, read(tib + TIB32_ORDINAL))?;
        narrow(we_pib + we_pib::PID, read(PIB_BASE + PIB_PID_OFFSET))?;
        narrow(we_pib + we_pib::PPID, read(PIB_BASE + PIB_PPID_OFFSET))?;
        narrow(we_pib + we_pib::HMTE, read(PIB_BASE + PIB32_HMTE))?;
        wide(we_pib + we_pib::PCHCMD, read(PIB_BASE + PIB_PCHCMD_OFFSET))?;
        wide(we_pib + we_pib::PCHENV, read(PIB_BASE + PIB_PCHENV_OFFSET))?;
        narrow(we_pib + we_pib::STATUS, read(PIB_BASE + PIB32_STATUS))?;
        narrow(we_pib + we_pib::TYPE, read(PIB_BASE + PIB32_TYPE))?;
        Some((we_tib, we_pib))
    }

    /// `DosGetInfoBlocks(PTIB *pptib, PPIB *pppib)` for a WE program: the
    /// 64-bit TIB and PIB, written afresh, their addresses in the 8-byte
    /// places the arguments point to (either may be NULL).
    fn we_get_info_blocks(&self, pptib: u64, pppib: u64) -> u32 {
        let lower = |p: u64| if p == 0 { Some(0) } else { self.we_lower(p) };
        let (Some(pptib), Some(pppib)) = (lower(pptib), lower(pppib)) else { return ERROR_INVALID_PARAMETER };
        let tib = match super::guest_mem::thread_tib() { 0 => TIB_BASE, t => t };
        let Some((we_tib, we_pib)) = self.write_we_info_blocks(tib) else { return ERROR_INVALID_PARAMETER };
        for (place, value) in [(pptib, we_tib), (pppib, we_pib)] {
            if place != 0 && self.guest_write::<u64>(place, u64::from(value)).is_none() {
                return ERROR_INVALID_PARAMETER;
            }
        }
        NO_ERROR
    }

    /// A CPU exception in a WE program, at its stub (ring 0): the frame the
    /// CPU left on the thread's ring-0 stack (`FRAME_WORDS`); None when it
    /// cannot be read.
    pub(crate) fn we_exception_frame(&self, vcpu: &dyn VcpuBackend) -> Option<[u64; FRAME_WORDS]> {
        let rsp = self.we_lower(vcpu.get_regs().ok()?.rsp)?;
        let offset = rsp.checked_sub(RING0_WINDOW).filter(|&o| o as usize + 8 * FRAME_WORDS <= PAGE_SIZE as usize)?;
        let ring0_page = super::paging::ring0_page_of_tlm(super::guest_mem::thread_tlm_backing())?;
        let mut frame = [0u64; FRAME_WORDS];
        for (i, word) in frame.iter_mut().enumerate() {
            *word = self.system_read::<u64>(ring0_page + offset + 8 * i as u32)?;
        }
        Some(frame)
    }

    /// `DosAllocMem(ppb, cb, flag)`, `DosFreeMem(pb)`, `DosSetMem(pb, cb,
    /// flag)` and `DosQueryMem(pb, pcb, pflag)` of a WE program at 64 bits
    /// (ADR-0203 addendum): `OBJ_ANY` memory from the pool and nowhere
    /// else, `WRP_OBJ_AREA` memory from the reservation area and nowhere
    /// else (ADR-0213 addendum 2026-12-19: where a block lies never
    /// depends on how full the pool is), its 8-byte address written whole;
    /// a block past 4 GB freed, changed or queried (`DosRead` / `DosWrite`
    /// are native calls, ADR-0213). None leaves the call to the generated
    /// table (a process without memory past 4 GB, an allocation without
    /// either flag, a block below 4 GB).
    fn we_memory_call(&self, name: &str, [a0, a1, a2]: [u64; 3]) -> Option<u32> {
        // ULONGs in 64-bit registers: their low halves (System V).
        let (cb, flag) = (a1 as u32, a2 as u32);
        // Warpine's own flag: the area alone, whatever the mode. A process
        // without the area has no memory for it (`ext_alloc_mem` checks
        // the other arguments first); a tiled block cannot lie there.
        if name == "DosAllocMem" && flag & WRP_OBJ_AREA != 0 {
            if flag & OBJ_TILE != 0 || self.we_read_u64(a0).is_none() { return Some(ERROR_INVALID_PARAMETER); }
            return Some(self.ext_alloc_mem(cb, flag & !WRP_OBJ_AREA, |va| self.we_write_u64(a0, va).is_some()));
        }
        // A block address the program has no memory at (past 4 GB in
        // neither the pool's window nor the area, the area's in a process
        // without one, or below 4 GB in the pool's own range, which is
        // mapped only at `WE_HIGH_BASE`) is no block:
        // as the handlers answer one below 4 GB or in the area, not the
        // boundary's refusal (one refusal rule). DosQueryMem is left to
        // its row: no handler of it answers an address so.
        if matches!(name, "DosFreeMem" | "DosSetMem") && self.we_lower(a0).is_none() && self.ext_offset(a0).is_none() {
            return Some(ERROR_INVALID_ADDRESS);
        }
        if !self.shared.we_ext.load(Ordering::Acquire) { return None; }
        match name {
            "DosAllocMem" if flag & OBJ_ANY != 0 => {
                if self.we_read_u64(a0).is_none() { return Some(ERROR_INVALID_PARAMETER) }
                let write = |va: u64| self.we_write_u64(a0, va).is_some();
                let pool = || self.alloc_mem_with(cb, flag, |gpa| write(self.we_raise(gpa)));
                // The pool, which fails when it is full; the area first
                // only for tests (`WARPINE_HIGH_MEMORY=area`).
                let rc = if self.shared.we_area_first.load(Ordering::Acquire) {
                    match self.ext_alloc_mem(cb, flag, write) { ERROR_NOT_ENOUGH_MEMORY => pool(), rc => rc }
                } else {
                    pool()
                };
                Some(rc)
            }
            "DosFreeMem" => self.ext_offset(a0).map(|off| self.ext_free_mem(off)),
            "DosSetMem" => self.ext_offset(a0).map(|off| self.ext_set_mem(off, cb, flag)),
            "DosQueryMem" => self.ext_offset(a0).map(|off| {
                let (pcb, pflag) = (a1, a2);
                let Some(cb) = self.we_read_u32(pcb).filter(|&cb| cb != 0) else { return ERROR_INVALID_PARAMETER };
                if self.we_read_u32(pflag).is_none() { return ERROR_INVALID_PARAMETER; }
                let (size, flags) = self.ext_query_mem(off, cb);
                if self.we_write_u32(pcb, size).is_none() || self.we_write_u32(pflag, flags).is_none() {
                    return ERROR_INVALID_PARAMETER;
                }
                NO_ERROR
            }),
            _ => None,
        }
    }

    /// What a WE program's exception (`frame`) is to Warpine, as for
    /// 32-bit programs (ADR-0114): settled when a TLB held older entries
    /// for the page or another thread allocated it just now (the program
    /// goes on); a guard page, now without its guard, or a thread's stack
    /// reaching its bottom pages (ADR-0180 addendum part 13: to the
    /// handlers, as `XCPT_GUARD_PAGE_VIOLATION` and
    /// `XCPT_UNABLE_TO_GROW_STACK`); anything else.
    pub(crate) fn we_fault_kind(&self, vcpu: &dyn VcpuBackend, frame: [u64; FRAME_WORDS]) -> WeFault {
        let [vector, error_code, ..] = frame;
        if vector != u64::from(PAGE_FAULT_VECTOR) { return WeFault::Other; }
        let Ok(sregs) = vcpu.get_sregs() else { return WeFault::Other };
        let error = error_code as u32;
        let (write, fetch) = (error & PF_ERROR_WRITE != 0, error & PF_ERROR_FETCH != 0);
        // Memory past 4 GB (ADR-0203 addendum): its own page states.
        if let Some(off) = self.ext_offset(sregs.cr2) {
            return match self.ext_fault(off, write, fetch) {
                Some(super::vmem::FaultKind::Retry) => WeFault::Settled,
                Some(super::vmem::FaultKind::Guard) => WeFault::Guard { write, addr: sregs.cr2 },
                _ => WeFault::Other,
            };
        }
        let Some(addr) = self.we_lower(sregs.cr2) else { return WeFault::Other };
        match self.page_fault_kind(addr, write, fetch) {
            Some(super::vmem::FaultKind::Retry) => WeFault::Settled,
            Some(super::vmem::FaultKind::Guard) => WeFault::Guard { write, addr: sregs.cr2 },
            Some(super::vmem::FaultKind::StackExhausted) => WeFault::StackExhausted,
            None if error & PF_ERROR_PRESENT == 0 && self.allocated_and_present(addr) => WeFault::Settled,
            _ => WeFault::Other,
        }
    }

    /// Go on where a WE program's exception (`frame`) happened: its RIP,
    /// RSP and RFLAGS, its ring-3 code and stack segments; the other
    /// registers are as the exception left them.
    pub(crate) fn we_resume(&self, vcpu: &mut dyn VcpuBackend, frame: [u64; FRAME_WORDS]) -> bool {
        let [_vector, _error, rip, _cs, rflags, rsp, _ss] = frame;
        let (Ok(mut regs), Ok(mut sregs)) = (vcpu.get_regs(), vcpu.get_sregs()) else { return false };
        regs.rip = rip;
        regs.rsp = rsp;
        regs.rflags = super::ring::guest_eflags(rflags as u32);
        let (cs, ds) = user_segments(&sregs.cs);
        sregs.cs = cs;
        sregs.ss = ds;
        vcpu.set_regs(&regs).is_ok() && vcpu.set_sregs(&sregs).is_ok()
    }

    /// Thread 1 of a WE program, at `entry` with its stack top `stack_top`
    /// (ADR-0180): long mode, the stack 16-byte aligned with Warpine's
    /// exit trap as the return address (a return ends the program), and in
    /// RDI, RSI, RDX and RCX what a 32-bit program finds on its stack: the
    /// module handle, 0, the environment and the command line.
    pub(crate) fn create_initial_vcpu_we(&self, entry: u64, stack_top: u64) -> Box<dyn VcpuBackend> {
        let mut vcpu = self.vm.create_vcpu(0).expect("WE: a vCPU");
        self.setup_we_descriptors();
        let Some(cr3) = self.alloc_paging_block_we(TIB_BASE) else {
            tracing::error!("no memory for thread 1's page tables: the program cannot start");
            std::process::exit(1);
        };
        self.setup_vcpu_segments_64bit(&mut *vcpu, u64::from(TIB_BASE), cr3);
        if self.write_we_info_blocks(TIB_BASE).is_none() {
            tracing::error!("the 64-bit TIB and PIB cannot be written: the program cannot start");
            std::process::exit(1);
        }
        let env = self.guest_read::<u32>(PIB_BASE + PIB_PCHENV_OFFSET).unwrap_or(ENV_ADDR);
        let cmdline = self.guest_read::<u32>(PIB_BASE + PIB_PCHCMD_OFFSET).unwrap_or(ENV_ADDR);
        let rsp = (stack_top & !0xF) - RETURN_ADDRESS_BYTES;
        if self.guest_write::<u64>(rsp as u32, u64::from(EXIT_TRAP_ADDR)).is_none() {
            tracing::error!("the program's stack cannot be written: the program cannot start");
            std::process::exit(1);
        }
        let mut regs = vcpu.get_regs().expect("WE: the vCPU's registers");
        regs.rip = entry;
        regs.rsp = rsp;
        regs.rflags = 2;
        regs.rdi = u64::from(EXE_MODULE_HANDLE);
        regs.rsi = 0;
        regs.rdx = u64::from(env);
        regs.rcx = u64::from(cmdline);
        // The WE DLLs the program imports initialize first (ADR-0198): it
        // starts in WARPINE.6, which calls their _DLL_InitTerm and returns
        // to the entry point with these registers, as a 32-bit program's
        // start does with its entry stack.
        if self.shared.dll_mgr.lock_or_recover().has_pending_init() {
            let start = rsp - RETURN_ADDRESS_BYTES;
            if self.guest_write::<u64>(start as u32, entry).is_none() {
                tracing::error!("the program's stack cannot be written: the program cannot start");
                std::process::exit(1);
            }
            regs.rsp = start;
            regs.rip = MAGIC_API_BASE + u64::from(WARPINE_BASE + WRP_START_PROCESS);
        }
        vcpu.set_regs(&regs).expect("WE: the vCPU's registers");
        vcpu
    }

    /// A call from a WE program at thunk `ordinal` (ADR-0180 point 4): its
    /// arguments from the registers, the registry's handler, the result in
    /// RAX and a return past the 8-byte return address, by the call's one
    /// route (`route`). A call WE programs cannot make ends the program;
    /// a pointer a route cannot pass answers the row's refusal
    /// (`we_refused`: `ERROR_INVALID_PARAMETER`, a PM call 0 with
    /// `PMERR_INVALID_PARAMETERS`, a pointer result NULL), and on the
    /// native route a pointer that is no memory is the handler's to fail
    /// (`guest_ptr::NO_MEMORY`, ADR-0213 addendum 2026-12-19).
    pub(crate) fn we_api_call(&self, vcpu: &mut dyn VcpuBackend, vcpu_id: u32, ordinal: u32) -> WeCallEnd {
        let (Ok(regs), Ok(upper)) = (vcpu.get_regs(), vcpu.get_upper_regs()) else {
            warn!("[VCPU {vcpu_id}] WE call {ordinal}: the registers cannot be read");
            return WeCallEnd::End(ThreadEnd::Process);
        };
        // DosGetInfoBlocks reads the caller's thread itself, and gives WE
        // programs their 64-bit blocks.
        let route = route(ordinal);
        let get_info_blocks = route == Route::InfoBlocks;
        // DosCreateThread(PTID, PFNTHREAD, ULONG param, ULONG flags, ULONG
        // cbStack): the function is WE code, run in long mode by a WE
        // thread (ADR-0180 addendum); the generated table leaves it out for
        // its function pointer.
        let create_thread = route == Route::CreateThread;
        // DosExitList(ULONG ordercode, PFNEXITLIST pfn): its routine is WE
        // code, called as a 64-bit function at the program's end.
        let exit_list = route == Route::ExitList;
        let table_call = api_registry::find(ordinal).filter(|_| route == Route::Table)
            .and_then(|e| TABLE_CALLS.iter().find(|t| t.module == e.module && t.name == e.name).map(|t| (e, t)));
        // TCPIP64 (ADR-0181): POSIX results, an int or ssize_t widened with
        // its sign, a pointer without.
        if let Some(call) = ordinal.checked_sub(TCPIP64_BASE).and_then(super::tcpip64::call).filter(|_| route == Route::Socket) {
            let mut registers = [regs.rdi, regs.rsi, regs.rdx, regs.rcx, upper[0], upper[1]];
            // A send's or receive's buffer past 4 GB, through a copy below
            // it (ADR-0210 stage 6).
            let bounced = self.we_bounce_socket(call.name, &mut registers);
            let stack = |i: usize| self.we_stack_arg(regs.rsp, i);
            let rc = match we_args(usize::from(call.args), call.pointers, 0, registers, stack, &|v| self.we_lower(v)) {
                Ok(mut args) => {
                    // A `size_t` above 4 GB is no smaller length: it saturates
                    // (code review 2026-12-10), so the call moves what it can.
                    for (i, arg) in args.iter_mut().enumerate().take(super::tcpip64::REGISTER_ARGS) {
                        if super::tcpip64::size_args(call.name) & (1 << i) != 0 && registers[i] > u64::from(u32::MAX) {
                            *arg = u32::MAX;
                        }
                    }
                    debug!("[VCPU {vcpu_id}] WE tcpip64_{}({:?})", call.name, &args[..usize::from(call.args)]);
                    self.tcpip64_call(call.ordinal, registry_args(args))
                }
                Err(e) => {
                    warn!("[VCPU {vcpu_id}] WE tcpip64_{}: {e:?}", call.name);
                    // A pointer result: NULL, with the error as for the others.
                    let failed = self.socket_failure(super::tcpip::SOCE_FAULT);
                    match call.ret { super::tcpip64::Ret::Int => failed, super::tcpip64::Ret::Ptr => 0 }
                }
            };
            if !bounced.write_back() {
                warn!("[VCPU {vcpu_id}] WE tcpip64_{}: a buffer past 4 GB went during the call", call.name);
            }
            let rax = match call.ret {
                super::tcpip64::Ret::Int => rc as i32 as i64 as u64,
                // A pointer it gives back (inet_ntop's, if_indextoname's
                // destination) in the window's terms (ADR-0187), or as
                // the program passed it when it went through a copy.
                super::tcpip64::Ret::Ptr => bounced.raised(rc).unwrap_or_else(|| self.we_raise(rc)),
            };
            drop(bounced);
            return self.we_return_raw(vcpu, vcpu_id, ordinal, rax);
        }
        // Exception handlers (ADR-0180 addendum, robustness part 7): their
        // records are WE's own 64-bit ones (`we_xcpt.rs`), which the
        // generated table, reading the 32-bit layouts, allows only NULL.
        let doscall = api_registry::find(ordinal).filter(|e| e.module == "DOSCALLS").map(|e| e.name);
        match doscall.filter(|_| route == Route::Exception) {
            Some("DosSetExceptionHandler") => {
                let rc = self.we_set_exception_handler(vcpu_id, regs.rdi);
                return self.we_return_raw(vcpu, vcpu_id, ordinal, u64::from(rc));
            }
            Some("DosUnsetExceptionHandler") => {
                let rc = self.we_unset_exception_handler(vcpu_id, regs.rdi);
                return self.we_return_raw(vcpu, vcpu_id, ordinal, u64::from(rc));
            }
            Some("DosRaiseException") => return match self.we_raise_exception(vcpu, vcpu_id, regs.rdi) {
                Some(Some(rc)) => self.we_return_raw(vcpu, vcpu_id, ordinal, u64::from(rc)),
                Some(None) => WeCallEnd::Continue,
                None => {
                    // Nothing handled it: the program ends with it.
                    let report = self.collect_crash_report(&*vcpu, vcpu_id, super::crash_dump::CrashContext::UnhandledVmexit {
                        description: "a WE program's DosRaiseException that no handler took".into(),
                    });
                    self.dump_crash_report(&report);
                    WeCallEnd::Unhandled(TC_EXCEPTION)
                }
            },
            Some("DosUnwindException") => return match self.we_unwind_exception(vcpu, vcpu_id, regs.rdi, regs.rsi, regs.rdx) {
                Some(rc) => self.we_return_raw(vcpu, vcpu_id, ordinal, u64::from(rc)),
                None => WeCallEnd::Continue,
            },
            _ => {}
        }
        // Memory past 4 GB (ADR-0203 addendum): the four memory calls take
        // its 64-bit addresses; every other call refuses a pointer there.
        if let Some(rc) = doscall.filter(|_| route == Route::Memory).and_then(|name| self.we_memory_call(name, [regs.rdi, regs.rsi, regs.rdx])) {
            return self.we_return_raw(vcpu, vcpu_id, ordinal, u64::from(rc));
        }
        // WARPINE.6 at a WE program's start (ADR-0198): its WE DLLs'
        // _DLL_InitTerm calls, then the entry point with the entry
        // registers (the chain keeps them, `ChainThen::StartProcess`).
        if route == Route::StartProcess {
            let chain = self.dll_init_chain(vcpu_id, super::pm_hook::ChainThen::StartProcess);
            return self.we_return(vcpu, vcpu_id, ordinal, chain);
        }
        let sub_call = we_subsystem(ordinal).filter(|_| route == Route::Subsystem);
        let pm_call = we_pm(ordinal).filter(|_| route == Route::Pm);
        // How the result reaches RAX (a pointer raised, a long
        // sign-extended), as the call's row says.
        let result_kind = we_call(ordinal).map(|(_, c)| c.result)
            .or(pm_call.map(|(_, _, c)| c.result)).or(sub_call.map(|(_, _, c)| c.result))
            .unwrap_or(WeResult::Plain);
        let som_special = api_registry::find(ordinal).filter(|_| route == Route::SomSpecial).map(|e| e.name);
        let result = match we_call(ordinal) {
            None if som_special.is_some() => {
                let registers = [regs.rdi, regs.rsi, regs.rdx, regs.rcx, upper[0], upper[1]];
                let stack = |i: usize| self.we_stack_arg(regs.rsp, i);
                let entry = api_registry::find(ordinal).expect("a SOM call");
                match som_special_args(som_special.expect("a SOM call"), registers, stack, &|v| self.we_lower(v)) {
                    Some(args) => (entry.handler)(self, vcpu, vcpu_id, registry_args(args)),
                    None => {
                        warn!("[VCPU {vcpu_id}] WE {}: an argument that cannot be passed", entry.name);
                        ApiResult::Normal(0)
                    }
                }
            }
            None if get_info_blocks => ApiResult::Normal(self.we_get_info_blocks(regs.rdi, regs.rsi)),
            None if exit_list => {
                let registers = [regs.rdi, regs.rsi, regs.rdx, regs.rcx, upper[0], upper[1]];
                // The routine is code: the program's, below 4 GB, never a
                // window address lowered to the pool's (ADR-0187).
                match we_args(2, 0b10, 0, registers, |_| None, &|v| u32::try_from(v).ok()) {
                    Ok(a) => self.dos_exit_list(vcpu_id, a[0], a[1]),
                    Err(e) => {
                        warn!("[VCPU {vcpu_id}] WE DosExitList: {e:?}");
                        ApiResult::Normal(ERROR_INVALID_PARAMETER)
                    }
                }
            }
            None if create_thread => {
                const CREATE_THREAD_ARGS: usize = 5;
                const CREATE_THREAD_POINTERS: u16 = 0b00001; // the TID's place
                let registers = [regs.rdi, regs.rsi, regs.rdx, regs.rcx, upper[0], upper[1]];
                // The function is code: the program's, below 4 GB (ADR-0187).
                let function_ok = u32::try_from(registers[1]).is_ok();
                match we_args(CREATE_THREAD_ARGS, CREATE_THREAD_POINTERS, 0, registers, |_| None, &|v| self.we_lower(v))
                    .and_then(|a| if function_ok { Ok(a) } else { Err(ArgError::PointerAbove4Gb(1)) }) {
                    // The parameter whole: a pointer or value of 64 bits.
                    Ok(a) => ApiResult::Normal(self.create_thread(vcpu_id, a[0], a[1], registers[2], a[3], a[4])),
                    Err(e) => {
                        warn!("[VCPU {vcpu_id}] WE DosCreateThread: {e:?}");
                        ApiResult::Normal(ERROR_INVALID_PARAMETER)
                    }
                }
            }
            _ if table_call.is_some() => {
                let (entry, call) = table_call.expect("a table call");
                let registers = [regs.rdi, regs.rsi, regs.rdx, regs.rcx, upper[0], upper[1]];
                let stack = |i: usize| self.we_stack_arg(regs.rsp, i);
                match we_args(usize::from(call.args), call.pointers, 0, registers, stack, &|v| self.we_lower(v)) {
                    Ok(args) => self.we_table_call(vcpu, vcpu_id, entry, call, args),
                    Err(e) => {
                        warn!("[VCPU {vcpu_id}] WE {}: {e:?}", entry.name);
                        ApiResult::Normal(ERROR_INVALID_PARAMETER)
                    }
                }
            }
            None if pm_call.is_some() => {
                let (module, relative, call) = pm_call.expect("a PM call");
                let registers = [regs.rdi, regs.rsi, regs.rdx, regs.rcx, upper[0], upper[1]];
                let stack = |i: usize| self.we_stack_arg(regs.rsp, i);
                let structs = struct_args(module, call.name);
                let struct_mask = structs.iter().fold(0u16, |m, s| m | (1 << s.arg));
                // Strings and buffers past 4 GB, through copies kept while
                // the call may still run the program (ADR-0210 stage 6).
                let kept = self.we_keep_copies(call, registers, &stack, call.mparams | struct_mask, regs.rsp);
                let lower = |v: u64| kept.as_ref().ok().and_then(|c| c.iter().find(|c| c.0 == v).map(|c| c.1)).or_else(|| self.we_lower(v));
                let args = kept.as_ref().map(|_| ()).map_err(|&e| e)
                    .and_then(|()| narrow_values_fit(usize::from(call.args), call.narrow_values, registers, stack))
                    .and_then(|()| we_args(usize::from(call.args), call.pointers | struct_mask, call.null_only & !struct_mask,
                                           registers, stack, &lower));
                match args {
                    Ok(args) => {
                        debug!("[VCPU {vcpu_id}] WE {}({:?})", call.name, &args[..usize::from(call.args).min(MAX_ARGS)]);
                        let mut dispatch = |a: [u32; MAX_ARGS]| {
                            let slot = |off: u64| -> u32 {
                                let k = (off / 4) as usize;
                                if !off.is_multiple_of(4) || k == 0 || k > MAX_ARGS { 0 } else { a[k - 1] }
                            };
                            if module == "PMWIN" { self.pmwin_with(vcpu_id, relative, &slot) } else { self.pmgpi_with(vcpu_id, relative, &slot) }
                        };
                        // Message parameters whole (ADR-0188 addendum 2):
                        // the arguments, and a QMSG's that WinDispatchMsg
                        // or WinCallMsgFilter is given.
                        let whole = |k: usize| if k < REGISTER_ARGS { Some(registers[k]) } else { stack(k - REGISTER_ARGS) };
                        let mut wide = WideMparams::default();
                        for k in 0..usize::from(call.args).min(MAX_ARGS) {
                            if call.mparams & (1 << k) != 0 && let Some(v) = whole(k) {
                                wide.args[k] = v;
                                wide.set |= 1 << k;
                            }
                        }
                        let qmsg_at = structs.iter().find(|s| std::ptr::eq(s.layout, &QMSG))
                            .and_then(|s| whole(s.arg)).filter(|&p| p != 0).and_then(|p| self.we_lower(p));
                        // WinCallMsgFilter's too, which its filters get
                        // whole (round nine W3).
                        if matches!(call.name, "WinDispatchMsg" | "WinCallMsgFilter") && let Some(at) = qmsg_at {
                            let mp = |off: u32| self.guest_read::<u64>(at + QMSG_MP1_64 + off).unwrap_or(0);
                            wide.qmsg = Some([mp(0), mp(8)]);
                        }
                        WIDE_MPARAMS.with(|c| c.set(wide));
                        let result = if structs.is_empty() { dispatch(args) } else {
                            self.we_struct_call(&mut dispatch, structs, args).unwrap_or_else(|why| self.we_refused(vcpu_id, call.refused, call.result, why))
                        };
                        // A QMSG written with whole message parameters (a
                        // message the program posted itself past 32 bits)
                        // got them with its copy's (`we_release_kept`).
                        WIDE_MPARAMS.with(|c| c.replace(WideMparams::default()));
                        result
                    }
                    Err(e) => {
                        warn!("[VCPU {vcpu_id}] WE {}: {e:?} (its pointers past 4 GB: {:?})", call.name, reach(call));
                        self.we_refused(vcpu_id, call.refused, call.result, Refusal::Arguments)
                    }
                }
            }
            None if sub_call.is_some() => {
                let (module, relative, call) = sub_call.expect("a subsystem call");
                let registers = [regs.rdi, regs.rsi, regs.rdx, regs.rcx, upper[0], upper[1]];
                let stack = |i: usize| self.we_stack_arg(regs.rsp, i);
                let structs = struct_args(module, call.name);
                let struct_mask = structs.iter().fold(0u16, |m, s| m | (1 << s.arg));
                match we_args(usize::from(call.args), call.pointers | struct_mask, call.null_only & !struct_mask, registers, stack,
                              &|v| self.we_lower(v)) {
                    Ok(args) => {
                        debug!("[VCPU {vcpu_id}] WE {}({:?})", call.name, &args[..usize::from(call.args).min(MAX_ARGS)]);
                        let mut dispatch = |a: [u32; MAX_ARGS]| ApiResult::Normal(self.we_subsystem_call(vcpu_id, module, relative, a));
                        if structs.is_empty() { dispatch(args) } else {
                            self.we_struct_call(&mut dispatch, structs, args).unwrap_or_else(|why| self.we_refused(vcpu_id, call.refused, call.result, why))
                        }
                    }
                    Err(e) => {
                        warn!("[VCPU {vcpu_id}] WE {}: {e:?} (its pointers past 4 GB: {:?})", call.name, reach(call));
                        self.we_refused(vcpu_id, call.refused, call.result, Refusal::Arguments)
                    }
                }
            }
            None => {
                warn!("[VCPU {vcpu_id}] WE call {ordinal} ({}) is not available to 64-bit programs yet",
                      super::api_trace::ordinal_to_name(ordinal));
                // A PM call fails as PM's do, not with a code that reads as
                // TRUE (ADR-0188 addendum 7).
                // PMWIN's and PMGPI's sub-dispatcher ordinals, or a
                // registry call of another PM module.
                let pm = (PMWIN_BASE..KBDCALLS_BASE).contains(&ordinal)
                    || api_registry::find(ordinal).is_some_and(|e| PM_FAILURE_MODULES.contains(&e.module));
                if pm {
                    self.pm_fail(vcpu_id, PMERR_INVALID_PARAMETERS)
                } else {
                    ApiResult::Normal(ERROR_INVALID_FUNCTION)
                }
            }
            // A native call (ADR-0213): its pointers whole, no copies.
            Some((entry, call)) if let Some(native) = super::we_native::find(entry.module, entry.name).filter(|_| route == Route::Native) => {
                let registers = [regs.rdi, regs.rsi, regs.rdx, regs.rcx, upper[0], upper[1]];
                let stack = |i: usize| self.we_stack_arg(regs.rsp, i);
                let argc = usize::from(call.args);
                let mut args = [0u64; super::we_native::NATIVE_ARGS];
                let mut read = narrow_values_fit(argc, call.narrow_values | call.mparams, registers, stack);
                for (k, arg) in args.iter_mut().enumerate().take(argc) {
                    match registers.get(k).copied().or_else(|| stack(k - REGISTER_ARGS)) {
                        Some(v) => *arg = v,
                        None => read = Err(ArgError::StackUnreadable(k)),
                    }
                }
                match read {
                    Ok(()) => {
                        debug!("[VCPU {vcpu_id}] WE {} natively({:x?})", entry.name, &args[..argc.min(super::we_native::NATIVE_ARGS)]);
                        (native.handler)(self, vcpu, vcpu_id, args)
                    }
                    Err(e) => {
                        warn!("[VCPU {vcpu_id}] WE {}: {e:?}", entry.name);
                        self.we_refused(vcpu_id, call.refused, call.result, Refusal::Arguments)
                    }
                }
            }
            Some((entry, call)) => {
                let mut registers = [regs.rdi, regs.rsi, regs.rdx, regs.rcx, upper[0], upper[1]];
                // The built-in classes' window procedure takes its MPARAMs
                // as a built-in window's handling does: a pointer into the
                // pool lowered, anything else past 32 bits refused (round
                // thirteen's review; its MPARAMs are register arguments).
                let mut lowered = Ok(());
                if LOWERED_MPARAM_CALLS.contains(&(entry.module, entry.name)) {
                    for k in (0..usize::from(call.args).min(REGISTER_ARGS)).filter(|k| call.mparams & (1 << k) != 0) {
                        match self.builtin_mparam(registers[k]) {
                            Some(low) => registers[k] = u64::from(low),
                            None => lowered = Err(ArgError::PointerAbove4Gb(k)),
                        }
                    }
                }
                let stack = |i: usize| self.we_stack_arg(regs.rsp, i);
                let argc = usize::from(call.args);
                // Structures converted (`STRUCT_CALLS`): pointers checked
                // whole, no longer NULL only.
                let structs = struct_args(entry.module, entry.name);
                let struct_mask = structs.iter().fold(0u16, |m, s| m | (1 << s.arg));
                // A registry call takes no MPARAM whole (DrgSendTransferMsg):
                // it must fit in 32 bits.
                // Strings and buffers past 4 GB of the generated marks: copied
                // below it for the handler (ADR-0210 stage 6).
                let bounced = if BOUNCE_MODULES.contains(&entry.module) {
                    self.we_bounce_in(call, argc, registers, &stack, 0, true)
                } else {
                    Ok(Bounced { loader: self, copies: Vec::new() })
                };
                let lower = |v: u64| bounced.as_ref().ok().and_then(|b| b.lower(v)).or_else(|| self.we_lower(v));
                let args = bounced.as_ref().map(|_| ()).map_err(|&e| e).and(lowered)
                    .and_then(|()| narrow_values_fit(argc, call.narrow_values | call.mparams, registers, stack))
                    .and_then(|()| we_args(argc, call.pointers | struct_mask, call.null_only & !struct_mask, registers, stack, &lower));
                match args {
                    Ok(args) => {
                        debug!("[VCPU {vcpu_id}] WE {}({:?})", entry.name, &args[..argc.min(MAX_ARGS)]);
                        // A place the call reads as well (`INOUT_PLACES`)
                        // holding a value above 32 bits is refused, not cut
                        // to its low half (ADR-0180 addendum, robustness
                        // part 4).
                        // A pointer in it is lowered as an argument is
                        // (ADR-0187) and raised again after the call; a
                        // count must fit in 32 bits.
                        let (inout, inout_pointers) = INOUT_PLACES.iter().find(|(n, _, _)| *n == entry.name)
                            .map_or((0, 0), |&(_, m, p)| (m, p));
                        // Every place checked before any is written (code
                        // review 2026-12-12: a failing call left a pool
                        // address in a place lowered before the failure).
                        let Some(writes) = self.we_place_writes(&args[..argc.min(MAX_ARGS)], inout, inout_pointers, call.pointer_outs) else {
                            let refused = self.we_refused(vcpu_id, call.refused, call.result, Refusal::Arguments);
                            return match refused {
                                ApiResult::Normal(v) => self.we_return_raw(vcpu, vcpu_id, ordinal, result_kind.rax(self, v)),
                                r => self.we_return(vcpu, vcpu_id, ordinal, r),
                            };
                        };
                        for (place, value) in writes { self.write_out::<u64>(place, value); }
                        let result = if structs.is_empty() {
                            (entry.handler)(self, vcpu, vcpu_id, registry_args(args))
                        } else {
                            match self.we_struct_call(&mut |a| (entry.handler)(self, vcpu, vcpu_id, registry_args(a)), structs, args) {
                                Ok(r) => r,
                                // Nothing was called: no place to raise.
                                Err(why) => {
                                    return self.we_return(vcpu, vcpu_id, ordinal, self.we_refused(vcpu_id, call.refused, call.result, why));
                                }
                            }
                        };
                        if let Ok(b) = &bounced && !b.write_back() {
                            warn!("[VCPU {vcpu_id}] WE {}: a buffer past 4 GB went during the call", entry.name);
                        }
                        // What the call wrote in a pointer's place: an
                        // address in the pool is the window's (ADR-0187).
                        for (i, &place) in args.iter().enumerate().take(argc.min(MAX_ARGS)) {
                            let raised = (call.pointer_outs | inout_pointers) & !(inout & !inout_pointers);
                            if raised & (1 << i) != 0 && place != 0
                                && let Some(v) = self.guest_read::<u32>(place) {
                                self.write_out::<u64>(place, self.we_raise(v));
                            }
                        }
                        result
                    }
                    Err(e) => {
                        warn!("[VCPU {vcpu_id}] WE {}: {e:?} (its pointers past 4 GB: {:?})", entry.name, reach(call));
                        self.we_refused(vcpu_id, call.refused, call.result, Refusal::Arguments)
                    }
                }
            }
        };
        // WM_SETFOCUS owed for focus changes this call made (round five P1).
        let result = self.send_deferred_focus(vcpu_id, result);
        match result {
            ApiResult::Normal(v) => self.we_return_raw(vcpu, vcpu_id, ordinal, result_kind.rax(self, v)),
            r => self.we_return(vcpu, vcpu_id, ordinal, r),
        }
    }

    /// A message call with a table of string pointers (`TABLE_CALLS`): the
    /// table's 8-byte entries, each below 4 GB, copied into a 4-byte table
    /// the handler reads, freed after the call.
    fn we_table_call(&self, vcpu: &mut dyn VcpuBackend, vcpu_id: u32, entry: &api_registry::ApiEntry,
                     call: &TableCall, mut args: [u32; MAX_ARGS]) -> ApiResult {
        let count = args[call.count];
        let table = args[call.table];
        // No table, or more entries than a message takes: the handler
        // answers (ERROR_MR_INV_IVCOUNT) without reading one.
        if table == 0 || count == 0 || count > MAX_TABLE_ENTRIES {
            return (entry.handler)(self, vcpu, vcpu_id, registry_args(args));
        }
        let mut entries = Vec::with_capacity(count as usize);
        for i in 0..count {
            let Some(at) = table.checked_add(8 * i) else { return ApiResult::Normal(ERROR_INVALID_PARAMETER) };
            match self.guest_read::<u64>(at).map(|p| if p == 0 { Some(0) } else { self.we_lower(p) }) {
                Some(Some(p)) => entries.push(p),
                _ => return ApiResult::Normal(ERROR_INVALID_PARAMETER),
            }
        }
        let Some(copy) = self.shared.mem_mgr.lock_or_recover().alloc_kept(4 * count) else {
            return ApiResult::Normal(ERROR_NOT_ENOUGH_MEMORY);
        };
        let bytes: Vec<u8> = entries.iter().flat_map(|p| p.to_le_bytes()).collect();
        let result = if self.guest_write_bytes(copy, &bytes).is_some() {
            args[call.table] = copy;
            (entry.handler)(self, vcpu, vcpu_id, registry_args(args))
        } else {
            ApiResult::Normal(ERROR_INVALID_PARAMETER)
        };
        self.shared.mem_mgr.lock_or_recover().free_block(copy);
        result
    }

    /// A WE program's 64-bit structure `w` at `at` as a 32-bit copy in a
    /// Warpine allocation a standard dialog keeps while it runs (round six
    /// W2); `None` for one that cannot be read, a pointer above the
    /// window, or no memory. Freed with [`Self::we_free_copy`].
    pub(crate) fn we_narrow_copy(&self, w: WideStruct, at: u32) -> Option<u32> {
        let read = |a: u32, len: usize| self.guest_read_bytes(a, len);
        let bytes = narrow(&read, &|p| self.we_lower(p), w.layout(), at, 1)?;
        let copy = self.shared.mem_mgr.lock_or_recover().alloc_kept(bytes.len() as u32)?;
        if self.guest_write_bytes(copy, &bytes).is_none() {
            self.we_free_copy(copy);
            return None;
        }
        Some(copy)
    }

    /// What a standard dialog wrote into its 32-bit copy `copy` widened
    /// back into the program's structure at `at` (its members but the
    /// pointers; `papszFQFilename`, a list of Warpine's, is written by the
    /// dialog itself, `we_write_file_list`).
    pub(crate) fn we_widen_from(&self, w: WideStruct, at: u32, copy: u32) {
        let l = w.layout();
        let (Some(narrow32), Some(mut wide)) = (self.guest_read_bytes(copy, l.size32 as usize),
                                                self.guest_read_bytes(at, l.size64 as usize)) else { return };
        widen_back(l, &mut wide, &narrow32);
        self.write_out_bytes(at, &wide);
    }

    /// A file dialog's list of chosen files `list` (8-byte pointers) as a
    /// 64-bit `FILEDLG`'s `papszFQFilename` at `at`, zero-extended.
    pub(crate) fn we_write_file_list(&self, at: u32, list: u32) {
        self.write_out::<u64>(at.wrapping_add(FILEDLG_FQ_FILENAME_64), u64::from(list));
    }

    /// Free a copy [`Self::we_narrow_copy`] made.
    pub(crate) fn we_free_copy(&self, copy: u32) {
        self.shared.mem_mgr.lock_or_recover().free_block(copy);
    }

    /// A call with structures laid out for 64-bit code (`STRUCT_CALLS`):
    /// each converted into a 32-bit copy in a Warpine allocation the
    /// handler reads, and what the call wrote copied back, the copies
    /// freed after the call (these calls end at once: no callback).
    fn we_struct_call(&self, call: &mut dyn FnMut([u32; MAX_ARGS]) -> ApiResult,
                      structs: &[StructArg], mut args: [u32; MAX_ARGS]) -> Result<ApiResult, Refusal> {
        let read = |at: u32, len: usize| self.guest_read_bytes(at, len);
        let mut copies: Vec<WeKept> = Vec::new();
        let free = |copies: &[WeKept]| {
            let mut mm = self.shared.mem_mgr.lock_or_recover();
            for k in copies { mm.free_block(k.copy); }
        };
        for s in structs {
            let at = args[s.arg];
            // Read by the handler at its 64-bit layout (`WIDE`).
            if at == 0 || std::ptr::eq(s.layout, &WIDE) { continue; }
            if s.levels.is_some_and(|(l, levels)| !levels.contains(&args[l])) { continue; }
            let n = s.count.map_or(1, |c| args[c]);
            // An open data's count is a LONG of at most DEVOPENSTRUC's
            // fields: a count past them reads no further than a 32-bit
            // caller's handler would, and 0 or less leaves the data to the
            // handler (code review: they read past the structure, or
            // refused a garbage field the handler never reads).
            let n = if std::ptr::eq(s.layout, &PSZ_ITEM) {
                if n as i32 <= 0 { 0 } else { n.min(DEVOPENSTRUC_FIELDS) }
            } else {
                n
            };
            // None (a list of none) leaves it to the handler; too many is
            // refused, past what the handler takes (GpiPolygons' 4096).
            if n == 0 { continue; }
            let max = if std::ptr::eq(s.layout, &POLYGON) {
                super::pm_area::MAX_POLYGONS
            } else if std::ptr::eq(s.layout, &PSZ_LIST) {
                // DrgDragFiles' own bound (round nine W4).
                super::pm_structs::MAX_DRAG_ITEMS
            } else {
                MAX_STRUCTS
            };
            if n > max { free(&copies); return Err(Refusal::Arguments); }
            let Some(bytes) = narrow(&read, &|p| self.we_lower(p), s.layout, at, n) else {
                free(&copies);
                return Err(Refusal::Arguments);
            };
            let Some(copy) = self.shared.mem_mgr.lock_or_recover().alloc_kept(bytes.len() as u32) else {
                free(&copies);
                return Err(Refusal::NoMemory);
            };
            copies.push(WeKept { layout: s.layout, at, copy, n, back: s.back, whole: None, whole_msg: 0 });
            if self.guest_write_bytes(copy, &bytes).is_none() {
                free(&copies);
                return Err(Refusal::Arguments);
            }
            args[s.arg] = copy;
        }
        let mut result = call(args);
        // A QMSG the handler wrote with whole message parameters.
        if let Some(whole) = WIDE_MPARAMS.with(|c| c.get()).qmsg
            && let Some(k) = copies.iter_mut().find(|k| std::ptr::eq(k.layout, &QMSG)) {
            k.whole = Some(whole);
            k.whole_msg = self.guest_read::<u32>(k.copy.wrapping_add(super::pm_hook::QMSG_MSG)).unwrap_or(0);
        }
        // A handler that calls into the program first (WinGetMsg's input
        // hooks, WinCallMsgFilter's filters) reads its copies as those
        // calls run and after them: they are kept until its chain ends
        // (round nine W3).
        match &mut result {
            ApiResult::CallChain(chain) => chain.we_kept.extend(copies),
            _ => self.we_release_kept(&copies, true),
        }
        Ok(result)
    }

    /// The 32-bit copies of a WE call's structures are done with: widened
    /// back into the program's (those it gets back, when `widen`), then
    /// freed. A `QMSG` the handler wrote with whole message parameters gets
    /// them, unless its low halves changed since (an accelerator's
    /// translation, a hook's change).
    pub(crate) fn we_release_kept(&self, kept: &[WeKept], widen: bool) {
        for k in kept.iter().filter(|k| widen && k.back) {
            let (Some(narrow32), Some(mut wide)) = (self.guest_read_bytes(k.copy, (k.layout.size32 * k.n) as usize),
                                                    self.guest_read_bytes(k.at, (k.layout.size64 * k.n) as usize)) else { continue };
            widen_back(k.layout, &mut wide, &narrow32);
            self.write_out_bytes(k.at, &wide);
            if let Some([mp1, mp2]) = k.whole {
                let low = |off: u32| self.guest_read::<u32>(k.copy + off).unwrap_or(0);
                if [low(super::pm_hook::QMSG_MSG), low(super::pm_hook::QMSG_MP1), low(super::pm_hook::QMSG_MP2)]
                    == [k.whole_msg, mp1 as u32, mp2 as u32] {
                    self.write_out::<u64>(k.at + QMSG_MP1_64, mp1);
                    self.write_out::<u64>(k.at + QMSG_MP1_64 + 8, mp2);
                }
            }
        }
        let mut mm = self.shared.mem_mgr.lock_or_recover();
        for k in kept { mm.free_block(k.copy); }
    }

    /// What a refused call answers (ADR-0188 addendum 7): its row's kind
    /// (`WeRefused`), and why (`Refusal`). A call whose result is a
    /// pointer answers NULL, never an error code a program would take
    /// for an address (ADR-0213 addendum 2026-12-19: SOM's 59 such rows).
    fn we_refused(&self, vcpu_id: u32, kind: WeRefused, result: WeResult, why: Refusal) -> ApiResult {
        if kind == WeRefused::Code && result == WeResult::Pointer { return ApiResult::Normal(0); }
        match (kind, why) {
            (WeRefused::Code, Refusal::Arguments) => ApiResult::Normal(ERROR_INVALID_PARAMETER),
            (WeRefused::Code, Refusal::NoMemory) => ApiResult::Normal(ERROR_NOT_ENOUGH_MEMORY),
            (WeRefused::PmFailure, Refusal::Arguments) => self.pm_fail(vcpu_id, PMERR_INVALID_PARAMETERS),
            (WeRefused::PmFailure, Refusal::NoMemory) => self.pm_fail(vcpu_id, PMERR_INSUFFICIENT_MEMORY),
        }
    }

    /// A WE call's return with RAX `rax`, past its 8-byte return address.
    pub(crate) fn we_return_raw(&self, vcpu: &mut dyn VcpuBackend, vcpu_id: u32, ordinal: u32, rax: u64) -> WeCallEnd {
        let Ok(mut regs) = vcpu.get_regs() else { return WeCallEnd::End(ThreadEnd::Process) };
        let Some(ret) = self.we_lower_phys(regs.rsp).and_then(|at| self.guest_read_phys::<u64>(at)) else {
            warn!("[VCPU {vcpu_id}] WE call {ordinal}: the return address cannot be read");
            self.end_process(TC_TRAP);
            return WeCallEnd::End(ThreadEnd::Process);
        };
        // A return address the CPU would refuse (not canonical) cannot be
        // loaded into RIP: the VM entry would fail. It ends the program as
        // the CPU's #GP would, a trap.
        if !is_canonical(ret) {
            warn!("[VCPU {vcpu_id}] WE call {ordinal}: return address {ret:#x} is not canonical");
            let report = self.collect_crash_report(&*vcpu, vcpu_id, super::crash_dump::CrashContext::UnhandledVmexit {
                description: format!("a WE call returned to a non-canonical address {ret:#x}"),
            });
            self.dump_crash_report(&report);
            self.end_process(TC_TRAP);
            return WeCallEnd::End(ThreadEnd::Process);
        }
        regs.rax = rax;
        regs.rip = ret;
        regs.rsp += RETURN_ADDRESS_BYTES;
        if vcpu.set_regs(&regs).is_err() { return WeCallEnd::End(ThreadEnd::Process); }
        WeCallEnd::Continue
    }

    /// A WE DLL's `_DLL_InitTerm` at `addr` (ADR-0198): `DosLoadModule`'s
    /// initialization (no `object_bases`; the handle then goes to
    /// `phmod`) or `DosFreeModule`'s termination (its objects freed after
    /// it), called System V (RDI the module handle, RSI 0 or 1) as the one
    /// step of a chain, which `vcpu.rs` builds as a WE frame: a 32-bit
    /// program's `ApiResult::CallGuest` pushes a 32-bit one instead.
    pub(crate) fn we_init_term_chain(&self, vcpu_id: u32, addr: u32, hmod: u32, phmod: u32, object_bases: Vec<u32>) -> ApiResult {
        use super::pm_hook::{CallChain, CallStep, ChainThen};
        let (flag, then) = if object_bases.is_empty() {
            (0, ChainThen::LoadModule { hmod, phmod })
        } else {
            self.shared.dll_mgr.lock_or_recover().pending_free.insert(hmod, object_bases);
            (1, ChainThen::FreeModule { hmod })
        };
        self.start_chain(CallChain::new(vcpu_id, vec![CallStep::hook(addr, vec![hmod, flag], false)], false, then))
    }

    /// The end of a WE call with `result`: its return, or the thread's or
    /// process's end.
    fn we_return(&self, vcpu: &mut dyn VcpuBackend, vcpu_id: u32, ordinal: u32, result: ApiResult) -> WeCallEnd {
        match result {
            ApiResult::Normal(rc) => self.we_return_raw(vcpu, vcpu_id, ordinal, u64::from(rc)),
            ApiResult::ExitThread(rc) => WeCallEnd::End(ThreadEnd::Thread(rc)),
            ApiResult::ExitProcess(rc) => WeCallEnd::ExitProcess(rc),
            ApiResult::ExitListNext => WeCallEnd::ExitListNext,
            // The calls a PM call makes into the program: `vcpu.rs` builds
            // WE frames for them (ADR-0188). A chain that runs the call
            // again keeps its argument registers.
            ApiResult::CallChain(mut chain) => {
                if let (Ok(r), Ok(u)) = (vcpu.get_regs(), vcpu.get_upper_regs()) {
                    chain.we_args = Some([r.rdi, r.rsi, r.rdx, r.rcx, u[0], u[1]]);
                }
                WeCallEnd::Result(ApiResult::CallChain(chain))
            }
            // A WE DLL's _DLL_InitTerm (ADR-0198), as a chain.
            ApiResult::CallGuest { addr, hmod, phmod, object_bases } =>
                WeCallEnd::Result(self.we_init_term_chain(vcpu_id, addr, hmod, phmod, object_bases)),
            // The C++ unwinder's calls (ADR-0207, round nine follow-ups):
            // answered in `vcpu.rs`, which holds the thread's calls into
            // the program, and returned there over 8 bytes.
            r @ ApiResult::CallbackFrames(_) => WeCallEnd::Result(r),
            r @ (ApiResult::Callback { .. } | ApiResult::WmCreateCallback { .. } | ApiResult::MinMaxFrame { .. }
                 | ApiResult::DlgRunLoop { .. } | ApiResult::DestroyWindows { .. }) => WeCallEnd::Result(r),
            _ => {
                warn!("[VCPU {vcpu_id}] WE call {ordinal} asked for a 32-bit-only call (a DLL's, an exception handler's)");
                self.end_process(TC_TRAP);
                WeCallEnd::End(ThreadEnd::Process)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    /// Round nine W3: a WE call's QMSG copy kept with its chain goes back
    /// into the program's 64-bit QMSG when the chain ends, its message
    /// parameters whole as the handler or a hook left them, unless their
    /// low halves changed since; then the copy is freed.
    #[test]
    fn a_kept_qmsg_copy_goes_back_whole_at_the_chains_end() {
        use super::super::mutex_ext::MutexExt;
        let l = super::super::Loader::new_mock();
        let prog = 0x5000u32;
        let copy_of = |whole: Option<[u64; 2]>| {
            let copy = l.shared.mem_mgr.lock_or_recover().alloc_kept(32).unwrap();
            for (i, w) in [9u32, 0x1001, 0x2345_6789, 0x42, 500, 10, 20, 0].into_iter().enumerate() {
                l.guest_write::<u32>(copy + 4 * i as u32, w).unwrap();
            }
            vec![super::WeKept { layout: &super::QMSG, at: prog, copy, n: 1, back: true, whole, whole_msg: 0x1001 }]
        };
        let mut kept = copy_of(None);
        let copy = kept[0].copy;
        assert_eq!(super::kept_qmsg_whole(&kept, copy), None);
        super::set_kept_qmsg_whole(&mut kept, copy, [0x1_2345_6789, 0x42], 0x1001);
        assert_eq!(super::kept_qmsg_whole(&kept, copy), Some([0x1_2345_6789, 0x42]));
        assert_eq!(super::kept_qmsg_whole(&kept, copy + 4), None, "only that copy");
        l.we_release_kept(&kept, true);
        let rd = |o: u32| l.guest_read::<u64>(prog + o).unwrap();
        assert_eq!((rd(super::QMSG_MP1_64), rd(super::QMSG_MP1_64 + 8)), (0x1_2345_6789, 0x42), "whole");
        assert_eq!(l.guest_read::<u32>(prog + 4).unwrap(), 0x1001);
        // A translation changed mp1 after the whole values were noted.
        let kept = copy_of(Some([0x1_2345_6789, 0x42]));
        l.guest_write::<u32>(kept[0].copy + super::super::pm_hook::QMSG_MP1, 0x77).unwrap();
        l.we_release_kept(&kept, true);
        assert_eq!(rd(super::QMSG_MP1_64), 0x77, "the changed value, not the stale whole one");
        // A translation changed the message, its parameters' low halves
        // the same by chance (round nine W3 review): not the stale ones.
        let kept = copy_of(Some([0x1_2345_6789, 0x42]));
        l.guest_write::<u32>(kept[0].copy + super::super::pm_hook::QMSG_MSG, 0x20).unwrap();
        l.we_release_kept(&kept, true);
        assert_eq!((rd(super::QMSG_MP1_64), l.guest_read::<u32>(prog + 4).unwrap()), (0x2345_6789, 0x20), "the translated message's");
        // Not widened (an exception left the chain): only freed.
        let kept = copy_of(None);
        l.guest_write::<u32>(prog + 4, 0xAAAA).unwrap();
        l.we_release_kept(&kept, false);
        assert_eq!(l.guest_read::<u32>(prog + 4).unwrap(), 0xAAAA, "left alone");
    }

    /// Where a block lies never depends on how full the pool is (ADR-0213
    /// addendum 2026-12-19): `OBJ_ANY` is the pool and fails when it is
    /// full, `WRP_OBJ_AREA` the reservation area alone.
    #[test]
    fn obj_any_stays_in_the_pool_and_the_area_is_asked_for() {
        let l = crate::loader::Loader::new_mock();
        l.shared.we_program.store(true, Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let place = 0x9000u64;
        let rw = PAG_READ | PAG_WRITE;
        let alloc = |cb: u32, flag: u32| {
            l.guest_write::<u64>(place as u32, 0).unwrap();
            (l.we_memory_call("DosAllocMem", [place, u64::from(cb), u64::from(flag)]), l.guest_read::<u64>(place as u32).unwrap())
        };
        let window = WE_HIGH_BASE..WE_EXT_AREA;
        let (rc, at) = alloc(0x10000, rw | OBJ_ANY);
        assert!(rc == Some(NO_ERROR) && window.contains(&at), "OBJ_ANY: the pool's window, {at:#x}");
        // The pool filled: OBJ_ANY fails, and nothing is taken from the area.
        while l.shared.pool_mgr.lock_or_recover().alloc(0x1000_0000).is_some() {}
        let (rc, at) = alloc(0x1000_0000, rw | OBJ_ANY);
        assert_eq!((rc, at), (Some(ERROR_NOT_ENOUGH_MEMORY), 0), "no fallback past the pool");
        // The flag, with OBJ_ANY or without: the area, the pool full or not.
        for flag in [rw | WRP_OBJ_AREA, rw | WRP_OBJ_AREA | OBJ_ANY] {
            let (rc, at) = alloc(0x1000_0000, flag);
            assert!(rc == Some(NO_ERROR) && at >= WE_EXT_AREA, "{flag:#x}: {rc:?} at {at:#x}");
        }
        // Bad arguments before any placement.
        for (cb, flag) in [(0x1000, rw | WRP_OBJ_AREA | OBJ_TILE), (0, rw | WRP_OBJ_AREA), (0x1000, WRP_OBJ_AREA),
                           (0x1000, rw | WRP_OBJ_AREA | 0x8000)] {
            assert_eq!(alloc(cb, flag), (Some(ERROR_INVALID_PARAMETER), 0), "{cb:#x} {flag:#x}");
        }
        assert_eq!(l.we_memory_call("DosAllocMem", [0x7000_0000_0000, 0x1000, u64::from(rw | WRP_OBJ_AREA)]), Some(ERROR_INVALID_PARAMETER),
                   "a place that is no memory");
        // A commit past the frames: no memory, and no fallback to the pool.
        assert_eq!(alloc(WE_EXT_SIZE + 0x1000, rw | PAG_COMMIT | WRP_OBJ_AREA).0, Some(ERROR_NOT_ENOUGH_MEMORY));
        // A block address that is no block (one refusal rule): past the
        // window and the area, and the pool's own range below 4 GB.
        for name in ["DosFreeMem", "DosSetMem"] {
            for at in [0x7000_0000_0000u64, u64::from(WE_POOL_BASE) + 0x1000] {
                assert_eq!(l.we_memory_call(name, [at, 0x1000, u64::from(rw | PAG_COMMIT)]), Some(ERROR_INVALID_ADDRESS), "{name} {at:#x}");
            }
            assert_eq!(l.we_memory_call(name, [0x9000, 0x1000, u64::from(rw | PAG_COMMIT)]), None, "{name}: below 4 GB, the handler's");
        }
        assert_eq!(l.we_memory_call("DosQueryMem", [0x7000_0000_0000, place, place]), None, "DosQueryMem: left to its row");
        // The test mode: OBJ_ANY is the area.
        l.shared.we_area_first.store(true, Ordering::Release);
        let (rc, at) = alloc(0x10000, rw | OBJ_ANY);
        assert!(rc == Some(NO_ERROR) && at >= WE_EXT_AREA, "area first: {at:#x}");
    }

    /// A process without the area has no memory for `WRP_OBJ_AREA`: the
    /// pool alone, or no high memory at all.
    #[test]
    fn the_area_flag_without_an_area_is_no_memory() {
        let flag = u64::from(PAG_READ | PAG_WRITE | WRP_OBJ_AREA);
        let pool_only = crate::loader::Loader::new_mock();
        pool_only.shared.we_program.store(true, Ordering::Relaxed);
        assert!(pool_only.enable_we_high_memory(crate::loader::paging::HighMemory::Pool));
        let none = crate::loader::Loader::new_mock();
        none.shared.we_program.store(true, Ordering::Relaxed);
        for l in [&pool_only, &none] {
            // The area's addresses are no block without an area.
            assert_eq!(l.we_memory_call("DosFreeMem", [WE_EXT_AREA + 0x1000, 0, 0]), Some(ERROR_INVALID_ADDRESS));
            l.guest_write::<u64>(0x9000, 0).unwrap();
            assert_eq!(l.we_memory_call("DosAllocMem", [0x9000, 0x1000, flag]), Some(ERROR_NOT_ENOUGH_MEMORY));
            assert_eq!(l.guest_read::<u64>(0x9000), Some(0));
        }
    }

    /// One route a call (ADR-0213 addendum 2026-12-19): every hand-kept
    /// list names calls that exist, each goes the route its list means,
    /// and no call is in two lists that would each claim it.
    #[test]
    fn every_call_has_one_route() {
        fn flat(module: &str, name: &str) -> Option<u32> {
            Some(api_registry::find_by_module_and_name(module, name)? + module_base(module)?)
        }
        // The flat ordinal: the module's own plus its base.
        let ordinal = |module: &str, name: &str| flat(module, name).unwrap_or_else(|| panic!("{module}.{name} is no call"));
        let row = |module: &str, name: &str| WE_CALLS.iter().any(|c| c.module == module && c.name == name);
        for name in EXCEPTION_CALLS { assert_eq!(route(ordinal("DOSCALLS", name)), Route::Exception, "{name}"); }
        for name in MEMORY_CALLS { assert_eq!(route(ordinal("DOSCALLS", name)), Route::Memory, "{name}"); }
        for name in SOM_SPECIAL_CALLS { assert_eq!(route(ordinal("SOM", name)), Route::SomSpecial, "{name}"); }
        for t in TABLE_CALLS { assert_eq!(route(ordinal(t.module, t.name)), Route::Table, "{}", t.name); }
        for n in super::super::we_native::WE_NATIVE { assert_eq!(route(ordinal(n.module, n.name)), Route::Native, "{}", n.name); }
        for (name, r) in [("DosGetInfoBlocks", Route::InfoBlocks), ("DosExitList", Route::ExitList), ("DosCreateThread", Route::CreateThread)] {
            assert_eq!(route(ordinal("DOSCALLS", name)), r, "{name}");
        }
        assert_eq!(route(WARPINE_BASE + WRP_START_PROCESS), Route::StartProcess);
        assert_eq!(route(TCPIP64_BASE + super::super::tcpip64::CALLS[0].ordinal), Route::Socket);
        // The lists that shape a routed call's arguments name rows.
        for (module, name, _) in STRUCT_CALLS { assert!(row(module, name), "STRUCT_CALLS: {module}.{name} is no row"); }
        for (name, _, _) in INOUT_PLACES { assert!(WE_CALLS.iter().any(|c| c.name == *name), "INOUT_PLACES: {name} is no row"); }
        for (module, name) in LOWERED_MPARAM_CALLS { assert!(row(module, name), "LOWERED_MPARAM_CALLS: {module}.{name} is no row"); }
        for module in BOUNCE_MODULES { assert!(WE_CALLS.iter().any(|c| c.module == *module), "BOUNCE_MODULES: {module}"); }
        // Each row goes the route of its kind, and a call outside the
        // rows only one of the special ones.
        for c in WE_CALLS {
            let r = route(c.ordinal);
            let expected: &[Route] = match c.module {
                "PMWIN" | "PMGPI" => &[Route::Pm],
                "VIOCALLS" | "KBDCALLS" | "MOUCALLS" => &[Route::Subsystem],
                _ => &[Route::Registry, Route::Native, Route::Memory, Route::Table, Route::Exception],
            };
            assert!(expected.contains(&r), "{}.{}: {r:?}", c.module, c.name);
            // A native call converts no structure and copies nothing.
            if r == Route::Native { assert!(struct_args(c.module, c.name).is_empty(), "{}", c.name); }
        }
        assert_eq!(route(0xFFFF_0000), Route::Unavailable);
    }

    /// What the calls take of memory past 4 GB, counted (ADR-0213 addendum
    /// 2026-12-19): the measure of the work left, pinned so a change in it
    /// is a decision. `Window` and `Partly` may only shrink: a call that
    /// joins them lost memory it took, or is a new call to convert.
    #[test]
    fn calls_reach_memory_past_4_gb_as_counted() {
        let mut counts = std::collections::BTreeMap::new();
        for c in WE_CALLS { *counts.entry(reach(c)).or_insert(0usize) += 1; }
        let counts: Vec<(Reach, usize)> = counts.into_iter().collect();
        assert_eq!(counts, REACH_COUNTS, "update REACH_COUNTS and ADR-0213's table");
    }

    /// Every call of `PM_RECORD_CALLS` is a PMWIN row with marks to copy.
    #[test]
    fn pm_record_calls_are_marked_rows() {
        for name in PM_RECORD_CALLS {
            let row = super::super::we_calls::WE_CALLS.iter().find(|c| c.module == "PMWIN" && c.name == *name)
                .unwrap_or_else(|| panic!("{name} is no PMWIN row"));
            assert!(!row.buffers.is_empty() || !row.fixed.is_empty(), "{name} has no marks");
        }
    }

    /// A PM call's copies stay while the thread's stack pointer is at or
    /// below the call's (the program run by the call, calling in turn),
    /// and are taken out once it is above (the call has returned) or a new
    /// call comes from the same depth.
    #[test]
    fn kept_copies_are_settled_once_their_call_has_returned() {
        let c = |va: u64, copy: u32, write: bool| (va, copy, 8u32, write);
        let copies = |v: Vec<(u64, u32, u32, bool)>| v.into_iter().map(|c| c.1).collect::<Vec<_>>();
        let mut kept = KeptCopies::default();
        assert!(kept.returned(0x9000, true).is_empty());
        kept.0.push((0x9000, vec![c(0x80_0000_0000, 0x100, false), c(0x80_0000_1000, 0x200, true)]));
        // The thread about to run at the call's own depth (the call waits,
        // and is made again) or deeper (a window procedure): kept.
        assert!(kept.returned(0x9000, false).is_empty());
        assert!(kept.returned(0x8000, true).is_empty());
        kept.0.push((0x8000, vec![c(0x80_0000_2000, 0x300, true)]));
        // The inner call returned to the procedure: its copies alone.
        assert_eq!(copies(kept.returned(0x8008, false)), [0x300]);
        assert_eq!(kept.len(), 1);
        kept.0.push((0x8000, vec![c(0x80_0000_2000, 0x400, false)]));
        // The outer call returned to the program: everything, with what
        // is to be written back marked.
        let mut done = kept.returned(0x9008, false);
        done.sort_unstable();
        assert_eq!(done.iter().map(|c| (c.1, c.3)).collect::<Vec<_>>(), [(0x100, false), (0x200, true), (0x400, false)]);
        assert_eq!(kept.len(), 0);
        // A new call from a call's own depth: the earlier one is over.
        kept.0.push((0x9000, vec![c(0x80_0000_0000, 0x500, false)]));
        assert_eq!(copies(kept.returned(0x9000, true)), [0x500]);
    }

    /// Round nine W3 review: a chain's kept copies go on with the chain
    /// that follows it (`ChainEnd::Next`), and back to the program when
    /// a chain ends otherwise.
    #[test]
    fn a_chains_kept_copies_follow_it_then_go_back() {
        use super::super::mutex_ext::MutexExt;
        use super::super::pm_hook::{CallChain, ChainEnd, ChainThen};
        let l = super::super::Loader::new_mock();
        let prog = 0x5000u32;
        let copy = l.shared.mem_mgr.lock_or_recover().alloc_kept(32).unwrap();
        l.guest_write::<u32>(copy + 4, 0x1001).unwrap();
        let kept = super::WeKept { layout: &super::QMSG, at: prog, copy, n: 1, back: true, whole: None, whole_msg: 0 };
        // A class manager's lookup goes on with a second chain.
        l.som_init();
        let mgr = l.shared.som.lock_or_recover().mgr;
        let mut first = CallChain::new(0, Vec::new(), false, ChainThen::SomFindInFile { mgr, id: 0, major: 0, minor: 0 });
        first.we_kept.push(kept.clone());
        let ChainEnd::Next(next) = l.finish_chain(&first) else { panic!("a next chain") };
        assert_eq!(next.we_kept, vec![kept.clone()], "moved on");
        assert_eq!(l.guest_read::<u32>(prog + 4), Some(0), "not back yet");
        let mut last = CallChain::new(0, Vec::new(), false, ChainThen::Return(0));
        last.we_kept = next.we_kept.clone();
        assert_eq!(l.finish_chain(&last), ChainEnd::Return(0));
        assert_eq!(l.guest_read::<u32>(prog + 4), Some(0x1001), "back at the end");
    }

    use super::*;

    /// How a refused call answers (ADR-0188 addendum 7): PM calls
    /// returning a value fail with 0 and the PM error, calls returning an
    /// error code (in PM's modules too) with ERROR_INVALID_PARAMETER.
    #[test]
    fn refused_calls_answer_as_their_module_fails() {
        let row = |module: &str, name: &str| WE_CALLS.iter().find(|c| c.module == module && c.name == name)
            .unwrap_or_else(|| panic!("{name} has a row")).refused;
        for (module, name) in [("HELPMGR", "WinCreateHelpInstance"), ("PMWIN", "WinQueryWindowText"), ("PMGPI", "GpiCreatePS"),
                               ("PMSHAPI", "PrfQueryProfileString"), ("PMDRAG", "DrgAllocDraginfo"), ("PMWP", "WinCreateObject")] {
            assert_eq!(row(module, name), WeRefused::PmFailure, "{name}");
        }
        for (module, name) in [("DOSCALLS", "DosWrite"), ("PMWIN", "WinWaitEventSem"), ("PMSPL", "SplEnumQueue"),
                               ("VIOCALLS", "VioWrtTTY")] {
            assert_eq!(row(module, name), WeRefused::Code, "{name}");
        }
        let l = super::super::Loader::new_mock();
        assert!(matches!(l.we_refused(1, WeRefused::PmFailure, WeResult::Plain, Refusal::Arguments), ApiResult::Normal(0)));
        assert_eq!(l.shared.pm_errors.take(1) & 0xFFFF, PMERR_INVALID_PARAMETERS, "the thread's PM error");
        assert!(matches!(l.we_refused(1, WeRefused::PmFailure, WeResult::Plain, Refusal::NoMemory), ApiResult::Normal(0)));
        assert_eq!(l.shared.pm_errors.take(1) & 0xFFFF, PMERR_INSUFFICIENT_MEMORY);
        assert!(matches!(l.we_refused(1, WeRefused::Code, WeResult::Plain, Refusal::Arguments), ApiResult::Normal(ERROR_INVALID_PARAMETER)));
        assert!(matches!(l.we_refused(1, WeRefused::Code, WeResult::Plain, Refusal::NoMemory), ApiResult::Normal(ERROR_NOT_ENOUGH_MEMORY)));
        // A pointer result: NULL, not a code read as an address.
        for why in [Refusal::Arguments, Refusal::NoMemory] {
            assert!(matches!(l.we_refused(1, WeRefused::Code, WeResult::Pointer, why), ApiResult::Normal(0)));
        }
        let pointers = WE_CALLS.iter().filter(|c| c.refused == WeRefused::Code && c.result == WeResult::Pointer).count();
        assert_eq!(pointers, 59, "SOM's calls giving pointers");
    }

    /// A WE DLL's `_DLL_InitTerm` (ADR-0198) is one System V step of a
    /// chain: at `DosLoadModule` with flag 0, the handle written when it
    /// returns TRUE; at `DosFreeModule` with flag 1, its objects freed
    /// after it and `NO_ERROR` returned.
    #[test]
    fn a_we_dlls_init_term_runs_as_a_chain() {
        use super::super::pm_hook::{CallStep, ChainEnd, ChainThen};
        let l = super::super::Loader::new_mock();
        let phmod = l.shared.mem_mgr.lock_or_recover().alloc(4).expect("memory");
        let ApiResult::CallChain(mut init) = l.we_init_term_chain(0, 0x0200_1000, 0x1234, phmod, vec![]) else { panic!("a chain") };
        assert!(matches!(&init.steps[0], CallStep::Guest { proc_addr: 0x0200_1000, args, .. } if args[..2] == [0x1234, 0]), "System V: hmod, 0");
        assert!(matches!(init.then, ChainThen::LoadModule { hmod: 0x1234, .. }));
        init.results.push(1);
        assert!(matches!(l.finish_chain(&init), ChainEnd::Return(0)));
        assert_eq!(l.guest_read::<u32>(phmod), Some(0x1234), "the handle written");

        let object = l.shared.mem_mgr.lock_or_recover().alloc(0x1000).expect("memory");
        let ApiResult::CallChain(mut term) = l.we_init_term_chain(0, 0x0200_1000, 0x1234, 0, vec![object]) else { panic!("a chain") };
        assert!(matches!(&term.steps[0], CallStep::Guest { args, .. } if args[..2] == [0x1234, 1]), "hmod, 1");
        term.results.push(1);
        assert!(matches!(l.finish_chain(&term), ChainEnd::Return(0)), "NO_ERROR");
        assert!(l.shared.dll_mgr.lock_or_recover().pending_free.is_empty());
        let again = l.shared.mem_mgr.lock_or_recover().alloc(0x1000);
        assert_eq!(again, Some(object), "its object was freed");
    }

    /// A standard dialog's 32-bit copy of a WE program's structure is
    /// Warpine's while the dialog runs: the program's `DosFreeMem` cannot
    /// take it (code review 2026-12-14, ADR-0193 rule 3), Warpine's own
    /// free gives it back.
    #[test]
    fn a_dialogs_narrow_copy_is_out_of_the_programs_reach() {
        let l = super::super::Loader::new_mock();
        let size = WideStruct::FileDlg.size64();
        let wide = l.shared.mem_mgr.lock_or_recover().alloc(size).expect("memory");
        assert!(l.guest_write::<u32>(wide, size).is_some(), "cbSize");
        let copy = l.we_narrow_copy(WideStruct::FileDlg, wide).expect("a copy");
        assert!(!l.shared.mem_mgr.lock_or_recover().begin_program_free(copy), "the program cannot free it");
        l.we_free_copy(copy);
        assert!(l.shared.mem_mgr.lock_or_recover().block_size(copy).is_none(), "Warpine's free gives it back");
    }

    /// Registers in order, then the stack; pointers whole, values
    /// truncated (their upper halves are undefined in the psABI).
    /// A fault above 4 GB keeps its 64-bit address in the report.
    #[test]
    fn a_fault_above_4_gb_is_reported_whole() {
        use super::super::crash_dump::CrashContext;
        let high = exception_context([14, 0x10, 0x1_2345_6789, 0x0B, 0x202, 0x7_0000, 0x13]);
        assert!(matches!(high, CrashContext::UnhandledVmexit { ref description } if description.contains("0x0000000123456789")), "{high:?}");
        assert!(matches!(exception_context([14, 4, 0x1_0000, 0x0B, 0x202, 0x7_0000, 0x13]), CrashContext::GuestException { fault_eip: 0x1_0000, .. }));
        assert!(is_canonical(0x7FFF_FFFF_FFFF) && is_canonical(0xFFFF_8000_0000_0000) && !is_canonical(0x8000_0000_0000_0000));
    }

    /// Lowering without a pool: below 4 GB as it is (`Loader::we_lower` in
    /// a process without high memory).
    fn low(v: u64) -> Option<u32> { u32::try_from(v).ok() }

    #[test]
    fn arguments_come_from_registers_then_the_stack() {
        let regs = [0xDEAD_0000_0000_0001, 0x0000_0000_0040_1000, 3, 4, 5, 6];
        let stack = |i: usize| Some(100 + i as u64);
        let a = we_args(8, 0b10, 0, regs, stack, &low).expect("valid");
        assert_eq!(&a[..8], &[1, 0x0040_1000, 3, 4, 5, 6, 100, 101]);
        assert_eq!(a[8..], [0; MAX_ARGS - 8], "past argc: zero");
    }

    /// A pointer at or above 4 GB is refused, never truncated; a value
    /// there is only truncated.
    #[test]
    fn pointers_above_4_gb_are_refused() {
        let regs = [1 << 32, 0, 0, 0, 0, 0];
        assert_eq!(we_args(2, 0b01, 0, regs, |_| None, &low), Err(ArgError::PointerAbove4Gb(0)));
        assert_eq!(we_args(2, 0b10, 0, regs, |_| None, &low).expect("a value")[0], 0);
        assert_eq!(we_args(7, 0b100_0000, 0, [0; 6], |_| Some(u64::from(u32::MAX) + 1), &low), Err(ArgError::PointerAbove4Gb(6)));
        assert_eq!(we_args(7, 0, 0, [0; 6], |_| None, &low), Err(ArgError::StackUnreadable(6)));
    }

    /// A pointer to data whose 64-bit layout is not defined yet passes only
    /// as NULL.
    #[test]
    fn layout_dependent_pointers_pass_only_as_null() {
        assert!(we_args(2, 0, 0b10, [7, 0, 0, 0, 0, 0], |_| None, &low).is_ok(), "NULL");
        assert_eq!(we_args(2, 0, 0b10, [7, 0x1000, 0, 0, 0, 0], |_| None, &low), Err(ArgError::LayoutNotYet(1)));
    }

    /// VIO, KBD and MOU calls (ADR-0180 addendum, part 17): an ordinal in
    /// their ranges finds its module, its ordinal there and the generated
    /// row; the arguments in WE's order are the Pascal slots: VioSetCurPos
    /// then VioGetCurPos give the position back.
    #[test]
    fn subsystem_calls_take_wes_arguments_as_pascal_slots() {
        let (module, relative, call) = we_subsystem(VIOCALLS_BASE + 15).expect("VioSetCurPos");
        assert_eq!((module, relative, call.name, call.args), ("VIOCALLS", 15, "VioSetCurPos", 3));
        assert!(we_subsystem(VIOCALLS_BASE + 9).is_some_and(|c| c.2.name == "VioGetCurPos"));
        assert!(we_subsystem(229).is_none(), "DosSleep: not a subsystem's");
        let l = crate::loader::Loader::new_mock();
        let mut a = [0u32; MAX_ARGS];
        a[..3].copy_from_slice(&[0, 7, 5]); // hvio, usColumn, usRow
        assert_eq!(l.we_subsystem_call(0, "VIOCALLS", 15, a), NO_ERROR);
        a[..3].copy_from_slice(&[0, 0x9004, 0x9000]); // hvio, pusColumn, pusRow
        assert_eq!(l.we_subsystem_call(0, "VIOCALLS", 9, a), NO_ERROR);
        assert_eq!((l.guest_read::<u16>(0x9000), l.guest_read::<u16>(0x9004)), (Some(5), Some(7)));
    }

    /// Round nine W4: DrgDragFiles' three tables of names are converted, as
    /// many 8-byte entries as its count (argument 4), NULL entries kept; a
    /// pointer above 4 GB outside the window refuses the call.
    #[test]
    fn drg_drag_files_tables_are_narrowed_by_their_count() {
        let rows = struct_args("PMDRAG", "DrgDragFiles");
        assert_eq!(rows.iter().map(|s| (s.arg, s.count)).collect::<Vec<_>>(), [(1, Some(4)), (2, Some(4)), (3, Some(4))]);
        assert!(rows.iter().all(|s| std::ptr::eq(s.layout, &PSZ_LIST) && !s.back));
        let table: Vec<u8> = [0x2000u64, 0, 0x3000].iter().flat_map(|v| v.to_le_bytes()).collect();
        let read = |_: u32, len: usize| Some(table[..len].to_vec());
        let narrowed = narrow(&read, &low, &PSZ_LIST, 0, 3).expect("narrowed");
        assert_eq!(narrowed, [0x2000u32, 0, 0x3000].iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>());
        let bad: Vec<u8> = 0x7f00_0000_0000u64.to_le_bytes().to_vec();
        assert!(narrow(&|_, len| Some(bad[..len].to_vec()), &low, &PSZ_LIST, 0, 1).is_none(), "unreachable");
        for name in ["DrgFreeDragtransfer", "DrgPostTransferMsg"] {
            assert!(std::ptr::eq(struct_args("PMDRAG", name)[0].layout, &WIDE), "{name}: at the program's width");
        }
        assert!(std::ptr::eq(struct_args("PMWP", "WinEnumObjectClasses")[0].layout, &WIDE));
    }

    /// `QMSG` (ADR-0188 and its addendum 2): its 64-bit `MPARAM`s reach
    /// the handler as their low halves (whole through `qmsg_mparams`), one
    /// past 32 bits too, and come back zero-extended.
    #[test]
    fn a_qmsg_carries_its_mparams_low_halves_to_the_handler() {
        let mut wide = vec![0u8; 40];
        wide[..4].copy_from_slice(&0x8001u32.to_le_bytes());
        wide[4..8].copy_from_slice(&0x1001u32.to_le_bytes());
        wide[8..16].copy_from_slice(&0x1234u64.to_le_bytes());
        wide[16..24].copy_from_slice(&0xFFFF_FFFFu64.to_le_bytes());
        wide[24..28].copy_from_slice(&77u32.to_le_bytes());
        let read = |_: u32, len: usize| Some(wide[..len].to_vec());
        let narrow32 = narrow(&read, &low, &QMSG, 0, 1).expect("narrowed");
        assert_eq!(narrow32.len(), 32);
        assert_eq!((&narrow32[8..12], &narrow32[12..16], &narrow32[16..20]),
                   (&0x1234u32.to_le_bytes()[..], &0xFFFF_FFFFu32.to_le_bytes()[..], &77u32.to_le_bytes()[..]));
        let mut back = vec![0xAAu8; 40];
        widen_back(&QMSG, &mut back, &narrow32);
        assert_eq!(back, wide, "the whole QMSG back, the MPARAMs zero-extended");
        let mut too_wide = wide.clone();
        too_wide[8..16].copy_from_slice(&0x1_0000_0000u64.to_le_bytes());
        let read = |_: u32, len: usize| Some(too_wide[..len].to_vec());
        let low32 = narrow(&read, &low, &QMSG, 0, 1).expect("an MPARAM past 32 bits is not refused");
        assert_eq!(&low32[8..12], &[0; 4], "its low half");
        assert!(narrow_values_fit(4, 0b1100, [1, 2, 3, 1 << 32, 0, 0], |_| None).is_err());
        assert!(narrow_values_fit(4, 0b1100, [1, 2, 3, 4, 0, 0], |_| None).is_ok());
    }

    /// What a call only writes (`WinQueryClassInfo`'s `CLASSINFO`) is never
    /// read, nor is a `QMSG`'s `MPARAM` refused: whatever the program left
    /// there is not refused, and the call's values come back zero-extended.
    #[test]
    fn a_structure_a_call_only_fills_is_not_refused_for_its_garbage() {
        let garbage = [0xA5u8; 40];
        let read = |_: u32, len: usize| Some(garbage[..len].to_vec());
        assert!(narrow(&read, &low, &QMSG, 0, 1).is_some(), "garbage MPARAMs are not refused");
        let class = narrow(&read, &low, &CLASSINFO, 0, 1).expect("CLASSINFO");
        assert_eq!(class.len(), 12);
        let mut filled = vec![0u8; 12];
        filled[..4].copy_from_slice(&4u32.to_le_bytes());
        filled[4..8].copy_from_slice(&0x0001_2340u32.to_le_bytes());
        filled[8..].copy_from_slice(&8u32.to_le_bytes());
        let mut wide = vec![0xA5u8; 16];
        widen_back(&CLASSINFO, &mut wide, &filled);
        assert_eq!(&wide[..4], &4u32.to_le_bytes());
        assert_eq!(&wide[4..12], &0x0001_2340u64.to_le_bytes(), "the window procedure zero-extended");
        assert_eq!(&wide[12..16], &8u32.to_le_bytes());
        let pm = WE_CALLS.iter().find(|c| c.name == "WinQueryWindowPtr").expect("WinQueryWindowPtr");
        assert_eq!(pm.result, WeResult::Pointer, "a pointer WinSetWindowPtr kept, raised");
    }

    /// Whole message parameters (ADR-0188 addendum 2) reach the PM
    /// handlers only for the arguments the WE call passed them in, and
    /// only while their low halves are the ones the handler read.
    #[test]
    fn whole_mparams_reach_the_pm_handlers_of_the_call_that_passed_them() {
        assert_eq!(mparam(2, 5), 5, "none set: a 32-bit caller's");
        let mut w = WideMparams { set: 0b100, qmsg: Some([0x1_0000_0001, 2]), ..WideMparams::default() };
        w.args[2] = 0x1_0000_0005;
        WIDE_MPARAMS.with(|c| c.set(w));
        assert_eq!(mparam(2, 5), 0x1_0000_0005);
        assert_eq!(mparam(2, 6), 6, "another low half: not this argument");
        assert_eq!(mparam(3, 7), 7, "an argument not set");
        assert_eq!(qmsg_mparams([1, 2]), [0x1_0000_0001, 2]);
        assert_eq!(qmsg_mparams([9, 2]), [9, 2]);
        WIDE_MPARAMS.with(|c| c.set(WideMparams::default()));
        assert_eq!(qmsg_mparams([1, 2]), [1, 2]);
        assert!(is_wide(1 << 32) && !is_wide(u64::from(u32::MAX)));
    }

    /// somInitMIClass (ADR-0189): the parents' sequence comes by value on
    /// the stack, the integers after it in registers, then the stack; the
    /// registry's words have the sequence after className.
    #[test]
    fn som_init_mi_class_takes_its_sequence_from_the_stack() {
        let registers = [0x5000, 0, 0x6000, 4, 8, 0];
        let stack = |i: usize| [2u64, 2, 0x7000, 1, 5].get(i).copied();
        let a = som_special_args("WrpSOMClass_somInitMIClass", registers, stack, &|v| u32::try_from(v).ok()).unwrap();
        assert_eq!(a[..11], [0x5000, 0, 0x6000, 2, 2, 0x7000, 4, 8, 0, 1, 5]);
        assert_eq!(som_special_args("WrpSomMethodError", registers, stack, &|_| None), Some([0; MAX_ARGS]));
        assert!(som_special_args("WrpSOMClass_somInitMIClass", registers, |_| None, &|v| u32::try_from(v).ok()).is_none());
    }

    /// The high-memory window (ADR-0187): without a pool only addresses
    /// below 4 GB are reached; with it, the window's are the pool's, the
    /// pool's own addresses and anything past the window are refused, and
    /// a pool address is given back as the window's.
    #[test]
    fn in_out_places_are_all_checked_before_any_is_written() {
        // Code review 2026-12-12: a failing call left a pool address in a
        // place lowered before the one that failed.
        let l = crate::loader::Loader::new_mock();
        l.shared.we_program.store(true, Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let (first, second) = (0x9000u32, 0x9008u32);
        l.guest_write::<u64>(first, WE_HIGH_BASE + 0x10).unwrap();
        l.guest_write::<u64>(second, 1 << 40).unwrap();
        // The first a pointer place, the second a count that does not fit.
        assert_eq!(l.we_place_writes(&[first, second], 0b11, 0b01, 0), None);
        assert_eq!(l.guest_read::<u64>(first), Some(WE_HIGH_BASE + 0x10), "the first left as it was");
        assert_eq!(l.guest_read::<u64>(second), Some(1 << 40));
        // Both good: planned, the pointer lowered, nothing written yet.
        l.guest_write::<u64>(second, 7).unwrap();
        let writes = l.we_place_writes(&[first, second], 0b11, 0b01, 0).expect("both fit");
        assert_eq!(writes, vec![(first, u64::from(WE_POOL_BASE + 0x10)), (second, 7)]);
        assert_eq!(l.guest_read::<u64>(first), Some(WE_HIGH_BASE + 0x10), "planned, not written");
        // An output-only pointer place keeps its low half, its upper cleared.
        l.guest_write::<u64>(first, 0xDEAD_0000_1234).unwrap();
        assert_eq!(l.we_place_writes(&[first], 0, 0, 0b1), Some(vec![(first, 0x1234)]));
    }

    /// Code review 2026-12-12: `DosFindFirst`'s `GEA2LIST` from a WE program
    /// was refused in the high-memory window (narrowed, not lowered).
    #[test]
    fn a_find_ea_list_in_the_high_window_is_read() {
        use crate::loader::mutex_ext::MutexExt;
        use crate::loader::vfs::{DriveConfig, EaEntry};
        use crate::loader::vfs_hostdir::HostDirBackend;
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::write(tmp.path().join("a.txt"), b"").unwrap();
        let l = crate::loader::Loader::new_mock();
        l.shared.we_program.store(true, Ordering::Relaxed);
        assert!(l.enable_we_pool());
        {
            let mut dm = l.shared.drive_mgr.lock_or_recover();
            dm.set_drive_config(2, DriveConfig { host_path: tmp.path().to_path_buf(), label: "T".into(), read_only: false });
            dm.mount(2, Box::new(HostDirBackend::new(tmp.path().to_path_buf()).unwrap()));
            dm.backend(2).unwrap().set_ea("a.txt", &EaEntry { name: "WANT".into(), value: b"yes".to_vec(), flags: 0 }).unwrap();
        }
        // The GEA2LIST in the pool, named by its window address.
        l.guest_write::<u64>(0x9000, 0).unwrap();
        assert_eq!(l.dos_alloc_mem(0x9000, 0x1000, PAG_COMMIT | PAG_READ | PAG_WRITE | OBJ_ANY), NO_ERROR);
        let gea = l.guest_read::<u32>(0x9000).unwrap();
        assert!((WE_POOL_BASE..WE_POOL_ALLOC_END).contains(&gea));
        let mut g = vec![0u8; 4];
        g.push(4);
        g.extend_from_slice(b"WANT\0");
        g.resize(g.len().next_multiple_of(4), 0);
        let mut gl = ((g.len() + 4) as u32).to_le_bytes().to_vec();
        gl.extend(g);
        l.guest_write_bytes(gea, &gl).unwrap();
        let (pdir, pcount, buf, spec) = (0x0030_0400u32, 0x0030_0404u32, 0x0032_0000u32, 0x0030_0410u32);
        l.guest_write_bytes(spec, b"C:\\*.TXT\0").unwrap();
        // A WE program's EAOP2: two 8-byte list pointers and oError.
        l.guest_write::<u64>(buf, WE_HIGH_BASE + u64::from(gea - WE_POOL_BASE)).unwrap();
        l.guest_write::<u64>(buf + 8, 0).unwrap();
        l.guest_write::<u32>(buf + 16, 0xFFFF).unwrap();
        l.guest_write::<u32>(pdir, 0xFFFF_FFFF).unwrap();
        l.guest_write::<u32>(pcount, 10).unwrap();
        assert_eq!(l.dos_find_first(spec, pdir, 0, buf, 0x400, pcount, FIL_QUERYEASFROMLIST), NO_ERROR);
        assert_eq!(l.guest_read::<u32>(pcount), Some(1), "found, with its list");
        // A pointer past the window is refused.
        l.guest_write::<u64>(buf, 0x8000_0000_0000).unwrap();
        l.guest_write::<u32>(pdir, 0xFFFF_FFFF).unwrap();
        assert_eq!(l.dos_find_first(spec, pdir, 0, buf, 0x400, pcount, FIL_QUERYEASFROMLIST), ERROR_INVALID_PARAMETER);
    }

    /// The native calls (ADR-0213) are registry calls and rows of the
    /// table whose arguments the native path may pass whole: no place
    /// written back (`pointer_outs`, `INOUT_PLACES`), no structure
    /// converted, no table of strings, no MPARAM, and the row's argument
    /// count within the handler's.
    #[test]
    fn native_calls_are_ones_their_path_can_make() {
        for n in super::super::we_native::WE_NATIVE {
            let entry = api_registry::find_by_module_and_name(n.module, n.name).and_then(api_registry::find).unwrap_or_else(|| panic!("{} is a registry call", n.name));
            let call = WE_CALLS.iter().find(|c| c.module == n.module && c.name == n.name).unwrap_or_else(|| panic!("{} is a WE call", n.name));
            assert_eq!(call.pointer_outs | call.mparams, 0, "{}", n.name);
            assert!(INOUT_PLACES.iter().all(|p| p.0 != n.name), "{}", n.name);
            assert!(struct_args(n.module, n.name).is_empty(), "{}: no structure converted", n.name);
            assert!(usize::from(call.args) <= super::super::we_native::NATIVE_ARGS && call.args == entry.argc, "{}", n.name);
            assert!(!LOWERED_MPARAM_CALLS.contains(&(n.module, n.name)), "{}", n.name);
            assert!(TABLE_CALLS.iter().all(|t| t.name != n.name), "{}: no table of strings", n.name);
        }
    }

    /// Round fourteen W1: an array past 4 GB is copied below it whole, its
    /// length told by a count behind a pointer, a count argument, a single
    /// record or a length in bytes, each copy marked written as the row
    /// says; a length past the bound refuses the argument.
    #[test]
    fn arrays_past_4_gb_are_copied_by_their_lengths() {
        let l = crate::loader::Loader::new_mock();
        l.shared.we_program.store(true, Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let mut va = 0u64;
        assert_eq!(l.ext_alloc_mem(0x2000, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { va = v; true }), NO_ERROR);
        let call = |name: &str| WE_CALLS.iter().find(|c| c.name == name).unwrap_or_else(|| panic!("{name}"));
        let records: Vec<u8> = (0u8..24).collect();
        l.we_write_bytes(va, &3u32.to_le_bytes()).unwrap();
        l.we_write_bytes(va + 0x100, &records).unwrap();
        let copy_of = |b: &Bounced<'_>, at: u64| b.copies.iter().find(|c| c.0 == at).map(|c| (c.2, c.3, l.guest_read_bytes(c.1, c.2 as usize).unwrap()));
        // DosQueryMuxWaitSem(hmux, pcSemRec, pSemRec, pflAttr): three
        // records, the count read through its pointer.
        let regs = [7, va, va + 0x100, va + 0x200, 0, 0];
        let b = l.we_bounce_in(call("DosQueryMuxWaitSem"), 4, regs, &|_| None, 0, true).unwrap();
        assert_eq!(copy_of(&b, va + 0x100), Some((24, true, records.clone())));
        assert_eq!(copy_of(&b, va).map(|c| c.0), Some(4), "the count itself, a fixed ULONG");
        drop(b);
        // DosCreateMuxWaitSem(pszName, phmux, cSemRec, pSemRec, flAttr):
        // two records, only read.
        let regs = [0, 0x9000, 2, va + 0x100, 0, 0];
        let b = l.we_bounce_in(call("DosCreateMuxWaitSem"), 5, regs, &|_| None, 0, true).unwrap();
        assert_eq!(copy_of(&b, va + 0x100), Some((16, false, records[..16].to_vec())));
        drop(b);
        // DosSetFileLocks(hFile, pflUnlock, pflLock, timeout, flags): one
        // FILELOCK each; DosQueryCp(cb, arCP, pcCP): cb bytes.
        let regs = [1, 0, va + 0x100, 0, 0, 0];
        let b = l.we_bounce_in(call("DosSetFileLocks"), 5, regs, &|_| None, 0, true).unwrap();
        assert_eq!(copy_of(&b, va + 0x100), Some((8, false, records[..8].to_vec())));
        drop(b);
        let regs = [12, va + 0x100, 0x9000, 0, 0, 0];
        let b = l.we_bounce_in(call("DosQueryCp"), 3, regs, &|_| None, 0, true).unwrap();
        assert_eq!(copy_of(&b, va + 0x100), Some((12, true, records[..12].to_vec())));
        drop(b);
        // A count whose records pass the bound: refused. A count's register
        // with bits above 32: its low half, as the handler sees it.
        l.we_write_bytes(va, &(BOUNCE_BUFFER_MAX / 8 + 1).to_le_bytes()).unwrap();
        let regs = [7, va, va + 0x100, va + 0x200, 0, 0];
        assert!(matches!(l.we_bounce_in(call("DosQueryMuxWaitSem"), 4, regs, &|_| None, 0, true), Err(ArgError::PointerAbove4Gb(2))));
        let regs = [0, 0x9000, (1 << 32) | 2, va + 0x100, 0, 0];
        let b = l.we_bounce_in(call("DosCreateMuxWaitSem"), 5, regs, &|_| None, 0, true).unwrap();
        assert_eq!(copy_of(&b, va + 0x100).map(|c| c.0), Some(16));
        drop(b);
        // The count read from below 4 GB, and zero records.
        l.guest_write::<u32>(0x9100, 2).unwrap();
        let regs = [7, 0x9100, va + 0x100, 0x9104, 0, 0];
        let b = l.we_bounce_in(call("DosQueryMuxWaitSem"), 4, regs, &|_| None, 0, true).unwrap();
        assert_eq!(copy_of(&b, va + 0x100).map(|c| c.0), Some(16));
        drop(b);
        let regs = [0, 0x9000, 0, va + 0x100, 0, 0];
        let b = l.we_bounce_in(call("DosCreateMuxWaitSem"), 5, regs, &|_| None, 0, true).unwrap();
        assert_eq!(copy_of(&b, va + 0x100).map(|c| c.0), Some(0));
        drop(b);
        // One address as the count and the records: the count's 4-byte
        // copy would be too short for them, so the call is refused.
        l.we_write_bytes(va, &2u32.to_le_bytes()).unwrap();
        let regs = [7, va, va, 0x9104, 0, 0];
        assert!(matches!(l.we_bounce_in(call("DosQueryMuxWaitSem"), 4, regs, &|_| None, 0, true), Err(ArgError::PointerAbove4Gb(2))));
        // DosQueryNPipeSemState(hsem, pnpss, cbBuf): cbBuf bytes, written.
        let regs = [3, va + 0x100, 18, 0, 0, 0];
        let b = l.we_bounce_in(call("DosQueryNPipeSemState"), 3, regs, &|_| None, 0, true).unwrap();
        assert_eq!(copy_of(&b, va + 0x100), Some((18, true, records[..18].to_vec())));
        drop(b);
        // DosExecPgm's argument block (two strings) and environment
        // (strings up to an empty one), whole past their first NUL.
        l.we_write_bytes(va + 0x400, b"prog\0-x foo\0\0junk").unwrap();
        l.we_write_bytes(va + 0x500, b"A=1\0B=2\0\0junk").unwrap();
        l.we_write_bytes(va + 0x600, b"\0junk").unwrap();
        let regs = [0x9000, 0, 0, va + 0x400, va + 0x500, 0x9200];
        let b = l.we_bounce_in(call("DosExecPgm"), 7, regs, &|_| Some(0x9300), 0, true).unwrap();
        assert_eq!(copy_of(&b, va + 0x400), Some((12, false, b"prog\0-x foo\0".to_vec())));
        assert_eq!(copy_of(&b, va + 0x500), Some((9, false, b"A=1\0B=2\0\0".to_vec())));
        drop(b);
        let regs = [0x9000, 0, 0, 0x9400, va + 0x600, 0x9200];
        let b = l.we_bounce_in(call("DosExecPgm"), 7, regs, &|_| Some(0x9300), 0, true).unwrap();
        assert_eq!(copy_of(&b, va + 0x600), Some((1, false, b"\0".to_vec())), "no environment strings");
        // Records below 4 GB are no copies.
        let regs = [0, 0x9000, 2, 0xA000, 0, 0];
        assert!(l.we_bounce_in(call("DosCreateMuxWaitSem"), 5, regs, &|_| None, 0, true).unwrap().copies.is_empty());
    }

    /// DosQuerySysInfo writes a WE program's buffer past 4 GB (ADR-0203
    /// stage 3's first registry call), and a 32-bit address as before.
    #[test]
    fn dos_query_sys_info_writes_past_4_gb() {
        let l = crate::loader::Loader::new_mock();
        l.shared.we_program.store(true, Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let mut va = 0u64;
        assert_eq!(l.ext_alloc_mem(0x1000, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { va = v; true }), NO_ERROR);
        let wide = crate::loader::guest_ptr::GuestPtr::wide(va);
        assert_eq!(l.dos_query_sys_info(QSV_MAX_PATH_LENGTH, QSV_PAGE_SIZE, wide, 4 * (QSV_PAGE_SIZE - QSV_MAX_PATH_LENGTH + 1)), NO_ERROR);
        assert_eq!(l.we_read_u32(va), Some(260), "QSV_MAX_PATH_LENGTH");
        assert_eq!(l.we_read_u32(va + 4 * u64::from(QSV_PAGE_SIZE - QSV_MAX_PATH_LENGTH)), Some(4096), "QSV_PAGE_SIZE");
        l.guest_write::<u32>(0x9000, 0).unwrap();
        assert_eq!(l.dos_query_sys_info(QSV_MAX_PATH_LENGTH, QSV_MAX_PATH_LENGTH, crate::loader::guest_ptr::GuestPtr::narrow(0x9000), 4), NO_ERROR);
        assert_eq!(l.guest_read::<u32>(0x9000), Some(260), "below 4 GB as before");
    }

    #[test]
    fn the_window_lowers_and_raises_pool_addresses() {
        let l = crate::loader::Loader::new_mock();
        l.shared.we_program.store(true, Ordering::Relaxed);
        assert_eq!(l.we_lower(0x1_0000_1000), None, "no pool yet");
        assert_eq!(l.we_lower(0x4000_0000), Some(0x4000_0000));
        assert!(l.enable_we_pool());
        assert_eq!(l.we_lower(WE_HIGH_BASE), Some(WE_POOL_BASE));
        assert_eq!(l.we_lower(WE_HIGH_BASE + 0x1234), Some(WE_POOL_BASE + 0x1234));
        assert_eq!(l.we_lower(WE_HIGH_BASE + u64::from(WE_POOL_ALLOC_END - WE_POOL_BASE)), None, "the pool's tables");
        // The larger pool (ADR-0203 addendum): 2.5 GB into the window, past
        // the 2 GB ADR-0187 gave, and the pool's last allocatable page.
        assert_eq!(l.we_lower(WE_HIGH_BASE + 0xA000_0000), Some(WE_POOL_BASE + 0xA000_0000));
        let last = WE_POOL_ALLOC_END - 0x1000;
        assert_eq!(l.we_lower(WE_HIGH_BASE + u64::from(last - WE_POOL_BASE)), Some(last));
        assert!(l.guest_write::<u32>(last + 0xFFC, 0x5A5A).is_some(), "its last page is memory");
        assert_eq!(l.we_lower(0x4000_0000), None, "the pool's own address");
        assert_eq!(l.we_lower(0x10_0000), Some(0x10_0000), "low memory as it is");
        assert_eq!(l.we_lower(0x8000_0000_0000), None);
        // ADR-0203 stage 3: the same addresses at 64 bits.
        assert_eq!(l.we_lower_phys(WE_HIGH_BASE + 0x1234), Some(u64::from(WE_POOL_BASE + 0x1234)));
        assert_eq!(l.we_lower_phys(0x8000_0000_0000), None);
        // Stack arguments past the return address, read through the window.
        let rsp = WE_HIGH_BASE + 0x2000;
        assert!(l.guest_write_phys::<u64>(u64::from(WE_POOL_BASE + 0x2010), 0xAABB_CCDD_EEFF_0011).is_some());
        assert_eq!(l.we_stack_arg(rsp, 1), Some(0xAABB_CCDD_EEFF_0011), "the second, at rsp + 16");
        assert_eq!(l.we_stack_arg(u64::MAX - 4, 0), None, "no wrap");
        assert_eq!(l.we_raise(WE_POOL_BASE + 0x1234), WE_HIGH_BASE + 0x1234);
        assert_eq!(l.we_raise(0x10_0000), 0x10_0000);
        // DosAllocMem(OBJ_ANY) allocates in the pool, DosFreeMem frees it.
        l.guest_write::<u64>(0x9000, 0).unwrap();
        assert_eq!(l.dos_alloc_mem(0x9000, 0x2000, PAG_COMMIT | PAG_READ | PAG_WRITE | OBJ_ANY), NO_ERROR);
        let gpa = l.guest_read::<u32>(0x9000).unwrap();
        assert!((WE_POOL_BASE..WE_POOL_ALLOC_END).contains(&gpa), "{gpa:#x}");
        assert!(l.guest_write::<u32>(gpa + 0x1FFC, 0xABCD).is_some());
        assert_eq!(l.dos_free_mem(gpa), NO_ERROR);
        assert_eq!(l.dos_free_mem(gpa), ERROR_INVALID_ADDRESS, "freed once");
        assert_eq!(l.dos_alloc_mem(0x9000, 0x2000, PAG_COMMIT | PAG_READ | PAG_WRITE), NO_ERROR);
        assert!(l.guest_read::<u32>(0x9000).unwrap() < WE_POOL_BASE, "without OBJ_ANY below");
    }

    /// A long-mode gate: the handler's offset split around the selector and
    /// type, its upper half in the second word (Intel SDM Vol. 3A, 6.14.1).
    #[test]
    fn long_mode_gates_hold_the_whole_offset() {
        let [low, high] = long_mode_gate(0x0001_2345_6789_ABCD, 0x1030);
        assert_eq!(low & 0xFFFF, 0xABCD);
        assert_eq!((low >> 16) & 0xFFFF, 0x1030, "the selector");
        assert_eq!((low >> 32) & 0x7, 0, "IST 0");
        assert_eq!((low >> 40) & 0xFF, 0x8E, "a present 64-bit interrupt gate at DPL 0");
        assert_eq!(low >> 48, 0x6789);
        assert_eq!(high, 0x0001_2345);
    }

    /// A WE thread's block: its TSS holds an 8-byte RSP0 (the 32-bit
    /// ESP0 and SS0 replaced), and its CR3 page is a PML4 leading to its
    /// PDPT; the process's code descriptors are 64-bit and its IDT 16-byte
    /// gates to the stubs.
    #[test]
    fn a_we_thread_gets_long_mode_tables_and_a_64_bit_tss() {
        let l = crate::loader::Loader::new_mock();
        let cr3 = l.alloc_paging_block_we(TIB_BASE).expect("a block");
        let base = crate::loader::paging::block_of_cr3(u64::from(cr3)).expect("its block");
        const RING0_PAGE: u32 = 3 * PAGE_SIZE;
        assert_eq!(l.system_read::<u64>(base + RING0_PAGE + TSS_ESP0_OFFSET), Some(u64::from(RING0_STACK_TOP)));
        let pml4 = l.system_read::<u64>(cr3).expect("the PML4");
        assert_eq!(pml4 & 0x7, 0x7, "present, writable, user");
        l.setup_we_descriptors();
        let code = l.system_read::<u64>(GDT_BASE + 0x08).expect("the user code descriptor");
        assert_eq!((code >> 53) & 1, 1, "L: 64-bit code");
        assert_eq!((code >> 54) & 1, 0, "D clear, as long mode wants");
        let gate = [l.system_read::<u64>(IDT_BASE + 14 * GATE_BYTES).unwrap(), l.system_read::<u64>(IDT_BASE + 14 * GATE_BYTES + 8).unwrap()];
        assert_eq!(gate, long_mode_gate(u64::from(IDT_HANDLER_BASE + 14 * STUB_BYTES), KERNEL_CODE_SEL), "#PF's gate");
    }

    /// The 64-bit TIB and PIB carry the 32-bit ones' values at ADR-0180's
    /// offsets; DosGetInfoBlocks puts their addresses in 8-byte places.
    #[test]
    fn we_info_blocks_are_widened_from_the_32_bit_ones() {
        let l = crate::loader::Loader::new_mock();
        l.guest_write::<u32>(TIB_BASE + TIB32_PSTACK, 0x0003_0000).unwrap();
        l.guest_write::<u32>(TIB_BASE + TIB32_PSTACKLIMIT, 0x0004_0000).unwrap();
        l.guest_write::<u32>(TIB_BASE + TIB_PTIB2_OFFSET, TIB_BASE + 0x40).unwrap();
        l.guest_write::<u32>(PIB_BASE + PIB_PID_OFFSET, 42).unwrap();
        l.guest_write::<u32>(PIB_BASE + PIB_PCHCMD_OFFSET, 0x0005_0000).unwrap();
        let (tib, pib) = l.write_we_info_blocks(TIB_BASE).expect("written");
        assert_eq!((tib, pib), (TIB_BASE + WE_TIB_OFFSET, PIB_BASE + WE_PIB_OFFSET));
        assert_eq!(l.guest_read::<u64>(tib + we_tib::PSTACK), Some(0x0003_0000));
        assert_eq!(l.guest_read::<u64>(tib + we_tib::PSTACKLIMIT), Some(0x0004_0000));
        assert_eq!(l.guest_read::<u64>(tib + we_tib::PTIB2), Some(u64::from(TIB_BASE + 0x40)));
        assert_eq!(l.guest_read::<u32>(pib + we_pib::PID), Some(42));
        assert_eq!(l.guest_read::<u64>(pib + we_pib::PCHCMD), Some(0x0005_0000));
        // The places a WE program passes are 8 bytes; NULL is skipped, a
        // place above 4 GB refused.
        let places = 0x0006_0000u32;
        l.guest_write::<u64>(places, u64::MAX).unwrap();
        assert_eq!(l.we_get_info_blocks(u64::from(places), 0), NO_ERROR);
        assert_eq!(l.guest_read::<u64>(places), Some(u64::from(tib)), "the upper half cleared");
        assert_eq!(l.we_get_info_blocks(1 << 32, 0), ERROR_INVALID_PARAMETER);
        // The 64-bit blocks fit before what follows the 32-bit ones.
        const { assert!(WE_TIB_OFFSET + we_tib::ORDINAL + 4 <= 0x100 && WE_PIB_OFFSET >= 0x1C) };
    }

    /// Resuming after a settled fault: RIP, RSP and RFLAGS from the frame
    /// (RFLAGS limited to what a program may set), the ring-3 64-bit code
    /// and stack segments back.
    #[test]
    fn a_settled_fault_resumes_where_it_happened() {
        use crate::loader::vm_backend::mock::MockVcpu;
        let l = crate::loader::Loader::new_mock();
        let mut vcpu = MockVcpu::new();
        assert!(l.we_resume(&mut vcpu, [14, 6, 0x0001_1CCD, 0x0B, 0x0001_0246, 0x0003_EFF8, 0x13]));
        let regs = vcpu.get_regs().unwrap();
        assert_eq!((regs.rip, regs.rsp), (0x0001_1CCD, 0x0003_EFF8));
        assert_eq!(regs.rflags, crate::loader::ring::guest_eflags(0x0001_0246));
        let sregs = vcpu.get_sregs().unwrap();
        assert_eq!((sregs.cs.l, sregs.cs.db, sregs.cs.dpl), (1, 0, crate::loader::ring::USER_RING));
        assert_eq!(sregs.ss.selector & 3, 3, "the ring-3 stack");
    }

    /// The frame's words become the report's vector, error code and RIP.
    #[test]
    fn an_exception_frame_is_read_as_the_cpu_pushed_it() {
        let ctx = exception_context([14, 6, 0x0001_0040, 0x0B, 0x246, 0x0003_FF00, 0x13]);
        assert!(matches!(ctx, crate::loader::crash_dump::CrashContext::GuestException {
            vector: 14, error_code: 6, fault_eip: 0x0001_0040, fault_cs: 0x0B, fault_eflags: 0x246 }));
    }

    /// WE's calls are the registry's, by name; others are not available.
    #[test]
    fn we_calls_are_found_through_the_registry() {
        let write = api_registry::find_by_module_and_name("DOSCALLS", "DosWrite").expect("DosWrite");
        let (entry, call) = we_call(write).expect("a WE call");
        assert_eq!((entry.name, call.args, call.pointers, call.null_only), ("DosWrite", 4, 0b1010, 0));
        let thread = api_registry::find_by_module_and_name("DOSCALLS", "DosCreateThread").expect("DosCreateThread");
        assert!(we_call(thread).is_none(), "a function pointer: no callbacks into WE code yet");
    }

    /// The registry's argument counts (what the trace prints) agree with
    /// the headers' prototypes for every call WE programs may make (three
    /// did not: DosSetFileMode, DosOpen, DosAllocMem).
    #[test]
    fn registry_argument_counts_match_the_prototypes() {
        // The subsystems' and PM's calls are sub-dispatched, not the registry's.
        for c in WE_CALLS.iter().filter(|c| !matches!(c.module, "VIOCALLS" | "KBDCALLS" | "MOUCALLS" | "PMWIN" | "PMGPI")) {
            let ordinal = api_registry::find_by_module_and_name(c.module, c.name).expect("in the registry")
                + crate::loader::constants::module_base(c.module).expect("a module");
            let entry = api_registry::find(ordinal).expect("its entry");
            assert_eq!(entry.argc, c.args, "{}'s argc", c.name);
        }
    }

    /// The message calls with string tables are the registry's, with the
    /// argument counts the handlers take, their tables and counts inside.
    #[test]
    fn table_calls_match_the_registry() {
        for t in TABLE_CALLS {
            let ordinal = api_registry::find_by_module_and_name(t.module, t.name).expect("in the registry")
                + crate::loader::constants::module_base(t.module).expect("a module");
            assert_eq!(api_registry::find(ordinal).expect("its entry").argc, t.args, "{}", t.name);
            assert!(t.table < usize::from(t.args) && t.count < usize::from(t.args));
            assert!(t.pointers & (1 << t.table) != 0, "{}'s table is checked below 4 GB", t.name);
        }
    }

    /// No registry handler that reads the caller's registers or stack
    /// itself (`|l,v,…|`) serves WE programs: `gen_api`'s `VCPU_HANDLERS`
    /// leaves each out of the generated table.
    /// Every row's arguments fit the array the handlers' slots read
    /// (found writing samples/rust_pm_controls, 2026-12-11: at 12,
    /// `WinCreateWindow`'s 13 kept it out of the table, and a WE program's
    /// child windows were never made).
    #[test]
    fn every_we_call_s_arguments_fit_and_win_create_window_is_one() {
        assert!(WE_CALLS.iter().all(|c| usize::from(c.args) <= MAX_ARGS && MAX_ARGS <= u16::BITS as usize));
        let c = WE_CALLS.iter().find(|c| c.name == "WinCreateWindow").expect("WinCreateWindow");
        assert_eq!(c.args, 13);
        // Its class and text names, and its control data and presentation
        // parameters, are pointers.
        assert_eq!(c.pointers, 0b1_1000_0000_0110);
    }

    #[test]
    fn handlers_reading_the_vcpu_are_not_we_calls() {
        let source = include_str!("api_registry.rs");
        let mut found = 0;
        for (i, _) in source.match_indices("handler: |l,v,") {
            let before = &source[..i];
            let name = before.rsplit_once("name: \"").and_then(|(_, n)| n.split_once('"')).map(|(n, _)| n).expect("its name");
            assert!(!WE_CALLS.iter().any(|c| c.name == name), "{name} reads the vCPU");
            found += 1;
        }
        assert!(found >= 7, "the handlers that read the vCPU are found ({found})");
    }

    /// Each converted structure's 32-bit layout is covered exactly once,
    /// its 64-bit members inside it; every structure argument is one the
    /// generated table allows only NULL (else the entry is stale).
    #[test]
    fn struct_layouts_cover_their_bytes() {
        for (name, l) in LAYOUTS {
            let mut covered = vec![false; l.size32 as usize];
            for m in l.members {
                let (at64, at32, len64, len32) = m.extent();
                assert!(at64 + len64 <= l.size64, "{name}: a member past its 64-bit size");
                for b in at32..at32 + len32 {
                    assert!(!covered[b as usize], "{name}: byte {b} twice");
                    covered[b as usize] = true;
                }
            }
            assert!(covered.iter().all(|&c| c), "{name}: a byte not covered");
        }
        for (module, name, structs) in STRUCT_CALLS {
            let call = WE_CALLS.iter().find(|c| c.module == *module && c.name == *name).unwrap_or_else(|| panic!("{name}"));
            for s in structs.iter() {
                // A buffer of data at other levels is a pointer; any other
                // structure argument is one the generated table allows
                // only NULL.
                let bits = if s.levels.is_some() { call.pointers } else { call.null_only };
                assert!(bits & (1 << s.arg) != 0, "{name}: argument {} is not as the table says", s.arg);
                assert!(s.count.is_none_or(|c| c < usize::from(call.args)), "{name}");
            }
        }
    }

    /// A structure converts to its 32-bit layout and back (its members but
    /// the pointers); a pointer above 4 GB is refused.
    #[test]
    fn structures_narrow_and_widen() {
        let mut wide = vec![0u8; 2 * LISTIO.size64 as usize];
        for (i, e) in wide.chunks_exact_mut(LISTIO.size64 as usize).enumerate() {
            e[0..4].copy_from_slice(&(7 + i as u32).to_le_bytes()); // hFile
            e[12..20].copy_from_slice(&(0x2_0000u64 + i as u64).to_le_bytes()); // pBuffer
            e[20..24].copy_from_slice(&64u32.to_le_bytes()); // NumBytes
        }
        let read = |_: u32, len: usize| Some(wide[..len].to_vec());
        let narrow32 = narrow(&read, &low, &LISTIO, 0, 2).expect("narrowed");
        assert_eq!(narrow32.len(), 2 * 52);
        assert_eq!(&narrow32[52..56], &8u32.to_le_bytes());
        assert_eq!(&narrow32[52 + 12..52 + 16], &0x2_0001u32.to_le_bytes());
        assert_eq!(&narrow32[52 + 16..52 + 20], &64u32.to_le_bytes());
        // The call writes Actual and RetCode; they come back, the pointer stays.
        let mut written = narrow32.clone();
        written[52 + 20..52 + 24].copy_from_slice(&64u32.to_le_bytes());
        written[52 + 24..52 + 28].copy_from_slice(&5u32.to_le_bytes());
        let mut back = wide.clone();
        widen_back(&LISTIO, &mut back, &written);
        assert_eq!(&back[56 + 24..56 + 28], &64u32.to_le_bytes());
        assert_eq!(&back[56 + 28..56 + 32], &5u32.to_le_bytes());
        assert_eq!(&back[56 + 12..56 + 20], &0x2_0001u64.to_le_bytes());
        let mut high = wide.clone();
        high[12..20].copy_from_slice(&0x1_0000_0000u64.to_le_bytes());
        let read = |_: u32, len: usize| Some(high[..len].to_vec());
        assert!(narrow(&read, &low, &LISTIO, 0, 1).is_none(), "a pointer above 4 GB");
    }

    /// Round six W2: FILEDLG, FONTDLG and HELPINIT narrow to their 32-bit
    /// layouts (pointers lowered, the rest moved) and back (the pointers
    /// left as the program had them); HELPINIT's length narrowed to 44.
    #[test]
    fn the_dialog_and_help_structures_narrow_and_widen() {
        let mut fd = vec![0u8; 360];
        fd[0..4].copy_from_slice(&328u32.to_le_bytes());
        fd[20..28].copy_from_slice(&0x0003_0000u64.to_le_bytes()); // pszTitle
        fd[68..76].copy_from_slice(&0x0003_0100u64.to_le_bytes()); // papszIDriveList
        fd[80..83].copy_from_slice(b"C:\\");
        fd[352..354].copy_from_slice(&7u16.to_le_bytes()); // usDlgId
        let read = |_: u32, len: usize| Some(fd[..len].to_vec());
        let n = narrow(&read, &low, &FILEDLG, 0, 1).expect("narrowed");
        assert_eq!(n.len(), 328);
        assert_eq!(&n[20..24], &0x0003_0000u32.to_le_bytes());
        assert_eq!(&n[44..48], &0x0003_0100u32.to_le_bytes());
        assert_eq!(&n[52..55], b"C:\\");
        assert_eq!(&n[320..322], &7u16.to_le_bytes());
        let mut written = n.clone();
        written[12..16].copy_from_slice(&1u32.to_le_bytes()); // lReturn
        written[316..320].copy_from_slice(&2u32.to_le_bytes()); // ulFQFCount
        let mut back = fd.clone();
        widen_back(&FILEDLG, &mut back, &written);
        assert_eq!(&back[12..16], &1u32.to_le_bytes());
        assert_eq!(&back[348..352], &2u32.to_le_bytes());
        assert_eq!(&back[20..28], &0x0003_0000u64.to_le_bytes(), "pointers left");
        let mut font = [0u8; 188];
        font[44..52].copy_from_slice(&0x0004_0000u64.to_le_bytes()); // pszFamilyname
        font[52..56].copy_from_slice(&(12u32 << 16).to_le_bytes()); // fxPointSize
        let read = |_: u32, len: usize| Some(font[..len].to_vec());
        let n = narrow(&read, &low, &FONTDLG, 0, 1).expect("narrowed");
        assert_eq!((&n[28..32], &n[32..36]), (&0x0004_0000u32.to_le_bytes()[..], &(12u32 << 16).to_le_bytes()[..]));
        let mut hi = [0u8; 60];
        hi[0..4].copy_from_slice(&60u32.to_le_bytes());
        hi[16..24].copy_from_slice(&0xFFFF_0005u64.to_le_bytes()); // a help-table resource
        hi[52..60].copy_from_slice(&0x0005_0000u64.to_le_bytes()); // pszHelpLibraryName
        let read = |_: u32, len: usize| Some(hi[..len].to_vec());
        let n = narrow(&read, &low, &HELPINIT, 0, 1).expect("narrowed");
        assert_eq!(&n[0..4], &44u32.to_le_bytes(), "the length narrowed");
        assert_eq!(&n[12..16], &0xFFFF_0005u32.to_le_bytes(), "a resource mark as it is");
        // `(PHELPTABLE)MAKELONG(id, 0xFFFF)` in 64-bit code: a signed LONG,
        // sign-extended; the same mark. Any other such value is refused.
        hi[16..24].copy_from_slice(&0xFFFF_FFFF_FFFF_0005u64.to_le_bytes());
        let read = |_: u32, len: usize| Some(hi[..len].to_vec());
        let n = narrow(&read, &low, &HELPINIT, 0, 1).expect("narrowed");
        assert_eq!(&n[12..16], &0xFFFF_0005u32.to_le_bytes(), "a sign-extended resource mark");
        hi[16..24].copy_from_slice(&0xFFFF_FFFF_8000_0005u64.to_le_bytes());
        let read = |_: u32, len: usize| Some(hi[..len].to_vec());
        assert!(narrow(&read, &low, &HELPINIT, 0, 1).is_none(), "no mark, no address");
        assert_eq!(&n[40..44], &0x0005_0000u32.to_le_bytes());
    }

    /// `PROGDETAILS`: its length narrowed to the 32-bit end of what the
    /// 64-bit length covers (the whole 96 bytes: 72, so `WinStartApp`
    /// reads `swpInitial`; up to `pszEnvironment`: 36), its pointers
    /// narrowed, the length never written back.
    #[test]
    fn a_structure_length_is_narrowed_with_it() {
        assert_eq!(narrow_length(&PROGDETAILS, 96), 72);
        assert_eq!(narrow_length(&PROGDETAILS, 60), 36);
        assert_eq!(narrow_length(&PROGDETAILS, 0), 0);
        let mut wide = vec![0u8; 96];
        wide[..4].copy_from_slice(&96u32.to_le_bytes());
        wide[20..28].copy_from_slice(&0x0002_0000u64.to_le_bytes()); // pszExecutable
        wide[60..64].copy_from_slice(&7u32.to_le_bytes()); // swpInitial.fl
        let read = |_: u32, len: usize| Some(wide[..len].to_vec());
        let narrow32 = narrow(&read, &low, &PROGDETAILS, 0, 1).expect("narrowed");
        assert_eq!(&narrow32[..4], &72u32.to_le_bytes());
        assert_eq!(&narrow32[16..20], &0x0002_0000u32.to_le_bytes());
        assert_eq!(&narrow32[36..40], &7u32.to_le_bytes());
        let mut back = wide.clone();
        widen_back(&PROGDETAILS, &mut back, &narrow32);
        assert_eq!(&back[..4], &96u32.to_le_bytes(), "the program's length stays");
    }

    /// Round nine follow-ups: the program list's queries write their
    /// structures at these sizes and their pointers from offset 12, 8 bytes
    /// each.
    #[test]
    fn the_program_lists_sizes_are_the_layouts() {
        use crate::loader::pmshapi::{PROGDETAILS_SIZE_WE, PROGTITLE_SIZE_WE};
        assert_eq!((PROGDETAILS.size64, PROGTITLE.size64), (PROGDETAILS_SIZE_WE, PROGTITLE_SIZE_WE));
        assert!(matches!(PROGTITLE.members[1], Member::Pointer { at64: 12, .. }));
        assert!(matches!(PROGDETAILS.members[2], Member::Pointer { at64: 12, .. }));
        assert!(matches!(PROGDETAILS.members[5], Member::Pointer { at64: 36, at32: 24 }), "the start-up directory: 12 + (24 - 12) * 2");
    }

    /// The 64-bit layouts are the SDK headers' as GCC lays them out for
    /// x86-64 (skipped without GCC).
    #[test]
    fn we_layouts_match_the_sdk_headers() {
        let has_gcc = std::process::Command::new("gcc").arg("--version").output().is_ok_and(|o| o.status.success());
        if !has_gcc { return; }
        let members: &[(&str, &[&str])] = &[
            ("EAOP2", &["fpGEA2List", "fpFEA2List", "oError"]),
            ("FILELOCKL", &["lOffset", "lRange"]),
            ("PRFPROFILE", &["cchUserName", "pszUserName", "cchSysName", "pszSysName"]),
            ("LISTIO", &["hFile", "CmdFlag", "Offset", "pBuffer", "NumBytes", "Actual", "RetCode", "Reserved", "Reserved2", "Reserved3"]),
            ("LISTIOL", &["hFile", "CmdFlag", "Offset", "pBuffer", "NumBytes", "Actual", "RetCode", "Reserved", "Reserved2", "Reserved3"]),
            ("PROGDETAILS", &["Length", "progt", "pszTitle", "pszExecutable", "pszParameters", "pszStartupDir", "pszIcon",
                              "pszEnvironment", "swpInitial"]),
            ("PROGTITLE", &["hprog", "progt", "pszTitle"]),
            ("VIOMODEINFO", &["cb", "fbType", "color", "col", "row", "hres", "vres", "fmt_ID", "attrib", "buf_addr", "buf_length",
                              "full_length", "partial_length", "ext_data_addr"]),
            ("VIOPHYSBUF", &["pBuf", "cb", "asel"]),
            ("QMSG", &["hwnd", "msg", "mp1", "mp2", "time", "ptl", "reserved"]),
            ("CLASSINFO", &["flClassStyle", "pfnWindowProc", "cbWindowData"]),
            ("FILEDLG", &["cbSize", "fl", "ulUser", "lReturn", "lSRC", "pszTitle", "pszOKButton", "pfnDlgProc", "pszIType",
                          "papszITypeList", "pszIDrive", "papszIDriveList", "hMod", "szFullFile", "papszFQFilename",
                          "ulFQFCount", "usDlgId", "x", "y", "sEAType"]),
            ("FONTDLG", &["cbSize", "hpsScreen", "hpsPrinter", "pszTitle", "pszPreview", "pszPtSizeList", "pfnDlgProc",
                          "pszFamilyname", "fxPointSize", "fl", "flFlags", "flType", "flTypeMask", "flStyle", "flStyleMask",
                          "clrFore", "clrBack", "ulUser", "lReturn", "lSRC", "lEmHeight", "lXHeight", "lExternalLeading",
                          "hMod", "fAttrs", "sNominalPointSize", "usWeight", "usWidth", "x", "y", "usDlgId", "usFamilyBufLen",
                          "usReserved"]),
            ("HELPINIT", &["cb", "ulReturnCode", "pszTutorialName", "phtHelpTable", "hmodHelpTableModule",
                           "hmodAccelActionBarModule", "idAccelTable", "idActionBar", "pszHelpWindowTitle", "fShowPanelId",
                           "pszHelpLibraryName"]),
            ("POLYGON", &["ulPoints", "aPointl"]),
        ];
        let mut c = String::from("#include <os2.h>\n#include <stddef.h>\n#include <stdio.h>\nint main(void) {\n");
        for (s, fields) in members {
            c += &format!("printf(\"{s} %zu\\n\", sizeof({s}));\n");
            for f in *fields {
                c += &format!("printf(\"{s}.{f} %zu %zu\\n\", offsetof({s}, {f}), sizeof((({s} *)0)->{f}));\n");
            }
        }
        c += "return 0; }\n";
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("l.c"), c).unwrap();
        let sdk = concat!(env!("CARGO_MANIFEST_DIR"), "/sdk/include");
        let out = std::process::Command::new("gcc").args(["-m64", "-I", sdk, "-o"]).arg(dir.path().join("l"))
            .arg(dir.path().join("l.c")).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let text = String::from_utf8(std::process::Command::new(dir.path().join("l")).output().unwrap().stdout).unwrap();
        let get = |key: &str| -> Vec<u32> {
            text.lines().find_map(|l| l.strip_prefix(key).and_then(|r| r.strip_prefix(' ')))
                .unwrap_or_else(|| panic!("{key}")).split(' ').map(|v| v.parse().unwrap()).collect()
        };
        for (name, l) in LAYOUTS {
            assert_eq!(get(name), [l.size64], "{name}'s size");
            // Every member's 64-bit extent falls inside one of the table's,
            // and a pointer member is the table's pointer there.
            let fields = members.iter().find(|(n, _)| n == name).unwrap().1;
            for f in fields {
                let v = get(&format!("{name}.{f}"));
                let (at, len) = (v[0], v[1]);
                // The headers' pointers must be the table's pointers.
                let pointer = matches!(*f, "fpGEA2List" | "fpFEA2List" | "pszUserName" | "pszSysName" | "pBuffer")
                    || f.starts_with("psz") || matches!(*f, "ext_data_addr" | "pBuf");
                let inside = l.members.iter().any(|m| match *m {
                    Member::Pointer { at64, .. } | Member::PointerOrResource { at64, .. } => at == at64 && len == 8,
                    Member::Bytes { at64, len: n, .. } => !pointer && at >= at64 && at + len <= at64 + n,
                    Member::Length { at64, .. } => !pointer && at == at64 && len == 4,
                    Member::Length16 { at64, .. } => !pointer && at == at64 && len == 2,
                    Member::Mparam { at64, .. } | Member::Out64 { at64, .. } => !pointer && at == at64 && len == 8,
                });
                assert!(inside, "{name}.{f} at {at}, {len} bytes, is not in the table");
            }
        }
    }

    /// Round nine follow-ups: the C++ unwinder's calls go on to the vCPU
    /// loop, which answers them from the thread's calls into the program
    /// (code review 2026-12-17: they once took the 32-bit return).
    #[test]
    fn the_unwinders_calls_are_answered_with_the_threads_calls() {
        use crate::loader::callback_leave::CallbackQuery;
        use crate::loader::vm_backend::mock::MockVcpu;
        let l = crate::loader::Loader::new_mock();
        let mut vcpu = MockVcpu::new();
        let end = l.we_return(&mut vcpu, 0, 20523, ApiResult::CallbackFrames(CallbackQuery::Leave { cfa: 0x9000 }));
        assert!(matches!(end, WeCallEnd::Result(ApiResult::CallbackFrames(CallbackQuery::Leave { cfa: 0x9000 }))));
    }
}
