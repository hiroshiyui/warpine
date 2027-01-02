// SPDX-License-Identifier: GPL-3.0-or-later
//
// The calls of WE programs (ADR-0180): Warpine's 64-bit format (ADR-0179)
// in long mode at ring 3, calling Warpine through the same INT 3 thunks
// as 32-bit programs with System V arguments.
//
// This is the call boundary: each call of `WE_CALLS` takes its one route
// (`route`) to its handler, its pointers at the program's width wherever
// its memory lies (`reach`: values or whole; `PARTLY` holds no row since
// round twenty-nine; ADR-0213), its result back in RAX (`we_return`). Beside it:
// a thread's set-up, its 64-bit TIB and PIB and its exception frames are
// `we_thread.rs`; the structures laid out otherwise at 64 bits
// (`STRUCT_CALLS`) and their copies `we_convert.rs`, over the layouts of
// `we_structs.rs`; argument shaping `we_args.rs`; the program's exception
// handlers `we_xcpt.rs`. Not yet (`doc/TODOs.md`, "WE"): callbacks other
// than window procedures and hooks.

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
pub(crate) use super::we_structs::WideStruct;
use super::we_structs::{QMSG, QMSG_MP1_64, WIDE};
use super::we_convert::{pointees_whole, struct_args, StructArg};
#[cfg(test)]
use super::we_convert::STRUCT_CALLS;
use super::we_thread::RETURN_ADDRESS_BYTES;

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
    /// A result as the program is to get it: a pointer whole, for a call
    /// that returns one into its argument ([`note_pointer_result`]), or
    /// a value a control keeps for the program ([`note_whole_result`]),
    /// which is never raised as an address would be.
    result: Option<u64>,
}

thread_local! {
    static WIDE_MPARAMS: std::cell::Cell<WideMparams> = std::cell::Cell::new(WideMparams::default());
}

/// The `QMSG` message parameters the call being made noted whole
/// ([`note_qmsg_mparams`]), for the conversion that keeps them with the
/// structure's copy (`we_convert.rs`).
pub(super) fn noted_qmsg_mparams() -> Option<[u64; 2]> {
    WIDE_MPARAMS.with(|c| c.get()).qmsg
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

thread_local! {
    /// The message parameters a built-in handler keeps as values
    /// (ADR-0214: an item's handle, a page's data), whole, each beside
    /// the 32 bits the handler was given for it; None for every other.
    static WHOLE_VALUES: std::cell::Cell<[Option<(u32, u64)>; 2]> = const { std::cell::Cell::new([None; 2]) };
}

/// Message parameter `k` (1 or 2) of the message a built-in handler is
/// processing, a value the control keeps for the program and whose 32
/// bits read `low` (ADR-0214): whole as a WE program gave it, never
/// lowered or followed; `low` for a 32-bit program.
pub(crate) fn message_value(k: usize, low: u32) -> u64 {
    match k.checked_sub(1).and_then(|i| WHOLE_VALUES.with(|c| c.get()).get(i).copied().flatten()) {
        Some((given, whole)) if given == low => whole,
        _ => u64::from(low),
    }
}

/// The message being handled returns `v`, a value kept for the program
/// (ADR-0214), whose low half is the handler's result: a WE program gets
/// all of it where the result goes back whole (the call boundary, a
/// chain's step).
///
/// A value of 32 bits is noted too: unnoted it would go back as a
/// pointer result does, and one that reads as a pool address or a
/// stand-in would be raised to another value (code review 2026-12-21).
pub(crate) fn note_whole_result(v: u64) {
    WIDE_MPARAMS.with(|c| c.set(WideMparams { result: Some(v), ..c.get() }));
}

/// No result is noted any more: before a message whose result a chain
/// takes, and after one whose result nobody takes (a posted message),
/// so a note never outlives its message (code review 2026-12-21).
pub(crate) fn drop_whole_result() {
    WIDE_MPARAMS.with(|c| c.set(WideMparams { result: None, ..c.get() }));
}

thread_local! {
    /// What the built-in classes' procedure noted as its result
    /// ([`note_whole_result`]) in the registry call being made, for the
    /// call's return (`we_registry_from` to `we_api_call`).
    static KEPT_RESULT: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

/// The whole result a handler noted for the result `low` it returned
/// ([`note_whole_result`]), taken: `low` when it noted none.
pub(crate) fn take_whole_result(low: u32) -> u64 {
    WIDE_MPARAMS.with(|c| {
        let w = c.get();
        c.set(WideMparams { result: None, ..w });
        w.result.filter(|&v| v as u32 == low).unwrap_or(u64::from(low))
    })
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

/// The longest string a call's structure names past 4 GB (with its NUL).
const WE_STRING_MAX: usize = 0x1_0000;
/// The longest list of strings read from a WE program's memory (an
/// environment, `DosExecPgm`'s arguments).
const WE_STRINGS_MAX: u32 = 0x10_0000;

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
    /// Strings the call only reads (`PCSZ`). The boundary copies nothing
    /// by this mark or the next since ADR-0213 stage 6: they are what
    /// the prototype says of the pointers, by which the three-place test
    /// (`we_places.rs`) writes its data and tests check the tables.
    #[cfg_attr(not(test), allow(dead_code))]
    pub strings: u16,
    /// Buffers with their lengths (by their names, `pInfoBuf` / `cbInfoBuf`):
    /// the buffer's argument, its length's, whether the call may write it.
    #[cfg_attr(not(test), allow(dead_code))]
    pub buffers: &'static [(u8, u8, bool)],
    /// Pointers to data of a size the type gives (`PULONG`, a plain
    /// structure): the argument, the size, whether the call may write it.
    /// The subsystem calls' copies are as long as these (`we_sub.rs`).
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
    /// A PM call's failure: 0 (FALSE, NULLHANDLE, `GPI_ERROR`), or what a
    /// GPI call fails with instead (`GPI_ALTERROR` …), with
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
pub(super) enum Refusal {
    /// An argument or a structure it points to cannot be passed.
    Arguments,
    /// No memory for a structure's 32-bit copy.
    NoMemory,
}

impl Refusal {
    /// Why `through_low_all` made no copies, or could not write one back,
    /// from its code.
    fn of_copying(rc: u32) -> Self {
        if rc == ERROR_NOT_ENOUGH_MEMORY { Refusal::NoMemory } else { Refusal::Arguments }
    }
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

/// Calls with an argument that is a value a WE program passes in 64 bits
/// and the handler takes in 32 (the call, the argument): one past 32 bits
/// becomes the largest, never its low half. A size that large is one no
/// heap has, so the call fails as for any size it has no room for
/// (`SOMError`); a module handle, the program's own `SOMLoadModule`'s, is
/// one the kernel's `SOMDeleteModule` does not know; an index, an offset,
/// a token or a version is none a class or TypeCode has (round forty-one).
/// Every SOM argument whose low half could pass for another valid value
/// belongs here.
const SATURATED_VALUES: &[(&str, &str, usize)] = &[
    ("SOM", "WrpSomMalloc", 0), ("SOM", "WrpSomCalloc", 0), ("SOM", "WrpSomCalloc", 1), ("SOM", "WrpSomRealloc", 1),
    ("SOM", "WrpSOMClass_somAllocate", 1), ("SOM", "WrpSomDeleteModule", 0),
    ("SOM", "WrpSOMClass_somInitClass", 3), ("SOM", "WrpSOMClass_somCheckVersion", 1), ("SOM", "WrpSOMClass_somCheckVersion", 2),
    ("SOM", "WrpSOMClass_somGetMemberToken", 1), ("SOM", "WrpSOMClass_somGetNthMethodInfo", 1),
    ("SOM", "WrpSOMClass_somGetNthMethodData", 1), ("SOM", "WrpTypeCode_parameter", 3),
    ("SOM", "somResolve", 1), ("SOM", "somClassResolve", 1), ("SOM", "somDataResolve", 1), ("SOM", "somDataResolveChk", 1),
];

/// Whether argument `k` of `module`'s call `name` is one of
/// [`SATURATED_VALUES`].
pub(crate) fn saturated(module: &str, name: &str, k: usize) -> bool {
    SATURATED_VALUES.contains(&(module, name, k))
}

/// The pointer arguments of `module`'s call `name`, as a call step's
/// mask of arguments to raise (its first eight).
pub(crate) fn pointer_mask(module: &str, name: &str) -> u8 {
    WE_CALLS.iter().find(|c| c.module == module && c.name == name).map_or(0, |c| (c.pointers & 0xFF) as u8)
}

/// What keeps the stand-ins a registry call makes (round thirty-six).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CallKeeper {
    /// The window that is this argument.
    Arg(usize),
    /// The window the call returns, which it created.
    Created,
}

/// The registry calls whose stand-ins have a keeper: a help table is
/// the help instance's, a help instance's `HELPINIT` the instance's.
/// The built-in classes' window procedure ([`LOWERED_MPARAM_CALLS`])
/// keeps them in its window, its first argument. Every other call's are
/// kept until their memory is freed (`we_alias::Keeper::Memory`), but SOM's and the bus's, which are the
/// call's own (`we_alias::CallStandIns`).
pub(crate) const CALL_KEEPERS: &[(&str, &str, CallKeeper)] = &[
    ("HELPMGR", "WinCreateHelpTable", CallKeeper::Arg(0)),
    ("HELPMGR", "WinCreateHelpInstance", CallKeeper::Created),
];

/// Registry calls whose MPARAMs are lowered as a built-in window's
/// handling lowers them (`Loader::builtin_mparam`), not refused past 32
/// bits: the built-in classes' window procedure, which a WE subclass
/// passes its messages on to (round thirteen's review).
const LOWERED_MPARAM_CALLS: &[(&str, &str)] = &[("WARPINE", "WrpBuiltinWindowProc"),
                                                 ("PMCTLS", "WinDefFileDlgProc"), ("PMCTLS", "WinDefFontDlgProc")];

/// The calls whose message parameters are, by the API's rule, no pointers
/// into memory of the program's own choosing (decided in round
/// twenty-nine): `DrgSendTransferMsg`'s are a `DRAGTRANSFER`, which only
/// `DrgAllocDragtransfer` makes and Warpine places below 4 GB, and the
/// operation's flags. They stay values of 32 bits (`narrow_values_fit`);
/// one past them fails as the handler fails a `DRAGTRANSFER` it did not
/// make. `ImIsIMEMessage` looks at those of `WM_IMEREQUEST` and
/// `WM_IMENOTIFY` only, which are flags.
const VALUE_MPARAM_CALLS: &[(&str, &str)] = &[("PMDRAG", "DrgSendTransferMsg"), ("OS2IM", "ImIsIMEMessage")];

/// The calls whose handler follows a structure it reads at the program's
/// width (`WIDE`) through its stand-in, or whose structure is memory
/// Warpine gave the program, never in the reservation area: taken
/// wherever it is. The standard dialogs follow theirs too, and the
/// strings and lists it names (`std_string`, round twenty-nine).
const WIDE_ANYWHERE: &[(&str, &str)] = &[("HELPMGR", "WinCreateHelpTable"), ("PMDRAG", "DrgFreeDragtransfer"),
                                         ("PMDRAG", "DrgPostTransferMsg"), ("PMCTLS", "WinFreeFileDlgList"),
                                         ("PMCTLS", "WinFileDlg"), ("PMCTLS", "WinFontDlg")];

/// The calls taking WE's own 64-bit exception records (`we_xcpt.rs`).
const EXCEPTION_CALLS: &[&str] = &["DosSetExceptionHandler", "DosUnsetExceptionHandler", "DosRaiseException", "DosUnwindException"];

/// The memory calls, which take an address in the reservation area whole
/// ([`super::Loader::we_memory_call`]) and are registry calls otherwise.
const MEMORY_CALLS: &[&str] = &["DosAllocMem", "DosFreeMem", "DosSetMem", "DosQueryMem"];

/// WARPINE's memory calls with 64-bit sizes (ADR-0210 addendum
/// 2026-12-20), taken whole by [`super::Loader::we_wide_memory_call`]:
/// their sizes are `ULONGLONG`s wherever the program has them, and their
/// block addresses may lie in the reservation area.
const WIDE_MEMORY_CALLS: &[&str] = &["WrpAllocMem", "WrpSetMem", "WrpQueryMem"];

/// How a WE program's call reaches its handler (ADR-0213 addendum
/// 2026-12-19): one route a call, decided by [`route`] alone, which the
/// dispatch follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Route {
    /// TCPIP64's sockets, through its own table (`tcpip64.rs`).
    Socket,
    /// VULKAN's calls, through theirs (`vulkan.rs`).
    Vulkan,
    /// EGL's and GLESV2's calls, through theirs (`egl.rs`, `gles.rs`).
    Egl,
    /// LIBUNI's, by its own handler at either width (`libuni.rs`).
    LibUni,
    /// OPENGL's calls, through theirs (`opengl.rs`).
    OpenGl,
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
    /// `WrpAtThreadEnd`: a 64-bit routine, its argument whole.
    AtThreadEnd,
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
    /// A call of Warpine's own that ended (`api_registry::retired`).
    Retired,
    /// No call a WE program can make.
    Unavailable,
}

/// The route of the call at `ordinal`, in the order the routes take
/// precedence.
pub(crate) fn route(ordinal: u32) -> Route {
    if ordinal.checked_sub(TCPIP64_BASE).and_then(super::tcpip64::call).is_some() { return Route::Socket; }
    if ordinal.checked_sub(VULKAN_BASE).and_then(super::vulkan::call).is_some() { return Route::Vulkan; }
    if (OPENGL_BASE..EGL_BASE).contains(&ordinal) && api_registry::find(ordinal).is_some() { return Route::OpenGl; }
    if (EGL_BASE..LIBUNI_BASE).contains(&ordinal) && api_registry::find(ordinal).is_some() { return Route::Egl; }
    if (LIBUNI_BASE..PMMERGE_BASE).contains(&ordinal) && api_registry::find(ordinal).is_some() { return Route::LibUni; }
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
        None if named("WARPINE", &["WrpAtThreadEnd"]) => Route::AtThreadEnd,
        _ if table => Route::Table,
        None if we_pm(ordinal).is_some() => Route::Pm,
        None if we_subsystem(ordinal).is_some() => Route::Subsystem,
        None if api_registry::retired(ordinal).is_some() => Route::Retired,
        None => Route::Unavailable,
        Some(_) if named("DOSCALLS", MEMORY_CALLS) || named("WARPINE", WIDE_MEMORY_CALLS) => Route::Memory,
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
/// left of each (ADR-0213 stage 6): none since round twenty-nine. A row
/// that joins them lost memory it took, or is a new call to convert.
#[cfg(test)]
const PARTLY: &[(&str, &str, &str)] = &[];

/// How many of `WE_CALLS`' rows reach how far (a test holds the rows to
/// it): the measure ADR-0213's stages brought down.
#[cfg(test)]
const REACH_COUNTS: &[(Reach, usize)] = &[(Reach::Values, 395), (Reach::Whole, 768)];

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
        || LOWERED_MPARAM_CALLS.contains(&(row.module, row.name))
        || VALUE_MPARAM_CALLS.contains(&(row.module, row.name)) { 0 } else { row.mparams };
    // A pointer that passes only as NULL (a structure laid out otherwise
    // that no table converts) is refused wherever it points.
    // (Code review: such a row was counted whole.)
    let needed = row.pointers | row.null_only;
    if row.pointers | row.null_only | row.mparams == 0 { Reach::Values }
    // The exception calls read a registration record and a report where
    // the program has them (`we_xcpt.rs`).
    // The subsystem calls' pointers are copied by `we_sub.rs`'s lengths.
    else if matches!(route, Route::Native | Route::Memory | Route::Exception | Route::Subsystem)
        || (needed & !(whole | struct_whole) == 0 && row.null_only & !(structs | whole) == 0 && mparams == 0) { Reach::Whole }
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
            "KBDCALLS" => self.kbdcalls_with(vcpu_id, ordinal, &slot),
            _ => self.moucalls_with(ordinal, &slot),
        }
    }

}

/// A WE call's arguments past the registers, by index.
pub(super) type StackArgs<'a> = &'a dyn Fn(usize) -> Option<u64>;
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
        let mut raw = (0..usize::from(call.args))
            .map(|k| registers.get(k).copied().or_else(|| stack(k - REGISTER_ARGS)))
            .collect::<Option<Vec<u64>>>()?;
        let far: Vec<_> = sized.iter().filter(|s| self.ext_offset(raw[s.arg]).is_some()).collect();
        let spans: Vec<(usize, Option<Span>)> = far.iter().map(|s| (s.arg, self.we_sized_span(s, &raw))).collect();
        self.we_told_rooms(far.into_iter(), &mut raw);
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
                        self.we_struct_call(&mut dispatch, structs, args, &[]).unwrap_or_else(|why| self.we_refused(vcpu_id, call, why))
                    }
                }
                Err(e) => {
                    warn!("[VCPU {vcpu_id}] WE {}: {e:?}", call.name);
                    self.we_refused(vcpu_id, call, Refusal::Arguments)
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

    /// A PMWIN or PMGPI call from a WE program's arguments (`stack`: its
    /// stack arguments past the registers'): the call's result, and a pointer
    /// result into an argument taken whole, all of it
    /// ([`note_pointer_result`]).
    pub(crate) fn we_pm_from(&self, vcpu_id: u32, relative: u32, call: &'static WeCall, registers: [u64; REGISTER_ARGS],
                             stack: &dyn Fn(usize) -> Option<u64>) -> (ApiResult, Option<u64>) {
        let module = call.module;
        // PMGPI's pointers into the reservation area: copies below 4 GB
        // as long as `we_sized.rs` says, for the call made again with
        // them (ADR-0213 stage 5c). No PMGPI call runs the program.
        if let Some((raw, spans)) = self.we_sized_spans(call, registers, stack) {
            return self.we_through_copies(&raw, &spans, registers, stack, &mut |r, s| self.we_pm_from(vcpu_id, relative, call, r, s))
                .unwrap_or_else(|rc| {
                    warn!("[VCPU {vcpu_id}] WE {}: its memory past 4 GB cannot be copied ({rc})", call.name);
                    (self.we_refused(vcpu_id, call, Refusal::of_copying(rc)), None)
                });
        }
        let structs = struct_args(module, call.name);
        let struct_mask = structs.iter().fold(0u16, |m, s| m | (1 << s.arg));
        // A QMSG given to WinDispatchMsg or WinCallMsgFilter, where the
        // program has it.
        let given = |k: usize| if k < REGISTER_ARGS { Some(registers[k]) } else { stack(k - REGISTER_ARGS) };
        let qmsg_at = structs.iter().find(|s| std::ptr::eq(s.layout, &QMSG)).and_then(|s| given(s.arg)).filter(|&p| p != 0)
            .and_then(|p| if self.ext_offset(p).is_some() { Some(GuestPtr::wide(p)) } else { self.we_lower(p).map(GuestPtr::narrow) });
        let (registers, far) = self.we_struct_places(call.name, structs, registers, stack);
        let below = stack;
        let no_memory = u64::from(super::guest_ptr::NO_MEMORY);
        let stack: StackArgs = &|i| if far.iter().any(|f| f.0 == i + REGISTER_ARGS) { Some(no_memory) } else { below(i) };
        // PMWIN's pointers its handlers take whole (`we_pm.rs`, ADR-0213
        // stage 5a): no copy, no lowering here, no refusal; so a
        // bitmap's bits (`we_sized::WHOLE`). Every other pointer is one
        // `we_sized.rs` sizes, copied before this (ADR-0213 stage 5c),
        // or is below 4 GB or in the window.
        let native = super::we_pm::whole(module, call.name) & !struct_mask;
        let lower = |v: u64| self.we_lower(v);
        let whole = |k: usize| if k < REGISTER_ARGS { Some(registers[k]) } else { stack(k - REGISTER_ARGS) };
        let mut wide = WideMparams::default();
        let args = narrow_values_fit(usize::from(call.args), call.narrow_values, registers, stack)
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
                    self.we_struct_call(&mut dispatch, structs, args, &far).unwrap_or_else(|why| self.we_refused(vcpu_id, call, why))
                };
                // A QMSG written with whole message parameters (a
                // message the program posted itself past 32 bits)
                // got them with its copy's (`we_release_kept`).
                let after = WIDE_MPARAMS.with(|c| c.replace(WideMparams::default()));
                // A pointer into an argument taken whole returns
                // at once, whole: a chain could carry only its
                // low half.
                // Only the whole of what the call returned: a value a
                // handler noted for another message it sent on the way
                // is not this call's (ADR-0214).
                let whole_result = after.result.filter(|&w| matches!(result, ApiResult::Normal(v) if v == w as u32));
                (result, whole_result)
            }
            Err(e) => {
                warn!("[VCPU {vcpu_id}] WE {}: {e:?} (its pointers past 4 GB: {:?})", call.name, reach(call));
                (self.we_refused(vcpu_id, call, Refusal::Arguments), None)
            }
        }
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
    /// at most [`WE_STRINGS_MAX`] bytes, else `None`.
    pub(crate) fn we_read_strings(&self, va: u64, pair: bool) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        let mut strings = 0;
        loop {
            let at = va.checked_add(out.len() as u64)?;
            let left = (WE_STRINGS_MAX as usize).checked_sub(out.len())?;
            let one = self.we_read_string(at, left.min(WE_STRING_MAX))?;
            let empty = one.len() == 1;
            out.extend_from_slice(&one);
            strings += 1;
            if if pair { strings == 2 } else { empty } { return Some(out); }
        }
    }

    /// The `i`th stack argument of a WE call (past its 8-byte return
    /// address) at `rsp`, read at 64 bits.
    fn we_stack_arg(&self, rsp: u64, i: usize) -> Option<u64> {
        let at = rsp.checked_add(RETURN_ADDRESS_BYTES.checked_mul(1 + i as u64)?)?;
        self.we_read_u64(at)
    }

    /// A message parameter for Warpine's own handling of a message (a
    /// built-in control's, a frame's, `WinDefWindowProc`'s), which reads
    /// 32 bits (ADR-0188 addendum 2): as it is when it fits; past 32 bits,
    /// a pointer into the high-memory window, lowered (ADR-0187), as no
    /// built-in message takes a wider integer, or a number below 0 as C
    /// widens it (`(MPARAM)LIT_END`; no program has memory there); None
    /// for any other.
    pub(crate) fn builtin_mparam(&self, v: u64) -> Option<u32> {
        u32::try_from(v).ok().or_else(|| i32::try_from(v as i64).ok().map(|n| n as u32)).or_else(|| self.we_lower(v))
    }

    /// Whether a message's whole parameters hold a pointer into the
    /// reservation area that [`Self::with_builtin_mparams`] would hand a
    /// built-in handler (and no value it would refuse): then a step for
    /// a built-in window carries them whole (round thirty-four).
    pub(crate) fn far_mparams(&self, mp1: u64, mp2: u64) -> bool {
        let far = |v: u64| self.builtin_mparam(v).is_none() && self.ext_offset(v).is_some();
        (far(mp1) || far(mp2)) && [mp1, mp2].iter().all(|&v| self.builtin_mparam(v).is_some() || far(v))
    }

    /// Run Warpine's own handling `f` of a message whose parameters are
    /// `mp1` / `mp2` whole (ADR-0213 stage 5b): each as
    /// [`Self::builtin_mparam`] gives it, or, a pointer into the
    /// reservation area, as `NO_MEMORY` with the whole value kept for the
    /// handler's [`message_pointer`] while `f` runs. A handler that does
    /// not take its pointer so fails it as no memory. None, `f` not run,
    /// for a parameter past 32 bits that is neither.
    pub(crate) fn with_builtin_mparams<R>(&self, mp1: u64, mp2: u64, f: impl FnOnce(u32, u32) -> R) -> Option<R> {
        self.with_builtin_values(mp1, mp2, 0, f)
    }

    /// [`Self::with_builtin_mparams`] for message `msg` to window `hwnd`:
    /// a parameter the window keeps as a value for the program
    /// ([`Self::value_mparams`], ADR-0214) is not lowered, not followed
    /// and never refused; the handler gets its low half and takes it
    /// whole with [`message_value`]. A stand-in the handling makes or
    /// finds again is kept by `hwnd`, released when it is destroyed
    /// (`we_alias::Keeper`, round thirty-six).
    pub(crate) fn with_builtin_message<R>(&self, hwnd: u32, msg: u32, mp1: u64, mp2: u64, f: impl FnOnce(u32, u32) -> R) -> Option<R> {
        let kept = |a, b| super::we_alias::with_keeper(super::we_alias::Keeper::Window(hwnd), || f(a, b));
        self.with_builtin_values(mp1, mp2, self.value_mparams(hwnd, msg, mp1, mp2), kept)
    }

    /// Which of a message's parameters (bit 0: `mp1`, bit 1: `mp2`) the
    /// built-in window `hwnd` keeps as a value for the program
    /// (ADR-0214): a list box item's handle, a menu item's, a notebook
    /// page's data. 0 when neither is past 32 bits, as every parameter of
    /// a 32-bit program's, so only a WE program's wide value asks the
    /// window's class.
    pub(crate) fn value_mparams(&self, hwnd: u32, msg: u32, mp1: u64, mp2: u64) -> u8 {
        if !is_wide(mp1) && !is_wide(mp2) { return 0; }
        let wm = self.shared.window_mgr.lock_or_recover();
        let Some(class) = wm.get_window(hwnd).map(|w| w.class_name.as_str()) else { return 0 };
        const MP2: u8 = 0b10;
        match msg {
            // A combination box passes the message to its list.
            LM_SETITEMHANDLE if class == super::pm_controls::CLASS_LISTBOX || class == super::pm_combo::CLASS_COMBOBOX => MP2,
            // Its help window and the viewer in it pass it to the instance.
            super::constants::HM_SET_USERDATA if [super::helpmgr::HELP_INSTANCE_CLASS, super::pm_helpview::HELP_VIEW_CLASS].contains(&class)
                || wm.help.is_help_window(hwnd) => MP2,
            super::pm_notebook::BKM_SETPAGEDATA if class == super::pm_notebook::CLASS_NOTEBOOK => MP2,
            MM_SETITEMHANDLE if class == "#Menu" => MP2,
            _ => 0,
        }
    }

    /// [`Self::with_builtin_mparams`], the parameters of `values` (bit 0:
    /// `mp1`, bit 1: `mp2`) kept as values.
    fn with_builtin_values<R>(&self, mp1: u64, mp2: u64, values: u8, f: impl FnOnce(u32, u32) -> R) -> Option<R> {
        let mut wide = [0u64; 2];
        let mut low = [0u32; 2];
        let mut whole = [None; 2];
        for (i, v) in [mp1, mp2].into_iter().enumerate() {
            if values & (1 << i) != 0 {
                // The low half; the handler takes the value whole.
                low[i] = v as u32;
                whole[i] = Some((low[i], v));
                continue;
            }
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
        let before_values = WHOLE_VALUES.with(|c| c.replace(whole));
        let r = f(low[0], low[1]);
        WIDE_MESSAGE.with(|c| c.set(before));
        WHOLE_VALUES.with(|c| c.set(before_values));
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

    /// `WrpAllocMem(ppb, pcb, flag)`, `WrpSetMem(pb, pcb, flag)` and
    /// `WrpQueryMem(pb, pcb, pflag)` of a WE program (WARPINE.48 to 50,
    /// ADR-0210 addendum 2026-12-20): the memory calls with their sizes
    /// `ULONGLONG`s at `pcb`, read and written wherever the program has
    /// them. A block goes where `DosAllocMem`'s flags put it; one of 4 GB
    /// or more only into the reservation area (`WRP_OBJ_AREA`, or
    /// `OBJ_ANY`, as the pool has no room for it). A block
    /// address in the area is taken whole, one below 4 GB or in the
    /// pool's window as the 32-bit calls take it.
    fn we_wide_memory_call(&self, name: &str, [a0, a1, a2]: [u64; 3]) -> u32 {
        let Some(cb) = self.we_read_u64(a1) else { return ERROR_INVALID_PARAMETER };
        match name {
            "WrpAllocMem" => {
                let flag = a2 as u32;
                // The places are checked before a block is made: both
                // written, so apart (the size would overwrite the block's
                // address and leave it unnamed).
                if a0.abs_diff(a1) < 8 || self.we_read_u64(a0).is_none() || self.we_write_u64(a1, cb).is_none() { return ERROR_INVALID_PARAMETER; }
                let low = u32::try_from(cb);
                let rc = if flag & WRP_OBJ_AREA != 0 {
                    if flag & OBJ_TILE != 0 { return ERROR_INVALID_PARAMETER; }
                    self.ext_alloc_mem(cb, flag & !WRP_OBJ_AREA, |va| self.we_write_u64(a0, va).is_some())
                } else if let Ok(cb) = low {
                    // As DosAllocMem: the pool for OBJ_ANY, below 4 GB
                    // otherwise, its address written whole (a process
                    // without the area: the pool's at its window).
                    self.we_memory_call("DosAllocMem", [a0, u64::from(cb), a2]).unwrap_or_else(|| {
                        self.alloc_mem_with(cb, flag, |gpa| self.we_write_u64(a0, self.we_raise(gpa)).is_some())
                    })
                } else if flag & OBJ_ANY != 0 {
                    self.alloc_any(cb, flag, |va| self.we_write_u64(a0, va).is_some())
                } else {
                    // Below 4 GB there is no room for it.
                    ERROR_NOT_ENOUGH_MEMORY
                };
                if rc == NO_ERROR {
                    // Writable, as checked above.
                    let _ = self.we_write_u64(a1, cb.saturating_add(u64::from(PAGE_SIZE - 1)) & !u64::from(PAGE_SIZE - 1));
                }
                rc
            }
            "WrpSetMem" => match (self.ext_offset(a0), self.we_lower(a0)) {
                (Some(off), _) => self.ext_set_mem(off, cb, a2 as u32),
                (None, Some(pb)) => self.set_mem_low(pb, cb, a2 as u32),
                (None, None) => ERROR_INVALID_ADDRESS,
            },
            "WrpQueryMem" => {
                if cb == 0 || self.we_read_u32(a2).is_none() { return ERROR_INVALID_PARAMETER; }
                let (size, flags) = match (self.ext_offset(a0), self.we_lower(a0)) {
                    (Some(off), _) => self.ext_query_mem(off, cb),
                    (None, Some(pb)) => {
                        let (size, flags) = self.query_mem_low(pb, u32::try_from(cb).unwrap_or(u32::MAX));
                        (u64::from(size), flags)
                    }
                    (None, None) => return ERROR_INVALID_ADDRESS,
                };
                if self.we_write_u64(a1, size).is_none() || self.we_write_u32(a2, flags).is_none() { return ERROR_INVALID_PARAMETER; }
                NO_ERROR
            }
            _ => ERROR_INVALID_FUNCTION,
        }
    }

    /// A WE program's `OBJ_ANY` block of `cb` bytes (ADR-0213 addendum
    /// 2026-12-22): from the pool, and from the reservation area when the
    /// pool has no room for it; the area first for tests only
    /// (`WARPINE_HIGH_MEMORY=area`). A tiled block stays out of the area,
    /// as one asked for there does. `write` takes the address the program
    /// has the block at.
    fn alloc_any(&self, cb: u64, flag: u32, write: impl Fn(u64) -> bool) -> u32 {
        // The flags' rules are the same in both.
        if !Self::alloc_mem_args_valid(1, flag) { return ERROR_INVALID_PARAMETER; }
        // A size past the pool's 32 bits is one it has no room for.
        let pool = || u32::try_from(cb).map_or(ERROR_NOT_ENOUGH_MEMORY,
                                               |cb| self.alloc_mem_with(cb, flag, |gpa| write(self.we_raise(gpa))));
        let area = || if flag & OBJ_TILE != 0 { ERROR_NOT_ENOUGH_MEMORY } else { self.ext_alloc_mem(cb, flag, &write) };
        if self.shared.we_area_first.load(Ordering::Acquire) {
            match area() { ERROR_NOT_ENOUGH_MEMORY => pool(), rc => rc }
        } else {
            match pool() { ERROR_NOT_ENOUGH_MEMORY => area(), rc => rc }
        }
    }

    /// `DosAllocMem(ppb, cb, flag)`, `DosFreeMem(pb)`, `DosSetMem(pb, cb,
    /// flag)` and `DosQueryMem(pb, pcb, pflag)` of a WE program at 64 bits
    /// (ADR-0203 addendum): `OBJ_ANY` memory from the pool, then the
    /// reservation area ([`Self::alloc_any`]), `WRP_OBJ_AREA` memory from
    /// the area and nowhere else, its 8-byte address written whole;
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
            return Some(self.ext_alloc_mem(u64::from(cb), flag & !WRP_OBJ_AREA, |va| self.we_write_u64(a0, va).is_some()));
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
                Some(self.alloc_any(u64::from(cb), flag, |va| self.we_write_u64(a0, va).is_some()))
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
            "DosSetMem" => self.ext_offset(a0).map(|off| self.ext_set_mem(off, u64::from(cb), flag)),
            "DosQueryMem" => self.ext_offset(a0).map(|off| {
                let (pcb, pflag) = (a1, a2);
                let Some(cb) = self.we_read_u32(pcb).filter(|&cb| cb != 0) else { return ERROR_INVALID_PARAMETER };
                if self.we_read_u32(pflag).is_none() { return ERROR_INVALID_PARAMETER; }
                let (size, flags) = self.ext_query_mem_32(off, cb);
                if self.we_write_u32(pcb, size).is_none() || self.we_write_u32(pflag, flags).is_none() {
                    return ERROR_INVALID_PARAMETER;
                }
                NO_ERROR
            }),
            _ => None,
        }
    }

    /// A call from a WE program at thunk `ordinal` (ADR-0180 point 4): its
    /// arguments from the registers, the registry's handler, the result in
    /// RAX and a return past the 8-byte return address, by the call's one
    /// route (`route`). A call WE programs cannot make answers
    /// `ERROR_INVALID_FUNCTION` (a PM module's 0 with
    /// `PMERR_INVALID_PARAMETERS`);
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
        // VULKAN (ADR-0217): its arguments whole, a `VkResult` widened with
        // its sign.
        if let Some(call) = ordinal.checked_sub(VULKAN_BASE).and_then(super::vulkan::call).filter(|_| route == Route::Vulkan) {
            let mut args = [0u64; super::vulkan::NATIVE_ARGS];
            args[..super::vulkan::REGISTER_ARGS].copy_from_slice(&[regs.rdi, regs.rsi, regs.rdx, regs.rcx, upper[0], upper[1]]);
            for (i, arg) in args.iter_mut().enumerate().take(call.params.len()).skip(super::vulkan::REGISTER_ARGS) {
                let Some(v) = self.we_stack_arg(regs.rsp, i - super::vulkan::REGISTER_ARGS) else {
                    // A program without a stack it can return from.
                    warn!("[VCPU {vcpu_id}] WE {}: a stack argument that cannot be read", call.name);
                    return self.we_return_raw(vcpu, vcpu_id, ordinal, u64::MAX);
                };
                *arg = v;
            }
            if call.params.iter().any(|p| matches!(p, crate::gpu::layout::Param::Float)) {
                match (args.first_chunk(), vcpu.save_fpu_state()) {
                    (Some(general), Ok(xsave)) => args = super::vulkan::with_floats(call, general, &xsave),
                    _ => warn!("[VCPU {vcpu_id}] WE {}: its floating point arguments cannot be read", call.name),
                }
            }
            debug!("[VCPU {vcpu_id}] WE {}({:x?})", call.name, &args[..call.params.len()]);
            let rax = self.vulkan_native(call.ordinal, args);
            return self.we_return_raw(vcpu, vcpu_id, ordinal, rax);
        }
        // OPENGL (ADR-0217): its arguments by the kinds of its own table.
        if route == Route::OpenGl {
            let general = [regs.rdi, regs.rsi, regs.rdx, regs.rcx, upper[0], upper[1]];
            return match self.opengl_wide(ordinal - OPENGL_BASE, general, || vcpu.save_fpu_state().ok(), |i| self.we_stack_arg(regs.rsp, i)) {
                Ok(rax) => self.we_return_raw(vcpu, vcpu_id, ordinal, rax),
                Err(chain) => self.we_return(vcpu, vcpu_id, ordinal, ApiResult::CallChain(chain)),
            };
        }
        if route == Route::Egl {
            let general = [regs.rdi, regs.rsi, regs.rdx, regs.rcx, upper[0], upper[1]];
            let rax = self.egl_wide(ordinal, vcpu_id, general, || vcpu.save_fpu_state().ok(), |i| self.we_stack_arg(regs.rsp, i));
            return self.we_return_raw(vcpu, vcpu_id, ordinal, rax);
        }
        // LIBUNI (ADR-0234): no call has more arguments than registers, but
        // for the doubles of UniStrfmon, the first eight in theirs.
        if route == Route::LibUni {
            const _: () = assert!(super::libuni::ARGS == 6);
            let xsave = std::cell::OnceCell::new();
            let amount = |i: usize| match i.checked_sub(super::opengl::XMMS) {
                Some(on_stack) => self.we_stack_arg(regs.rsp, on_stack).map(f64::from_bits),
                None => super::opengl::register_double(xsave.get_or_init(|| vcpu.save_fpu_state().unwrap_or_default()), i),
            };
            let rax = self.libuni(ordinal, [regs.rdi, regs.rsi, regs.rdx, regs.rcx, upper[0], upper[1]], &amount);
            return self.we_return_raw(vcpu, vcpu_id, ordinal, rax);
        }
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
        // its 64-bit addresses and sizes themselves.
        if let Some(rc) = doscall.filter(|_| route == Route::Memory).and_then(|name| self.we_memory_call(name, [regs.rdi, regs.rsi, regs.rdx])) {
            return self.we_return_raw(vcpu, vcpu_id, ordinal, u64::from(rc));
        }
        // WARPINE's memory calls with 64-bit sizes: never the row's.
        if route == Route::Memory && let Some(e) = api_registry::find(ordinal).filter(|e| e.module == "WARPINE") {
            let rc = self.we_wide_memory_call(e.name, [regs.rdi, regs.rsi, regs.rdx]);
            return self.we_return_raw(vcpu, vcpu_id, ordinal, u64::from(rc));
        }
        if route == Route::Retired {
            warn!("{} was called: it ended before Warpine 1.0, and the program needs a new build", api_registry::retired(ordinal).unwrap_or_default());
            return self.we_return_raw(vcpu, vcpu_id, ordinal, u64::from(api_registry::RETIRED_ANSWER));
        }
        // WARPINE.6 at a WE program's start (ADR-0198): its WE DLLs'
        // _DLL_InitTerm calls, then the entry point with the entry
        // registers (the chain keeps them, `ChainThen::StartProcess`).
        if route == Route::StartProcess {
            let chain = self.start_process(vcpu_id);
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
        // A SOM or bus call's stand-ins are its own (round forty-six):
        // dropped once its result, which may be one, is given back, or
        // with the calls into the program it goes on with.
        let stand_ins = api_registry::find(ordinal)
            .filter(|e| route == Route::SomSpecial || (route == Route::Registry && aliased(e.module, e.name)))
            .map(|_| self.call_stand_ins());
        let keeper = stand_ins.as_ref().map(super::we_alias::CallStandIns::enter);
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
            // Its routine is code, below 4 GB as DosExitList's.
            None if route == Route::AtThreadEnd => ApiResult::Normal(match u32::try_from(regs.rdi) {
                Ok(pfn) => self.wrp_at_thread_end(vcpu_id, pfn, regs.rsi),
                Err(_) => ERROR_INVALID_PARAMETER,
            }),
            None if create_thread => {
                const CREATE_THREAD_ARGS: usize = 5;
                let registers = [regs.rdi, regs.rsi, regs.rdx, regs.rcx, upper[0], upper[1]];
                // The function is code: the program's, below 4 GB (ADR-0187).
                let function_ok = u32::try_from(registers[1]).is_ok();
                match we_args(CREATE_THREAD_ARGS, 0, 0, registers, |_| None, &|_| None)
                    .and_then(|a| if function_ok { Ok(a) } else { Err(ArgError::PointerAbove4Gb(1)) }) {
                    // The TID's place wherever the program has it, and the
                    // parameter whole: a pointer or value of 64 bits.
                    Ok(a) => ApiResult::Normal(self.create_thread(vcpu_id, GuestPtr::wide(registers[0]), a[1], registers[2], a[3], a[4])),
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
                let (result, whole) = self.we_pm_from(vcpu_id, relative, call, registers, &|i| self.we_stack_arg(regs.rsp, i));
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
                        self.we_refused(vcpu_id, call, Refusal::Arguments)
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
                            self.we_refused(vcpu_id, call, Refusal::of_copying(rc))
                        })
                    }
                    None => self.we_registry_from(vcpu, vcpu_id, entry, call, registers, &stack),
                }
            }
        };
        drop(keeper);
        // Taken whatever the result, so none is left for a later call.
        let kept = KEPT_RESULT.with(std::cell::Cell::take);
        let rax = |v: u32| kept.filter(|&w| w as u32 == v).unwrap_or_else(|| result_kind.rax(self, v));
        // What the windows are owed for a focus change this call made.
        let result = self.send_owed(vcpu_id, result, rax);
        match result {
            ApiResult::Normal(v) => {
                self.we_return_raw(vcpu, vcpu_id, ordinal, rax(v))
            }
            ApiResult::CallChain(mut chain) => {
                chain.stand_ins = stand_ins;
                self.we_return(vcpu, vcpu_id, ordinal, ApiResult::CallChain(chain))
            }
            r => self.we_return(vcpu, vcpu_id, ordinal, r),
        }
    }

    /// A registry call that is no native one, with these arguments
    /// ([`Self::we_registry_args`]), the stand-ins it makes kept by what
    /// [`CALL_KEEPERS`] says (round thirty-six).
    fn we_registry_from(&self, vcpu: &mut dyn VcpuBackend, vcpu_id: u32, entry: &api_registry::ApiEntry, call: &'static WeCall,
                        registers: [u64; REGISTER_ARGS], stack: &dyn Fn(usize) -> Option<u64>) -> ApiResult {
        use super::we_alias::{with_keeper, Keeper};
        let builtin_proc = LOWERED_MPARAM_CALLS.contains(&(entry.module, entry.name));
        let keeper = CALL_KEEPERS.iter().find(|c| (c.0, c.1) == (entry.module, entry.name)).map(|c| c.2)
            .or(builtin_proc.then_some(CallKeeper::Arg(0)));
        match keeper {
            Some(CallKeeper::Arg(k)) => with_keeper(Keeper::Window(registers[k] as u32),
                                                    || self.we_registry_args(vcpu, vcpu_id, entry, call, registers, stack)),
            Some(CallKeeper::Created) => self.with_created_keeper(|| self.we_registry_args(vcpu, vcpu_id, entry, call, registers, stack),
                                                                  |r| match r { ApiResult::Normal(h) => Keeper::Window(*h), _ => Keeper::Memory }),
            // The call's own (`we_api_call`).
            None if aliased(entry.module, entry.name) => self.we_registry_args(vcpu, vcpu_id, entry, call, registers, stack),
            // Said, not inherited from what runs around it (code review).
            None => with_keeper(Keeper::Memory, || self.we_registry_args(vcpu, vcpu_id, entry, call, registers, stack)),
        }
    }

    /// A registry call that is no native one, with these arguments:
    /// its pointers below 4 GB or in the pool's window, lowered; its
    /// converted structures narrowed; its pointers' places raised.
    fn we_registry_args(&self, vcpu: &mut dyn VcpuBackend, vcpu_id: u32, entry: &api_registry::ApiEntry, call: &'static WeCall,
                        mut registers: [u64; REGISTER_ARGS], stack: &dyn Fn(usize) -> Option<u64>) -> ApiResult {
        // The built-in classes' window procedure takes its MPARAMs
        // as a built-in window's handling does: a pointer into the
        // pool lowered, anything else past 32 bits refused (round
        // thirteen's review; its MPARAMs are register arguments).
        // One into the reservation area is kept whole for the
        // handler that takes it there (`message_pointer`, ADR-0213
        // stage 5b), its 32-bit value `NO_MEMORY`.
        // A parameter the window keeps as a value for the program
        // (`value_mparams`, ADR-0214) goes whole, as `WinSendMsg` gives
        // it: a subclassed list box, menu or notebook keeps a handle as
        // one not subclassed does (code review 2026-12-21).
        let mut lowered = Ok(());
        let mut wide_message = [0u64; 2];
        let mut whole_values = [None; 2];
        let builtin_proc = LOWERED_MPARAM_CALLS.contains(&(entry.module, entry.name));
        if builtin_proc {
            let mparams: Vec<usize> = (0..usize::from(call.args).min(REGISTER_ARGS)).filter(|k| call.mparams & (1 << k) != 0).collect();
            let mp = |i: usize| mparams.get(i).map_or(0, |&k| registers[k]);
            // (hwnd, msg, mp1, mp2), as every row of the list takes them.
            let values = self.value_mparams(registers[0] as u32, registers[1] as u32, mp(0), mp(1));
            for (i, k) in mparams.into_iter().enumerate() {
                if i < whole_values.len() && values & (1 << i) != 0 {
                    let low = registers[k] as u32;
                    whole_values[i] = Some((low, registers[k]));
                    registers[k] = u64::from(low);
                    continue;
                }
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
        for &(_, _, k) in SATURATED_VALUES.iter().filter(|v| (v.0, v.1) == (entry.module, entry.name)) {
            registers[k] = registers[k].min(u64::from(u32::MAX));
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
        let (registers, far) = self.we_struct_places(call.name, structs, registers, stack);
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
                    return self.we_refused(vcpu_id, call, Refusal::Arguments);
                };
                for (place, value) in writes { self.write_out::<u64>(place, value); }
                let before_whole = WIDE_MPARAMS.with(|c| c.replace(wide));
                let result = if structs.is_empty() {
                    let before = WIDE_MESSAGE.with(|c| c.replace(wide_message));
                    let before_values = WHOLE_VALUES.with(|c| c.replace(whole_values));
                    let r = (entry.handler)(self, vcpu, vcpu_id, registry_args(args));
                    WIDE_MESSAGE.with(|c| c.set(before));
                    WHOLE_VALUES.with(|c| c.set(before_values));
                    r
                } else {
                    match self.we_struct_call(&mut |a| (entry.handler)(self, vcpu, vcpu_id, registry_args(a)), structs, args, &far) {
                        Ok(r) => r,
                        // Nothing was called: no place to raise.
                        Err(why) => {
                            WIDE_MPARAMS.with(|c| c.set(before_whole));
                            return self.we_refused(vcpu_id, call, why);
                        }
                    }
                };
                // A value the built-in procedure returns for the program
                // goes back as it is (`we_api_call`).
                let noted = WIDE_MPARAMS.with(|c| c.replace(before_whole)).result;
                KEPT_RESULT.with(|c| c.set(noted.filter(|_| builtin_proc)));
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
                self.we_refused(vcpu_id, call, Refusal::Arguments)
            }
        }

    }

    /// What a refused call answers (ADR-0188 addendum 7): its row's kind
    /// (`WeRefused`), and why (`Refusal`). A call whose result is a
    /// pointer answers NULL, never an error code a program would take
    /// for an address (ADR-0213 addendum 2026-12-19: SOM's 59 such rows).
    fn we_refused(&self, vcpu_id: u32, call: &WeCall, why: Refusal) -> ApiResult {
        if call.refused == WeRefused::Code && call.result == WeResult::Pointer { return ApiResult::Normal(0); }
        match (call.refused, why) {
            (WeRefused::Code, Refusal::Arguments) => ApiResult::Normal(ERROR_INVALID_PARAMETER),
            (WeRefused::Code, Refusal::NoMemory) => ApiResult::Normal(ERROR_NOT_ENOUGH_MEMORY),
            (WeRefused::PmFailure, _) => {
                let error = if why == Refusal::NoMemory { PMERR_INSUFFICIENT_MEMORY } else { PMERR_INVALID_PARAMETERS };
                ApiResult::Normal(self.pm_fail_value(vcpu_id, error, super::pm_gpi_rules::failure_of(call.name)))
            }
        }
    }

    /// What a crash report says of the WE call about to be made, read
    /// before it changes anything, and the stack it was made on:
    /// [`we_record_call`](Self::we_record_call) puts it into the ring.
    pub(crate) fn we_note_call(&self, vcpu: &dyn VcpuBackend, ordinal: u32) -> Option<(String, u64)> {
        let (regs, upper) = (vcpu.get_regs().ok()?, vcpu.get_upper_regs().ok()?);
        let registers = [regs.rdi, regs.rsi, regs.rdx, regs.rcx, upper[0], upper[1]];
        let arg = |i: usize| registers.get(i).copied().or_else(|| self.we_stack_arg(regs.rsp, i - REGISTER_ARGS)).unwrap_or(0);
        let text = super::api_trace::format_call_of(super::api_trace::ordinal_to_name(ordinal), ordinal, &arg,
                                                    &|ptr| self.string_at(GuestPtr::wide(ptr)));
        Some((text, regs.rsp))
    }

    /// The call `noted` before it was made, into the ring of the last
    /// calls (`api_ring.rs`), with its result when the registers `after`
    /// it say that it has returned.
    pub(crate) fn we_record_call(&self, after: Option<&super::vm_backend::GuestRegs>, ordinal: u32, noted: Option<(String, u64)>) {
        let Some((call_str, rsp)) = noted else { return };
        let returned = after.filter(|r| r.rsp == rsp.wrapping_add(RETURN_ADDRESS_BYTES));
        self.shared.api_ring.lock_or_recover().push(super::ApiCallRecord {
            ordinal,
            module: super::api_trace::module_for_ordinal(ordinal),
            name: super::api_trace::ordinal_to_name(ordinal),
            call_str,
            ret_val: returned.map_or(0, |r| r.rax),
            seq: 0, // overwritten by ApiRingBuffer::push()
        });
    }

    /// A WE call's return with RAX `rax`, past its 8-byte return address. A
    /// call interrupted to be made again does not return: the program stays
    /// at the thunk, as a 32-bit one does (`interrupt.rs`).
    pub(crate) fn we_return_raw(&self, vcpu: &mut dyn VcpuBackend, vcpu_id: u32, ordinal: u32, rax: u64) -> WeCallEnd {
        if super::interrupt::is_made_again() {
            debug!("[VCPU {vcpu_id}] WE call {ordinal} interrupted; it is made again");
            return WeCallEnd::Continue;
        }
        let Ok(mut regs) = vcpu.get_regs() else { return WeCallEnd::End(ThreadEnd::Process) };
        let Some(ret) = self.we_lower_phys(regs.rsp).and_then(|at| self.guest_read_phys::<u64>(at)) else {
            warn!("[VCPU {vcpu_id}] WE call {ordinal}: the return address cannot be read");
            self.end_by_trap();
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
            self.end_by_trap();
            return WeCallEnd::End(ThreadEnd::Process);
        }
        regs.rax = rax;
        regs.rip = ret;
        regs.rsp += RETURN_ADDRESS_BYTES;
        if vcpu.set_regs(&regs).is_err() { return WeCallEnd::End(ThreadEnd::Process); }
        WeCallEnd::Continue
    }

    /// `DosLoadModule`'s result for a WE program whose handle place is
    /// `phmod`, as it passed it (ADR-0213 stage 3b): the handler was given
    /// the place below 4 GB, or a copy of it, which a chain of
    /// `_DLL_InitTerm` calls must not write once the call's copies are
    /// gone. The chain writes the handle where the program has the place.
    pub(crate) fn we_load_module_result(&self, result: ApiResult, phmod: super::guest_ptr::GuestPtr) -> ApiResult {
        use super::pm_hook::ChainThen;
        match result {
            ApiResult::CallChain(mut chain) => {
                match chain.then {
                    ChainThen::LoadModule { hmod, .. } => chain.then = ChainThen::LoadModule { hmod, phmod },
                    // The terminations of a load that failed: no handle.
                    _ => self.give_module_handle(phmod, 0),
                }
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
            // The C++ unwinder's calls (ADR-0207, round nine follow-ups):
            // answered in `vcpu.rs`, which holds the thread's calls into
            // the program, and returned there over 8 bytes.
            r @ ApiResult::CallbackFrames(_) => WeCallEnd::Result(r),
            r @ (ApiResult::Callback { .. } | ApiResult::WmCreateCallback { .. } | ApiResult::MinMaxFrame { .. }
                 | ApiResult::DlgRunLoop { .. } | ApiResult::DestroyWindows { .. }) => WeCallEnd::Result(r),
            _ => {
                warn!("[VCPU {vcpu_id}] WE call {ordinal} asked for a 32-bit-only call (a DLL's, an exception handler's)");
                self.end_by_trap();
                WeCallEnd::End(ThreadEnd::Process)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    /// A call's room for an answer in the area reaches the handler as long
    /// as its copy is; below 4 GB it is the program's own number.
    #[test]
    fn a_room_in_the_area_is_told_as_its_copy() {
        use super::super::guest_ptr::THROUGH_LOW_MAX;
        let l = crate::loader::Loader::new_mock();
        l.shared.we_program.store(true, Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let mut at = 0u64;
        assert_eq!(l.ext_alloc_mem(0x40_0000, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { at = v; true }), NO_ERROR);
        let title = super::super::we_calls::WE_CALLS.iter().find(|c| c.name == "WinQueryTaskTitle").expect("a WE call");
        // (sid, pszTitle, cbTitle)
        let (raw, spans) = l.we_sized_spans(title, [0, at, 0x40_0000, 0, 0, 0], &|_| None).expect("a pointer in the area");
        assert_eq!(raw[2], u64::from(THROUGH_LOW_MAX));
        assert!(matches!(spans[..], [(1, Some(Span::Bytes { len: THROUGH_LOW_MAX, written: true }))]));
        assert!(l.we_sized_spans(title, [0, 0x2000, 0x40_0000, 0, 0, 0], &|_| None).is_none());
    }

    /// The memory calls with 64-bit sizes (ADR-0210 addendum 2026-12-20):
    /// a block where `DosAllocMem`'s flags put it, 4 GB and more in the
    /// area alone, sizes and places read and written whole.
    #[test]
    fn the_memory_calls_with_64_bit_sizes_place_blocks_as_dosallocmem_does() {
        const GB: u64 = 1 << 30;
        let l = crate::loader::Loader::new_mock();
        l.shared.we_program.store(true, Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let (place, pcb, pflag) = (0x9000u64, 0x9010u64, 0x9020u64);
        let rw = PAG_READ | PAG_WRITE;
        let alloc = |cb: u64, flag: u32| {
            l.guest_write::<u64>(place as u32, 0).unwrap();
            l.guest_write::<u64>(pcb as u32, cb).unwrap();
            let rc = l.we_wide_memory_call("WrpAllocMem", [place, pcb, u64::from(flag)]);
            (rc, l.guest_read::<u64>(place as u32).unwrap(), l.guest_read::<u64>(pcb as u32).unwrap())
        };
        let set = |pb: u64, cb: u64, flag: u32| {
            l.guest_write::<u64>(pcb as u32, cb).unwrap();
            l.we_wide_memory_call("WrpSetMem", [pb, pcb, u64::from(flag)])
        };
        let query = |pb: u64, cb: u64| {
            l.guest_write::<u64>(pcb as u32, cb).unwrap();
            let rc = l.we_wide_memory_call("WrpQueryMem", [pb, pcb, pflag]);
            (rc, l.guest_read::<u64>(pcb as u32).unwrap(), l.guest_read::<u32>(pflag as u32).unwrap())
        };
        // Each place DosAllocMem has, the size given written back.
        let (rc, low, got) = alloc(0x1801, rw | PAG_COMMIT);
        assert!(rc == NO_ERROR && low != 0 && low < 1 << 32 && got == 0x2000, "below 4 GB: {rc} {low:#x} {got:#x}");
        let (rc, window, _) = alloc(0x1000, rw | PAG_COMMIT | OBJ_ANY);
        assert!(rc == NO_ERROR && (WE_HIGH_BASE..WE_EXT_AREA).contains(&window), "the pool's window: {window:#x}");
        // 4 GB and more: the area alone, by its flag or by OBJ_ANY.
        assert_eq!(alloc(4 * GB, rw).0, ERROR_NOT_ENOUGH_MEMORY, "below 4 GB there is no room");
        assert_eq!(alloc(4 * GB, rw | OBJ_ANY | OBJ_TILE).0, ERROR_NOT_ENOUGH_MEMORY, "nor for a tiled block");
        for flag in [OBJ_ANY, OBJ_ANY | OBJ_TILE] {
            assert_eq!(alloc(4 * GB, flag).0, ERROR_INVALID_PARAMETER, "no access asked for: {flag:#x}");
        }
        let (rc, any, got) = alloc(4 * GB + 1, rw | OBJ_ANY);
        assert!(rc == NO_ERROR && any >= WE_EXT_AREA && got == 4 * GB + 0x1000, "OBJ_ANY: {rc} {any:#x} {got:#x}");
        assert_eq!(l.we_memory_call("DosFreeMem", [any, 0, 0]), Some(NO_ERROR));
        let (rc, big, got) = alloc(6 * GB + 5, rw | WRP_OBJ_AREA);
        assert!(rc == NO_ERROR && big >= WE_EXT_AREA && got == 6 * GB + 0x1000, "{rc} {big:#x} {got:#x}");
        assert_eq!(alloc(6 * GB, rw | WRP_OBJ_AREA | OBJ_TILE).0, ERROR_INVALID_PARAMETER);
        assert_eq!(alloc(0, rw | WRP_OBJ_AREA).0, ERROR_INVALID_PARAMETER);
        let (rc, _, kept) = alloc(u64::MAX, rw | WRP_OBJ_AREA);
        assert_eq!((rc, kept), (ERROR_NOT_ENOUGH_MEMORY, u64::MAX), "no size the area holds; the size left as it was");
        // The whole run at 64 bits; pages committed at both ends.
        assert_eq!(query(big, u64::MAX), (NO_ERROR, 6 * GB + 0x1000, rw | PAG_BASE));
        assert_eq!(set(big, 0x1000, rw | PAG_COMMIT), NO_ERROR);
        assert_eq!(set(big + 6 * GB, 0x1000, rw | PAG_COMMIT), NO_ERROR);
        assert_eq!(query(big + 0x1000, u64::MAX), (NO_ERROR, 6 * GB - 0x1000, rw), "the reserved run between");
        assert_eq!(query(big + 6 * GB, 0x10), (NO_ERROR, 0x1000, rw | PAG_COMMIT));
        assert_eq!(set(big, 7 * GB, PAG_READ), ERROR_CROSSES_OBJECT_BOUNDARY, "past the block");
        // Blocks elsewhere, as the 32-bit calls take them.
        assert_eq!(query(low, 0x10000), (NO_ERROR, 0x2000, rw | PAG_COMMIT | PAG_BASE));
        assert_eq!(set(low, 0x1000, PAG_READ), NO_ERROR);
        assert_eq!(query(low, 0x10000).1, 0x1000, "its first page alone read-only now");
        assert_eq!(set(low, 5 * GB, PAG_READ), ERROR_CROSSES_OBJECT_BOUNDARY, "no block below 4 GB is that long");
        assert_eq!(query(window, 0x1000), (NO_ERROR, 0x1000, rw | PAG_COMMIT | PAG_BASE));
        assert_eq!(set(window, 0x1000, PAG_READ), NO_ERROR);
        // Addresses and places that are no memory.
        assert_eq!(set(0x7000_0000_0000, 0x1000, PAG_READ), ERROR_INVALID_ADDRESS);
        assert_eq!(query(0x7000_0000_0000, 0x1000).0, ERROR_INVALID_ADDRESS);
        assert_eq!(query(big, 0).0, ERROR_INVALID_PARAMETER);
        assert_eq!(l.we_wide_memory_call("WrpAllocMem", [place, 0x7000_0000_0000, u64::from(rw)]), ERROR_INVALID_PARAMETER);
        assert_eq!(l.we_wide_memory_call("WrpQueryMem", [big, pcb, 0x7000_0000_0000]), ERROR_INVALID_PARAMETER);
        l.guest_write::<u64>(pcb as u32, 0x1000).unwrap();
        assert_eq!(l.we_wide_memory_call("WrpAllocMem", [0x7000_0000_0000, pcb, u64::from(rw | WRP_OBJ_AREA)]), ERROR_INVALID_PARAMETER);
        // Freed by DosFreeMem.
        assert_eq!(l.we_memory_call("DosFreeMem", [big, 0, 0]), Some(NO_ERROR));
        assert_eq!(query(big, 0x1000).2, PAG_FREE);
        for name in WIDE_MEMORY_CALLS {
            assert_eq!(route(WE_CALLS.iter().find(|c| c.module == "WARPINE" && c.name == *name).expect("a row").ordinal), Route::Memory, "{name}");
        }
    }

    /// `OBJ_ANY` is the pool, and the reservation area when the pool has
    /// no room (ADR-0213 addendum 2026-12-22); `WRP_OBJ_AREA` is the area
    /// alone.
    #[test]
    fn obj_any_goes_on_in_the_area_when_the_pool_is_full() {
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
        // The pool filled: what does not fit goes on in the area, but for
        // a tiled block; what fits is still the pool's.
        while l.shared.pool_mgr.lock_or_recover().alloc(0x1000_0000).is_some() {}
        let (rc, at) = alloc(0x1000_0000, rw | OBJ_ANY);
        assert!(rc == Some(NO_ERROR) && at >= WE_EXT_AREA, "{rc:?} at {at:#x}");
        assert_eq!(alloc(0x1000_0000, rw | OBJ_ANY | OBJ_TILE), (Some(ERROR_NOT_ENOUGH_MEMORY), 0), "a tiled block");
        let (rc, at) = alloc(0x1000, rw | OBJ_ANY);
        assert!(rc == Some(NO_ERROR) && window.contains(&at), "{rc:?} at {at:#x}");
        // Neither has room: more committed than the area has frames.
        assert_eq!(alloc(WE_EXT_SIZE + 0x1000, rw | PAG_COMMIT | OBJ_ANY), (Some(ERROR_NOT_ENOUGH_MEMORY), 0), "nowhere");
        // Bad flags are refused, not taken for a lack of room.
        assert_eq!(alloc(0x1000_0000, OBJ_ANY), (Some(ERROR_INVALID_PARAMETER), 0), "no access asked for");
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
        // The test mode: OBJ_ANY is the area, but for a tiled block.
        l.shared.we_area_first.store(true, Ordering::Release);
        let (rc, at) = alloc(0x10000, rw | OBJ_ANY);
        assert!(rc == Some(NO_ERROR) && at >= WE_EXT_AREA, "area first: {at:#x}");
        let (rc, at) = alloc(0x10000, rw | OBJ_ANY | OBJ_TILE);
        assert!(rc == Some(NO_ERROR) && window.contains(&at), "area first, tiled: {at:#x}");
    }

    /// A process with the pool and no area (the review of round
    /// thirty-three): `WrpAllocMem` with `OBJ_ANY` names its block at the
    /// pool's window, as `DosAllocMem` does, not at the pool's own
    /// guest-physical address, which the program has no memory at. The
    /// size's place and the block's must lie apart.
    #[test]
    fn wrpallocmem_names_a_pool_block_at_its_window_without_an_area() {
        let l = crate::loader::Loader::new_mock();
        l.shared.we_program.store(true, Ordering::Relaxed);
        assert!(l.enable_we_high_memory(crate::loader::paging::HighMemory::Pool));
        let (place, pcb) = (0x9000u64, 0x9010u64);
        let flag = u64::from(PAG_READ | PAG_WRITE | PAG_COMMIT | OBJ_ANY);
        l.guest_write::<u64>(place as u32, 0).unwrap();
        l.guest_write::<u64>(pcb as u32, 0x1000).unwrap();
        assert_eq!(l.we_wide_memory_call("WrpAllocMem", [place, pcb, flag]), NO_ERROR);
        let va = l.guest_read::<u64>(place as u32).unwrap();
        assert!(va >= WE_HIGH_BASE && l.we_lower(va).is_some(), "at the window: {va:#x}");
        // Written, changed, asked about and freed by that address.
        assert!(l.we_write_u64(va, 0x1122_3344_5566_7788).is_some());
        assert_eq!(l.we_read_u64(va), Some(0x1122_3344_5566_7788));
        assert_eq!(l.we_wide_memory_call("WrpSetMem", [va, pcb, u64::from(PAG_READ)]), NO_ERROR);
        l.guest_write::<u64>(pcb as u32, u64::MAX).unwrap();
        assert_eq!(l.we_wide_memory_call("WrpQueryMem", [va, pcb, 0x9020]), NO_ERROR);
        assert_eq!((l.guest_read::<u64>(pcb as u32), l.guest_read::<u32>(0x9020)), (Some(0x1000), Some(PAG_COMMIT | PAG_READ | PAG_BASE)));
        assert_eq!(l.dos_free_mem(l.we_lower(va).unwrap()), NO_ERROR);
        // One place for both: refused, no block made.
        l.guest_write::<u64>(place as u32, 0x1000).unwrap();
        for (a, b) in [(place, place), (place, place + 4), (place + 7, place)] {
            assert_eq!(l.we_wide_memory_call("WrpAllocMem", [a, b, flag]), ERROR_INVALID_PARAMETER, "{a:#x} {b:#x}");
        }
        assert_eq!(l.guest_read::<u64>(place as u32), Some(0x1000));
        // What the pool has no room for: no area to go on in, below 4 GB
        // of size or past it, by either call.
        l.guest_write::<u64>(place as u32, 0).unwrap();
        for cb in [0xF000_0000u64, 5 << 30] {
            l.guest_write::<u64>(pcb as u32, cb).unwrap();
            assert_eq!(l.we_wide_memory_call("WrpAllocMem", [place, pcb, u64::from(PAG_READ | OBJ_ANY)]), ERROR_NOT_ENOUGH_MEMORY, "{cb:#x}");
        }
        assert_eq!(l.we_memory_call("DosAllocMem", [place, 0xF000_0000, u64::from(PAG_READ | OBJ_ANY)]), None, "left to the row");
        assert_eq!(l.guest_read::<u64>(place as u32), Some(0));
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
        assert_eq!(route(VULKAN_BASE + 1), Route::Vulkan);
        assert_eq!(route(OPENGL_BASE + 1), Route::OpenGl);
        assert_eq!([route(EGL_BASE + 1), route(GLESV2_BASE + 1), route(GLESV2_BASE - 1)], [Route::Egl, Route::Egl, Route::Unavailable]);
        assert_eq!([route(LIBUNI_BASE + 1), route(LIBUNI_BASE + 1000)], [Route::LibUni, Route::Unavailable]);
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
        assert_eq!([route(WARPINE_BASE + 33), route(0xFFFF_0000)], [Route::Retired, Route::Unavailable]);
    }

    /// What the calls take of memory past 4 GB, counted (ADR-0213 addendum
    /// 2026-12-19): the measure of the work left, pinned so a change in it
    /// is a decision. `Partly` may only shrink (`PARTLY`): a call that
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

    /// The calls whose message parameters are values by decision
    /// (`VALUE_MPARAM_CALLS`) have no pointer besides, and hold a value
    /// past 32 bits off as any narrow value.
    #[test]
    fn value_message_parameters_are_held_to_32_bits() {
        for &(module, name) in VALUE_MPARAM_CALLS {
            let row = WE_CALLS.iter().find(|c| (c.module, c.name) == (module, name)).expect("a row");
            assert!(row.mparams != 0 && row.null_only | row.pointer_outs == 0 && super::super::we_sized::covered(row) == row.pointers, "{name}");
            assert_eq!(reach(row), Reach::Whole);
            let mut registers = [0u64; REGISTER_ARGS];
            let k = row.mparams.trailing_zeros() as usize;
            registers[k] = 0x80_0000_1000;
            assert_eq!(narrow_values_fit(usize::from(row.args), row.narrow_values | row.mparams, registers, |_| None),
                       Err(ArgError::PointerAbove4Gb(k)));
        }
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

        // A SOM size past 32 bits, or one that reads as an address of the
        // pool or its window, is no memory for it: SOMError's code, the
        // default routine ending the program (round forty-one).
        use crate::loader::som::SOMERROR_OUT_OF_MEMORY;
        for size in [0x4000_0000, WE_HIGH_BASE + 48, at, u64::MAX] {
            for (name, args) in [("WrpSomMalloc", [size, 0]), ("WrpSomCalloc", [size, 1]), ("WrpSomCalloc", [1, size]), ("WrpSomRealloc", [0, size])] {
                let (entry, call) = find("SOM", name);
                let r = l.we_registry_from(&mut vcpu, 0, entry, call, [args[0], args[1], 0, 0, 0, 0], &|_| None);
                assert!(matches!(r, ApiResult::ExitProcess(SOMERROR_OUT_OF_MEMORY)), "{name} {size:#x}");
            }
        }
        // A module handle that is none of the kernel's, whatever its low half.
        let (entry, call) = find("SOM", "WrpSomDeleteModule");
        for token in [0x4000_1000, 0x12_3456_7890, WE_HIGH_BASE + 0x1000, at] {
            let r = l.we_registry_from(&mut vcpu, 0, entry, call, [token, 0, 0, 0, 0, 0], &|_| None);
            assert!(matches!(r, ApiResult::Normal(ERROR_INVALID_HANDLE)), "{token:#x}");
        }

        // Every row of the list is a value of a SOM call, not a pointer.
        for &(module, name, k) in SATURATED_VALUES {
            let (_, call) = find(module, name);
            assert!(k < usize::from(call.args) && k < REGISTER_ARGS && call.pointers & (1 << k) == 0, "{name}'s argument {k}");
        }

        // WinFreeFileDlgList(papsz): a list is memory Warpine gave; one in
        // the area is none of them, by the handler's own answer.
        let (entry, call) = find("PMCTLS", "WinFreeFileDlgList");
        assert!(matches!(l.we_registry_from(&mut vcpu, 0, entry, call, [at, 0, 0, 0, 0, 0], &|_| None), ApiResult::Normal(0)));
        // A structure the handler reads at the program's width is its
        // stand-in for the handler.
        let (registers, far) = l.we_struct_places("WinFileDlg", struct_args("PMCTLS", "WinFileDlg"), [1, 1, at + 8, 0, 0, 0], &|_| None);
        assert!(far.is_empty());
        assert_eq!(l.alias_address(registers[2] as u32), Some(at + 8));
        // ... which the dialogs' helpers follow: a FILEDLG there is
        // narrowed for the dialog and widened back.
        use crate::loader::we_structs::{FILEDLG, FILEDLG_FQ_FILENAME_64};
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

    use super::*;

    /// How a refused call answers (ADR-0188 addendum 7): PM calls
    /// returning a value fail with 0 and the PM error, calls returning an
    /// error code (in PM's modules too) with ERROR_INVALID_PARAMETER.
    #[test]
    fn refused_calls_answer_as_their_module_fails() {
        let call = |module: &str, name: &str| WE_CALLS.iter().find(|c| c.module == module && c.name == name)
            .unwrap_or_else(|| panic!("{name} has a row"));
        let row = |module: &str, name: &str| call(module, name).refused;
        for (module, name) in [("HELPMGR", "WinCreateHelpInstance"), ("PMWIN", "WinQueryWindowText"), ("PMGPI", "GpiCreatePS"),
                               ("PMSHAPI", "PrfQueryProfileString"), ("PMDRAG", "DrgAllocDraginfo"), ("PMWP", "WinCreateObject")] {
            assert_eq!(row(module, name), WeRefused::PmFailure, "{name}");
        }
        for (module, name) in [("DOSCALLS", "DosWrite"), ("PMWIN", "WinWaitEventSem"), ("PMSPL", "SplEnumQueue"),
                               ("VIOCALLS", "VioWrtTTY")] {
            assert_eq!(row(module, name), WeRefused::Code, "{name}");
        }
        let l = super::super::Loader::new_mock();
        // A call that fails with -1 or -255 does so refused too: 0 is an
        // answer of its own.
        for (name, value) in [("GpiQueryPel", -1i32), ("GpiQueryFonts", -1), ("GpiQueryColor", -255)] {
            assert!(matches!(l.we_refused(1, call("PMGPI", name), Refusal::Arguments), ApiResult::Normal(v) if v == value as u32), "{name}");
        }
        assert!(matches!(l.we_refused(1, call("PMGPI", "GpiCreatePS"), Refusal::Arguments), ApiResult::Normal(0)));
        assert_eq!(l.shared.pm_errors.take(1) & 0xFFFF, PMERR_INVALID_PARAMETERS, "the thread's PM error");
        assert!(matches!(l.we_refused(1, call("PMGPI", "GpiCreatePS"), Refusal::NoMemory), ApiResult::Normal(0)));
        assert_eq!(l.shared.pm_errors.take(1) & 0xFFFF, PMERR_INSUFFICIENT_MEMORY);
        assert!(matches!(l.we_refused(1, call("DOSCALLS", "DosWrite"), Refusal::Arguments), ApiResult::Normal(ERROR_INVALID_PARAMETER)));
        assert!(matches!(l.we_refused(1, call("DOSCALLS", "DosWrite"), Refusal::NoMemory), ApiResult::Normal(ERROR_NOT_ENOUGH_MEMORY)));
        // A pointer result: NULL, not a code read as an address.
        // The copies' code says which (round forty).
        assert_eq!((Refusal::of_copying(ERROR_NOT_ENOUGH_MEMORY), Refusal::of_copying(ERROR_INVALID_PARAMETER)), (Refusal::NoMemory, Refusal::Arguments));
        let pointer = WE_CALLS.iter().find(|c| c.refused == WeRefused::Code && c.result == WeResult::Pointer).expect("SOM's");
        for why in [Refusal::Arguments, Refusal::NoMemory] {
            assert!(matches!(l.we_refused(1, pointer, why), ApiResult::Normal(0)));
        }
        let pointers = WE_CALLS.iter().filter(|c| c.refused == WeRefused::Code && c.result == WeResult::Pointer).count();
        assert_eq!(pointers, 59, "SOM's calls giving pointers");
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
            match l.we_pm_from(TID, relative, row, registers, &|_| None) { (ApiResult::Normal(v), None) => v, other => panic!("{other:?}") }
        };
        // A 4 x 2 bitmap of 24 bits a pel: its header across a page's end,
        // its bits and their format in the area too.
        let (header, info, bits) = (at + 0xFF8, at + 0x1100, at + 0x1FF0);
        let mut h = Vec::new();
        for word in [16u32, 4, 2, 1 | 24 << 16] { h.extend(word.to_le_bytes()); }
        put(header, &h);
        put(info, &h);
        put(bits, &[0x40; 24]);
        let hps = u64::from(l.shared.window_mgr.lock_or_recover().create_ps(0));
        let hbm = call("GpiCreateBitmap", &[hps, header, u64::from(CBM_INIT), bits, info]);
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

    /// ADR-0214, code review 2026-12-21: a handle comes back from the
    /// call boundary as it was set, whatever it reads as: one past 32
    /// bits, and one of 32 bits that reads as a pool address (never
    /// raised to the window's). A result noted for one call is not the
    /// next call's.
    #[test]
    fn a_kept_value_returns_from_the_boundary_as_it_was_set() {
        use crate::loader::constants::{HM_QUERY, HM_SET_USERDATA, LIT_END, LM_INSERTITEM, LM_QUERYITEMCOUNT, LM_QUERYITEMHANDLE, LM_SETITEMHANDLE, WE_POOL_BASE};
        const HMQW_USERDATA: u64 = 0xF3;
        const TID: u32 = 1;
        let l = crate::loader::Loader::new_mock();
        l.shared.we_program.store(true, Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let call = |name: &str, a: &[u64]| {
            let ordinal = WE_CALLS.iter().find(|c| c.module == "PMWIN" && c.name == name).unwrap_or_else(|| panic!("{name}")).ordinal;
            let (_, relative, row) = we_pm(ordinal).unwrap_or_else(|| panic!("{name} is a PM call"));
            let mut registers = [0u64; REGISTER_ARGS];
            for (r, &v) in registers.iter_mut().zip(a) { *r = v; }
            l.we_pm_from(TID, relative, row, registers, &|_| None)
        };
        let list = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(TID, hmq);
            let frame = wm.create_window("WC_FRAME".to_string(), HWND_DESKTOP, hmq);
            wm.create_window("WC_LISTBOX".to_string(), frame, hmq)
        };
        let text = 0x0010_0000u32;
        l.guest_write_bytes(text, b"one\0").unwrap();
        assert!(matches!(call("WinSendMsg", &[u64::from(list), u64::from(LM_INSERTITEM), u64::from(LIT_END), u64::from(text)]), (ApiResult::Normal(0), None)));
        // `(MPARAM)LIT_END`, widened with its sign.
        assert!(matches!(call("WinSendMsg", &[u64::from(list), u64::from(LM_INSERTITEM), -1i64 as u64, u64::from(text)]), (ApiResult::Normal(1), None)));
        let pool = u64::from(WE_POOL_BASE) + 0x1000;
        assert_ne!(l.we_raise(pool as u32), pool, "a pointer result of this value would be raised");
        for handle in [pool, 0xFEDC_BA98_7654_3210, WE_HIGH_BASE + 0x2000, 7] {
            assert!(matches!(call("WinSendMsg", &[u64::from(list), u64::from(LM_SETITEMHANDLE), 0, handle]), (ApiResult::Normal(1), None)), "{handle:#x}");
            match call("WinSendMsg", &[u64::from(list), u64::from(LM_QUERYITEMHANDLE), 0, 0]) {
                (ApiResult::Normal(low), Some(whole)) => assert_eq!((low, whole), (handle as u32, handle)),
                other => panic!("{handle:#x}: {other:?}"),
            }
            // The next call's result is its own.
            assert!(matches!(call("WinSendMsg", &[u64::from(list), u64::from(LM_QUERYITEMCOUNT), 0, 0]), (ApiResult::Normal(2), None)));
        }
        // A help instance's user data, too.
        let help = crate::loader::helpmgr::tests::an_instance(&l);
        assert_ne!(help, 0);
        for data in [pool, 0xFEDC_BA98_7654_3210] {
            assert!(matches!(call("WinSendMsg", &[u64::from(help), u64::from(HM_SET_USERDATA), 0, data]), (ApiResult::Normal(1), None)), "{data:#x}");
            match call("WinSendMsg", &[u64::from(help), u64::from(HM_QUERY), HMQW_USERDATA << 16, 0]) {
                (ApiResult::Normal(low), Some(whole)) => assert_eq!((low, whole), (data as u32, data)),
                other => panic!("{data:#x}: {other:?}"),
            }
        }
        // Sent to its help window or the viewer in it, it is as whole.
        let (win, view) = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let hmq = wm.thread_queue(TID).unwrap();
            let win = wm.create_window("WC_FRAME".to_string(), HWND_DESKTOP, hmq);
            (win, wm.create_window(crate::loader::pm_helpview::HELP_VIEW_CLASS.to_string(), win, hmq))
        };
        assert_eq!(l.value_mparams(win, HM_SET_USERDATA, 0, 0xFEDC_BA98_7654_3210), 0, "a frame that is none");
        assert_eq!(l.value_mparams(view, HM_SET_USERDATA, 0, 0xFEDC_BA98_7654_3210), 0b10);
        crate::loader::helpmgr::tests::with_help_window(&l, help, win);
        assert_eq!(l.value_mparams(win, HM_SET_USERDATA, 0, 0xFEDC_BA98_7654_3210), 0b10);
        // A posted query's note is dropped: a later taker gets its own.
        note_whole_result(0x1_0000_0005);
        drop_whole_result();
        assert_eq!(take_whole_result(5), 5);
    }

    /// Code review 2026-12-21: a WE subclass passes a message on to the
    /// built-in classes' procedure (`WrpBuiltinWindowProc`), which keeps
    /// a handle whole and gives it back whole, as an unsubclassed list
    /// does through `WinSendMsg`.
    #[test]
    fn the_builtin_procedure_keeps_a_subclassed_controls_value_whole() {
        use crate::loader::constants::{LIT_END, LM_INSERTITEM, LM_QUERYITEMHANDLE, LM_SETITEMHANDLE, WE_POOL_BASE};
        use crate::loader::vm_backend::mock::MockVcpu;
        let l = crate::loader::Loader::new_mock();
        l.shared.we_program.store(true, Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let mut vcpu = MockVcpu::new();
        let (entry, call) = WE_CALLS.iter().find(|c| c.name == "WrpBuiltinWindowProc").and_then(|c| we_call(c.ordinal)).expect("a row");
        let list = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            let frame = wm.create_window("WC_FRAME".to_string(), HWND_DESKTOP, hmq);
            wm.create_window("WC_LISTBOX".to_string(), frame, hmq)
        };
        let text = 0x0010_0000u32;
        l.guest_write_bytes(text, b"one\0").unwrap();
        let mut send = |msg: u32, mp1: u64, mp2: u64| {
            let r = l.we_registry_from(&mut vcpu, 0, entry, call, [u64::from(list), u64::from(msg), mp1, mp2, 0, 0], &|_| None);
            (r, KEPT_RESULT.with(std::cell::Cell::take))
        };
        assert!(matches!(send(LM_INSERTITEM, u64::from(LIT_END), u64::from(text)), (ApiResult::Normal(0), None)));
        for handle in [WE_HIGH_BASE + 0x2000, 0x80_0000_4000, 0xFEDC_BA98_7654_3210, u64::from(WE_POOL_BASE) + 0x1000] {
            assert!(matches!(send(LM_SETITEMHANDLE, 0, handle), (ApiResult::Normal(1), None)), "{handle:#x}");
            match send(LM_QUERYITEMHANDLE, 0, 0) {
                (ApiResult::Normal(low), Some(whole)) => assert_eq!((low, whole), (handle as u32, handle)),
                other => panic!("{handle:#x}: {other:?}"),
            }
        }
        // An index past 32 bits is still no value.
        assert!(matches!(send(LM_SETITEMHANDLE, 0xFEDC_BA98_7654_3210, 1), (ApiResult::Normal(0), None)));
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
            l.we_pm_from(TID, relative, row, registers, &|_| None)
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
        // the queue; one taken out to be sent by itself is a step with
        // the parameters whole, so the control reads the memory where it
        // is (round thirty-four; it was a step of words, no memory).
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
        assert_eq!(chain.steps.front(), Some(&crate::loader::pm_hook::CallStep::BuiltinWhole { hwnd: list, msg: LM_INSERTITEM, mp1: u64::from(LIT_END), mp2: text }));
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
            l.we_pm_from(TID, relative, row, registers, &|i| rest.get(i).copied())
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
        assert_eq!(l.window_params_done(0, block, ask, 1), 7);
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

    /// The calls with one `LONGLONG` by value.
    const WIDE_VALUE_CALLS: &[&str] = &["DosOpenL", "DosProtectOpenL", "DosProtectSetFilePtrL", "DosProtectSetFileSizeL", "DosSetFilePtrL", "DosSetFileSizeL"];

    /// A row's values are 32 bits wide, so a call with a `LONGLONG` by
    /// value goes the native way, which takes it whole: the calls that
    /// have fewer arguments than a 32-bit program's stack has words.
    #[test]
    fn calls_with_a_64_bit_value_go_natively() {
        let mut wide: Vec<&str> = WE_CALLS.iter()
            .filter(|c| crate::loader::constants::module_base(c.module).and_then(|base| api_registry::find(base + api_registry::find_by_module_and_name(c.module, c.name)?))
                .is_some_and(|e| c.module == "DOSCALLS" && c.args < e.argc))
            .map(|c| c.name).collect();
        for name in &wide { assert_eq!(route(api_registry::find_by_module_and_name("DOSCALLS", name).expect("a call")), Route::Native, "{name}"); }
        wide.sort_unstable();
        assert_eq!(wide, WIDE_VALUE_CALLS);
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
            // A LONGLONG by value is one register here, two words on a
            // 32-bit program's stack (`gen_api`'s WIDE_VALUE_CALLS).
            let wide = u8::from(WIDE_VALUE_CALLS.contains(&n.name));
            assert!(usize::from(call.args) <= super::super::we_native::NATIVE_ARGS && call.args + wide == entry.argc, "{}", n.name);
            assert!(!LOWERED_MPARAM_CALLS.contains(&(n.module, n.name)), "{}", n.name);
            assert!(TABLE_CALLS.iter().all(|t| t.name != n.name), "{}: no table of strings", n.name);
        }
    }

    /// ADR-0213 stage 6: the boundary copies nothing by a row's marks any
    /// more. Every string of a PMWIN or PMGPI row is one its handler
    /// takes where it is, or one `we_sized.rs` gives a length.
    #[test]
    fn no_pm_string_is_left_to_the_rows_marks() {
        for row in WE_CALLS.iter().filter(|c| matches!(c.module, "PMWIN" | "PMGPI")) {
            let taken = crate::loader::we_pm::whole(row.module, row.name) | crate::loader::we_sized::covered(row);
            assert_eq!(row.strings & row.pointers & !taken, 0, "{}.{}", row.module, row.name);
        }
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
        let whole = l.shared.pool_mgr.lock_or_recover().alloc(WE_POOL_ALLOC_END - WE_POOL_BASE).expect("the whole pool");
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
        l.shared.pool_mgr.lock_or_recover().free(whole);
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
            assert_eq!(entry.argc, c.args + u8::from(WIDE_VALUE_CALLS.contains(&c.name)), "{}'s argc", c.name);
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
            // It shows the vCPU's registers, and takes its arguments
            // from the boundary.
            if name == "DosDumpProcess" { continue; }
            assert!(!WE_CALLS.iter().any(|c| c.name == name), "{name} reads the vCPU");
            found += 1;
        }
        assert!(found >= 6, "the handlers that read the vCPU are found ({found})");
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
