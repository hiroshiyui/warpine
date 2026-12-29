// SPDX-License-Identifier: GPL-3.0-or-later
//
// The structures a WE call converts (ADR-0180 addendum, ADR-0213 stage
// 6): which argument of which call is a structure laid out otherwise at
// 64 bits (`STRUCT_CALLS`), what its pointers name (`POINTEES`), and the
// loader's side of the conversion: the 32-bit copy a handler takes
// (`we_struct_call`), wherever the program's structure lies
// (`we_struct_places`), and its way back (`we_release_kept`). The layouts
// and the conversion itself, which need no loader, are `we_structs.rs`;
// the call boundary is `we_exec.rs`.

use tracing::debug;

use super::guest_ptr::GuestPtr;
use super::mutex_ext::MutexExt;
use super::we_args::{MAX_ARGS, REGISTER_ARGS};
use super::we_exec::{noted_qmsg_mparams, Refusal, StackArgs};
use super::we_structs::{narrow, widen_back, Layout, Member, WideStruct, CLASSINFO, FILEDLG_FQ_FILENAME_64, HELPINIT, ICONINFO,
                        ICONINFO_CB_ICON_DATA_64, ICONINFO_FILE_NAME_64, ICONINFO_FORMAT_64, ICONINFO_ICON_DATA_64, POLYGON, STD_DLG_PROC_64, PRFPROFILE, PROGDETAILS, PSZ_ITEM, PSZ_LIST, QMSG, QMSG_MP1_64, VIOMODEINFO, VIOPHYSBUF, WIDE};
use super::ApiResult;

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
pub(super) type StructPlaces = ([u64; REGISTER_ARGS], Vec<(usize, u64)>);

/// A structure argument of a call: argument `arg` points at one (or, with
/// `count`, as many as that argument says) laid out as `layout`; `back`:
/// the call writes into it, so its members but the pointers are copied
/// back after; `levels`: only when argument `.0` (an information level)
/// is one of `.1` (a buffer that is an `EAOP2` at those levels alone).
#[derive(Debug)]
pub(super) struct StructArg {
    pub(super) arg: usize,
    pub(super) layout: &'static Layout,
    pub(super) count: Option<usize>,
    pub(super) back: bool,
    pub(super) levels: Option<(usize, &'static [u32])>,
}

/// The calls whose structures WE programs pass laid out for 64-bit code
/// (ADR-0180 addendum, robustness part 11): converted into a 32-bit copy
/// in a Warpine allocation for the handler, where the generated table allowed them only NULL.
pub(super) static STRUCT_CALLS: &[(&str, &str, &[StructArg])] = &[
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
    ("PMGPI", "GpiCreatePolygonRegion", &[StructArg { arg: 2, layout: &POLYGON, count: Some(1), back: false, levels: None }]),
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
    // A file's icon (round twenty-nine): read only.
    ("PMWP", "WinSetFileIcon", &[StructArg { arg: 1, layout: &ICONINFO, count: None, back: false, levels: None }]),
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
    // The icon file's name, and the icon's bytes by `cbIconData`.
    // Each only for the format that uses it (`we_struct_pointees`).
    (&ICONINFO, ICONINFO_FILE_NAME_64, Pointee::Text),
    (&ICONINFO, ICONINFO_ICON_DATA_64, Pointee::Counted { count_at64: ICONINFO_CB_ICON_DATA_64, unit: 1 }),
];

/// Whether every pointer a structure of `layout` holds may name memory
/// anywhere.
pub(super) fn pointees_whole(layout: &Layout) -> bool {
    layout.members.iter().all(|m| match *m {
        Member::Pointer { at64, .. } | Member::PointerOrResource { at64, .. } => POINTEES.iter().any(|p| std::ptr::eq(p.0, layout) && p.1 == at64),
        _ => true,
    })
}

/// The calls whose structure is memory Warpine gave, which is never in
/// the reservation area: an address there is no memory to them.
const NOT_WARPINES_THERE: &[&str] = &["DrgFreeDragtransfer", "DrgPostTransferMsg", "DrgSendTransferMsg", "WinFreeFileDlgList"];

/// Structures one argument converts, at most (`DosListIO`'s entries).
const MAX_STRUCTS: u32 = 1024;
/// DEVOPENSTRUC's fields (`pszLogAddress` … `pszQueueProcParams`): the most
/// `PSZ`s a `DevOpenDC` / `SplQmOpen` open data is read for.
const DEVOPENSTRUC_FIELDS: u32 = 9;

/// The structure arguments of call `module.name`, if it has any.
pub(super) fn struct_args(module: &str, name: &str) -> &'static [StructArg] {
    STRUCT_CALLS.iter().find(|(m, n, _)| *m == module && *n == name).map_or(&[], |(_, _, a)| a)
}

impl super::Loader {
    /// A WE program's 64-bit structure `w` at `at` as a 32-bit copy in a
    /// Warpine allocation a standard dialog keeps while it runs (round six
    /// W2); `None` for one that cannot be read, a pointer that is no
    /// address of the program's, or no memory. A string or list it names
    /// in the reservation area is its stand-in in the copy, which the
    /// dialog follows (`std_string`, round twenty-nine). Freed with
    /// [`Self::we_free_copy`]. `at` is
    /// the structure's address, or its stand-in for one in the
    /// reservation area (ADR-0213 stage 6), as for the two calls below.
    pub(crate) fn we_narrow_copy(&self, w: WideStruct, at: u32) -> Option<u32> {
        let there = self.alias_ptr(at);
        let image = self.read_bytes_at(there, w.layout().size64 as usize)?;
        // The dialog's procedure is code, below 4 GB, and the file list
        // is Warpine's to give: one in the area is refused, no stand-in
        // made for it (code review: a stand-in became the dialog's
        // procedure, and the program ended by a fault).
        let word = |off: u32| image.get(off as usize..off as usize + 8).and_then(|b| b.try_into().ok()).map(u64::from_le_bytes);
        let fixed: &[u32] = match w { WideStruct::FileDlg => &[STD_DLG_PROC_64, FILEDLG_FQ_FILENAME_64], _ => &[STD_DLG_PROC_64] };
        if fixed.iter().any(|&off| word(off).is_none_or(|p| self.ext_offset(p).is_some())) { return None; }
        let read = |_: u32, len: usize| image.get(..len).map(<[u8]>::to_vec);
        let bytes = narrow(&read, &|p| self.alias_lower(p), w.layout(), 0, 1)?;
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
    pub(super) fn we_struct_call(&self, call: &mut dyn FnMut([u32; MAX_ARGS]) -> ApiResult,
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
            // area (`far`, `we_struct_places`).
            let at = far.iter().find(|f| f.0 == s.arg).map_or(GuestPtr::narrow(args[s.arg]), |f| GuestPtr::wide(f.1));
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
            // What the call gives has nowhere to go: the handler is told so
            // before it acts. A message was taken from the queue and lost.
            // Help's structure is read, and only its result written.
            let len = (s.layout.size64 as usize).saturating_mul(n as usize);
            if s.back && !std::ptr::eq(s.layout, &HELPINIT) && !self.output_ok_at(at, len) {
                args[s.arg] = super::guest_ptr::NO_MEMORY;
                continue;
            }
            // Read once, whole: the pointers and counts the copies are
            // made by are the ones the handler's structure holds (code
            // review: read twice, another thread could raise a count
            // past its copy between the reads).
            let image = self.read_bytes_at(at, len);
            let read = |_: u32, len: usize| image.as_deref().and_then(|b| b.get(..len)).map(<[u8]>::to_vec);
            let placed = match self.we_struct_pointees(s, image.as_deref().unwrap_or(&[]), &mut copies, &mut taken) {
                Ok(placed) => placed,
                Err(why) => { free(&copies); return Err(why); }
            };
            // An `ICONINFO`'s pointer that is no address of the program's
            // is no memory to the handler, which reads only the one its
            // format uses (code review: garbage in the unused field, which
            // a 32-bit program's call ignores, refused the call).
            let lenient = std::ptr::eq(s.layout, &ICONINFO);
            let lower = |p: u64| placed.iter().find(|c| c.0 == p).map(|c| c.1).or_else(|| self.we_lower(p))
                .or(lenient.then_some(super::guest_ptr::NO_MEMORY));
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
        if let Some(whole) = noted_qmsg_mparams()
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
    pub(super) fn we_struct_places(&self, name: &str, structs: &[StructArg], mut registers: [u64; REGISTER_ARGS], stack: StackArgs) -> StructPlaces {
        let mut far = Vec::new();
        for s in structs {
            let value = if s.arg < REGISTER_ARGS { Some(registers[s.arg]) } else { stack(s.arg - REGISTER_ARGS) };
            let Some(va) = value.filter(|&v| self.ext_offset(v).is_some()) else { continue };
            // Read by its handler at the program's width: a stand-in,
            // which a handler that takes one there follows (the standard
            // dialogs, a help table); for any other it is no memory, as
            // it is none of Warpine's (a `DRAGTRANSFER`, a file list).
            // (No stand-in is spent on those: code review.)
            if std::ptr::eq(s.layout, &WIDE) {
                if s.arg < REGISTER_ARGS {
                    let alias = if NOT_WARPINES_THERE.contains(&name) { None } else { self.alias_lower(va) };
                    registers[s.arg] = u64::from(alias.unwrap_or(super::guest_ptr::NO_MEMORY));
                }
                continue;
            }
            if s.arg < REGISTER_ARGS { registers[s.arg] = u64::from(super::guest_ptr::NO_MEMORY); }
            far.push((s.arg, va));
        }
        (registers, far)
    }

    /// What the pointers of the structures `s` in `image` (their bytes
    /// at the 64-bit layout, read once) name in the reservation area
    /// (`POINTEES`), copied below 4 GB for the call: each such pointer
    /// with its copy's address, the copies added to `copies` to be
    /// released with the structures' (what the call wrote going back
    /// first). A pointer whose memory cannot be read, has no length, or
    /// cannot be written where the call writes it, is
    /// [`super::guest_ptr::NO_MEMORY`] for the handler, as one below 4 GB
    /// that is no memory; more than [`super::guest_ptr::THROUGH_LOW_MAX`]
    /// bytes in all refuses the call, before any of them is read.
    fn we_struct_pointees(&self, s: &StructArg, image: &[u8], copies: &mut Vec<WeKept>, taken: &mut u32) -> Result<Vec<(u64, u32)>, Refusal> {
        use super::guest_ptr::{NO_MEMORY, THROUGH_LOW_MAX};
        let mut placed: Vec<(u64, u32)> = Vec::new();
        // Each address once, as long as its longest use, written if any
        // use writes it (code review: two fields naming one address
        // shared the first one's copy, too short for the second).
        let mut wanted: Vec<(u64, Option<u32>, bool)> = Vec::new();
        for (i, one) in image.chunks_exact(s.layout.size64.max(1) as usize).enumerate() {
            for &(_, at64, kind) in POINTEES.iter().filter(|p| std::ptr::eq(p.0, s.layout)) {
                let word = |off: u32, len: usize| one.get(off as usize..(off as usize).checked_add(len)?);
                let Some(p) = word(at64, 8).and_then(|b| b.try_into().ok()).map(u64::from_le_bytes) else { continue };
                if self.ext_offset(p).is_none() { continue; }
                // An `ICONINFO`'s pointer its format does not use is not
                // read by the handler: no copy.
                if std::ptr::eq(s.layout, &ICONINFO) {
                    let format = word(ICONINFO_FORMAT_64, 4).and_then(|b| b.try_into().ok()).map(u32::from_le_bytes);
                    let used = match at64 {
                        ICONINFO_FILE_NAME_64 => super::pm_pointer::ICON_FILE,
                        _ => super::pm_pointer::ICON_DATA,
                    };
                    if format != Some(used) { continue; }
                }
                let there = GuestPtr::wide(p);
                let count = |off: u32| word(off, 4).and_then(|b| b.try_into().ok()).map(u32::from_le_bytes);
                let string = || self.whole_string_len(there);
                let (len, written) = match kind {
                    Pointee::Kept => {
                        if !placed.iter().any(|c| c.0 == p) { placed.push((p, self.alias_lower(p).unwrap_or(NO_MEMORY))); }
                        continue;
                    }
                    Pointee::Text => (string(), false),
                    Pointee::TextList => (self.we_read_strings(p, false).and_then(|b| u32::try_from(b.len()).ok()), false),
                    Pointee::Buffer { count_at64 } if s.back => (count(count_at64), true),
                    Pointee::Buffer { .. } => (string(), false),
                    Pointee::Counted { count_at64, unit } => (count(count_at64).and_then(|c| c.checked_mul(unit)), false),
                    // (The copy's own length field keeps what the program
                    // wrote: a handler that came to read driver data
                    // would have to hold it to the copy's length.)
                    Pointee::OpenData if i == DEVOPENSTRUC_PDRIV as usize => (self.read_at::<u32>(there).map(|cb| cb.clamp(4, DRIVDATA_MAX)), false),
                    Pointee::OpenData => (string(), false),
                };
                let len = len.filter(|&l| l > 0);
                match wanted.iter_mut().find(|w| w.0 == p) {
                    // No length for one use: no memory for all of them.
                    Some(w) => *w = (p, w.1.zip(len).map(|(a, b)| a.max(b)), w.2 || written),
                    None => wanted.push((p, len, written)),
                }
            }
        }
        for (p, len, written) in wanted {
            if placed.iter().any(|c| c.0 == p) { continue; }
            let there = GuestPtr::wide(p);
            let Some(len) = len else {
                placed.push((p, NO_MEMORY));
                continue;
            };
            // The bound before the read (code review: a count from the
            // program's memory was read at its full length first).
            *taken = taken.checked_add(len).filter(|&t| t <= THROUGH_LOW_MAX).ok_or(Refusal::Arguments)?;
            // What the call writes must be writable now, as a 32-bit
            // caller's buffer is checked by its handler (code review).
            let bytes = Some(()).filter(|()| !written || self.output_ok_at(there, len as usize)).and_then(|()| self.read_bytes_at(there, len as usize));
            let Some(bytes) = bytes else {
                placed.push((p, NO_MEMORY));
                continue;
            };
            let copy = self.shared.mem_mgr.lock_or_recover().alloc_kept(len).ok_or(Refusal::NoMemory)?;
            copies.push(WeKept { layout: &WIDE, at: GuestPtr::narrow(0), copy, n: 0, back: false, whole: None, whole_msg: 0, pointee: written.then_some((p, len)) });
            if self.guest_write_bytes(copy, &bytes).is_none() { return Err(Refusal::NoMemory); }
            placed.push((p, copy));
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;
    use crate::loader::constants::NO_ERROR;
    use crate::loader::we_calls::WE_CALLS;
    use crate::loader::we_exec::WeResult;

    fn low(v: u64) -> Option<u32> { u32::try_from(v).ok() }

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
        let (placed, places) = l.we_struct_places("", structs, registers, &|_| None);
        assert_eq!((placed[k], &places[..]), (u64::from(crate::loader::guest_ptr::NO_MEMORY), &[(k, far)][..]));
        registers[k] = 0x3000;
        let (placed, none) = l.we_struct_places("", structs, registers, &|_| None);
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
        // Memory the program does not have is none to the handler, which
        // took the message and lost it.
        let gone = [(k, at + 0x10_0000)];
        let result = l.we_struct_call(&mut |a| { assert_eq!(a[k], crate::loader::guest_ptr::NO_MEMORY); ApiResult::Normal(0) }, structs, args, &gone);
        assert!(matches!(result, Ok(ApiResult::Normal(0))));
    }

    /// The review of round twenty-seven: a length from the program's
    /// memory is bounded before anything is read by it; two fields
    /// naming one address share a copy as long as the longer; a buffer
    /// the call writes must be writable before the call; and no stand-in
    /// is spent on a structure that is memory only Warpine gives.
    #[test]
    fn a_structures_pointees_are_bounded_shared_and_checked() {
        use crate::loader::constants::{PAG_COMMIT, PAG_READ, PAG_WRITE};
        use crate::loader::guest_ptr::NO_MEMORY;
        let l = crate::loader::Loader::new_mock();
        l.shared.we_program.store(true, Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let (mut at, mut fixed) = (0u64, 0u64);
        assert_eq!(l.ext_alloc_mem(0x3000, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { at = v; true }), NO_ERROR);
        assert_eq!(l.ext_alloc_mem(0x1000, PAG_COMMIT | PAG_READ, |v| { fixed = v; true }), NO_ERROR);
        let u32_at = |p: u32| l.guest_read::<u32>(p).expect("a copy");
        let profile = |cch: u32, user: u64, cch2: u32, sys: u64| {
            let mut b = Vec::new();
            b.extend(cch.to_le_bytes());
            b.extend(user.to_le_bytes());
            b.extend(cch2.to_le_bytes());
            b.extend(sys.to_le_bytes());
            l.write_bytes_at(GuestPtr::wide(at), &b).expect("the area");
        };
        let structs = struct_args("PMSHAPI", "PrfQueryProfile");
        let mut args = [0u32; MAX_ARGS];
        args[1] = NO_MEMORY;
        let far = [(1usize, at)];
        let blocks = || l.shared.mem_mgr.lock_or_recover().largest_free();

        // A count of gigabytes: refused, nothing read, nothing kept.
        let before = blocks();
        profile(0xBFFF_F000, at + 0x1000, 8, at + 0x2000);
        let result = l.we_struct_call(&mut |_| panic!("the handler must not run"), structs, args, &far);
        assert!(matches!(result, Err(Refusal::Arguments)));
        assert_eq!(blocks(), before, "no copy is left");

        // One address for both names: one copy, as long as the longer.
        profile(1, at + 0x1000, 260, at + 0x1000);
        let result = l.we_struct_call(&mut |a| {
            let (psz, psz2) = (u32_at(a[1] + 4), u32_at(a[1] + 12));
            assert_eq!(psz, psz2);
            assert!(l.shared.mem_mgr.lock_or_recover().block_size(psz).is_some_and(|n| n >= 260), "room for the longer");
            l.guest_write_bytes(psz, &[b'S'; 260]).expect("the copy");
            ApiResult::Normal(1)
        }, structs, args, &far);
        assert!(matches!(result, Ok(ApiResult::Normal(1))));
        assert_eq!(l.read_bytes_at(GuestPtr::wide(at + 0x1000), 260), Some(vec![b'S'; 260]), "all of it goes back");

        // A buffer the program cannot write: no memory for the handler,
        // which fails it as a 32-bit caller's.
        profile(16, fixed, 8, at + 0x2000);
        let result = l.we_struct_call(&mut |a| {
            assert_eq!(u32_at(a[1] + 4), NO_MEMORY);
            assert_ne!(u32_at(a[1] + 12), NO_MEMORY);
            ApiResult::Normal(0)
        }, structs, args, &far);
        assert!(matches!(result, Ok(ApiResult::Normal(0))));

        // A file list or a DRAGTRANSFER in the area is none of Warpine's:
        // no memory, and no stand-in used; a dialog's structure gets one.
        for name in NOT_WARPINES_THERE {
            let (registers, far) = l.we_struct_places(name, &[StructArg { arg: 0, layout: &WIDE, count: None, back: false, levels: None }],
                                                      [at + 0x800, 0, 0, 0, 0, 0], &|_| None);
            assert!(far.is_empty());
            assert_eq!(registers[0], u64::from(NO_MEMORY), "{name}");
        }
        assert_eq!(l.alias_lower(at + 0x800).and_then(|w| l.alias_address(w)), Some(at + 0x800));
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
        for (n, p) in [(2u32, points), (0x1000u32, points + 16)] {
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
}
