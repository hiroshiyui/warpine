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
// VIO window of its own (`DosRead` / `DosWrite`, the VIO, KBD and MOU
// calls). Not yet (`doc/TODOs.md`, "WE"): callbacks other than window
// procedures and hooks.

use super::guest_ptr::{GuestPtr, Span};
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
pub(crate) use super::we_structs::{Layout, WideStruct};
use super::we_structs::{narrow, widen_back, Member, CLASSINFO, FILEDLG_FQ_FILENAME_64, HELPINIT, POLYGON, PRFPROFILE,
                        PROGDETAILS, PSZ_ITEM, PSZ_LIST, QMSG, QMSG_MP1_64, VIOMODEINFO, VIOPHYSBUF, WIDE};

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

/// A 32-bit copy of a WE call's structure (`we_struct_call`), kept with
/// the call's chain while the program's code it calls runs (round nine
/// W3), released by [`super::Loader::we_release_kept`].
#[derive(Debug, Clone)]
pub(crate) struct WeKept {
    layout: &'static Layout,
    /// The program's structure, where it has it, and the copy.
    at: GuestPtr,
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
    /// The copy of what a structure's pointer names past 4 GB
    /// (`POINTEES`), no structure's: where the program has it and how
    /// many bytes go back there, for memory the call writes.
    pointee: Option<(u64, u32)>,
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
        std::ptr::eq(self.layout, o.layout) && (self.at, self.copy, self.n, self.back, self.whole, self.whole_msg, self.pointee) == (o.at, o.copy, o.n, o.back, o.whole, o.whole_msg, o.pointee)
    }
}

/// A call's registers with its converted structures in the reservation
/// area replaced, and those arguments with their addresses there
/// (`we_struct_places`).
type StructPlaces = ([u64; REGISTER_ARGS], Vec<(usize, u64)>);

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
/// in a Warpine allocation for the handler, where the generated table allowed them only NULL.
static STRUCT_CALLS: &[(&str, &str, &[StructArg])] = &[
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
    ("PMDRAG", "DrgDragFiles", &[StructArg { arg: 1, layout: &PSZ_LIST, count: Some(4), back: false, levels: None },
                                 StructArg { arg: 2, layout: &PSZ_LIST, count: Some(4), back: false, levels: None },
                                 StructArg { arg: 3, layout: &PSZ_LIST, count: Some(4), back: false, levels: None }]),
    ("PMCTLS", "WinFreeFileDlgList", &[StructArg { arg: 0, layout: &WIDE, count: None, back: false, levels: None }]),
    ("PMCTLS", "WinFontDlg", &[StructArg { arg: 2, layout: &WIDE, count: None, back: false, levels: None }]),
    // The information calls whose buffer is an EAOP2 at one level (else
    // data laid out alike): FIL_QUERYEASFROMLIST to query, FIL_QUERYEASIZE
    // (level 2) to set.
];

/// What a converted structure's pointer names, for one in the reservation
/// area: its handler reads a 32-bit copy of the structure, so the memory
/// goes to it as a copy below 4 GB as long as this says (ADR-0213 stage
/// 6), as a call's own pointers do (`we_sized.rs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pointee {
    /// A string the call reads, to its NUL.
    Text,
    /// Strings one after another to an empty one (an environment).
    TextList,
    /// As many bytes as the structure's `ULONG` at `count_at64`, for a
    /// call that fills the structure (`back`); a string for one that
    /// only reads it (`PRFPROFILE`'s names).
    Buffer { count_at64: u32 },
    /// `unit` bytes for each of the structure's `ULONG` at `count_at64`,
    /// read (`POLYGON`'s points).
    Counted { count_at64: u32, unit: u32 },
    /// A `DEVOPENSTRUC`'s field: a string, but the third, the driver's
    /// data, as long as its own first `LONG` says.
    OpenData,
    /// Memory the handler keeps by its address and reads later (a help
    /// table): a stand-in (`we_alias.rs`), which the handler follows.
    Kept,
}

/// The index of `pdriv` among a `DEVOPENSTRUC`'s fields.
const DEVOPENSTRUC_PDRIV: u32 = 2;
/// The longest driver data taken from the reservation area.
const DRIVDATA_MAX: u32 = 0x1_0000;
/// A `POINTL`.
const POINTL_BYTES: u32 = 8;

/// Each converted structure's pointers (`Member::Pointer`, by `at64`)
/// with what they name. One not here is taken below 4 GB or in the
/// window only (`reach` counts its call so).
static POINTEES: &[(&Layout, u32, Pointee)] = &[
    (&PROGDETAILS, 12, Pointee::Text), (&PROGDETAILS, 20, Pointee::Text), (&PROGDETAILS, 28, Pointee::Text),
    (&PROGDETAILS, 36, Pointee::Text), (&PROGDETAILS, 44, Pointee::Text), (&PROGDETAILS, 52, Pointee::TextList),
    (&PRFPROFILE, 4, Pointee::Buffer { count_at64: 0 }), (&PRFPROFILE, 16, Pointee::Buffer { count_at64: 12 }),
    (&PSZ_LIST, 0, Pointee::Text),
    (&PSZ_ITEM, 0, Pointee::OpenData),
    (&POLYGON, 4, Pointee::Counted { count_at64: 0, unit: POINTL_BYTES }),
    // The tutorial's name, the help table (`helpmgr.rs` reads it when
    // help is asked for, at the program's width), the window's title
    // and the libraries.
    (&HELPINIT, 8, Pointee::Text), (&HELPINIT, 16, Pointee::Kept), (&HELPINIT, 40, Pointee::Text), (&HELPINIT, 52, Pointee::Text),
];

/// Whether every pointer a structure of `layout` holds may name memory
/// anywhere.
fn pointees_whole(layout: &Layout) -> bool {
    layout.members.iter().all(|m| match *m {
        Member::Pointer { at64, .. } | Member::PointerOrResource { at64, .. } => POINTEES.iter().any(|p| std::ptr::eq(p.0, layout) && p.1 == at64),
        _ => true,
    })
}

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
    /// The arguments of `args` that are pointers a converted handler
    /// takes whole ([`pointer`], `we_pm.rs`): ones that are not memory
    /// below 4 GB or in the pool's window, their slots
    /// [`NO_MEMORY`](super::guest_ptr::NO_MEMORY).
    ptrs: u16,
    /// A pointer result whole, for a call that returns one into its
    /// argument ([`note_pointer_result`]).
    result: Option<u64>,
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

/// Argument `k` of the PM call being made, a pointer whose slot reads
/// `low`, at the program's width (ADR-0213 stage 5): a 32-bit program's,
/// or a WE program's below 4 GB or lowered from the pool's window,
/// narrow; any other of a WE program's whole, to be reached where it is
/// (the reservation area) or to fail as no memory.
pub(crate) fn pointer(k: usize, low: u32) -> GuestPtr {
    let w = WIDE_MPARAMS.with(|c| c.get());
    if k < MAX_ARGS && w.ptrs & (1 << k) != 0 && low == super::guest_ptr::NO_MEMORY { GuestPtr::wide(w.args[k]) } else { GuestPtr::narrow(low) }
}

thread_local! {
    /// The message parameters, whole, of the message Warpine's own
    /// handling is processing on this thread, for the ones that are
    /// pointers into the reservation area (0: none): their 32-bit values
    /// read [`NO_MEMORY`](super::guest_ptr::NO_MEMORY), and
    /// [`message_pointer`] gives them back (ADR-0213 stage 5b).
    static WIDE_MESSAGE: std::cell::Cell<[u64; 2]> = const { std::cell::Cell::new([0; 2]) };
}

/// Message parameter `k` (1 or 2) of the message a built-in handler is
/// processing, a pointer whose 32-bit value reads `low`, at the program's
/// width: narrow for a 32-bit program's, or a WE program's below 4 GB or
/// lowered from the pool's window; a WE program's pointer into the
/// reservation area whole, to be reached where it is.
pub(crate) fn message_pointer(k: usize, low: u32) -> GuestPtr {
    let wide = WIDE_MESSAGE.with(|c| c.get());
    match k.checked_sub(1).and_then(|i| wide.get(i)) {
        Some(&va) if va != 0 && low == super::guest_ptr::NO_MEMORY => GuestPtr::wide(va),
        _ => GuestPtr::narrow(low),
    }
}

/// The PM call being made returns the pointer `p`, one into an argument
/// it took whole: the call boundary gives a WE program all of it, a
/// 32-bit program the value returned beside it.
pub(crate) fn note_pointer_result(p: GuestPtr) {
    if let GuestPtr::Wide(va) = p { WIDE_MPARAMS.with(|c| c.set(WideMparams { result: Some(va), ..c.get() })); }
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

/// The longest string past 4 GB a call takes (with its NUL): a path or a
/// name, well inside it.
const BOUNCE_STRING_MAX: usize = 0x1_0000;
/// The largest buffer past 4 GB a call takes through a copy; a larger one
/// is refused as before (`DosRead` / `DosWrite`, native calls, move theirs
/// in chunks).
const BOUNCE_BUFFER_MAX: u32 = 0x10_0000;

/// A PMGPI call's strings past 4 GB, copied into blocks of Warpine's
/// below it for its handler (ADR-0210 stage 6; PMWIN's calls take theirs
/// where they are, `we_pm.rs`): each one's address in the program, its
/// copy's and its length. The copies are freed when this goes.
pub(crate) struct Bounced<'a> {
    loader: &'a super::Loader,
    copies: Vec<Copied>,
}

/// One copy below 4 GB: the program's address, the copy's, its length and
/// whether the call may write it.
type Copied = (u64, u32, u32, bool);

impl Bounced<'_> {
    /// The copy of the program's address `va`, if it has one.
    #[cfg(test)]
    fn lower(&self, va: u64) -> Option<u32> {
        self.copies.iter().find(|c| c.0 == va).map(|c| c.1)
    }

    /// Each address in the program with its copy's and the bytes there.
    fn places(&self) -> Vec<(u64, u32, u32)> {
        self.copies.iter().map(|c| (c.0, c.1, c.2)).collect()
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
    /// (No call copies by them since round twenty-three; the three-place
    /// test sizes its data by them. They go with the other marks, ADR-0213
    /// stage 6.)
    #[cfg_attr(not(test), allow(dead_code))]
    pub buffers: &'static [(u8, u8, bool)],
    /// Pointers to data of a size the type gives (`PULONG`, a plain
    /// structure): the argument, the size, whether the call may write it.
    pub fixed: &'static [(u8, u32, bool)],
    /// How the call's result reaches the program in RAX.
    pub result: WeResult,
    /// What the call answers when its arguments are refused.
    pub refused: WeRefused,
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

/// A message call that is no row of the generated table: `DosGetMessage`
/// as its import takes it (MSG.6, the SDK's msgstub.c: the bound message
/// segment first, then PCHAR *pTable, ULONG cTable, PCHAR pBuf, ULONG
/// cbBuf, ULONG msgnumber, PCSZ pszFile, PULONG pcbMsg). Its pointers go
/// whole to `we_native::get_message`, which reads the table's 8-byte
/// entries where the program has them (ADR-0213 stage 3b).
struct TableCall {
    module: &'static str,
    name: &'static str,
    args: u8,
}

static TABLE_CALLS: &[TableCall] = &[TableCall { module: "MSG", name: "DosGetMessage", args: 8 }];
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

/// Whether `module`'s call `name` has a handler that follows a stand-in
/// (`we_alias.rs`) for a pointer into the reservation area: the boundary
/// lowers such a pointer to one, and every access of the handler to
/// memory a program may have named resolves it (SOM's `som_at`, the bus
/// calls' `bus_at`, whose `any` values point on into the program's
/// memory; ADR-0213 stage 5d).
pub(crate) fn aliased(module: &str, name: &str) -> bool {
    module == "SOM" || (module == "WARPINE" && name.starts_with("WrpBus"))
}

/// Calls whose result is an integer by its type and a pointer by its
/// use: raised as a pointer's is. `somvalistGetTarget` gives a va_list's
/// first argument, the object of a method call, as an `unsigned long`.
const RAISED_RESULTS: &[(&str, &str)] = &[("SOM", "somvalistGetTarget")];

/// Calls with an argument that is an integer by its type and a pointer
/// by its use (the call, the argument): lowered as a SOM word is
/// (`som_lower`), not cut to its low half. `somvalistSetTarget`'s value.
const LOWERED_VALUES: &[(&str, &str, usize)] = &[("SOM", "somvalistSetTarget", 1)];

/// The pointer arguments of `module`'s call `name`, as a call step's
/// mask of arguments to raise (its first eight).
pub(crate) fn pointer_mask(module: &str, name: &str) -> u8 {
    WE_CALLS.iter().find(|c| c.module == module && c.name == name).map_or(0, |c| (c.pointers & 0xFF) as u8)
}

/// Registry calls whose MPARAMs are lowered as a built-in window's
/// handling lowers them (`Loader::builtin_mparam`), not refused past 32
/// bits: the built-in classes' window procedure, which a WE subclass
/// passes its messages on to (round thirteen's review).
const LOWERED_MPARAM_CALLS: &[(&str, &str)] = &[("WARPINE", "WrpBuiltinWindowProc"),
                                                 ("PMCTLS", "WinDefFileDlgProc"), ("PMCTLS", "WinDefFontDlgProc")];

/// The calls whose handler follows a structure it reads at the program's
/// width (`WIDE`) through its stand-in, or whose structure is memory
/// Warpine gave the program, never in the reservation area: taken
/// wherever it is. The standard dialogs follow theirs too, but not the
/// strings it names.
const WIDE_ANYWHERE: &[(&str, &str)] = &[("HELPMGR", "WinCreateHelpTable"), ("PMDRAG", "DrgFreeDragtransfer"),
                                         ("PMDRAG", "DrgPostTransferMsg"), ("PMCTLS", "WinFreeFileDlgList")];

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
    /// [`TABLE_CALLS`]: a message call outside the rows, its pointers whole.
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
    /// address in the area is taken whole, as is the place `DosAllocMem`
    /// writes its block's address to, whatever its flags). For PMWIN's
    /// calls carrying message parameters (`we_pm::WHOLE_MPARAMS`) it says
    /// the call passes them on whole: what Warpine's own handling of a
    /// message does with a pointer is the message's handler's.
    Whole,
    /// Some of its pointers only, each row named with its reason in
    /// `PARTLY`: the others are taken below 4 GB or in the window.
    Partly,
}

/// The calls that do not take every pointer wherever it is, with what is
/// left of each (ADR-0213 stage 6): a row that joins them lost memory it
/// took, or is a new call to convert.
#[cfg(test)]
const PARTLY: &[(&str, &str, &str)] = &[
    ("PMWIN", "WinCreateWindow", "pCtlData and pPresParams: as long as the window's class says"),
    ("PMCTLS", "WinFileDlg", "the strings its FILEDLG names, kept while the dialog runs"),
    ("PMCTLS", "WinFontDlg", "the strings its FONTDLG names, kept while the dialog runs"),
    ("PMDRAG", "DrgSendTransferMsg", "its message parameters are values of 32 bits: a DRAGTRANSFER is Warpine's memory"),
];

/// How many of `WE_CALLS`' rows reach how far (a test holds the rows to
/// it): the measure ADR-0213's stages brought down.
#[cfg(test)]
const REACH_COUNTS: &[(Reach, usize)] = &[(Reach::Values, 327), (Reach::Whole, 667), (Reach::Partly, 4)];

/// How far `row`'s call reaches ([`Reach`]), from its [`route`] and the
/// tables that say which of its pointers are taken where they are.
pub(crate) fn reach(row: &WeCall) -> Reach {
    let route = route(row.ordinal);
    // A PMWIN call's pointers its handler takes whole (`we_pm.rs`).
    // A PM call's pointers copied by their lengths or taken whole
    // (`we_sized.rs`).
    // A SOM or bus call's, as stand-ins its handler follows (`aliased`).
    let aliased = if route == Route::Registry && aliased(row.module, row.name) { row.pointers } else { 0 };
    let whole = if route == Route::Pm { super::we_pm::whole(row.module, row.name) } else { 0 } | super::we_sized::covered(row) | aliased;
    // A converted structure (`STRUCT_CALLS`) is read and written back
    // where it is (`we_struct_places`); so is what its pointers name
    // where `POINTEES` says how long it is. One its handler reads at the
    // program's width (`WIDE`) is taken where `WIDE_ANYWHERE` or
    // `we_sized::REGISTRY_WHOLE` says so.
    let anywhere = |s: &&StructArg| if std::ptr::eq(s.layout, &WIDE) {
        WIDE_ANYWHERE.contains(&(row.module, row.name)) || whole & (1 << s.arg) != 0
    } else {
        pointees_whole(s.layout)
    };
    let all = struct_args(row.module, row.name);
    let structs = all.iter().fold(0u16, |m, s| m | (1 << s.arg));
    let struct_whole = all.iter().filter(anywhere).fold(0u16, |m, s| m | (1 << s.arg));
    // PMWIN's message parameters go whole wherever they point (`we_pm.rs`).
    // So does the built-in classes' procedure (`LOWERED_MPARAM_CALLS`).
    let mparams = if (row.module == "PMWIN" && super::we_pm::WHOLE_MPARAMS.contains(&row.name))
        || LOWERED_MPARAM_CALLS.contains(&(row.module, row.name)) { 0 } else { row.mparams };
    // A pointer that passes only as NULL (a structure laid out otherwise
    // that no table converts) is refused wherever it points.
    let needed = row.pointers | (row.null_only & structs);
    if row.pointers | row.null_only | row.mparams == 0 { Reach::Values }
    // The exception calls' registration records are on the thread's
    // stack, by the API's rule and below 4 GB; a report is read where the
    // program has it (`we_xcpt.rs`).
    // The subsystem calls' pointers are copied by `we_sub.rs`'s lengths.
    else if matches!(route, Route::Native | Route::Memory | Route::Exception | Route::Subsystem)
        || (needed & !(whole | struct_whole) == 0 && mparams == 0) { Reach::Whole }
    else { Reach::Partly }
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

}

/// A WE call's arguments past the registers, by index.
type StackArgs<'a> = &'a dyn Fn(usize) -> Option<u64>;
/// A WE call made with these registers and stack arguments.
type MadeWith<'a, T> = &'a mut dyn FnMut([u64; REGISTER_ARGS], StackArgs) -> T;
/// A call's pointers into the reservation area: the argument, and how
/// far the call reaches there (`None`: no memory for the handler).
type AreaSpans = Vec<(usize, Option<Span>)>;

impl super::Loader {
    /// A call some of whose pointers lie in the reservation area, made
    /// through copies below 4 GB as long as `spans` says (argument, the
    /// pointer, how far the call reaches there; `None`: no memory for the
    /// handler), written back after it (ADR-0213 addendum 2026-12-20):
    /// `run` gets the arguments with the copies' addresses. `Err` with
    /// `through_low_all`'s code when the copying itself was refused and
    /// `run` did not run.
    fn we_through_copies<T>(&self, raw: &[u64], spans: &[(usize, Option<Span>)], registers: [u64; REGISTER_ARGS],
                            stack: StackArgs, run: MadeWith<T>) -> Result<T, u32> {
        let copied: Vec<(GuestPtr, Span)> = spans.iter().filter_map(|&(arg, span)| Some((GuestPtr::wide(raw[arg]), span?))).collect();
        let mut made = None;
        let rc = self.through_low_all(&copied, |lows| {
            let mut given = raw.to_vec();
            let mut lows = lows.iter();
            for &(arg, span) in spans {
                given[arg] = u64::from(match span { Some(_) => *lows.next().expect("a copy for each span"), None => super::guest_ptr::NO_MEMORY });
            }
            let mut low_registers = registers;
            for (r, &v) in low_registers.iter_mut().zip(&given) { *r = v; }
            made = Some(run(low_registers, &|i| given.get(i + REGISTER_ARGS).copied().or_else(|| stack(i))));
            NO_ERROR
        });
        // A copy that could not go back (its page freed meanwhile) fails
        // the call, as the subsystem calls' does.
        match made {
            Some(made) if rc == NO_ERROR => Ok(made),
            _ => Err(rc),
        }
    }

    /// A PM call's pointers into the reservation area with the lengths
    /// `we_sized.rs` gives them; empty when none lies there (or an
    /// argument cannot be read: the call is refused as before).
    fn we_sized_spans(&self, call: &WeCall, registers: [u64; REGISTER_ARGS], stack: &dyn Fn(usize) -> Option<u64>)
        -> Option<(Vec<u64>, AreaSpans)> {
        let sized = super::we_sized::sized(call.module, call.name);
        if sized.is_empty() { return None; }
        let raw = (0..usize::from(call.args))
            .map(|k| registers.get(k).copied().or_else(|| stack(k - REGISTER_ARGS)))
            .collect::<Option<Vec<u64>>>()?;
        let spans: Vec<(usize, Option<Span>)> = sized.iter()
            .filter(|s| self.ext_offset(raw[s.arg]).is_some())
            .map(|s| (s.arg, self.we_sized_span(s, &raw)))
            .collect();
        if spans.is_empty() { None } else { Some((raw, spans)) }
    }

    /// A subsystem call (`module`'s ordinal `relative`, row `call`) with a
    /// WE program's arguments: the six `registers`, then `stack`'s words.
    fn we_subsystem_from(&self, vcpu_id: u32, module: &'static str, relative: u32, call: &'static WeCall,
                         registers: [u64; REGISTER_ARGS], stack: &dyn Fn(usize) -> Option<u64>) -> ApiResult {
        let structs = struct_args(module, call.name);
        let struct_mask = structs.iter().fold(0u16, |m, s| m | (1 << s.arg));
        // The call with these arguments, its pointers below 4 GB
        // or in the window.
        let run = |registers: [u64; REGISTER_ARGS], stack: &dyn Fn(usize) -> Option<u64>| {
            match we_args(usize::from(call.args), call.pointers | struct_mask, call.null_only & !struct_mask, registers, stack,
                          &|v| self.we_lower(v)) {
                Ok(args) => {
                    debug!("[VCPU {vcpu_id}] WE {}({:?})", call.name, &args[..usize::from(call.args).min(MAX_ARGS)]);
                    let mut dispatch = |a: [u32; MAX_ARGS]| ApiResult::Normal(self.we_subsystem_call(vcpu_id, module, relative, a));
                    if structs.is_empty() { dispatch(args) } else {
                        self.we_struct_call(&mut dispatch, structs, args, &[]).unwrap_or_else(|why| self.we_refused(vcpu_id, call.refused, call.result, why))
                    }
                }
                Err(e) => {
                    warn!("[VCPU {vcpu_id}] WE {}: {e:?}", call.name);
                    self.we_refused(vcpu_id, call.refused, call.result, Refusal::Arguments)
                }
            }
        };
        // The pointers into the reservation area, each as long as
        // its call reads or writes there (`we_sub.rs`): copies
        // below 4 GB for the sub-dispatcher, written back after it
        // (ADR-0213 addendum 2026-12-20). A converted structure is
        // copied at its 64-bit layout and narrowed from the copy.
        // (An argument that cannot be read: the call is refused as before.)
        let Some(raw) = (0..usize::from(call.args))
            .map(|k| registers.get(k).copied().or_else(|| stack(k - REGISTER_ARGS)))
            .collect::<Option<Vec<u64>>>() else { return run(registers, stack) };
        let converted: Vec<(usize, u32, bool)> = structs.iter().map(|s| (s.arg, s.layout.size64, s.back)).collect();
        let area: Vec<(usize, GuestPtr, Span)> = super::we_sub::sized(call, &converted).iter()
            .filter(|s| self.ext_offset(raw[s.arg]).is_some())
            .map(|s| (s.arg, GuestPtr::wide(raw[s.arg]), self.we_sub_span(s, &raw)))
            .collect();
        if area.is_empty() { run(registers, stack) } else {
            let spans: Vec<(GuestPtr, Span)> = area.iter().map(|&(_, p, span)| (p, span)).collect();
            let other = std::cell::RefCell::new(None);
            let rc = self.through_low_all(&spans, |lows| {
                let mut given = raw.clone();
                for (&(arg, _, _), &low) in area.iter().zip(lows) { given[arg] = u64::from(low); }
                let mut low_registers = registers;
                for (r, &v) in low_registers.iter_mut().zip(&given) { *r = v; }
                match run(low_registers, &|i| given.get(i + REGISTER_ARGS).copied().or_else(|| stack(i))) {
                    ApiResult::Normal(v) => v,
                    end => { *other.borrow_mut() = Some(end); NO_ERROR }
                }
            });
            other.into_inner().unwrap_or(ApiResult::Normal(rc))
        }
    }

    /// A WE program's address as the guest address Warpine reaches it at
    /// (ADR-0187): one below 4 GB as it is, but not the pool's own
    /// addresses, which the program has no mapping of; one in the
    /// high-memory window (`WE_HIGH_BASE` and up, the pool's allocatable
    /// part) the pool's; None for any other.
    /// What a registry call's 8-byte pointer places (`pointer_outs`) hold
    /// for the handler, planned before any is written (code review
    /// 2026-12-12): each its upper half cleared with the low half kept;
    /// `None`, nothing written, when a place is not writable.
    fn we_place_writes(&self, args: &[u32], pointer_outs: u16) -> Option<Vec<(u32, u64)>> {
        let mut writes = Vec::new();
        for (i, &place) in args.iter().enumerate() {
            if place == 0 || pointer_outs & (1u16 << i) == 0 { continue; }
            // A pointer's place is 8 bytes: its upper half cleared, the
            // handler writes the low one.
            let low = self.guest_read::<u32>(place)?;
            if !self.guest_output_ok(place, 8) { return None; }
            writes.push((place, u64::from(low)));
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
    /// Copy a call's strings that lie past 4 GB (`call`'s marks; arguments
    /// of `skip` left alone, taken whole) into blocks of Warpine's below
    /// it (ADR-0210 stage 6). A string longer than [`BOUNCE_STRING_MAX`],
    /// or one whose pages cannot be read, refuses the argument, as a
    /// pointer past 4 GB was refused before.
    fn we_bounce_in(&self, call: &WeCall, argc: usize, registers: [u64; REGISTER_ARGS], stack: &impl Fn(usize) -> Option<u64>, skip: u16)
                    -> Result<Bounced<'_>, ArgError> {
        let mut out = Bounced { loader: self, copies: Vec::new() };
        let arg = |k: usize| if k < REGISTER_ARGS { Some(registers[k]) } else { stack(k - REGISTER_ARGS) };
        let past = |k: usize| arg(k).filter(|&v| skip & (1 << k) == 0 && self.ext_offset(v).is_some());
        for k in (0..argc.min(MAX_ARGS)).filter(|k| call.strings & (1 << k) != 0) {
            let Some(va) = past(k) else { continue };
            // One address given twice: its copy serves both.
            if out.copies.iter().any(|c| c.0 == va) { continue; }
            let text = self.we_read_string(va, BOUNCE_STRING_MAX).ok_or(ArgError::PointerAbove4Gb(k))?;
            let len = u32::try_from(text.len()).map_err(|_| ArgError::PointerAbove4Gb(k))?;
            let copy = self.alloc_for_warpine(len.max(1)).ok_or(ArgError::PointerAbove4Gb(k))?;
            out.copies.push((va, copy, len, false));
            self.guest_write_bytes(copy, &text).ok_or(ArgError::PointerAbove4Gb(k))?;
        }
        Ok(out)
    }

    /// A PMWIN or PMGPI call from a WE program's arguments (`stack`: its
    /// stack arguments past the registers', `rsp` its stack pointer, by
    /// which kept copies are settled): the call's result, and a pointer
    /// result into an argument taken whole, all of it
    /// ([`note_pointer_result`]).
    pub(crate) fn we_pm_from(&self, vcpu_id: u32, relative: u32, call: &'static WeCall, registers: [u64; REGISTER_ARGS],
                             stack: &dyn Fn(usize) -> Option<u64>, rsp: u64) -> (ApiResult, Option<u64>) {
        let module = call.module;
        // PMGPI's pointers into the reservation area: copies below 4 GB
        // as long as `we_sized.rs` says, for the call made again with
        // them (ADR-0213 stage 5c). No PMGPI call runs the program.
        if let Some((raw, spans)) = self.we_sized_spans(call, registers, stack) {
            return self.we_through_copies(&raw, &spans, registers, stack, &mut |r, s| self.we_pm_from(vcpu_id, relative, call, r, s, rsp))
                .unwrap_or_else(|rc| {
                    warn!("[VCPU {vcpu_id}] WE {}: its memory past 4 GB cannot be copied ({rc})", call.name);
                    (self.we_refused(vcpu_id, call.refused, call.result, Refusal::Arguments), None)
                });
        }
        let structs = struct_args(module, call.name);
        let struct_mask = structs.iter().fold(0u16, |m, s| m | (1 << s.arg));
        // A QMSG given to WinDispatchMsg or WinCallMsgFilter, where the
        // program has it.
        let given = |k: usize| if k < REGISTER_ARGS { Some(registers[k]) } else { stack(k - REGISTER_ARGS) };
        let qmsg_at = structs.iter().find(|s| std::ptr::eq(s.layout, &QMSG)).and_then(|s| given(s.arg)).filter(|&p| p != 0)
            .and_then(|p| if self.ext_offset(p).is_some() { Some(GuestPtr::wide(p)) } else { self.we_lower(p).map(GuestPtr::narrow) });
        let (registers, far) = self.we_struct_places(structs, registers, stack);
        let below = stack;
        let no_memory = u64::from(super::guest_ptr::NO_MEMORY);
        let stack: StackArgs = &|i| if far.iter().any(|f| f.0 == i + REGISTER_ARGS) { Some(no_memory) } else { below(i) };
        // PMWIN's pointers its handlers take whole (`we_pm.rs`, ADR-0213
        // stage 5a): no copy, no lowering here, no refusal; so a
        // bitmap's bits (`we_sized::WHOLE`). The kept copies (ADR-0210
        // stage 6) find no string to take since stage 5c.
        let native = super::we_pm::whole(module, call.name) & !struct_mask;
        let kept = self.we_keep_copies(call, registers, &stack, call.mparams | struct_mask | native, rsp);
        let lower = |v: u64| kept.as_ref().ok().and_then(|c| c.iter().find(|c| c.0 == v).map(|c| c.1)).or_else(|| self.we_lower(v));
        let whole = |k: usize| if k < REGISTER_ARGS { Some(registers[k]) } else { stack(k - REGISTER_ARGS) };
        let mut wide = WideMparams::default();
        let args = kept.as_ref().map(|_| ()).map_err(|&e| e)
            .and_then(|()| narrow_values_fit(usize::from(call.args), call.narrow_values, registers, stack))
            .and_then(|()| we_args(usize::from(call.args), (call.pointers | struct_mask) & !native, call.null_only & !struct_mask,
                                   registers, stack, &lower))
            .and_then(|mut args| {
                for k in (0..usize::from(call.args).min(MAX_ARGS)).filter(|k| native & (1 << k) != 0) {
                    let v = whole(k).ok_or(ArgError::StackUnreadable(k))?;
                    match self.we_lower(v) {
                        Some(low) => args[k] = low,
                        None => {
                            args[k] = super::guest_ptr::NO_MEMORY;
                            wide.args[k] = v;
                            wide.ptrs |= 1 << k;
                        }
                    }
                }
                Ok(args)
            });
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
                for k in 0..usize::from(call.args).min(MAX_ARGS) {
                    if call.mparams & (1 << k) != 0 && let Some(v) = whole(k) {
                        wide.args[k] = v;
                        wide.set |= 1 << k;
                    }
                }
                // WinCallMsgFilter's too, which its filters get
                // whole (round nine W3).
                if matches!(call.name, "WinDispatchMsg" | "WinCallMsgFilter") && let Some(at) = qmsg_at {
                    let mp = |off: u32| at.checked_add(u64::from(QMSG_MP1_64 + off)).and_then(|p| self.read_at::<u64>(p)).unwrap_or(0);
                    wide.qmsg = Some([mp(0), mp(8)]);
                }
                WIDE_MPARAMS.with(|c| c.set(wide));
                let result = if structs.is_empty() { dispatch(args) } else {
                    self.we_struct_call(&mut dispatch, structs, args, &far).unwrap_or_else(|why| self.we_refused(vcpu_id, call.refused, call.result, why))
                };
                // A QMSG written with whole message parameters (a
                // message the program posted itself past 32 bits)
                // got them with its copy's (`we_release_kept`).
                let after = WIDE_MPARAMS.with(|c| c.replace(WideMparams::default()));
                // A pointer into an argument taken whole returns
                // at once, whole: a chain could carry only its
                // low half.
                let whole_result = after.result.filter(|_| matches!(result, ApiResult::Normal(_)));
                (result, whole_result)
            }
            Err(e) => {
                warn!("[VCPU {vcpu_id}] WE {}: {e:?} (its pointers past 4 GB: {:?})", call.name, reach(call));
                (self.we_refused(vcpu_id, call.refused, call.result, Refusal::Arguments), None)
            }
        }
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
    /// that cannot be read, or is too long, refuses the argument. With
    /// each, the bytes its copy holds from there.
    fn we_keep_copies(&self, call: &WeCall, registers: [u64; REGISTER_ARGS], stack: &impl Fn(usize) -> Option<u64>, skip: u16, rsp: u64)
                      -> Result<Vec<(u64, u32, u32)>, ArgError> {
        self.we_settle_returned(rsp, true);
        let mut bounced = self.we_bounce_in(call, usize::from(call.args), registers, stack, skip)?;
        let pairs = bounced.places();
        let copies = std::mem::take(&mut bounced.copies);
        if !copies.is_empty() { KEPT_COPIES.with(|k| k.borrow_mut().0.push((rsp, copies))); }
        Ok(pairs)
    }

    /// The string at a WE program's address `va`, with its NUL, read a page
    /// at a time; None without a NUL in `max` bytes or past a page the
    /// program cannot read.
    fn we_read_string(&self, va: u64, max: usize) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        let mut at = va;
        while out.len() < max {
            // To the page's end: no sum that an address in the last page
            // could carry past 64 bits.
            let n = ((u64::from(PAGE_SIZE) - (at & u64::from(PAGE_SIZE - 1))) as usize).min(max - out.len());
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
    pub(crate) fn we_read_strings(&self, va: u64, pair: bool) -> Option<Vec<u8>> {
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

    /// Run Warpine's own handling `f` of a message whose parameters are
    /// `mp1` / `mp2` whole (ADR-0213 stage 5b): each as
    /// [`Self::builtin_mparam`] gives it, or, a pointer into the
    /// reservation area, as `NO_MEMORY` with the whole value kept for the
    /// handler's [`message_pointer`] while `f` runs. A handler that does
    /// not take its pointer so fails it as no memory. None, `f` not run,
    /// for a parameter past 32 bits that is neither.
    pub(crate) fn with_builtin_mparams<R>(&self, mp1: u64, mp2: u64, f: impl FnOnce(u32, u32) -> R) -> Option<R> {
        let mut wide = [0u64; 2];
        let mut low = [0u32; 2];
        for (i, v) in [mp1, mp2].into_iter().enumerate() {
            low[i] = match self.builtin_mparam(v) {
                Some(l) => l,
                None => {
                    self.ext_offset(v)?;
                    wide[i] = v;
                    super::guest_ptr::NO_MEMORY
                }
            };
        }
        let before = WIDE_MESSAGE.with(|c| c.replace(wide));
        let r = f(low[0], low[1]);
        WIDE_MESSAGE.with(|c| c.set(before));
        Some(r)
    }

    /// A WE procedure's 64-bit result as Warpine takes it (round nine W1):
    /// a value below 4 GB as it is, a pointer into the high-memory window
    /// lowered (`we_lower`), anything else its low half, as before.
    pub(crate) fn we_narrow(&self, rax: u64) -> u32 {
        u32::try_from(rax).ok().or_else(|| self.we_lower(rax)).unwrap_or(rax as u32)
    }

    /// The other way: a pool address as the window's, the stand-in of a
    /// pointer into the reservation area as that pointer (`we_alias.rs`),
    /// any other as it is.
    pub(crate) fn we_raise(&self, gpa: u32) -> u64 {
        if self.shared.we_pool.load(Ordering::Acquire) && (WE_POOL_BASE..WE_POOL_ALLOC_END).contains(&gpa) {
            WE_HIGH_BASE + u64::from(gpa - WE_POOL_BASE)
        } else if let Some(va) = self.alias_address(gpa) {
            va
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
            // Without either flag the block lies below 4 GB, but its
            // address's place may lie in the area, where the row's
            // lowering does not reach (found by the three-place test,
            // round eighteen): written whole there.
            "DosAllocMem" if self.ext_offset(a0).is_some() => {
                if self.we_read_u64(a0).is_none() { return Some(ERROR_INVALID_PARAMETER) }
                Some(self.alloc_mem_with(cb, flag, |gpa| self.we_write_u64(a0, u64::from(gpa)).is_some()))
            }
            "DosFreeMem" => self.ext_offset(a0).map(|off| {
                let rc = self.ext_free_mem(off);
                // Pools in it that were never unset end with it.
                if rc == NO_ERROR { self.forget_area_pools(); }
                rc
            }),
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
            // Its arguments whole (ADR-0213 stage 4): each pointer is taken
            // where the program has it, by the length its call gives.
            let mut args = [0u64; super::tcpip64::NATIVE_ARGS];
            args[..super::tcpip64::REGISTER_ARGS].copy_from_slice(&[regs.rdi, regs.rsi, regs.rdx, regs.rcx, upper[0], upper[1]]);
            let mut read = true;
            for (i, arg) in args.iter_mut().enumerate().take(usize::from(call.args)).skip(super::tcpip64::REGISTER_ARGS) {
                match self.we_stack_arg(regs.rsp, i - super::tcpip64::REGISTER_ARGS) {
                    Some(v) => *arg = v,
                    None => read = false,
                }
            }
            debug!("[VCPU {vcpu_id}] WE tcpip64_{}({:x?})", call.name, &args[..usize::from(call.args)]);
            let rax = if read {
                self.tcpip64_native(call.ordinal, args)
            } else {
                warn!("[VCPU {vcpu_id}] WE tcpip64_{}: a stack argument that cannot be read", call.name);
                // A pointer result: NULL, with the error as for the others.
                let failed = self.socket_failure(super::tcpip::SOCE_FAULT);
                match call.ret { super::tcpip64::Ret::Int => failed as i32 as i64 as u64, super::tcpip64::Ret::Ptr => 0 }
            };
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
        let result_kind = we_call(ordinal).map(|(e, c)| if RAISED_RESULTS.contains(&(e.module, e.name)) { WeResult::Pointer } else { c.result })
            .or(pm_call.map(|(_, _, c)| c.result)).or(sub_call.map(|(_, _, c)| c.result))
            .unwrap_or(WeResult::Plain);
        let som_special = api_registry::find(ordinal).filter(|_| route == Route::SomSpecial).map(|e| e.name);
        let result = match we_call(ordinal) {
            None if som_special.is_some() => {
                let registers = [regs.rdi, regs.rsi, regs.rdx, regs.rcx, upper[0], upper[1]];
                let stack = |i: usize| self.we_stack_arg(regs.rsp, i);
                let entry = api_registry::find(ordinal).expect("a SOM call");
                match som_special_args(som_special.expect("a SOM call"), registers, stack, &|v| self.alias_lower(v)) {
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
                let (_, call) = table_call.expect("a table call");
                let registers = [regs.rdi, regs.rsi, regs.rdx, regs.rcx, upper[0], upper[1]];
                let stack = |i: usize| self.we_stack_arg(regs.rsp, i);
                let mut args = [0u64; super::we_native::NATIVE_ARGS];
                let read = args.iter_mut().enumerate().take(usize::from(call.args))
                    .all(|(k, arg)| registers.get(k).copied().or_else(|| stack(k - REGISTER_ARGS)).map(|v| *arg = v).is_some());
                if read {
                    super::we_native::get_message(self, args)
                } else {
                    warn!("[VCPU {vcpu_id}] WE {}: its stack arguments cannot be read", call.name);
                    ApiResult::Normal(ERROR_INVALID_PARAMETER)
                }
            }
            None if pm_call.is_some() => {
                let (_, relative, call) = pm_call.expect("a PM call");
                let registers = [regs.rdi, regs.rsi, regs.rdx, regs.rcx, upper[0], upper[1]];
                let (result, whole) = self.we_pm_from(vcpu_id, relative, call, registers, &|i| self.we_stack_arg(regs.rsp, i), regs.rsp);
                // A pointer into an argument taken whole returns at once,
                // whole: a chain could carry only its low half.
                if let Some(va) = whole { return self.we_return_raw(vcpu, vcpu_id, ordinal, va); }
                result
            }
            None if sub_call.is_some() => {
                let (module, relative, call) = sub_call.expect("a subsystem call");
                let registers = [regs.rdi, regs.rsi, regs.rdx, regs.rcx, upper[0], upper[1]];
                self.we_subsystem_from(vcpu_id, module, relative, call, registers, &|i| self.we_stack_arg(regs.rsp, i))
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
                let registers = [regs.rdi, regs.rsi, regs.rdx, regs.rcx, upper[0], upper[1]];
                let stack = |i: usize| self.we_stack_arg(regs.rsp, i);
                // A PM module's pointers into the reservation area: copies
                // below 4 GB as long as `we_sized.rs` says, for the call
                // made with them (ADR-0213 stage 5c).
                match self.we_sized_spans(call, registers, &stack) {
                    Some((raw, spans)) => {
                        let made = self.we_through_copies(&raw, &spans, registers, &stack,
                                                          &mut |r, s| self.we_registry_from(vcpu, vcpu_id, entry, call, r, s));
                        made.unwrap_or_else(|rc| {
                            warn!("[VCPU {vcpu_id}] WE {}: its memory past 4 GB cannot be copied ({rc})", entry.name);
                            self.we_refused(vcpu_id, call.refused, call.result, Refusal::Arguments)
                        })
                    }
                    None => self.we_registry_from(vcpu, vcpu_id, entry, call, registers, &stack),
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

    /// A registry call that is no native one, with these arguments:
    /// its pointers below 4 GB or in the pool's window, lowered; its
    /// converted structures narrowed; its pointers' places raised.
    fn we_registry_from(&self, vcpu: &mut dyn VcpuBackend, vcpu_id: u32, entry: &api_registry::ApiEntry, call: &'static WeCall,
                        mut registers: [u64; REGISTER_ARGS], stack: &dyn Fn(usize) -> Option<u64>) -> ApiResult {
        // The built-in classes' window procedure takes its MPARAMs
        // as a built-in window's handling does: a pointer into the
        // pool lowered, anything else past 32 bits refused (round
        // thirteen's review; its MPARAMs are register arguments).
        // One into the reservation area is kept whole for the
        // handler that takes it there (`message_pointer`, ADR-0213
        // stage 5b), its 32-bit value `NO_MEMORY`.
        let mut lowered = Ok(());
        let mut wide_message = [0u64; 2];
        if LOWERED_MPARAM_CALLS.contains(&(entry.module, entry.name)) {
            let mparams = (0..usize::from(call.args).min(REGISTER_ARGS)).filter(|k| call.mparams & (1 << k) != 0);
            for (i, k) in mparams.enumerate() {
                match self.builtin_mparam(registers[k]) {
                    Some(low) => registers[k] = u64::from(low),
                    None if i < wide_message.len() && self.ext_offset(registers[k]).is_some() => {
                        wide_message[i] = registers[k];
                        registers[k] = u64::from(super::guest_ptr::NO_MEMORY);
                    }
                    None => lowered = Err(ArgError::PointerAbove4Gb(k)),
                }
            }
        }
        for &(_, _, k) in LOWERED_VALUES.iter().filter(|v| (v.0, v.1) == (entry.module, entry.name)) {
            if k < REGISTER_ARGS { registers[k] = u64::from(self.som_lower(registers[k])); }
        }
        let argc = usize::from(call.args);
        // The pointers this call's handler takes where they are
        // (`we_sized::REGISTRY_WHOLE`, `pointer`).
        let mut wide = WideMparams::default();
        let whole = super::we_sized::registry_whole(entry.module, entry.name);
        for k in (0..REGISTER_ARGS).filter(|k| whole & (1 << k) != 0) {
            if self.ext_offset(registers[k]).is_some() {
                wide.args[k] = registers[k];
                wide.ptrs |= 1 << k;
                registers[k] = u64::from(super::guest_ptr::NO_MEMORY);
            }
        }
        // Structures converted (`STRUCT_CALLS`): pointers checked
        // whole, no longer NULL only.
        let structs = struct_args(entry.module, entry.name);
        let struct_mask = structs.iter().fold(0u16, |m, s| m | (1 << s.arg));
        let (registers, far) = self.we_struct_places(structs, registers, stack);
        let below = stack;
        let no_memory = u64::from(super::guest_ptr::NO_MEMORY);
        let stack: StackArgs = &|i| if far.iter().any(|f| f.0 == i + REGISTER_ARGS) { Some(no_memory) } else { below(i) };
        // A registry call takes no MPARAM whole (DrgSendTransferMsg):
        // it must fit in 32 bits.
        // No registry call takes memory past 4 GB through the
        // boundary's copies any more (ADR-0213 stage 3b: DOSCALLS'
        // calls are native entries); a pointer is in the window
        // or below it.
        // A SOM call's pointer into the reservation area is its stand-in,
        // which the kernel follows where the program has it (`som_at`,
        // ADR-0213 stage 5d).
        let aliased = aliased(entry.module, entry.name);
        let lower = |v: u64| if aliased { self.alias_lower(v) } else { self.we_lower(v) };
        let args = lowered
            .and_then(|()| narrow_values_fit(argc, call.narrow_values | call.mparams, registers, stack))
            .and_then(|()| we_args(argc, call.pointers | struct_mask, call.null_only & !struct_mask, registers, stack, &lower));
        match args {
            Ok(args) => {
                debug!("[VCPU {vcpu_id}] WE {}({:?})", entry.name, &args[..argc.min(MAX_ARGS)]);
                // Every place checked before any is written (code
                // review 2026-12-12: a failing call left a pool
                // address in a place lowered before the failure).
                let Some(writes) = self.we_place_writes(&args[..argc.min(MAX_ARGS)], call.pointer_outs) else {
                    return self.we_refused(vcpu_id, call.refused, call.result, Refusal::Arguments);
                };
                for (place, value) in writes { self.write_out::<u64>(place, value); }
                let before_whole = WIDE_MPARAMS.with(|c| c.replace(wide));
                let result = if structs.is_empty() {
                    let before = WIDE_MESSAGE.with(|c| c.replace(wide_message));
                    let r = (entry.handler)(self, vcpu, vcpu_id, registry_args(args));
                    WIDE_MESSAGE.with(|c| c.set(before));
                    r
                } else {
                    match self.we_struct_call(&mut |a| (entry.handler)(self, vcpu, vcpu_id, registry_args(a)), structs, args, &far) {
                        Ok(r) => r,
                        // Nothing was called: no place to raise.
                        Err(why) => {
                            WIDE_MPARAMS.with(|c| c.set(before_whole));
                            return self.we_refused(vcpu_id, call.refused, call.result, why);
                        }
                    }
                };
                WIDE_MPARAMS.with(|c| c.set(before_whole));
                // What the call wrote in a pointer's place: an
                // address in the pool is the window's (ADR-0187).
                for (i, &place) in args.iter().enumerate().take(argc.min(MAX_ARGS)) {
                    if call.pointer_outs & (1 << i) != 0 && place != 0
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

    /// A WE program's 64-bit structure `w` at `at` as a 32-bit copy in a
    /// Warpine allocation a standard dialog keeps while it runs (round six
    /// W2); `None` for one that cannot be read, a pointer above the
    /// window, or no memory. Freed with [`Self::we_free_copy`]. `at` is
    /// the structure's address, or its stand-in for one in the
    /// reservation area (ADR-0213 stage 6), as for the two calls below.
    pub(crate) fn we_narrow_copy(&self, w: WideStruct, at: u32) -> Option<u32> {
        let there = self.alias_ptr(at);
        let read = |_: u32, len: usize| self.read_bytes_at(there, len);
        let bytes = narrow(&read, &|p| self.we_lower(p), w.layout(), 0, 1)?;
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
        let there = self.alias_ptr(at);
        let (Some(narrow32), Some(mut wide)) = (self.guest_read_bytes(copy, l.size32 as usize),
                                                self.read_bytes_at(there, l.size64 as usize)) else { return };
        widen_back(l, &mut wide, &narrow32);
        if self.write_bytes_at(there, &wide).is_none() { debug!("  a dialog's structure is no longer writable: not given back"); }
    }

    /// A file dialog's list of chosen files `list` (8-byte pointers) as a
    /// 64-bit `FILEDLG`'s `papszFQFilename` at `at`, zero-extended.
    pub(crate) fn we_write_file_list(&self, at: u32, list: u32) {
        let place = self.alias_ptr(at).checked_add(u64::from(FILEDLG_FQ_FILENAME_64));
        if place.and_then(|p| self.write_at::<u64>(p, u64::from(list))).is_none() { debug!("  a FILEDLG is no longer writable: its list not given"); }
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
                      structs: &[StructArg], mut args: [u32; MAX_ARGS], far: &[(usize, u64)]) -> Result<ApiResult, Refusal> {
        let mut copies: Vec<WeKept> = Vec::new();
        // The bytes copied for the structures' pointers so far.
        let mut taken = 0u32;
        let free = |copies: &[WeKept]| {
            let mut mm = self.shared.mem_mgr.lock_or_recover();
            for k in copies { mm.free_block(k.copy); }
        };
        for s in structs {
            // Read by the handler at its 64-bit layout (`WIDE`).
            if args[s.arg] == 0 || std::ptr::eq(s.layout, &WIDE) { continue; }
            // Where the program has it: below 4 GB, or in the reservation
            // area (`far`, `we_struct_places`); read once, whole.
            let at = far.iter().find(|f| f.0 == s.arg).map_or(GuestPtr::narrow(args[s.arg]), |f| GuestPtr::wide(f.1));
            let read = |_: u32, len: usize| self.read_bytes_at(at, len);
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
            let placed = match self.we_struct_pointees(s, at, n, &mut copies, &mut taken) {
                Ok(placed) => placed,
                Err(why) => { free(&copies); return Err(why); }
            };
            let lower = |p: u64| placed.iter().find(|c| c.0 == p).map(|c| c.1).or_else(|| self.we_lower(p));
            let Some(bytes) = narrow(&read, &lower, s.layout, 0, n) else {
                free(&copies);
                return Err(Refusal::Arguments);
            };
            let Some(copy) = self.shared.mem_mgr.lock_or_recover().alloc_kept(bytes.len() as u32) else {
                free(&copies);
                return Err(Refusal::NoMemory);
            };
            copies.push(WeKept { layout: s.layout, at, copy, n, back: s.back, whole: None, whole_msg: 0, pointee: None });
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

    /// A call's converted structures (`STRUCT_CALLS`) that lie in the
    /// reservation area: each such argument with its address, and the
    /// registers with [`super::guest_ptr::NO_MEMORY`] in its place,
    /// which the lowering lets through (the caller does so for the
    /// arguments past the registers). `we_struct_call` reads the
    /// structure where it is and `we_release_kept` writes it back there;
    /// its handler sees a copy at the 32-bit layout, as of any converted
    /// structure (ADR-0213 stage 6). A structure read at its 64-bit
    /// layout (`WIDE`) becomes its stand-in, and its handler follows it.
    fn we_struct_places(&self, structs: &[StructArg], mut registers: [u64; REGISTER_ARGS], stack: StackArgs) -> StructPlaces {
        let mut far = Vec::new();
        for s in structs {
            let value = if s.arg < REGISTER_ARGS { Some(registers[s.arg]) } else { stack(s.arg - REGISTER_ARGS) };
            let Some(va) = value.filter(|&v| self.ext_offset(v).is_some()) else { continue };
            // Read by its handler at the program's width: a stand-in,
            // which a handler that takes one there follows (the standard
            // dialogs, a help table); for any other it is no memory, as
            // it is none of Warpine's (a `DRAGTRANSFER`, a file list).
            if std::ptr::eq(s.layout, &WIDE) {
                if s.arg < REGISTER_ARGS && let Some(alias) = self.alias_lower(va) { registers[s.arg] = u64::from(alias); }
                continue;
            }
            if s.arg < REGISTER_ARGS { registers[s.arg] = u64::from(super::guest_ptr::NO_MEMORY); }
            far.push((s.arg, va));
        }
        (registers, far)
    }

    /// What the pointers of `n` structures `s` at `at` name in the
    /// reservation area (`POINTEES`), copied below 4 GB for the call:
    /// each such pointer with its copy's address, the copies added to
    /// `copies` to be released with the structures' (what the call wrote
    /// going back first). A pointer whose memory cannot be read, or has
    /// no length, is [`super::guest_ptr::NO_MEMORY`] for the handler, as
    /// one below 4 GB that is no memory; more than
    /// [`super::guest_ptr::THROUGH_LOW_MAX`] bytes in all refuses the call.
    fn we_struct_pointees(&self, s: &StructArg, base: GuestPtr, n: u32, copies: &mut Vec<WeKept>, taken: &mut u32) -> Result<Vec<(u64, u32)>, Refusal> {
        use super::guest_ptr::{NO_MEMORY, THROUGH_LOW_MAX};
        let mut placed: Vec<(u64, u32)> = Vec::new();
        for i in 0..n {
            let Some(one) = u64::from(i).checked_mul(u64::from(s.layout.size64)).and_then(|off| base.checked_add(off)) else { break };
            for &(_, at64, kind) in POINTEES.iter().filter(|p| std::ptr::eq(p.0, s.layout)) {
                let field = |off: u32| one.checked_add(u64::from(off));
                let Some(p) = field(at64).and_then(|f| self.read_at::<u64>(f)) else { continue };
                if self.ext_offset(p).is_none() || placed.iter().any(|c| c.0 == p) { continue; }
                let there = GuestPtr::wide(p);
                let count = |off: u32| field(off).and_then(|f| self.read_at::<u32>(f));
                let string = || self.whole_string_len(there);
                let (len, written) = match kind {
                    Pointee::Kept => {
                        placed.push((p, self.alias_lower(p).unwrap_or(NO_MEMORY)));
                        continue;
                    }
                    Pointee::Text => (string(), false),
                    Pointee::TextList => (self.we_read_strings(p, false).and_then(|b| u32::try_from(b.len()).ok()), false),
                    Pointee::Buffer { count_at64 } if s.back => (count(count_at64), true),
                    Pointee::Buffer { .. } => (string(), false),
                    Pointee::Counted { count_at64, unit } => (count(count_at64).and_then(|c| c.checked_mul(unit)), false),
                    Pointee::OpenData if i == DEVOPENSTRUC_PDRIV => (self.read_at::<u32>(there).map(|cb| cb.clamp(4, DRIVDATA_MAX)), false),
                    Pointee::OpenData => (string(), false),
                };
                let bytes = len.filter(|&l| l > 0).and_then(|l| self.read_bytes_at(there, l as usize).map(|b| (l, b)));
                let Some((len, bytes)) = bytes else {
                    placed.push((p, NO_MEMORY));
                    continue;
                };
                *taken = taken.checked_add(len).filter(|&t| t <= THROUGH_LOW_MAX).ok_or(Refusal::Arguments)?;
                let copy = self.shared.mem_mgr.lock_or_recover().alloc_kept(len).ok_or(Refusal::NoMemory)?;
                copies.push(WeKept { layout: &WIDE, at: GuestPtr::narrow(0), copy, n: 0, back: false, whole: None, whole_msg: 0, pointee: written.then_some((p, len)) });
                if self.guest_write_bytes(copy, &bytes).is_none() { return Err(Refusal::NoMemory); }
                placed.push((p, copy));
            }
        }
        Ok(placed)
    }

    /// The 32-bit copies of a WE call's structures are done with: widened
    /// back into the program's (those it gets back, when `widen`), then
    /// freed. A `QMSG` the handler wrote with whole message parameters gets
    /// them, unless its low halves changed since (an accelerator's
    /// translation, a hook's change).
    pub(crate) fn we_release_kept(&self, kept: &[WeKept], widen: bool) {
        // What the call wrote through a structure's pointer goes back
        // where the program has it.
        for (k, (va, len)) in kept.iter().filter(|_| widen).filter_map(|k| Some((k, k.pointee?))) {
            let back = self.guest_read_bytes(k.copy, len as usize).and_then(|b| self.write_bytes_at(GuestPtr::wide(va), &b));
            if back.is_none() { debug!("  a structure's buffer at {va:#x} is no longer writable: not given back"); }
        }
        for k in kept.iter().filter(|k| widen && k.back) {
            let at = k.at;
            let (Some(narrow32), Some(mut wide)) = (self.guest_read_bytes(k.copy, (k.layout.size32 * k.n) as usize),
                                                    self.read_bytes_at(at, (k.layout.size64 * k.n) as usize)) else { continue };
            widen_back(k.layout, &mut wide, &narrow32);
            if self.write_bytes_at(at, &wide).is_none() { debug!("  a converted structure is no longer writable: not given back"); }
            if let Some([mp1, mp2]) = k.whole {
                let low = |off: u32| self.guest_read::<u32>(k.copy + off).unwrap_or(0);
                if [low(super::pm_hook::QMSG_MSG), low(super::pm_hook::QMSG_MP1), low(super::pm_hook::QMSG_MP2)]
                    == [k.whole_msg, mp1 as u32, mp2 as u32] {
                    let whole = [mp1.to_le_bytes(), mp2.to_le_bytes()].concat();
                    if at.checked_add(u64::from(QMSG_MP1_64)).and_then(|p| self.write_bytes_at(p, &whole)).is_none() {
                        debug!("  a QMSG is no longer writable: its parameters not given back whole");
                    }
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
    pub(crate) fn we_init_term_chain(&self, vcpu_id: u32, addr: u32, hmod: u32, phmod: super::guest_ptr::GuestPtr, object_bases: Vec<u32>) -> ApiResult {
        use super::pm_hook::{CallChain, CallStep, ChainThen};
        let (flag, then) = if object_bases.is_empty() {
            (0, ChainThen::LoadModule { hmod, phmod })
        } else {
            self.shared.dll_mgr.lock_or_recover().pending_free.insert(hmod, object_bases);
            (1, ChainThen::FreeModule { hmod })
        };
        self.start_chain(CallChain::new(vcpu_id, vec![CallStep::hook(addr, vec![hmod, flag], false)], false, then))
    }

    /// `DosLoadModule`'s result for a WE program whose handle place is
    /// `phmod`, as it passed it (ADR-0213 stage 3b): the handler was given
    /// the place below 4 GB, or a copy of it, which a chain of
    /// `_DLL_InitTerm` calls must not write once the call's copies are
    /// gone. The chain writes the handle where the program has the place.
    pub(crate) fn we_load_module_result(&self, vcpu_id: u32, result: ApiResult, phmod: super::guest_ptr::GuestPtr) -> ApiResult {
        use super::pm_hook::ChainThen;
        match result {
            ApiResult::CallGuest { addr, hmod, object_bases, .. } => self.we_init_term_chain(vcpu_id, addr, hmod, phmod, object_bases),
            ApiResult::CallChain(mut chain) => {
                if let ChainThen::LoadModule { hmod, .. } = chain.then { chain.then = ChainThen::LoadModule { hmod, phmod }; }
                ApiResult::CallChain(chain)
            }
            other => other,
        }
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
                WeCallEnd::Result(self.we_init_term_chain(vcpu_id, addr, hmod, super::guest_ptr::GuestPtr::narrow(phmod), object_bases)),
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
            vec![super::WeKept { layout: &super::QMSG, at: GuestPtr::narrow(prog), copy, n: 1, back: true, whole, pointee: None, whole_msg: 0x1001 }]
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
        // An allocation without either flag whose address's place is in
        // the area: the block below 4 GB, its address written whole there
        // (the three-place test's finding); a place that cannot be
        // written fails it as below 4 GB.
        l.guest_write::<u64>(place as u32, 0).unwrap();
        assert_eq!(l.we_memory_call("DosAllocMem", [place, 0x2000, u64::from(rw | PAG_COMMIT | WRP_OBJ_AREA)]), Some(NO_ERROR));
        let far = l.guest_read::<u64>(place as u32).unwrap();
        assert!(l.we_write_u64(far, u64::MAX).is_some());
        assert_eq!(l.we_memory_call("DosAllocMem", [far, 0x1000, u64::from(rw | PAG_COMMIT)]), Some(NO_ERROR));
        let low = l.we_read_u64(far).unwrap();
        assert!(low != 0 && low < u64::from(WE_POOL_BASE), "a block below 4 GB, its address whole: {low:#x}");
        assert_eq!(l.we_memory_call("DosAllocMem", [far, 0, u64::from(rw)]), Some(ERROR_INVALID_PARAMETER), "its arguments checked alike");
        assert_eq!(l.we_memory_call("DosSetMem", [far, 0x1000, u64::from(PAG_DECOMMIT)]), Some(NO_ERROR));
        assert_eq!(l.we_memory_call("DosAllocMem", [far, 0x1000, u64::from(rw)]), Some(ERROR_INVALID_PARAMETER), "a place that cannot be read");
        assert_eq!(l.we_memory_call("DosAllocMem", [place, 0x1000, u64::from(rw)]), None, "a place below 4 GB: the row's");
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
        for (module, name) in LOWERED_MPARAM_CALLS {
            assert!(row(module, name), "LOWERED_MPARAM_CALLS: {module}.{name} is no row");
            // Its whole message pointers are kept only around a call
            // without converted structures.
            assert!(struct_args(module, name).is_empty(), "{name}");
        }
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
        let partly: Vec<(&str, &str)> = WE_CALLS.iter().filter(|c| reach(c) == Reach::Partly).map(|c| (c.module, c.name)).collect();
        let mut named: Vec<(&str, &str)> = PARTLY.iter().map(|c| (c.0, c.1)).collect();
        named.sort_by_key(|c| WE_CALLS.iter().position(|r| (r.module, r.name) == *c));
        assert_eq!(partly, named, "the calls that take only some pointers anywhere, each with its reason");
    }

    /// Round twenty (ADR-0213 stage 3b): every call of DOSCALLS, QUECALLS,
    /// NLS, MSG and UCONV takes its memory wherever the program has it.
    /// A new call of theirs is a native entry from its first day.
    #[test]
    fn the_base_modules_calls_take_memory_anywhere() {
        for c in WE_CALLS.iter().filter(|c| matches!(c.module, "DOSCALLS" | "QUECALLS" | "NLS" | "MSG" | "UCONV")) {
            assert!(matches!(reach(c), Reach::Values | Reach::Whole), "{}.{}: {:?}", c.module, c.name, reach(c));
        }
    }

    /// A converted structure in the reservation area reaches its call as
    /// a stand-in, read and written back where the program has it; one
    /// below 4 GB is left as it is.
    #[test]
    fn a_converted_structure_may_lie_in_the_area() {
        use crate::loader::constants::{PAG_COMMIT, PAG_READ, PAG_WRITE};
        let l = crate::loader::Loader::new_mock();
        l.shared.we_program.store(true, Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let mut at = 0u64;
        assert_eq!(l.ext_alloc_mem(0x2000, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { at = v; true }), NO_ERROR);
        let structs = struct_args("PMWIN", "WinPeekMsg");
        let k = structs.iter().find(|s| std::ptr::eq(s.layout, &QMSG)).expect("its QMSG").arg;
        let far = at + 0xFF0;
        let mut registers = [0u64; REGISTER_ARGS];
        registers[k] = far;
        let (placed, places) = l.we_struct_places(structs, registers, &|_| None);
        assert_eq!((placed[k], &places[..]), (u64::from(crate::loader::guest_ptr::NO_MEMORY), &[(k, far)][..]));
        registers[k] = 0x3000;
        let (placed, none) = l.we_struct_places(structs, registers, &|_| None);
        assert_eq!((placed[k], none.len()), (0x3000, 0), "below 4 GB: as it is");
        // The call's structure: read there at 64 bits, the handler's
        // copy at 32, what it wrote given back there.
        let mut wide = Vec::new();
        for word in [0x0000_0222_0000_0111u64, 0x9_0000_0003, 0x9_0000_0004, 0x555, 0x0000_0007_0000_0006] { wide.extend(word.to_le_bytes()); }
        wide.truncate(QMSG.size64 as usize);
        l.write_bytes_at(GuestPtr::wide(far), &wide).expect("the area");
        let mut args = [0u32; MAX_ARGS];
        args[k] = crate::loader::guest_ptr::NO_MEMORY;
        let mut seen = 0;
        let result = l.we_struct_call(&mut |a| {
            seen = l.guest_read::<u32>(a[k] + super::super::pm_hook::QMSG_MSG).expect("the copy");
            l.guest_write::<u32>(a[k] + super::super::pm_hook::QMSG_MSG, 0x777).expect("the copy");
            ApiResult::Normal(1)
        }, structs, args, &places);
        assert!(matches!(result, Ok(ApiResult::Normal(1))));
        assert_eq!(seen, 0x222, "the message, narrowed from the area");
        assert_eq!(l.read_at::<u32>(GuestPtr::wide(far + 4)), Some(0x777), "and written back there");
    }

    /// What a converted structure's pointers name in the reservation
    /// area goes to the handler as copies below 4 GB, as long as
    /// `POINTEES` says; what a call writes there goes back; memory that
    /// cannot be read is none for the handler.
    #[test]
    fn a_structures_pointers_may_name_memory_in_the_area() {
        use crate::loader::constants::{PAG_COMMIT, PAG_READ, PAG_WRITE};
        use crate::loader::guest_ptr::NO_MEMORY;
        let l = crate::loader::Loader::new_mock();
        l.shared.we_program.store(true, Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let mut at = 0u64;
        assert_eq!(l.ext_alloc_mem(0x3000, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { at = v; true }), NO_ERROR);
        let put = |off: u64, bytes: &[u8]| l.write_bytes_at(GuestPtr::wide(at + off), bytes).expect("the area");
        let u32_at = |p: u32| l.guest_read::<u32>(p).expect("a copy");
        let text_at = |p: u32| l.guest_read_bytes(p, 8).expect("a copy");

        // PrfQueryProfile's PRFPROFILE: two buffers as long as their
        // counts, written and given back.
        let (user, sys) = (at + 0x1000, at + 0x1FFC);
        let mut profile = Vec::new();
        profile.extend(16u32.to_le_bytes());
        profile.extend(user.to_le_bytes());
        profile.extend(8u32.to_le_bytes());
        profile.extend(sys.to_le_bytes());
        put(0, &profile);
        let structs = struct_args("PMSHAPI", "PrfQueryProfile");
        let mut args = [0u32; MAX_ARGS];
        args[1] = NO_MEMORY;
        let far = [(1usize, at)];
        let result = l.we_struct_call(&mut |a| {
            let (cch, psz, cch2, psz2) = (u32_at(a[1]), u32_at(a[1] + 4), u32_at(a[1] + 8), u32_at(a[1] + 12));
            assert_eq!((cch, cch2), (16, 8));
            assert!(psz != NO_MEMORY && psz2 != NO_MEMORY && psz != psz2);
            l.guest_write_bytes(psz, b"USER.INI\0").expect("the copy");
            l.guest_write_bytes(psz2, b"SYS.INI\0").expect("the copy");
            ApiResult::Normal(1)
        }, structs, args, &far);
        assert!(matches!(result, Ok(ApiResult::Normal(1))));
        assert_eq!(l.read_bytes_at(GuestPtr::wide(user), 9).as_deref(), Some(&b"USER.INI\0"[..]));
        assert_eq!(l.read_bytes_at(GuestPtr::wide(sys), 8).as_deref(), Some(&b"SYS.INI\0"[..]), "across two pages");
        assert_eq!(l.read_at::<u64>(GuestPtr::wide(at + 4)), Some(user), "the pointers are the program's still");

        // PrfReset reads the same structure's names as strings.
        put(0x1000, b"A.INI\0");
        put(0x1FFC, b"B.INI\0");
        let result = l.we_struct_call(&mut |a| {
            assert_eq!(&text_at(u32_at(a[1] + 4))[..6], b"A.INI\0");
            assert_eq!(&text_at(u32_at(a[1] + 12))[..6], b"B.INI\0");
            l.guest_write_bytes(u32_at(a[1] + 4), b"x").expect("the copy");
            ApiResult::Normal(1)
        }, struct_args("PMSHAPI", "PrfReset"), args, &far);
        assert!(matches!(result, Ok(ApiResult::Normal(1))));
        assert_eq!(l.read_bytes_at(GuestPtr::wide(user), 1).as_deref(), Some(&b"A"[..]), "only read: nothing goes back");

        // GpiPolygons: each POLYGON's points by its count; a count whose
        // points are no memory is none for the handler.
        let points = at + 0x2000;
        let mut polygons = Vec::new();
        for (n, p) in [(2u32, points), (0x4_0000u32, points + 16)] {
            polygons.extend(n.to_le_bytes());
            polygons.extend(p.to_le_bytes());
        }
        put(0x100, &polygons);
        put(0x2000, &[1, 0, 0, 0, 2, 0, 0, 0, 3, 0, 0, 0, 4, 0, 0, 0]);
        let mut args = [0u32; MAX_ARGS];
        (args[1], args[2]) = (2, NO_MEMORY);
        let result = l.we_struct_call(&mut |a| {
            assert_eq!(u32_at(a[2]), 2);
            assert_eq!(l.guest_read_bytes(u32_at(a[2] + 4), 16).expect("the points")[8], 3);
            assert_eq!(u32_at(a[2] + 12), NO_MEMORY, "more points than there is memory");
            ApiResult::Normal(1)
        }, struct_args("PMGPI", "GpiPolygons"), args, &[(2, at + 0x100)]);
        assert!(matches!(result, Ok(ApiResult::Normal(1))));

        // DevOpenDC's open data: strings, but the driver's data by its
        // own length.
        let mut open = Vec::new();
        for p in [at + 0x2100, 0, at + 0x2200] { open.extend(u64::to_le_bytes(p)); }
        put(0x200, &open);
        put(0x2100, b"LPT1\0");
        put(0x2200, &[12, 0, 0, 0, 7, 0, 0, 0, 9, 9, 9, 9]);
        let mut args = [0u32; MAX_ARGS];
        (args[3], args[4]) = (3, NO_MEMORY);
        let mut made = Vec::new();
        let result = l.we_struct_call(&mut |a| {
            made.extend([a[4], u32_at(a[4]), u32_at(a[4] + 8)]);
            assert_eq!(&text_at(u32_at(a[4]))[..5], b"LPT1\0");
            assert_eq!(u32_at(a[4] + 4), 0);
            assert_eq!(l.guest_read_bytes(u32_at(a[4] + 8), 12).expect("the driver's data")[8], 9);
            ApiResult::Normal(1)
        }, struct_args("PMGPI", "DevOpenDC"), args, &[(4, at + 0x200)]);
        assert!(matches!(result, Ok(ApiResult::Normal(1))));
        let mm = l.shared.mem_mgr.lock_or_recover();
        assert!(made.len() == 3 && made.iter().all(|&copy| mm.block_size(copy).is_none()), "every copy is freed");
    }

    /// ADR-0213 stage 6: a registry call's pointer its handler takes
    /// where it is reaches it whole (`REGISTRY_WHOLE`: the unwinder's
    /// places, the program list's buffer), and a structure a handler
    /// reads at the program's width reaches it as a stand-in.
    #[test]
    fn registry_handlers_take_pointers_in_the_area() {
        use crate::loader::constants::{PAG_COMMIT, PAG_READ, PAG_WRITE};
        use crate::loader::vm_backend::mock::MockVcpu;
        use crate::loader::callback_leave::CallbackQuery;
        let l = crate::loader::Loader::new_mock();
        l.shared.we_program.store(true, Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let mut at = 0u64;
        assert_eq!(l.ext_alloc_mem(0x2000, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { at = v; true }), NO_ERROR);
        let mut vcpu = MockVcpu::new();
        let find = |module: &str, name: &str| {
            let call = WE_CALLS.iter().find(|c| c.module == module && c.name == name).expect("a row");
            let (entry, _) = we_call(call.ordinal).expect("a registry call");
            (entry, call)
        };
        // WrpQueryCallbackCaller(cfa, peip, pesp): the places whole in
        // the query the run loop answers.
        let (entry, call) = find("WARPINE", "WrpQueryCallbackCaller");
        let r = l.we_registry_from(&mut vcpu, 0, entry, call, [0x8F00, at + 0xFFE, 0x9000, 0, 0, 0], &|_| None);
        let ApiResult::CallbackFrames(CallbackQuery::Caller { cfa, peip, pesp }) = r else { panic!("the query") };
        assert_eq!((cfa, peip, pesp), (0x8F00, GuestPtr::wide(at + 0xFFE), GuestPtr::narrow(0x9000)));
        assert_eq!(WIDE_MPARAMS.with(|c| c.get()).ptrs, 0, "nothing is left for the next call");

        // PrfQueryDefinition(hini, hprog, pDetails, cb): no such program,
        // the handler's own answer with its buffer there.
        let (entry, call) = find("PMSHAPI", "PrfQueryDefinition");
        let hini = u64::from(crate::loader::constants::HINI_USERPROFILE);
        assert!(matches!(l.we_registry_from(&mut vcpu, 0, entry, call, [hini, 0x0002_7777, at, 64, 0, 0], &|_| None), ApiResult::Normal(0)));
        assert_eq!(l.shared.pm_errors.take(0) & 0xFFFF, crate::loader::constants::PMERR_INVALID_PROGRAM_HANDLE);

        // WinFreeFileDlgList(papsz): a list is memory Warpine gave; one in
        // the area is none of them, by the handler's own answer.
        let (entry, call) = find("PMCTLS", "WinFreeFileDlgList");
        assert!(matches!(l.we_registry_from(&mut vcpu, 0, entry, call, [at, 0, 0, 0, 0, 0], &|_| None), ApiResult::Normal(0)));
        // A structure the handler reads at the program's width is its
        // stand-in for the handler.
        let (registers, far) = l.we_struct_places(struct_args("PMCTLS", "WinFileDlg"), [1, 1, at + 8, 0, 0, 0], &|_| None);
        assert!(far.is_empty());
        assert_eq!(l.alias_address(registers[2] as u32), Some(at + 8));
        // ... which the dialogs' helpers follow: a FILEDLG there is
        // narrowed for the dialog and widened back.
        use crate::loader::we_structs::FILEDLG;
        let mut dlg = vec![0u8; FILEDLG.size64 as usize];
        dlg[..4].copy_from_slice(&FILEDLG.size64.to_le_bytes());
        l.write_bytes_at(GuestPtr::wide(at + 8), &dlg).expect("the area");
        let copy = l.we_narrow_copy(WideStruct::FileDlg, registers[2] as u32).expect("a copy");
        l.guest_write::<u32>(copy + 12, 0x1234).expect("the copy");
        l.we_widen_from(WideStruct::FileDlg, registers[2] as u32, copy);
        l.we_write_file_list(registers[2] as u32, 0x5000);
        l.we_free_copy(copy);
        assert_eq!(l.read_at::<u32>(GuestPtr::wide(at + 8 + 12)), Some(0x1234), "lReturn, written back there");
        assert_eq!(l.read_at::<u64>(GuestPtr::wide(at + 8 + u64::from(FILEDLG_FQ_FILENAME_64))), Some(0x5000));
    }

    /// Rounds twenty-six and twenty-seven (ADR-0213 stages 5d and 6):
    /// every SOM call and every bus call takes its pointers as stand-ins,
    /// and WARPINE's others through copies or where they are.
    #[test]
    fn som_and_warpine_calls_take_memory_anywhere() {
        for c in WE_CALLS.iter().filter(|c| matches!(c.module, "SOM" | "WARPINE")) {
            assert!(matches!(reach(c), Reach::Values | Reach::Whole), "{}.{}: {:?}", c.module, c.name, reach(c));
            if aliased(c.module, c.name) { assert_eq!(c.pointer_outs | c.null_only | c.mparams, 0, "{}: a stand-in in a place", c.name); }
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
        let kept = super::WeKept { layout: &super::QMSG, at: GuestPtr::narrow(prog), copy, n: 1, back: true, pointee: None, whole: None, whole_msg: 0 };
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
        let ApiResult::CallChain(mut init) = l.we_init_term_chain(0, 0x0200_1000, 0x1234, crate::loader::guest_ptr::GuestPtr::narrow(phmod), vec![]) else { panic!("a chain") };
        assert!(matches!(&init.steps[0], CallStep::Guest { proc_addr: 0x0200_1000, args, .. } if args[..2] == [0x1234, 0]), "System V: hmod, 0");
        assert!(matches!(init.then, ChainThen::LoadModule { hmod: 0x1234, .. }));
        init.results.push(1);
        assert!(matches!(l.finish_chain(&init), ChainEnd::Return(0)));
        assert_eq!(l.guest_read::<u32>(phmod), Some(0x1234), "the handle written");

        let object = l.shared.mem_mgr.lock_or_recover().alloc(0x1000).expect("memory");
        let ApiResult::CallChain(mut term) = l.we_init_term_chain(0, 0x0200_1000, 0x1234, crate::loader::guest_ptr::GuestPtr::narrow(0), vec![object]) else { panic!("a chain") };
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

    /// A subsystem call's pointers into the reservation area reach the
    /// sub-dispatcher as copies as long as the call reads or writes there
    /// (ADR-0213 addendum 2026-12-20, `we_sub.rs`), written back after it.
    #[test]
    fn subsystem_calls_take_pointers_in_the_area() {
        use crate::loader::constants::{ERROR_VIO_INVALID_PARMS, PAG_COMMIT, PAG_READ, PAG_WRITE, WE_EXT_AREA};
        let l = crate::loader::Loader::new_mock();
        l.shared.we_program.store(true, Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let mut at = 0u64;
        assert_eq!(l.ext_alloc_mem(0x2000, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { at = v; true }), NO_ERROR);
        assert!(at >= WE_EXT_AREA);
        let put = |va: u64, bytes: &[u8]| l.write_bytes_at(GuestPtr::wide(va), bytes).expect("the area's memory");
        let get = |va: u64, n: usize| l.read_bytes_at(GuestPtr::wide(va), n).expect("the area's memory");
        let call = |relative: u32, a: &[u64]| {
            let (module, relative, row) = we_subsystem(VIOCALLS_BASE + relative).expect("a VIO call");
            let mut registers = [0u64; REGISTER_ARGS];
            for (r, &v) in registers.iter_mut().zip(a) { *r = v; }
            let rest: Vec<u64> = a.iter().skip(REGISTER_ARGS).copied().collect();
            match l.we_subsystem_from(0, module, relative, row, registers, &|i| rest.get(i).copied()) {
                ApiResult::Normal(rc) => rc,
                _ => panic!("a subsystem call ends at once"),
            }
        };
        // VioSetCurPos(hvio, usColumn, usRow), VioGetCurPos(hvio, pusColumn, pusRow).
        assert_eq!(call(15, &[0, 7, 5]), NO_ERROR);
        assert_eq!(call(9, &[0, at + 4, at]), NO_ERROR);
        assert_eq!((get(at, 2), get(at + 4, 2)), (vec![5, 0], vec![7, 0]));
        // One place below 4 GB, the other in the area.
        assert_eq!(call(9, &[0, 0x9004, at + 8]), NO_ERROR);
        assert_eq!((get(at + 8, 2), l.guest_read::<u16>(0x9004)), (vec![5, 0], Some(7)));
        // VioWrtCharStrAtt(hvio, pAttr, usColumn, usRow, cb, pch), its
        // count's register holding more than a USHORT above it; then
        // VioReadCellStr(hvio, usColumn, usRow, pcb, pch), as long as *pcb.
        let (text, attr, pcb, cells) = (at + 0x100, at + 0x180, at + 0x200, at + 0xFFC);
        put(text, b"area");
        put(attr, &[0x2E]);
        assert_eq!(call(48, &[0, attr, 3, 2, 0xABCD_0000_0004, text]), NO_ERROR);
        put(pcb, &8u16.to_le_bytes());
        put(cells, &[0xEE; 12]);
        assert_eq!(call(24, &[0, 3, 2, pcb, cells]), NO_ERROR);
        assert_eq!(get(cells, 12), b"a\x2Er\x2Ee\x2Ea\x2E\xEE\xEE\xEE\xEE", "eight bytes across two pages, no more");
        assert_eq!(get(pcb, 2), [8, 0]);
        // The count below 4 GB and the buffer in the area.
        l.guest_write::<u16>(0x9010, 4).unwrap();
        assert_eq!(call(24, &[0, 3, 2, 0x9010, cells]), NO_ERROR);
        assert_eq!(l.guest_read::<u16>(0x9010), Some(4));
        // VioScrollUp(hvio, pCell, cbLines, usRightCol, usBotRow,
        // usLeftCol, usTopRow): its seventh argument from the stack.
        put(at + 0x300, b"x\x07");
        assert_eq!(call(7, &[0, at + 0x300, 1, 79, 24, 0, 0]), NO_ERROR);
        // VioGetMode(hvio, pvioModeInfo): the 64-bit structure, narrowed
        // from its copy and widened back into the area.
        put(at + 0x400, &[0; 38]);
        put(at + 0x400, &38u16.to_le_bytes());
        assert_eq!(call(21, &[0, at + 0x400]), NO_ERROR);
        let mode = get(at + 0x400, 38);
        assert_eq!(u16::from_le_bytes([mode[0], mode[1]]), 38, "its cb, the 64-bit layout's");
        assert!(u16::from_le_bytes([mode[4], mode[5]]) >= 80, "its columns");
        // Where no memory is, the handler fails the call, and nothing is
        // written to the other place.
        put(at + 4, &[0xEE, 0xEE]);
        assert_eq!(call(9, &[0, at + 4, at + 0x10_0000]), ERROR_VIO_INVALID_PARMS);
        assert_eq!(get(at + 4, 2), [0xEE, 0xEE]);
        // One place given twice in the area: two copies of it, refused.
        assert_eq!(call(9, &[0, at, at]), ERROR_INVALID_PARAMETER);
        // A page the program may not write is no place for an answer.
        assert_eq!(l.ext_set_mem(l.ext_offset(at + 0x1000).unwrap(), 0x1000, PAG_READ), NO_ERROR);
        assert_eq!(call(9, &[0, at + 4, at + 0x1000]), ERROR_VIO_INVALID_PARMS);
        // It is read from, though: VioWrtCharStr(hvio, usColumn, usRow,
        // cb, pch), its cells read back; and a record a call only reads
        // need not be writable: VioSetCurType(hvio, pvioCursorInfo).
        assert_eq!(l.ext_set_mem(l.ext_offset(at + 0x1000).unwrap(), 0x1000, PAG_READ | PAG_WRITE), NO_ERROR);
        put(at + 0x1000, b"read");
        put(at + 0x1100, &[14, 0, 15, 0, 1, 0, 0, 0]);
        assert_eq!(l.ext_set_mem(l.ext_offset(at + 0x1000).unwrap(), 0x1000, PAG_READ), NO_ERROR);
        assert_eq!(call(13, &[0, 0, 6, 4, at + 0x1000]), NO_ERROR);
        put(pcb, &4u16.to_le_bytes());
        assert_eq!(call(30, &[0, 0, 6, pcb, at + 0x300]), NO_ERROR, "VioReadCharStr");
        assert_eq!(get(at + 0x300, 4), b"read");
        assert_eq!(call(32, &[0, at + 0x1100]), NO_ERROR, "VioSetCurType from a read-only page");
        // A count of 65535 for a buffer as long as the screen's rest:
        // no more is asked of the program's memory than is written.
        let (rows, cols) = { let c = l.shared.console_mgr.lock_or_recover(); (u64::from(c.rows), u64::from(c.cols)) };
        put(pcb, &u16::MAX.to_le_bytes());
        assert_eq!(call(30, &[0, cols - 8, rows - 1, pcb, at + 0xFF8]), NO_ERROR, "the last 8 cells into the page's last 8 bytes");
        assert_eq!(get(pcb, 2), [8, 0]);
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

    /// PMGPI's pointers into the reservation area reach its handlers as
    /// copies as long as `we_sized.rs` says, written back after the call;
    /// a bitmap's bits are read where they are (ADR-0213 stage 5c).
    #[test]
    fn pmgpi_calls_take_pointers_in_the_area() {
        use crate::loader::constants::{CBM_INIT, PAG_COMMIT, PAG_READ, PAG_WRITE};
        const TID: u32 = 1;
        let l = crate::loader::Loader::new_mock();
        l.shared.we_program.store(true, Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let mut at = 0u64;
        assert_eq!(l.ext_alloc_mem(0x3000, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { at = v; true }), NO_ERROR);
        let put = |va: u64, bytes: &[u8]| l.write_bytes_at(GuestPtr::wide(va), bytes).expect("the area's memory");
        let get = |va: u64, n: usize| l.read_bytes_at(GuestPtr::wide(va), n).expect("the area's memory");
        let call = |name: &str, a: &[u64]| {
            let ordinal = WE_CALLS.iter().find(|c| c.module == "PMGPI" && c.name == name).unwrap_or_else(|| panic!("{name}")).ordinal;
            let (_, relative, row) = we_pm(ordinal).unwrap_or_else(|| panic!("{name} is a PM call"));
            let mut registers = [0u64; REGISTER_ARGS];
            for (r, &v) in registers.iter_mut().zip(a) { *r = v; }
            match l.we_pm_from(TID, relative, row, registers, &|_| None, 0x8000) { (ApiResult::Normal(v), None) => v, other => panic!("{other:?}") }
        };
        // A 4 x 2 bitmap of 24 bits a pel: its header across a page's end,
        // its bits and their format in the area too.
        let (header, info, bits) = (at + 0xFF8, at + 0x1100, at + 0x1FF0);
        let mut h = Vec::new();
        for word in [16u32, 4, 2, 1 | 24 << 16] { h.extend(word.to_le_bytes()); }
        put(header, &h);
        put(info, &h);
        put(bits, &[0x40; 24]);
        let hbm = call("GpiCreateBitmap", &[0, header, u64::from(CBM_INIT), bits, info]);
        assert_ne!(hbm, 0, "a bitmap from memory in the area");
        // Its header comes back into the area.
        let back = at + 0x2FF0;
        put(back, &[16, 0, 0, 0, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE]);
        assert_eq!(call("GpiQueryBitmapInfoHeader", &[u64::from(hbm), back]), 1);
        assert_eq!(get(back, 16), h);
        // No memory there: the handler fails it. A count no copy can
        // hold: refused.
        assert_eq!(call("GpiQueryBitmapInfoHeader", &[u64::from(hbm), at + 0x10_0000]), 0);
        assert_eq!(call("GpiPolyLine", &[1, 0x0100_0000, at]), 0);
        // An argument on the stack is given its copy as well.
        let raw = [0, 0, 0, 0, 0, 0, at + 0x20];
        put(at + 0x20, b"seventh\0");
        let seen = l.we_through_copies(&raw, &[(6, Some(Span::Bytes { len: 8, written: true }))], [0; REGISTER_ARGS], &|_| None,
                                       &mut |_, stack| {
                                           let low = u32::try_from(stack(0).expect("the seventh argument")).expect("below 4 GB");
                                           let was = l.guest_read_bytes(low, 8).expect("the copy");
                                           l.guest_write_bytes(low, b"written\0").expect("the copy");
                                           was
                                       });
        assert_eq!(seen.expect("made"), b"seventh\0");
        assert_eq!(get(at + 0x20, 8), b"written\0");
        // Memory the table says is Warpine's own: none for the handler.
        let none = l.we_through_copies(&raw, &[(6, None)], [0; REGISTER_ARGS], &|_| None, &mut |_, stack| stack(0));
        assert_eq!(none.expect("made"), Some(u64::from(crate::loader::guest_ptr::NO_MEMORY)));
    }

    /// ADR-0213 stage 5b: Warpine's own handling of a message takes a
    /// pointer into the reservation area where it is (a list box's text
    /// in and out, `WinSendMsg` and `WinDefWindowProc`'s frame rectangle),
    /// a value past 32 bits that is no pointer is still refused, a pointer
    /// `WinSetWindowPtr` kept comes back whole, and a word Warpine keeps
    /// for such a pointer is a stand-in that goes back whole.
    #[test]
    fn builtin_messages_take_pointers_in_the_area() {
        use crate::loader::constants::{LIT_END, LM_INSERTITEM, LM_QUERYITEMTEXT, PAG_COMMIT, PAG_READ, PAG_WRITE, WE_EXT_AREA, WM_CALCFRAMERECT};
        use crate::loader::guest_ptr::NO_MEMORY;
        const TID: u32 = 1;
        let l = crate::loader::Loader::new_mock();
        l.shared.we_program.store(true, Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let mut at = 0u64;
        assert_eq!(l.ext_alloc_mem(0x3000, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { at = v; true }), NO_ERROR);
        let put = |va: u64, bytes: &[u8]| l.write_bytes_at(GuestPtr::wide(va), bytes).expect("the area's memory");
        let get = |va: u64, n: usize| l.read_bytes_at(GuestPtr::wide(va), n).expect("the area's memory");
        let call = |name: &str, a: &[u64]| {
            let ordinal = WE_CALLS.iter().find(|c| c.module == "PMWIN" && c.name == name).unwrap_or_else(|| panic!("{name}")).ordinal;
            let (_, relative, row) = we_pm(ordinal).unwrap_or_else(|| panic!("{name} is a PM call"));
            let mut registers = [0u64; REGISTER_ARGS];
            for (r, &v) in registers.iter_mut().zip(a) { *r = v; }
            l.we_pm_from(TID, relative, row, registers, &|_| None, 0x8000)
        };
        let value = |r: (ApiResult, Option<u64>)| match r { (ApiResult::Normal(v), None) => v, other => panic!("{other:?}") };
        let (frame, list) = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(TID, hmq);
            let frame = wm.create_window("WC_FRAME".to_string(), HWND_DESKTOP, hmq);
            let list = wm.create_window("WC_LISTBOX".to_string(), frame, hmq);
            (frame, list)
        };
        // A list box's text from the area, across a page's end, and back
        // into the area.
        let (text, buf) = (at + 0xFFC, at + 0x1FFE);
        put(text, b"area item\0");
        assert_eq!(value(call("WinSendMsg", &[u64::from(list), u64::from(LM_INSERTITEM), u64::from(LIT_END), text])), 0, "its index");
        put(buf, &[0xEE; 8]);
        assert_eq!(value(call("WinSendMsg", &[u64::from(list), u64::from(LM_QUERYITEMTEXT), 6 << 16, buf])), 5);
        assert_eq!(get(buf, 8), b"area \0\xEE\xEE");
        // Nothing is kept past the message.
        assert_eq!(message_pointer(2, NO_MEMORY), GuestPtr::narrow(NO_MEMORY));
        // No memory there: the handler fails it; a value past 32 bits
        // that is no pointer is refused as before.
        assert_eq!(value(call("WinSendMsg", &[u64::from(list), u64::from(LM_QUERYITEMTEXT), 6 << 16, at + 0x10_0000])), 0);
        assert_eq!(value(call("WinSendMsg", &[u64::from(list), u64::from(LM_QUERYITEMTEXT), 6 << 16, 0x7000_0000_0000])), 0);
        // WinDefWindowProc's WM_CALCFRAMERECT with the rectangle there.
        put(at, &[0; 16]);
        l.write_rectl_at(GuestPtr::wide(at), crate::loader::pm_rect::Rectl::new(0, 0, 200, 100));
        assert_eq!(value(call("WinDefWindowProc", &[u64::from(frame), u64::from(WM_CALCFRAMERECT), at, 1])), 1);
        // WinSetWindowPtr / WinQueryWindowPtr: the pointer whole; the
        // word reads its low half, and a word set since wins.
        assert_eq!(value(call("WinSetWindowPtr", &[u64::from(list), 0, at + 0x20])), 1);
        assert!(matches!(call("WinQueryWindowPtr", &[u64::from(list), 0]), (ApiResult::Normal(_), Some(p)) if p == at + 0x20));
        assert_eq!(value(call("WinSetWindowPtr", &[u64::from(list), 0, 0x9000])), 1);
        assert_eq!(value(call("WinQueryWindowPtr", &[u64::from(list), 0])), 0x9000);
        // WinPostMsg to a built-in window keeps such a pointer whole in
        // the queue; one taken out to be sent by itself is a step of
        // words, so the control reads no memory, never the low half.
        assert_eq!(value(call("WinPostMsg", &[u64::from(list), u64::from(LM_INSERTITEM), u64::from(LIT_END), text])), 1);
        let posted = {
            let wm = l.shared.window_mgr.lock_or_recover();
            let hmq = wm.find_hmq_for_hwnd(list).unwrap();
            let mq = wm.get_mq(hmq).unwrap();
            let last = mq.lock_or_recover().messages.back().cloned();
            last.expect("the posted message")
        };
        assert_eq!(posted.wide, Some([u64::from(LIT_END), text]));
        let ApiResult::CallChain(chain) = l.auto_dispatch(TID, [list, LM_INSERTITEM, posted.mp1, posted.mp2], posted.wide, 0) else { panic!("a chain") };
        assert_eq!(chain.steps.front(), Some(&crate::loader::pm_hook::CallStep::Builtin { hwnd: list, msg: LM_INSERTITEM, mp1: LIT_END, mp2: NO_MEMORY }));
        assert_eq!(value(call("WinPostMsg", &[u64::from(list), u64::from(LM_INSERTITEM), 0, 0x7000_0000_0000])), 0, "no pointer: refused");
        // A kept word for a pointer there: a stand-in that is no memory,
        // resolved to read it, and given back whole.
        let word = l.alias_lower(text).expect("a stand-in");
        assert!(l.guest_read::<u8>(word).is_none());
        assert_eq!(l.we_raise(word), text);
        assert_eq!(l.string_at(l.alias_ptr(word)), "area item");
        assert_eq!(l.alias_lower(text), Some(word), "the same word again");
        assert_eq!(l.alias_lower(WE_EXT_AREA - 0x1000), None, "no address of the area");
        assert_eq!(l.alias_lower(0x9000), Some(0x9000), "below 4 GB as it is");
    }

    /// PMWIN's calls take their strings, buffers and records in the
    /// reservation area (ADR-0213 stage 5a): read and written where they
    /// are, by the handler's own lengths, no copy made; a call that runs
    /// the program gives its procedure the buffer's own address and
    /// settles it there afterwards; a pointer result into an argument
    /// comes back whole.
    #[test]
    fn pmwin_calls_take_pointers_in_the_area() {
        use crate::loader::constants::{PAG_COMMIT, PAG_READ, PAG_WRITE, WE_EXT_AREA};
        use crate::loader::pm_hook::{ChainThen, ParamsAsk};
        const TID: u32 = 1;
        let l = crate::loader::Loader::new_mock();
        l.shared.we_program.store(true, Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let mut at = 0u64;
        assert_eq!(l.ext_alloc_mem(0x3000, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { at = v; true }), NO_ERROR);
        assert!(at >= WE_EXT_AREA);
        let put = |va: u64, bytes: &[u8]| l.write_bytes_at(GuestPtr::wide(va), bytes).expect("the area's memory");
        let get = |va: u64, n: usize| l.read_bytes_at(GuestPtr::wide(va), n).expect("the area's memory");
        let call = |name: &str, a: &[u64]| {
            let ordinal = WE_CALLS.iter().find(|c| c.module == "PMWIN" && c.name == name).unwrap_or_else(|| panic!("{name}")).ordinal;
            let (_, relative, row) = we_pm(ordinal).unwrap_or_else(|| panic!("{name} is a PM call"));
            let mut registers = [0u64; REGISTER_ARGS];
            for (r, &v) in registers.iter_mut().zip(a) { *r = v; }
            let rest: Vec<u64> = a.iter().skip(REGISTER_ARGS).copied().collect();
            let made = l.we_pm_from(TID, relative, row, registers, &|i| rest.get(i).copied(), 0x8000);
            assert!(!has_kept_copies(), "{name}: a copy was made");
            made
        };
        let value = |r: (ApiResult, Option<u64>)| match r { (ApiResult::Normal(v), None) => v, other => panic!("{other:?}") };
        let (hmq, frame, own) = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(TID, hmq);
            let frame = wm.create_window("WC_FRAME".to_string(), HWND_DESKTOP, hmq);
            // A window of a program's class, with its procedure.
            let own = wm.create_window("Own".to_string(), frame, hmq);
            wm.get_window_mut(own).unwrap().pfn_wp = 0x4000;
            (hmq, frame, own)
        };
        assert!(hmq != 0);
        // WinSetRect(hab, prcl, …) / WinInflateRect: a record there.
        assert_eq!(value(call("WinSetRect", &[0, at, 1, 2, 30, 40])), 1);
        assert_eq!(value(call("WinInflateRect", &[0, at, 1, 1])), 1);
        let words: Vec<i32> = get(at, 16).chunks(4).map(|w| i32::from_le_bytes(w.try_into().unwrap())).collect();
        assert_eq!(words, [0, 1, 31, 41]);
        // A string read there, across a page's end, and a buffer written
        // there as long as the call says, no byte more.
        let (text, buf) = (at + 0xFFA, at + 0x1FFC);
        put(text, b"area's text\0");
        assert_eq!(value(call("WinSetWindowText", &[u64::from(frame), text])), 1);
        put(buf, &[0xEE; 12]);
        assert_eq!(value(call("WinQueryWindowText", &[u64::from(frame), 8, buf])), 7);
        assert_eq!(get(buf, 12), b"area's \0\xEE\xEE\xEE\xEE");
        // One pointer below 4 GB, the other in the area.
        l.guest_write_bytes(0x9000, b"area's text\0").unwrap();
        assert_eq!(value(call("WinCompareStrings", &[0, 0, 0, 0x9000, text, 0])), WCS_EQ);
        // No memory at all: the handler fails it, as below 4 GB.
        assert_eq!(value(call("WinQueryWindowText", &[u64::from(frame), 8, at + 0x10_0000])), 0);
        assert_eq!(value(call("WinSetRect", &[0, WE_EXT_AREA - 0x1000, 1, 2, 3, 4])), 0);
        // WinNextChar(hab, idcp, idcc, psz): the next character's address,
        // whole; WinPrevChar from the string's end.
        assert!(matches!(call("WinNextChar", &[0, 0, 0, text]), (ApiResult::Normal(_), Some(next)) if next == text + 1));
        assert!(matches!(call("WinPrevChar", &[0, 0, 0, text, text + 11]), (ApiResult::Normal(_), Some(prev)) if prev == text + 10));
        // A window with a procedure of the program's: WM_QUERYWINDOWPARAMS
        // carries the buffer's own address, and the chain's end ends the
        // string there.
        put(buf, &[0xEE; 12]);
        let (r, whole) = call("WinQueryWindowText", &[u64::from(own), 8, buf]);
        let ApiResult::CallChain(chain) = r else { panic!("{r:?}") };
        assert_eq!(whole, None);
        let ChainThen::WindowParams { block, ask } = chain.then else { panic!("{:?}", chain.then) };
        assert_eq!(ask, ParamsAsk::Text { buf: GuestPtr::wide(buf), max: 8 });
        let layout = l.wndparams_layout();
        assert_eq!(l.guest_read::<u64>(block + layout.psz_text), Some(buf), "pszText is the program's buffer");
        assert_eq!(get(buf, 1), [0], "emptied first");
        // The procedure writes its text; the call's end bounds it.
        put(buf, b"procedure's");
        assert_eq!(l.window_params_done(block, ask, 1), 7);
        assert_eq!(get(buf, 12), b"procedu\0e's\xEE");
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
    fn a_pointer_place_keeps_its_low_half() {
        let l = crate::loader::Loader::new_mock();
        l.shared.we_program.store(true, Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let first = 0x9000u32;
        // An output-only pointer place keeps its low half, its upper cleared.
        l.guest_write::<u64>(first, 0xDEAD_0000_1234).unwrap();
        assert_eq!(l.we_place_writes(&[first], 0b1), Some(vec![(first, 0x1234)]));
        assert_eq!(l.guest_read::<u64>(first), Some(0xDEAD_0000_1234), "planned, not written");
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
    /// the boundary lowers first, no structure the
    /// boundary converts, no MPARAM, and the row's
    /// argument count within the handler's. A pointer's place the call
    /// writes (`pointer_outs`) is the entry's own to raise
    /// (`we_native::raised`), which the three-place test holds it to.
    #[test]
    fn native_calls_are_ones_their_path_can_make() {
        for n in super::super::we_native::WE_NATIVE {
            let base = crate::loader::constants::module_base(n.module).expect("a module");
            let entry = api_registry::find_by_module_and_name(n.module, n.name).and_then(|o| api_registry::find(base + o))
                .unwrap_or_else(|| panic!("{} is a registry call", n.name));
            let call = WE_CALLS.iter().find(|c| c.module == n.module && c.name == n.name).unwrap_or_else(|| panic!("{} is a WE call", n.name));
            assert_eq!(call.mparams, 0, "{}", n.name);
            assert!(struct_args(n.module, n.name).is_empty(), "{}: no structure converted", n.name);
            assert!(usize::from(call.args) <= super::super::we_native::NATIVE_ARGS && call.args == entry.argc, "{}", n.name);
            assert!(!LOWERED_MPARAM_CALLS.contains(&(n.module, n.name)), "{}", n.name);
            assert!(TABLE_CALLS.iter().all(|t| t.name != n.name), "{}: no table of strings", n.name);
        }
    }

    /// What is left of the copies (round twenty-three): a PMGPI call's
    /// string past 4 GB gets one copy below it, shared by an address given
    /// twice; an argument the handler takes whole (`skip`) gets none, and
    /// a string too long refuses its argument.
    #[test]
    fn a_pmgpi_string_past_4_gb_is_copied_once() {
        let l = crate::loader::Loader::new_mock();
        l.shared.we_program.store(true, Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let mut va = 0u64;
        assert_eq!(l.ext_alloc_mem(0x2000, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { va = v; true }), NO_ERROR);
        l.we_write_bytes(va, b"abc\0").unwrap();
        let row = WE_CALLS.iter().find(|c| c.module == "PMGPI" && c.strings != 0).expect("a PMGPI call with a string");
        let k = row.strings.trailing_zeros() as usize;
        let args = |v: u64| { let mut a = [0u64; MAX_ARGS]; a[k] = v; a };
        let registers = |v: u64| -> [u64; REGISTER_ARGS] { args(v)[..REGISTER_ARGS].try_into().unwrap() };
        let on_stack = |v: u64| move |i: usize| args(v).get(REGISTER_ARGS + i).copied();
        let b = l.we_bounce_in(row, MAX_ARGS, registers(va), &on_stack(va), 0).unwrap();
        let copy = b.lower(va).expect("the string's copy");
        assert_eq!(b.places(), [(va, copy, 4)]);
        assert_eq!(l.guest_read_bytes(copy, 4).as_deref(), Some(&b"abc\0"[..]));
        drop(b);
        let b = l.we_bounce_in(row, MAX_ARGS, registers(va), &on_stack(va), 1 << k).unwrap();
        assert!(b.places().is_empty(), "taken whole: no copy");
        drop(b);
        // Below 4 GB: the program's own address serves.
        assert!(l.we_bounce_in(row, MAX_ARGS, registers(0x3000), &on_stack(0x3000), 0).unwrap().places().is_empty());
        // No NUL within the limit: the argument is refused.
        let mut long = 0u64;
        let size = (BOUNCE_STRING_MAX as u32 + 0x1000).next_multiple_of(0x1000);
        assert_eq!(l.ext_alloc_mem(size, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { long = v; true }), NO_ERROR);
        l.we_write_bytes(long, &vec![b'x'; BOUNCE_STRING_MAX + 0x100]).unwrap();
        assert!(matches!(l.we_bounce_in(row, MAX_ARGS, registers(long), &on_stack(long), 0), Err(ArgError::PointerAbove4Gb(a)) if a == k));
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
            assert!(usize::from(t.args) <= crate::loader::we_native::NATIVE_ARGS);
            assert!(WE_CALLS.iter().all(|c| c.name != t.name), "{}: a row's call is a native entry", t.name);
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

    /// Every structure argument is one the generated table allows only
    /// NULL (else the entry is stale).
    #[test]
    fn struct_calls_convert_arguments_the_table_leaves_null() {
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
