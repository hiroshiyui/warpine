//! WE programs' native calls (ADR-0213): registry calls whose handlers take
//! [`GuestPtr`]s, given a WE program's pointers whole, as it passed them.
//! `we_exec` makes them without its copies below 4 GB: the row's marks
//! (`strings`, `buffers`, `fixed`) and the lowering of the
//! pointers are not used, the row giving the argument count, the result's
//! kind and the refusal. The registry's entry makes the same handler's
//! narrow pointers for 32-bit programs.

use super::constants::{ENUMEA_REFTYPE_FHANDLE, ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER, ERROR_NOT_ENOUGH_MEMORY, FIL_QUERYEASFROMLIST,
                       FIL_QUERYEASFROMLISTL, FIL_QUERYEASIZE, FIL_QUERYEASIZEL, NO_ERROR};
use super::guest_ptr::{GuestPtr, NO_MEMORY, Span, THROUGH_LOW_MAX};
use super::mutex_ext::MutexExt;
use super::spl_records::SplObject;
use super::uconv::Conversion;
use super::vm_backend::VcpuBackend;
use super::we_structs::{widen_back, EAOP2};
use super::ApiResult;

/// The registry handler's argument count (`api_registry::ApiEntry`).
pub(crate) const NATIVE_ARGS: usize = 10;

/// A native call's handler: the loader, the vCPU, the thread, and the
/// arguments as the program passed them, 64 bits each (a value's low 32
/// bits are its `ULONG`, as System V passes it).
pub(crate) type NativeHandler = fn(&super::Loader, &mut dyn VcpuBackend, u32, [u64; NATIVE_ARGS]) -> ApiResult;

pub(crate) struct WeNative {
    pub module: &'static str,
    pub name: &'static str,
    pub handler: NativeHandler,
}

/// A `ULONG` argument: its low 32 bits.
fn value(v: u64) -> u32 {
    v as u32
}

/// The room a program states for an answer at `at`, or a structure's
/// stated size: in the reservation area no more than a copy holds, and the
/// handler is told the same. No answer of these calls is longer, so a
/// program may state as much as it has (round forty-two: a room of more
/// than 1 MB was refused); a search gives what fits and goes on from there
/// with its next call. Anywhere else there is no copy, and the room is
/// what the program says.
fn room(l: &super::Loader, at: u64, v: u64) -> u32 {
    if l.ext_offset(at).is_some() { value(v).min(THROUGH_LOW_MAX) } else { value(v) }
}

/// `len` bytes the call writes, or only reads.
fn written(len: u32) -> Span {
    Span::Bytes { len, written: true }
}
fn read(len: u32) -> Span {
    Span::Bytes { len, written: false }
}
/// A `ULONG` the call writes (and may read first).
const PLACE: Span = Span::Bytes { len: 4, written: true };

/// A `LONGLONG`'s place the call writes.
const WIDE_PLACE: Span = Span::Bytes { len: 8, written: true };
/// A pointer's place the call writes: 8 bytes in a WE program, of which
/// the handler writes the low four (`raised`).
const POINTER_PLACE: Span = Span::Bytes { len: POINTER_BYTES, written: true };
const POINTER_BYTES: u32 = 8;
/// A `FILELOCKL` the call reads: two `LONGLONG`s, alike at both widths.
const FILELOCKL: Span = Span::Bytes { len: 16, written: false };
/// A `FILELOCK`: two `LONG`s.
const FILELOCK: Span = Span::Bytes { len: 8, written: false };

/// A handler whose insides take 32-bit addresses, given its pointers
/// below 4 GB with the lengths it reads and writes there
/// (`Loader::through_low_all`, ADR-0213 stage 2).
fn low(l: &super::Loader, ptrs: &[(u64, Span)], f: impl FnOnce(&[u32]) -> u32) -> u32 {
    let ptrs: Vec<(GuestPtr, Span)> = ptrs.iter().map(|&(p, s)| (GuestPtr::wide(p), s)).collect();
    l.through_low_all(&ptrs, f)
}
fn through(l: &super::Loader, ptrs: &[(u64, Span)], f: impl FnOnce(&[u32]) -> u32) -> ApiResult {
    ApiResult::Normal(low(l, ptrs, f))
}

/// An address that names a block or a module's data below 4 GB (shared
/// memory, a resource), or that a stub never reads: as it is there or in
/// the pool's window; one in the reservation area is none of those, and
/// the handler answers it as any address that is not ([`NO_MEMORY`]).
fn address(l: &super::Loader, a: u64) -> u32 {
    l.low_of(GuestPtr::wide(a)).unwrap_or(NO_MEMORY)
}

/// A call that writes an address into a pointer's place (`place`, one of
/// `f`'s pointers given as [`POINTER_PLACE`]): the handler writes its 32
/// bits, and the place then holds them whole, an address in the pool as
/// the window's (ADR-0187). A place below 4 GB whose eight bytes cannot
/// all be written is the handler's to fail.
fn raised(l: &super::Loader, place: u32, f: impl FnOnce(u32) -> u32) -> u32 {
    let place = if place != 0 && !l.guest_output_ok(place, POINTER_BYTES as usize) { NO_MEMORY } else { place };
    let before = l.guest_read::<u32>(place).filter(|_| place != 0);
    let rc = f(place);
    // What the call wrote there, whole. A call that failed and wrote
    // nothing leaves the program's eight bytes as they were (the review
    // of round nineteen: the boundary's lowering cleared their upper
    // half). A place the program freed meanwhile fails the call.
    match l.guest_read::<u32>(place).filter(|_| place != 0) {
        Some(v) if rc != NO_ERROR && Some(v) == before => rc,
        Some(v) if l.guest_write::<u64>(place, l.we_raise(v)).is_none() => ERROR_INVALID_PARAMETER,
        _ => rc,
    }
}

/// A buffer as long as its length's place says (DosQueryFSAttach,
/// DosQueryCurrentDir; 0 when the place cannot be read: the handler fails
/// the call then), with the call's other pointers: `f` gets the buffer,
/// the place and the others. The handler is given that same length in
/// the place (its copy, for one in the area). A program that changes a
/// place below 4 GB meanwhile gets at most its buffer's copy filled,
/// which is a block of Warpine's of whole pages, and that much written
/// back. Without a place there is no buffer: the handler refuses the call.
fn sized_by_place(l: &super::Loader, buffer: u64, place: u64, others: &[(u64, Span)], f: impl FnOnce(u32, u32, &[u32]) -> u32) -> ApiResult {
    let len = if place == 0 { 0 } else { l.read_at::<u32>(GuestPtr::wide(place)).unwrap_or(0) };
    // Both calls answer a name or two, far below what a copy holds.
    let mut ptrs = vec![(buffer, written(len.min(THROUGH_LOW_MAX))), (place, PLACE)];
    ptrs.extend_from_slice(others);
    through(l, &ptrs, |p| {
        // Written best effort: a place that cannot be written is the
        // handler's to fail, after its other checks (one refusal rule).
        if p[1] != 0 { let _ = l.guest_write::<u32>(p[1], len); }
        f(p[0], p[1], &p[2..])
    })
}

/// A WE program's `EAOP2` at `p` (24 bytes: two list pointers and the
/// error's offset) for a handler that reads the 32-bit one: `f` gets a
/// 12-byte copy in a block of Warpine's, its lists below 4 GB (each as
/// long as its own `cbList` says, the lists being laid out alike), the
/// full list written back when the call writes it (`fea_written`: a
/// query's). The error's offset goes back to the program's. NULL stays
/// NULL; one that cannot be read is the handler's to fail.
fn with_eaop2(l: &super::Loader, p: u64, fea_written: bool, f: impl FnOnce(u32) -> u32) -> u32 {
    if p == 0 { return f(0); }
    let at = GuestPtr::wide(p);
    let Some(mut wide) = l.read_bytes_at(at, EAOP2.size64 as usize) else { return f(NO_MEMORY) };
    let list = |at64: usize| u64::from_le_bytes(wide[at64..at64 + 8].try_into().expect("8 bytes"));
    // A call that only sets attributes reads no list of names.
    let (gea, fea) = (if fea_written { list(0) } else { 0 }, list(8));
    // A list's first `ULONG` is its length; one that cannot be read is
    // asked for those four bytes, and so given to the handler as no memory.
    let len = |list: u64| match list {
        0 => 0,
        list => l.read_at::<u32>(GuestPtr::wide(list)).unwrap_or(0).max(4),
    };
    low(l, &[(gea, read(len(gea))), (fea, Span::Bytes { len: len(fea), written: fea_written })], |lists| {
        // By position, not by value: the same address given for both
        // lists has two copies, the names' read and the answer's written
        // back (the review of round nineteen).
        let mut narrowed = Vec::with_capacity(EAOP2.size32 as usize);
        for list in lists { narrowed.extend_from_slice(&list.to_le_bytes()); }
        narrowed.extend_from_slice(&wide[16..20]);
        let Some(copy) = l.alloc_for_warpine(EAOP2.size32) else { return ERROR_NOT_ENOUGH_MEMORY };
        let rc = match l.guest_write_bytes(copy, &narrowed) {
            Some(()) => f(copy),
            None => ERROR_INVALID_PARAMETER,
        };
        if let Some(after) = l.guest_read_bytes(copy, EAOP2.size32 as usize).filter(|after| *after != narrowed) {
            let before = wide.clone();
            widen_back(&EAOP2, &mut wide, &after);
            // The error's offset alone: told best effort, as the call's
            // own code already says that it failed.
            if wide != before { let _ = l.write_bytes_at(at, &wide); }
        }
        l.shared.mem_mgr.lock_or_recover().free(copy);
        rc
    })
}

/// An information buffer that is an `EAOP2` at `levels` (a query's list
/// written, `fea_written`) and `cb` bytes at any other, which the call
/// writes or only reads (`written`).
fn info_buffer(l: &super::Loader, level: u32, levels: &[u32], buffer: u64, cb: u32, is_written: bool, f: impl FnOnce(u32) -> u32) -> u32 {
    if levels.contains(&level) {
        with_eaop2(l, buffer, is_written, f)
    } else {
        low(l, &[(buffer, Span::Bytes { len: cb, written: is_written })], |p| f(p[0]))
    }
}
/// The levels whose buffer is an `EAOP2`: of the queries, and of the sets.
const QUERY_EA_LEVELS: &[u32] = &[FIL_QUERYEASFROMLIST, FIL_QUERYEASFROMLISTL];
const SET_EA_LEVELS: &[u32] = &[FIL_QUERYEASIZE, FIL_QUERYEASIZEL];

/// A `SEMRECORD`: a semaphore's handle and the user's word.
const SEMRECORD_BYTES: u32 = 8;
/// The most records a muxwait semaphore holds (`DCMW_MAX_SEMRECORDS`).
const MAX_SEMRECORDS: u32 = 64;
/// A `DATETIME` with its padding, and a `RESULTCODES`.
const DATETIME_BYTES: u32 = 12;
const RESULTCODES_BYTES: u32 = 8;

/// DosExecPgm's argument strings (two, `pair`) or environment (strings
/// to an empty one): as long as they are where the program has them; a
/// list that cannot be measured is given as a string, for the handler
/// to fail.
fn strings(l: &super::Loader, at: u64, pair: bool) -> Span {
    match l.we_read_strings(at, pair) {
        Some(text) => read(text.len() as u32),
        None => Span::Str,
    }
}


/// A queue's element written out for a WE program (DosReadQueue,
/// DosPeekQueue): the data's word as its writer passed it (a queue does
/// not read it, and it may be no address: neither lowered nor raised),
/// whole in its 8-byte place, the
/// count, the `REQUESTDATA` and the priority where they are asked for.
fn give_element(l: &super::Loader, e: &super::ipc::QueueEntry, request: u64, count: u64, data: u64, priority: u64) -> bool {
    let at = GuestPtr::wide;
    l.write_at::<u64>(at(data), e.addr).is_some()
        && l.write_at::<u32>(at(count), e.len).is_some()
        && (request == 0 || (l.write_at::<u32>(at(request), e.pid).is_some() && l.write_at::<u32>(at(request.wrapping_add(4)), e.event).is_some()))
        && (priority == 0 || l.write_bytes_at(at(priority), &[e.priority as u8]).is_some())
}

/// A `COUNTRYCODE`, the most a `COUNTRYINFO` holds, and the most an NLS
/// table does (a collating sequence's 256 weights).
const COUNTRYCODE_BYTES: u32 = 8;
const COUNTRYINFO_BYTES: u32 = 44;
const NLS_TABLE_BYTES: u32 = 256;
/// The most a message file's list of code pages takes.
const MESSAGE_CP_BYTES: u32 = 64;
/// The longest UCS-2 name a conversion object is made from, with its NUL.
const UCS_NAME_UNITS: u64 = 514;

/// A UCS-2 string as long as it is where the program has it, with its
/// NUL; one that ends in no memory is given whole, for the handler to
/// fail.
fn ucs_string(l: &super::Loader, at: u64) -> Span {
    let units = (0..UCS_NAME_UNITS).find(|i| l.read_at::<u16>(GuestPtr::wide(at.wrapping_add(i * 2))).is_none_or(|unit| unit == 0));
    read(units.map_or(UCS_NAME_UNITS, |n| n + 1) as u32 * 2)
}

/// A message call's table of `count` string pointers at `table`, 8 bytes
/// an entry in a WE program: `f` gets a table of 4-byte entries below
/// 4 GB, each string there (a copy of one in the area). No table, no
/// entries or more than a message takes: the handler answers without
/// reading one; an entry that cannot be read is the handler's to fail.
fn message_table(l: &super::Loader, table: u64, count: u32, f: impl FnOnce(u32) -> u32) -> u32 {
    if table == 0 || count == 0 || count > super::msgcalls::MAX_INSERTIONS { return f(address(l, table)); }
    let entries: Option<Vec<(u64, Span)>> = (0..u64::from(count))
        .map(|i| l.read_at::<u64>(GuestPtr::wide(table.wrapping_add(8 * i))).map(|p| (p, Span::Str)))
        .collect();
    let Some(entries) = entries else { return f(NO_MEMORY) };
    low(l, &entries, |strings| {
        let Some(copy) = l.alloc_for_warpine(4 * count) else { return ERROR_NOT_ENOUGH_MEMORY };
        let bytes: Vec<u8> = strings.iter().flat_map(|p| p.to_le_bytes()).collect();
        let rc = match l.guest_write_bytes(copy, &bytes) {
            Some(()) => f(copy),
            None => ERROR_INVALID_PARAMETER,
        };
        l.shared.mem_mgr.lock_or_recover().free(copy);
        rc
    })
}

/// DosGetMessage as its import takes it (MSG.6; no row of the generated
/// table, `we_exec`'s `TABLE_CALLS`): the bound message segment (the
/// program's own data, below 4 GB), pTable, cTable, pBuf, cbBuf,
/// msgnumber, pszFile, pcbMsg.
pub(crate) fn get_message(l: &super::Loader, a: [u64; NATIVE_ARGS]) -> ApiResult {
    let (count, room) = (value(a[2]), room(l, a[3], a[4]));
    ApiResult::Normal(message_table(l, a[1], count, |table| {
        low(l, &[(a[3], written(room)), (a[6], Span::Str), (a[7], PLACE)],
            |p| l.dos_get_message(address(l, a[0]), table, count, p[0], room, value(a[5]), p[1], p[2]))
    }))
}

/// DosOpen's pointers (and DosProtectOpen's, with the place of its lock,
/// 0 for none): the name, the handle's and the action's places, the
/// `EAOP2`.
fn open(l: &super::Loader, a: [u64; NATIVE_ARGS], lock: u64, f: impl FnOnce(&[u32], u32) -> u32) -> ApiResult {
    ApiResult::Normal(with_eaop2(l, a[7], false, |eaop2| low(l, &[(a[0], Span::Str), (a[1], PLACE), (a[2], PLACE), (lock, PLACE)], |p| f(p, eaop2))))
}

/// DosEnumAttribute(ulRefType, pvFile, ulEntry, pvBuf, cbBuf, pulCount,
/// ulInfoLevel): `pvFile` is a handle's place or a path, as the reference
/// type says.
fn enum_attribute(l: &super::Loader, a: [u64; NATIVE_ARGS], f: impl FnOnce(&[u32]) -> u32) -> ApiResult {
    let file = if value(a[0]) == ENUMEA_REFTYPE_FHANDLE { read(4) } else { Span::Str };
    through(l, &[(a[1], file), (a[3], written(room(l, a[3], a[4]))), (a[5], PLACE)], f)
}

/// DosQueryMemState(pb, pcb, pflState): memory in the reservation area by
/// its own page states (`ext_query_mem`), any other through the handler.
fn query_mem_state(l: &super::Loader, a: [u64; NATIVE_ARGS]) -> ApiResult {
    let (pcb, pstate) = (GuestPtr::wide(a[1]), GuestPtr::wide(a[2]));
    let Some(off) = l.ext_of(GuestPtr::wide(a[0])) else {
        return through(l, &[(a[1], PLACE), (a[2], PLACE)], |p| l.dos_query_mem_state(address(l, a[0]), p[0], p[1]));
    };
    let Some(cb) = l.read_at::<u32>(pcb).filter(|&cb| cb != 0) else { return ApiResult::Normal(ERROR_INVALID_PARAMETER) };
    if !l.output_ok_at(pcb, 4) || !l.output_ok_at(pstate, 4) { return ApiResult::Normal(ERROR_INVALID_PARAMETER); }
    let (size, flags) = l.ext_query_mem_32(off, cb);
    let done = l.write_at::<u32>(pcb, size).and_then(|()| l.write_at::<u32>(pstate, super::vmem::mem_state(flags)));
    ApiResult::Normal(if done.is_some() { NO_ERROR } else { ERROR_INVALID_PARAMETER })
}

pub(crate) static WE_NATIVE: &[WeNative] = &[
    // WinEnumObjectClasses(pObjClass, pulSize): the chain written at the
    // program's width, its pointers the buffer's own addresses (stage 5b).
    WeNative { module: "PMWP", name: "WinEnumObjectClasses",
               handler: |l, _v, _i, a| ApiResult::Normal(l.win_enum_object_classes_at(GuestPtr::wide(a[0]), GuestPtr::wide(a[1]))) },
    // The colours of controls: an array of CTLCOLOR, two LONGs each.
    WeNative { module: "PMMERGE", name: "WinQueryControlColors",
               handler: |l, _v, i, a| l.win_query_control_colors(i, [0, 1, 2, 3].map(|n| value(a[n])), GuestPtr::wide(a[4])) },
    WeNative { module: "PMMERGE", name: "WinSetControlColors",
               handler: |l, _v, i, a| l.win_set_control_colors(i, [0, 1, 2, 3].map(|n| value(a[n])), GuestPtr::wide(a[4])) },
    // The spooler's queries (`pmspl.rs`, ADR-0238): records at the program's
    // width, with pointers into its own buffer.
    // SplEnum…(pszComputerName, ulLevel, pBuf, cbBuf, pcReturned, pcTotal, pcbNeeded, pReserved).
    WeNative { module: "PMSPL", name: "SplEnumQueue",
               handler: |l, _v, _i, a| ApiResult::Normal(l.spl_enum(SplObject::Queue, value(a[1]), room(l, a[2], a[3]), [0, 2, 4, 5, 6].map(|n| GuestPtr::wide(a[n])))) },
    WeNative { module: "PMSPL", name: "SplEnumDevice",
               handler: |l, _v, _i, a| ApiResult::Normal(l.spl_enum(SplObject::Device, value(a[1]), room(l, a[2], a[3]), [0, 2, 4, 5, 6].map(|n| GuestPtr::wide(a[n])))) },
    WeNative { module: "PMSPL", name: "SplEnumDriver",
               handler: |l, _v, _i, a| ApiResult::Normal(l.spl_enum(SplObject::Driver, value(a[1]), room(l, a[2], a[3]), [0, 2, 4, 5, 6].map(|n| GuestPtr::wide(a[n])))) },
    WeNative { module: "PMSPL", name: "SplEnumPort",
               handler: |l, _v, _i, a| ApiResult::Normal(l.spl_enum(SplObject::Port, value(a[1]), room(l, a[2], a[3]), [0, 2, 4, 5, 6].map(|n| GuestPtr::wide(a[n])))) },
    WeNative { module: "PMSPL", name: "SplEnumQueueProcessor",
               handler: |l, _v, _i, a| ApiResult::Normal(l.spl_enum(SplObject::QueueProcessor, value(a[1]), room(l, a[2], a[3]), [0, 2, 4, 5, 6].map(|n| GuestPtr::wide(a[n])))) },
    // SplEnumPrinter(pszComputerName, uLevel, flType, pBuf, cbBuf, pcReturned, pcTotal, pcbNeeded, pReserved).
    WeNative { module: "PMSPL", name: "SplEnumPrinter",
               handler: |l, _v, _i, a| ApiResult::Normal(l.spl_enum(SplObject::Printer(value(a[2])), value(a[1]), room(l, a[3], a[4]),
                                                                    [0, 3, 5, 6, 7].map(|n| GuestPtr::wide(a[n])))) },
    // SplQueryQueue(pszComputerName, pszQueueName, ulLevel, pBuf, cbBuf, pcbNeeded) / SplQueryDevice.
    WeNative { module: "PMSPL", name: "SplQueryQueue",
               handler: |l, _v, i, a| ApiResult::Normal(l.spl_query(i, SplObject::Queue, value(a[2]), room(l, a[3], a[4]), [0, 1, 3, 5].map(|n| GuestPtr::wide(a[n])))) },
    WeNative { module: "PMSPL", name: "SplQueryDevice",
               handler: |l, _v, i, a| ApiResult::Normal(l.spl_query(i, SplObject::Device, value(a[2]), room(l, a[3], a[4]), [0, 1, 3, 5].map(|n| GuestPtr::wide(a[n])))) },
    // SplQmWrite(hspl, lCount, pData).
    WeNative { module: "PMSPL", name: "SplQmWrite",
               handler: |l, _v, i, a| ApiResult::Normal(l.spl_qm_write(i, value(a[0]), value(a[1]), GuestPtr::wide(a[2]))) },
    // DosQuerySysInfo(iStart, iLast, pBuf, cbBuf).
    WeNative { module: "DOSCALLS", name: "DosQuerySysInfo",
               handler: |l, _v, _i, a| ApiResult::Normal(l.dos_query_sys_info(value(a[0]), value(a[1]), GuestPtr::wide(a[2]), value(a[3]))) },
    // DosRead(hFile, pBuffer, cbRead, pcbActual) / DosWrite.
    WeNative { module: "DOSCALLS", name: "DosRead",
               handler: |l, _v, _i, a| ApiResult::Normal(l.plain(value(a[0]), || l.dos_read_at(value(a[0]), GuestPtr::wide(a[1]), value(a[2]), GuestPtr::wide(a[3])))) },
    WeNative { module: "DOSCALLS", name: "DosWrite",
               handler: |l, _v, _i, a| ApiResult::Normal(l.plain(value(a[0]), || l.dos_write_at(value(a[0]), GuestPtr::wide(a[1]), value(a[2]), GuestPtr::wide(a[3])))) },
    // Stage 2: DOSCALLS' buffers that were refused past 4 GB.
    // DosQueryModuleName(hmod, cbName, pch); DosQueryExtLIBPATH(psz, flags).
    WeNative { module: "DOSCALLS", name: "DosQueryModuleName",
               handler: |l, _v, _i, a| ApiResult::Normal(l.dos_query_module_name(value(a[0]), value(a[1]), GuestPtr::wide(a[2]))) },
    WeNative { module: "DOSCALLS", name: "DosQueryExtLIBPATH",
               handler: |l, _v, _i, a| ApiResult::Normal(l.dos_query_ext_libpath(GuestPtr::wide(a[0]), value(a[1]))) },
    // DosSysCtl(function, pvData): its one function takes no data.
    WeNative { module: "DOSCALLS", name: "DosSysCtl",
               handler: |l, _v, _i, a| ApiResult::Normal(l.dos_sys_ctl(value(a[0]))) },
    // DosFindFirst(pszSpec, phdir, flAttribute, pfindbuf, cbBuf, pcFileNames, ulInfoLevel).
    WeNative { module: "DOSCALLS", name: "DosFindFirst",
               handler: |l, _v, _i, a| through(l, &[(a[0], Span::Str), (a[1], PLACE), (a[3], written(room(l, a[3], a[4]))), (a[5], PLACE)],
                                              |p| l.dos_find_first(p[0], p[1], value(a[2]), p[2], room(l, a[3], a[4]), p[3], value(a[6]))) },
    // DosFindNext(hDir, pfindbuf, cbfindbuf, pcFilenames).
    WeNative { module: "DOSCALLS", name: "DosFindNext",
               handler: |l, _v, _i, a| through(l, &[(a[1], written(room(l, a[1], a[2]))), (a[3], PLACE)],
                                              |p| l.dos_find_next(value(a[0]), p[0], room(l, a[1], a[2]), p[1])) },
    // DosQueryFSAttach(pszDeviceName, ulOrdinal, ulFSAInfoLevel, pfsqb, pcbBuffLength).
    WeNative { module: "DOSCALLS", name: "DosQueryFSAttach",
               handler: |l, _v, _i, a| sized_by_place(l, a[3], a[4], &[(a[0], Span::Str)],
                                                     |buffer, place, p| l.dos_query_fs_attach(p[0], value(a[1]), value(a[2]), buffer, place)) },
    // DosTransactNPipe(hpipe, pOutbuf (sent), cbOut, pInbuf (received), cbIn, pcbRead).
    WeNative { module: "DOSCALLS", name: "DosTransactNPipe",
               handler: |l, _v, _i, a| {
                   let at = GuestPtr::wide;
                   ApiResult::Normal(l.dos_transact_npipe_at(value(a[0]), at(a[1]), value(a[2]), at(a[3]), value(a[4]), at(a[5])))
               } },
    // DosCallNPipe(pszName, pInbuf (sent), cbIn, pOutbuf (received), cbOut, pcbActual, msec).
    WeNative { module: "DOSCALLS", name: "DosCallNPipe",
               handler: |l, _v, _i, a| {
                   let at = GuestPtr::wide;
                   ApiResult::Normal(l.dos_call_npipe_at(at(a[0]), at(a[1]), value(a[2]), at(a[3]), value(a[4]), at(a[5]), value(a[6])))
               } },
    // DosPeekNPipe(hpipe, pBuf, cbBuf, pcbActual, pAvail (AVAILDATA, two USHORTs), pState).
    WeNative { module: "DOSCALLS", name: "DosPeekNPipe",
               handler: |l, _v, _i, a| {
                   let at = GuestPtr::wide;
                   ApiResult::Normal(l.dos_peek_npipe_at(value(a[0]), at(a[1]), value(a[2]), at(a[3]), at(a[4]), at(a[5])))
               } },
    // Stage 3a (round nineteen): DOSCALLS' files and paths, and its other
    // calls that refused memory in the area or took it in part.
    // DosOpen(pszFileName, phf, pulAction, cbFile, ulAttribute, fsOpenFlags, fsOpenMode, peaop2).
    WeNative { module: "DOSCALLS", name: "DosOpen",
               handler: |l, _v, _i, a| open(l, a, 0, |p, eaop2| l.dos_open_plain(p[0], p[1], p[2], super::doscalls::NewFile { size: i64::from(value(a[3])), attributes: value(a[4]) }, value(a[5]), value(a[6]), eaop2)) },
    // DosProtectOpen(…, peaop2, pfhFileHandleLockID).
    WeNative { module: "DOSCALLS", name: "DosProtectOpen",
               handler: |l, _v, _i, a| open(l, a, a[8], |p, eaop2| l.dos_protect_open(p[0], p[1], p[2], super::doscalls::NewFile { size: i64::from(value(a[3])), attributes: value(a[4]) }, value(a[5]), value(a[6]), eaop2, p[3])) },
    // The large files' own names: a LONGLONG is one argument.
    WeNative { module: "DOSCALLS", name: "DosOpenL",
               handler: |l, _v, _i, a| open(l, a, 0, |p, eaop2| l.dos_open_plain(p[0], p[1], p[2], super::doscalls::NewFile { size: a[3] as i64, attributes: value(a[4]) }, value(a[5]), value(a[6]), eaop2)) },
    WeNative { module: "DOSCALLS", name: "DosProtectOpenL",
               handler: |l, _v, _i, a| open(l, a, a[8], |p, eaop2| l.dos_protect_open(p[0], p[1], p[2], super::doscalls::NewFile { size: a[3] as i64, attributes: value(a[4]) }, value(a[5]), value(a[6]), eaop2, p[3])) },
    // DosSetFilePtrL(hFile, ib, method, ibActual) / DosProtectSetFilePtrL(…, fhFileHandleLockID).
    WeNative { module: "DOSCALLS", name: "DosSetFilePtrL",
               handler: |l, _v, _i, a| through(l, &[(a[3], WIDE_PLACE)], |p| l.plain(value(a[0]), || l.dos_set_file_ptr_l(value(a[0]), a[1] as i64, value(a[2]), p[0]))) },
    WeNative { module: "DOSCALLS", name: "DosProtectSetFilePtrL",
               handler: |l, _v, _i, a| through(l, &[(a[3], WIDE_PLACE)], |p| {
                   l.dos_protect(value(a[0]), value(a[4]), || l.dos_set_file_ptr_l(value(a[0]), a[1] as i64, value(a[2]), p[0]))
               }) },
    // DosSetFileSizeL(hFile, cbSize) / DosProtectSetFileSizeL(…, fhFileHandleLockID).
    WeNative { module: "DOSCALLS", name: "DosSetFileSizeL",
               handler: |l, _v, _i, a| ApiResult::Normal(l.plain(value(a[0]), || l.dos_set_file_size_l(value(a[0]), a[1] as i64))) },
    WeNative { module: "DOSCALLS", name: "DosProtectSetFileSizeL",
               handler: |l, _v, _i, a| ApiResult::Normal(l.dos_protect(value(a[0]), value(a[2]), || l.dos_set_file_size_l(value(a[0]), a[1] as i64))) },
    // DosCreateDir(pszDirName, peaop2).
    WeNative { module: "DOSCALLS", name: "DosCreateDir",
               handler: |l, _v, _i, a| ApiResult::Normal(with_eaop2(l, a[1], false, |eaop2| low(l, &[(a[0], Span::Str)], |p| l.dos_create_dir_with_eas(p[0], eaop2)))) },
    // DosQueryPathInfo(pszPathName, ulInfoLevel, pInfoBuf, cbInfoBuf).
    WeNative { module: "DOSCALLS", name: "DosQueryPathInfo",
               handler: |l, _v, _i, a| ApiResult::Normal(info_buffer(l, value(a[1]), QUERY_EA_LEVELS, a[2], room(l, a[2], a[3]), true, |buffer| {
                   low(l, &[(a[0], Span::Str)], |p| l.dos_query_path_info(p[0], value(a[1]), buffer, room(l, a[2], a[3])))
               })) },
    // DosQueryFileInfo(hf, ulInfoLevel, pInfo, cbInfoBuf) / DosProtectQueryFileInfo(…, fhFileHandleLockID).
    WeNative { module: "DOSCALLS", name: "DosQueryFileInfo",
               handler: |l, _v, _i, a| ApiResult::Normal(l.plain(value(a[0]), || {
                   info_buffer(l, value(a[1]), QUERY_EA_LEVELS, a[2], room(l, a[2], a[3]), true,
                               |buffer| l.dos_query_file_info(value(a[0]), value(a[1]), buffer, room(l, a[2], a[3])))
               })) },
    WeNative { module: "DOSCALLS", name: "DosProtectQueryFileInfo",
               handler: |l, _v, _i, a| ApiResult::Normal(l.dos_protect(value(a[0]), value(a[4]), || {
                   info_buffer(l, value(a[1]), QUERY_EA_LEVELS, a[2], room(l, a[2], a[3]), true,
                               |buffer| l.dos_query_file_info(value(a[0]), value(a[1]), buffer, room(l, a[2], a[3])))
               })) },
    // DosSetPathInfo(pszPathName, ulInfoLevel, pInfoBuf, cbInfoBuf, flOptions).
    WeNative { module: "DOSCALLS", name: "DosSetPathInfo",
               handler: |l, _v, _i, a| ApiResult::Normal(info_buffer(l, value(a[1]), SET_EA_LEVELS, a[2], room(l, a[2], a[3]), false, |buffer| {
                   low(l, &[(a[0], Span::Str)], |p| l.dos_set_path_info(p[0], value(a[1]), buffer, room(l, a[2], a[3]), value(a[4])))
               })) },
    // DosSetFileInfo(hf, ulInfoLevel, pInfoBuf, cbInfoBuf).
    WeNative { module: "DOSCALLS", name: "DosSetFileInfo",
               handler: |l, _v, _i, a| ApiResult::Normal(l.plain(value(a[0]), || {
                   info_buffer(l, value(a[1]), SET_EA_LEVELS, a[2], room(l, a[2], a[3]), false,
                               |buffer| l.dos_set_file_info(value(a[0]), value(a[1]), buffer, room(l, a[2], a[3])))
               })) },
    // DosSetFileMode(pszFileName, ulAttribute, ulReserved).
    WeNative { module: "DOSCALLS", name: "DosSetFileMode",
               handler: |l, _v, _i, a| through(l, &[(a[0], Span::Str)], |p| l.dos_set_file_mode(p[0], value(a[1]))) },
    // DosQueryCurrentDir(disknum, pBuf, pcbBuf).
    WeNative { module: "DOSCALLS", name: "DosQueryCurrentDir",
               handler: |l, _v, _i, a| sized_by_place(l, a[1], a[2], &[], |buffer, place, _| l.dos_query_current_dir(value(a[0]), buffer, place)) },
    // DosEditName(metalevel, pszSource, pszEdit, pszTarget, cbTarget).
    WeNative { module: "DOSCALLS", name: "DosEditName",
               handler: |l, _v, _i, a| through(l, &[(a[1], Span::Str), (a[2], Span::Str), (a[3], written(room(l, a[3], a[4])))],
                                              |p| l.dos_edit_name(value(a[0]), p[0], p[1], p[2], room(l, a[3], a[4]))) },
    // DosEnumAttribute / DosProtectEnumAttribute(…, fhFileHandleLockID): the
    // lock is checked for a handle's reference alone.
    WeNative { module: "DOSCALLS", name: "DosEnumAttribute",
               handler: |l, _v, _i, a| enum_attribute(l, a, |p| l.dos_enum_attribute(value(a[0]), p[0], value(a[2]), p[1], room(l, a[3], a[4]), p[2], value(a[6]))) },
    WeNative { module: "DOSCALLS", name: "DosProtectEnumAttribute",
               handler: |l, _v, _i, a| enum_attribute(l, a, |p| {
                   let call = || l.dos_enum_attribute(value(a[0]), p[0], value(a[2]), p[1], room(l, a[3], a[4]), p[2], value(a[6]));
                   if value(a[0]) == ENUMEA_REFTYPE_FHANDLE { l.dos_protect(l.guest_read::<u32>(p[0]).unwrap_or(0), value(a[7]), call) } else { call() }
               }) },
    // DosProtectRead / DosProtectWrite(hFile, pBuffer, cb, pcbActual, fhFileHandleLockID).
    WeNative { module: "DOSCALLS", name: "DosProtectRead",
               handler: |l, _v, _i, a| ApiResult::Normal(l.dos_protect(value(a[0]), value(a[4]),
                                                                     || l.dos_read_at(value(a[0]), GuestPtr::wide(a[1]), value(a[2]), GuestPtr::wide(a[3])))) },
    WeNative { module: "DOSCALLS", name: "DosProtectWrite",
               handler: |l, _v, _i, a| ApiResult::Normal(l.dos_protect(value(a[0]), value(a[4]),
                                                                     || l.dos_write_at(value(a[0]), GuestPtr::wide(a[1]), value(a[2]), GuestPtr::wide(a[3])))) },
    // DosSetFileLocksL(hFile, pflUnlock, pflLock, timeout, flags) / DosProtectSetFileLocksL(…, fhFileHandleLockID).
    WeNative { module: "DOSCALLS", name: "DosSetFileLocksL",
               handler: |l, _v, _i, a| through(l, &[(a[1], FILELOCKL), (a[2], FILELOCKL)],
                                              |p| l.plain(value(a[0]), || l.dos_set_file_locks_l(value(a[0]), p[0], p[1], value(a[3]), value(a[4])))) },
    WeNative { module: "DOSCALLS", name: "DosProtectSetFileLocksL",
               handler: |l, _v, _i, a| through(l, &[(a[1], FILELOCKL), (a[2], FILELOCKL)], |p| {
                   l.dos_protect(value(a[0]), value(a[5]), || l.dos_protect_set_file_locks_l(value(a[0]), p[0], p[1], value(a[3]), value(a[4]), value(a[5])))
               }) },
    // DosCancelLockRequestL(hFile, pflLock).
    WeNative { module: "DOSCALLS", name: "DosCancelLockRequestL",
               handler: |l, _v, _i, a| through(l, &[(a[1], FILELOCKL)], |p| l.plain(value(a[0]), || l.dos_cancel_lock_request(value(a[0]), p[0], true))) },
    // DosQueryNPipeInfo(hpipe, infolevel, pBuf, cbBuf).
    WeNative { module: "DOSCALLS", name: "DosQueryNPipeInfo",
               handler: |l, _v, _i, a| through(l, &[(a[2], written(room(l, a[2], a[3])))], |p| l.dos_query_npipe_info(value(a[0]), value(a[1]), p[0], room(l, a[2], a[3]))) },
    // DosScanEnv(pszName, ppszValue).
    WeNative { module: "DOSCALLS", name: "DosScanEnv",
               handler: |l, _v, _i, a| through(l, &[(a[0], Span::Str), (a[1], POINTER_PLACE)], |p| raised(l, p[1], |place| l.dos_scan_env(p[0], place))) },
    // DosDevConfig(pdevinfo, item): one byte.
    WeNative { module: "DOSCALLS", name: "DosDevConfig",
               handler: |l, _v, _i, a| through(l, &[(a[0], written(1))], |p| l.dos_dev_config(p[0], value(a[1]))) },
    // DosAllocSharedMem(ppb, pszName, cb, flag) / DosGetNamedSharedMem(ppb, pszName, flag).
    WeNative { module: "DOSCALLS", name: "DosAllocSharedMem",
               handler: |l, _v, _i, a| through(l, &[(a[0], POINTER_PLACE), (a[1], Span::Str)],
                                              |p| raised(l, p[0], |place| l.dos_alloc_shared_mem(place, p[1], value(a[2]), value(a[3])))) },
    WeNative { module: "DOSCALLS", name: "DosGetNamedSharedMem",
               handler: |l, _v, _i, a| through(l, &[(a[0], POINTER_PLACE), (a[1], Span::Str)],
                                              |p| raised(l, p[0], |place| l.dos_get_named_shared_mem(place, p[1], value(a[2])))) },
    // DosGetSharedMem(pb, flag) / DosGiveSharedMem(pb, pid, flag): a shared
    // block's address, never in the area.
    WeNative { module: "DOSCALLS", name: "DosGetSharedMem",
               handler: |l, _v, _i, a| ApiResult::Normal(l.dos_get_shared_mem(address(l, a[0]), value(a[1]))) },
    WeNative { module: "DOSCALLS", name: "DosGiveSharedMem",
               handler: |l, _v, _i, a| ApiResult::Normal(l.dos_give_shared_mem(address(l, a[0]), value(a[1]), value(a[2]))) },
    WeNative { module: "DOSCALLS", name: "DosQueryMemState", handler: |l, _v, _i, a| query_mem_state(l, a) },
    // DosQueryProcAddr(hmod, ordinal, pszName, ppfn).
    WeNative { module: "DOSCALLS", name: "DosQueryProcAddr",
               handler: |l, _v, _i, a| through(l, &[(a[2], Span::Str), (a[3], POINTER_PLACE)],
                                              |p| raised(l, p[1], |place| l.dos_query_proc_addr(value(a[0]), value(a[1]), p[0], place))) },
    // DosGetResource(hmod, idType, idName, ppb) / DosFreeResource(pb).
    WeNative { module: "DOSCALLS", name: "DosGetResource",
               handler: |l, _v, _i, a| through(l, &[(a[3], POINTER_PLACE)],
                                              |p| raised(l, p[0], |place| l.dos_get_resource(value(a[0]), value(a[1]), value(a[2]), place))) },
    WeNative { module: "DOSCALLS", name: "DosFreeResource",
               handler: |l, _v, _i, a| ApiResult::Normal(l.dos_free_resource(address(l, a[0]))) },
    // DosQueryModFromEIP(phMod, pObjNum, cbBuf, pBuf, pOffset, address): the
    // address is a `ULONG`, as the header has it.
    WeNative { module: "DOSCALLS", name: "DosQueryModFromEIP",
               handler: |l, _v, _i, a| through(l, &[(a[0], PLACE), (a[1], PLACE), (a[3], written(room(l, a[3], a[2]))), (a[4], PLACE)],
                                              |p| l.dos_query_mod_from_eip(p[0], p[1], room(l, a[3], a[2]), p[2], p[3], value(a[5]))) },
    // DosAllocThreadLocalMemory(cb, p).
    WeNative { module: "DOSCALLS", name: "DosAllocThreadLocalMemory",
               handler: |l, _v, _i, a| through(l, &[(a[1], POINTER_PLACE)], |p| raised(l, p[0], |place| l.dos_alloc_thread_local_memory(value(a[0]), place))) },
    // Round nineteen, second step: the file calls that went through the
    // boundary's copies, by the lengths their handlers read and write.
    // DosDelete / DosForceDelete / DosDeleteDir / DosSetCurrentDir(psz).
    WeNative { module: "DOSCALLS", name: "DosDelete", handler: |l, _v, _i, a| through(l, &[(a[0], Span::Str)], |p| l.dos_delete(p[0])) },
    WeNative { module: "DOSCALLS", name: "DosForceDelete", handler: |l, _v, _i, a| through(l, &[(a[0], Span::Str)], |p| l.dos_delete(p[0])) },
    WeNative { module: "DOSCALLS", name: "DosDeleteDir", handler: |l, _v, _i, a| through(l, &[(a[0], Span::Str)], |p| l.dos_delete_dir(p[0])) },
    WeNative { module: "DOSCALLS", name: "DosSetCurrentDir",
               handler: |l, _v, _i, a| through(l, &[(a[0], Span::Str)], |p| l.dos_set_current_dir(p[0])) },
    // DosMove(pszOld, pszNew) / DosCopy(pszOld, pszNew, option).
    WeNative { module: "DOSCALLS", name: "DosMove",
               handler: |l, _v, _i, a| through(l, &[(a[0], Span::Str), (a[1], Span::Str)], |p| l.dos_move(p[0], p[1])) },
    WeNative { module: "DOSCALLS", name: "DosCopy",
               handler: |l, _v, _i, a| through(l, &[(a[0], Span::Str), (a[1], Span::Str)], |p| l.dos_copy(p[0], p[1], value(a[2]))) },
    // DosSearchPath(flag, pszPathOrName, pszFilename, pBuf, cbBuf).
    WeNative { module: "DOSCALLS", name: "DosSearchPath",
               handler: |l, _v, _i, a| through(l, &[(a[1], Span::Str), (a[2], Span::Str), (a[3], written(room(l, a[3], a[4])))],
                                              |p| l.dos_search_path(value(a[0]), p[0], p[1], p[2], room(l, a[3], a[4]))) },
    // DosQueryAppType(pszName, pFlags).
    WeNative { module: "DOSCALLS", name: "DosQueryAppType",
               handler: |l, _v, _i, a| through(l, &[(a[0], Span::Str), (a[1], PLACE)], |p| l.dos_query_app_type(p[0], p[1])) },
    // DosQueryFSInfo / DosSetFSInfo(disknum, infolevel, pBuf, cbBuf).
    WeNative { module: "DOSCALLS", name: "DosQueryFSInfo",
               handler: |l, _v, _i, a| through(l, &[(a[2], written(room(l, a[2], a[3])))], |p| l.dos_query_fs_info(value(a[0]), value(a[1]), p[0], room(l, a[2], a[3]))) },
    WeNative { module: "DOSCALLS", name: "DosSetFSInfo",
               handler: |l, _v, _i, a| through(l, &[(a[2], read(room(l, a[2], a[3])))], |p| l.dos_set_fs_info(value(a[0]), value(a[1]), p[0], room(l, a[2], a[3]))) },
    // DosQueryCurrentDisk(pdisknum, plogical); DosQueryVerify(pBool).
    WeNative { module: "DOSCALLS", name: "DosQueryCurrentDisk",
               handler: |l, _v, _i, a| through(l, &[(a[0], PLACE), (a[1], PLACE)], |p| l.dos_query_current_disk(p[0], p[1])) },
    WeNative { module: "DOSCALLS", name: "DosQueryVerify", handler: |l, _v, _i, a| through(l, &[(a[0], PLACE)], |p| l.dos_query_verify(p[0])) },
    // DosQueryHType(hFile, pType, pAttr); DosQueryFHState(hFile, pMode) /
    // DosProtectQueryFHState(…, fhFileHandleLockID); DosDupHandle(hFile, phNew).
    WeNative { module: "DOSCALLS", name: "DosQueryHType",
               handler: |l, _v, _i, a| through(l, &[(a[1], PLACE), (a[2], PLACE)], |p| l.dos_query_h_type(value(a[0]), p[0], p[1])) },
    WeNative { module: "DOSCALLS", name: "DosQueryFHState",
               handler: |l, _v, _i, a| through(l, &[(a[1], PLACE)], |p| l.plain(value(a[0]), || l.dos_query_fh_state(value(a[0]), p[0]))) },
    WeNative { module: "DOSCALLS", name: "DosProtectQueryFHState",
               handler: |l, _v, _i, a| through(l, &[(a[1], PLACE)], |p| l.dos_protect(value(a[0]), value(a[2]), || l.dos_query_fh_state(value(a[0]), p[0]))) },
    WeNative { module: "DOSCALLS", name: "DosDupHandle",
               handler: |l, _v, _i, a| through(l, &[(a[1], PLACE)], |p| l.plain(value(a[0]), || l.dos_dup_handle(value(a[0]), p[0]))) },
    // DosSetFilePtr(hFile, ib, method, ibActual) / DosProtectSetFilePtr(…, fhFileHandleLockID).
    WeNative { module: "DOSCALLS", name: "DosSetFilePtr",
               handler: |l, _v, _i, a| through(l, &[(a[3], PLACE)], |p| l.plain(value(a[0]), || l.dos_set_file_ptr(value(a[0]), value(a[1]) as i32, value(a[2]), p[0]))) },
    WeNative { module: "DOSCALLS", name: "DosProtectSetFilePtr",
               handler: |l, _v, _i, a| through(l, &[(a[3], PLACE)], |p| {
                   l.dos_protect(value(a[0]), value(a[4]), || l.dos_set_file_ptr(value(a[0]), value(a[1]) as i32, value(a[2]), p[0]))
               }) },
    // DosSetRelMaxFH(pcbReqCount, pcbCurMaxFH).
    WeNative { module: "DOSCALLS", name: "DosSetRelMaxFH",
               handler: |l, _v, _i, a| through(l, &[(a[0], PLACE), (a[1], PLACE)], |p| l.dos_set_rel_max_fh(p[0], p[1])) },
    // DosSetFileLocks(hFile, pflUnlock, pflLock, timeout, flags) /
    // DosProtectSetFileLocks(…, fhFileHandleLockID); DosCancelLockRequest(hFile, pflLock).
    WeNative { module: "DOSCALLS", name: "DosSetFileLocks",
               handler: |l, _v, _i, a| through(l, &[(a[1], FILELOCK), (a[2], FILELOCK)],
                                              |p| l.plain(value(a[0]), || l.dos_set_file_locks(value(a[0]), p[0], p[1], value(a[3]), value(a[4])))) },
    WeNative { module: "DOSCALLS", name: "DosProtectSetFileLocks",
               handler: |l, _v, _i, a| through(l, &[(a[1], FILELOCK), (a[2], FILELOCK)],
                                              |p| l.dos_protect_set_file_locks(value(a[0]), p[0], p[1], value(a[3]), value(a[4]), value(a[5]))) },
    WeNative { module: "DOSCALLS", name: "DosCancelLockRequest",
               handler: |l, _v, _i, a| through(l, &[(a[1], FILELOCK)], |p| l.plain(value(a[0]), || l.dos_cancel_lock_request(value(a[0]), p[0], false))) },
    // DosProtectSetFileInfo(hf, ulInfoLevel, pInfoBuf, cbInfoBuf, fhFileHandleLockID).
    WeNative { module: "DOSCALLS", name: "DosProtectSetFileInfo",
               handler: |l, _v, _i, a| ApiResult::Normal(l.dos_protect(value(a[0]), value(a[4]), || {
                   info_buffer(l, value(a[1]), SET_EA_LEVELS, a[2], room(l, a[2], a[3]), false,
                               |buffer| l.dos_set_file_info(value(a[0]), value(a[1]), buffer, room(l, a[2], a[3])))
               })) },
    // Stage 3b (round twenty): the rest of DOSCALLS that went through the
    // boundary's copies.
    // DosGetInfoSeg(pselGlobal, pselLocal): two selectors.
    WeNative { module: "DOSCALLS", name: "DosGetInfoSeg",
               handler: |l, _v, i, a| through(l, &[(a[0], written(2)), (a[1], written(2))], |p| l.dos_get_info_seg(i, p[0], p[1])) },
    // DosErrClass(code, pClass, pAction, pLocus).
    WeNative { module: "DOSCALLS", name: "DosErrClass",
               handler: |l, _v, _i, a| through(l, &[(a[1], PLACE), (a[2], PLACE), (a[3], PLACE)], |p| l.dos_err_class(value(a[0]), p[0], p[1], p[2])) },
    // DosGetDateTime / DosSetDateTime(pdt).
    WeNative { module: "DOSCALLS", name: "DosGetDateTime",
               handler: |l, _v, _i, a| through(l, &[(a[0], written(DATETIME_BYTES))], |p| l.dos_get_date_time(p[0])) },
    WeNative { module: "DOSCALLS", name: "DosSetDateTime",
               handler: |l, _v, _i, a| through(l, &[(a[0], read(DATETIME_BYTES))], |p| l.dos_set_date_time(p[0])) },
    // DosTmrQueryFreq(pulTmrFreq) / DosTmrQueryTime(pqwTmrTime).
    WeNative { module: "DOSCALLS", name: "DosTmrQueryFreq", handler: |l, _v, _i, a| through(l, &[(a[0], PLACE)], |p| l.dos_tmr_query_freq(p[0])) },
    WeNative { module: "DOSCALLS", name: "DosTmrQueryTime", handler: |l, _v, _i, a| through(l, &[(a[0], written(8))], |p| l.dos_tmr_query_time(p[0])) },
    // DosAsyncTimer / DosStartTimer(msec, hsem, phtimer).
    WeNative { module: "DOSCALLS", name: "DosAsyncTimer",
               handler: |l, _v, _i, a| through(l, &[(a[2], PLACE)], |p| l.dos_start_timer(value(a[0]), value(a[1]), p[0], false)) },
    WeNative { module: "DOSCALLS", name: "DosStartTimer",
               handler: |l, _v, _i, a| through(l, &[(a[2], PLACE)], |p| l.dos_start_timer(value(a[0]), value(a[1]), p[0], true)) },
    // DosCreatePipe(phfRead, phfWrite, cb); DosCreateNPipe(pszName, pHpipe, …);
    // DosQueryNPHState(hpipe, pState); DosWaitNPipe(pszName, msec).
    WeNative { module: "DOSCALLS", name: "DosCreatePipe",
               handler: |l, _v, _i, a| through(l, &[(a[0], PLACE), (a[1], PLACE)], |p| l.dos_create_pipe(p[0], p[1], value(a[2]))) },
    WeNative { module: "DOSCALLS", name: "DosCreateNPipe",
               handler: |l, _v, _i, a| through(l, &[(a[0], Span::Str), (a[1], PLACE)], |p| {
                   l.dos_create_npipe(p[0], p[1], value(a[2]), value(a[3]), value(a[4]), value(a[5]), value(a[6]))
               }) },
    WeNative { module: "DOSCALLS", name: "DosQueryNPHState",
               handler: |l, _v, _i, a| through(l, &[(a[1], PLACE)], |p| l.dos_query_nph_state(value(a[0]), p[0])) },
    WeNative { module: "DOSCALLS", name: "DosWaitNPipe",
               handler: |l, _v, _i, a| through(l, &[(a[0], Span::Str)], |p| l.dos_wait_npipe(p[0], value(a[1]))) },
    // DosQueryNPipeSemState(hsem, pnpss, cbBuf).
    WeNative { module: "DOSCALLS", name: "DosQueryNPipeSemState",
               handler: |l, _v, _i, a| through(l, &[(a[1], written(room(l, a[1], a[2])))], |p| l.dos_query_npipe_sem_state(value(a[0]), p[0], room(l, a[1], a[2]))) },
    // DosWaitChild(action, option, pres, ppid, pid).
    WeNative { module: "DOSCALLS", name: "DosWaitChild",
               handler: |l, _v, _i, a| through(l, &[(a[2], written(RESULTCODES_BYTES)), (a[3], PLACE)],
                                              |p| l.dos_wait_child(value(a[0]), value(a[1]), p[0], p[1], value(a[4]))) },
    // DosExecPgm(pObjname, cbObjname, execFlag, pArg, pEnv, pRes, pName).
    WeNative { module: "DOSCALLS", name: "DosExecPgm",
               handler: |l, _v, _i, a| through(l, &[(a[0], written(room(l, a[0], a[1]))), (a[3], strings(l, a[3], true)), (a[4], strings(l, a[4], false)),
                                                    (a[5], written(RESULTCODES_BYTES)), (a[6], Span::Str)],
                                              |p| l.dos_exec_pgm(p[0], room(l, a[0], a[1]), value(a[2]), p[1], p[2], p[3], p[4])) },
    // DosWaitThread(ptid, option).
    WeNative { module: "DOSCALLS", name: "DosWaitThread",
               handler: |l, _v, i, a| through(l, &[(a[0], PLACE)], |p| l.dos_wait_thread(i, p[0], value(a[1]))) },
    // DosQueryCp(cb, arCP, pcCP).
    WeNative { module: "DOSCALLS", name: "DosQueryCp",
               handler: |l, _v, _i, a| through(l, &[(a[1], written(room(l, a[1], a[0]))), (a[2], PLACE)], |p| l.dos_query_cp(room(l, a[1], a[0]), p[0], p[1])) },
    // DosQueryModuleHandle(pszModname, phmod); DosQueryProcType(hmod, ordinal,
    // pszName, pulProcType); DosQueryResourceSize(hmod, idt, idn, pulSize);
    // DosSetExtLIBPATH(pszExtLIBPATH, flags).
    WeNative { module: "DOSCALLS", name: "DosQueryModuleHandle",
               handler: |l, _v, _i, a| through(l, &[(a[0], Span::Str), (a[1], PLACE)], |p| l.dos_query_module_handle(p[0], p[1])) },
    WeNative { module: "DOSCALLS", name: "DosQueryProcType",
               handler: |l, _v, _i, a| through(l, &[(a[2], Span::Str), (a[3], PLACE)], |p| l.dos_query_proc_type(value(a[0]), value(a[1]), p[0], p[1])) },
    WeNative { module: "DOSCALLS", name: "DosQueryResourceSize",
               handler: |l, _v, _i, a| through(l, &[(a[3], PLACE)], |p| l.dos_query_resource_size(value(a[0]), value(a[1]), value(a[2]), p[0])) },
    WeNative { module: "DOSCALLS", name: "DosSetExtLIBPATH",
               handler: |l, _v, _i, a| through(l, &[(a[0], Span::Str)], |p| l.dos_set_ext_libpath(p[0], value(a[1]))) },
    // Event and mutex semaphores: Create(pszName, ph, flAttr, state),
    // Open(pszName, ph), Reset / Query(h, pulPostCt), DosQueryMutexSem(h,
    // ppid, ptid, pulCount).
    WeNative { module: "DOSCALLS", name: "DosCreateEventSem",
               handler: |l, _v, _i, a| through(l, &[(a[0], Span::Str), (a[1], PLACE)], |p| l.dos_create_event_sem(p[0], p[1], value(a[2]), value(a[3]))) },
    WeNative { module: "DOSCALLS", name: "DosOpenEventSem",
               handler: |l, _v, _i, a| through(l, &[(a[0], Span::Str), (a[1], PLACE)], |p| l.dos_open_event_sem(p[0], p[1])) },
    WeNative { module: "DOSCALLS", name: "DosResetEventSem",
               handler: |l, _v, _i, a| through(l, &[(a[1], PLACE)], |p| l.dos_reset_event_sem(value(a[0]), p[0])) },
    WeNative { module: "DOSCALLS", name: "DosQueryEventSem",
               handler: |l, _v, _i, a| through(l, &[(a[1], PLACE)], |p| l.dos_query_event_sem(value(a[0]), p[0])) },
    WeNative { module: "DOSCALLS", name: "DosCreateMutexSem",
               handler: |l, _v, i, a| through(l, &[(a[0], Span::Str), (a[1], PLACE)], |p| l.dos_create_mutex_sem(i, p[0], p[1], value(a[2]), value(a[3]))) },
    WeNative { module: "DOSCALLS", name: "DosOpenMutexSem",
               handler: |l, _v, _i, a| through(l, &[(a[0], Span::Str), (a[1], PLACE)], |p| l.dos_open_mutex_sem(p[0], p[1])) },
    WeNative { module: "DOSCALLS", name: "DosQueryMutexSem",
               handler: |l, _v, _i, a| through(l, &[(a[1], PLACE), (a[2], PLACE), (a[3], PLACE)], |p| l.dos_query_mutex_sem(value(a[0]), p[0], p[1], p[2])) },
    // Muxwait semaphores: DosCreateMuxWaitSem(pszName, phmux, cSemRec,
    // pSemRec, flAttr), its records as many as it says (the handler
    // refuses more than it holds before it reads them).
    WeNative { module: "DOSCALLS", name: "DosCreateMuxWaitSem",
               handler: |l, _v, _i, a| through(l, &[(a[0], Span::Str), (a[1], PLACE), (a[3], read(value(a[2]).min(MAX_SEMRECORDS) * SEMRECORD_BYTES))],
                                              |p| l.dos_create_mux_wait_sem(p[0], p[1], value(a[2]), p[2], value(a[4]))) },
    WeNative { module: "DOSCALLS", name: "DosOpenMuxWaitSem",
               handler: |l, _v, _i, a| through(l, &[(a[0], Span::Str), (a[1], PLACE)], |p| l.dos_open_mux_wait_sem(p[0], p[1])) },
    // DosWaitMuxWaitSem(hmux, ulTimeout, pulUser); DosAddMuxWaitSem(hmux, pSemRec).
    WeNative { module: "DOSCALLS", name: "DosWaitMuxWaitSem",
               handler: |l, _v, i, a| through(l, &[(a[2], PLACE)], |p| l.dos_wait_mux_wait_sem(i, value(a[0]), value(a[1]), p[0])) },
    WeNative { module: "DOSCALLS", name: "DosAddMuxWaitSem",
               handler: |l, _v, _i, a| through(l, &[(a[1], read(SEMRECORD_BYTES))], |p| l.dos_add_mux_wait_sem(value(a[0]), p[0])) },
    // DosQueryMuxWaitSem(hmux, pcSemRec, pSemRec, pflAttr): room for as
    // many records as the count's place says, at most what a muxwait holds.
    WeNative { module: "DOSCALLS", name: "DosQueryMuxWaitSem",
               handler: |l, _v, _i, a| {
                   let room = l.read_at::<u32>(GuestPtr::wide(a[1])).unwrap_or(0).min(MAX_SEMRECORDS);
                   through(l, &[(a[1], PLACE), (a[2], written(room * SEMRECORD_BYTES)), (a[3], PLACE)],
                           |p| l.dos_query_mux_wait_sem(value(a[0]), p[0], p[1], p[2]))
               } },
    // DosSetSignalExceptionFocus(flag, pulTimes); DosEnterMustComplete /
    // DosExitMustComplete(pulNesting).
    WeNative { module: "DOSCALLS", name: "DosSetSignalExceptionFocus",
               handler: |l, _v, _i, a| through(l, &[(a[1], PLACE)], |p| l.dos_set_signal_exception_focus(value(a[0]), p[0])) },
    WeNative { module: "DOSCALLS", name: "DosEnterMustComplete", handler: |l, _v, i, a| through(l, &[(a[0], PLACE)], |p| l.dos_must_complete(i, p[0], true)) },
    WeNative { module: "DOSCALLS", name: "DosExitMustComplete", handler: |l, _v, i, a| through(l, &[(a[0], PLACE)], |p| l.dos_must_complete(i, p[0], false)) },
    // DosFreeThreadLocalMemory(p): the thread-local words' address, below 4 GB.
    WeNative { module: "DOSCALLS", name: "DosFreeThreadLocalMemory",
               handler: |l, _v, _i, a| ApiResult::Normal(l.dos_free_thread_local_memory(address(l, a[0]))) },
    // Refused for the most part, as for a 32-bit program.
    WeNative { module: "DOSCALLS", name: "DosDevIOCtl",
               handler: |l, _v, _i, a| ApiResult::Normal(l.dos_dev_ioctl(value(a[0]), value(a[1]), value(a[2]), address(l, a[3]), value(a[4]), address(l, a[5]),
                                                                       address(l, a[6]), value(a[7]), address(l, a[8]))) },
    // DosFSCtl(pData, cbData, pcbData, pParms, cbParms, pcbParms, function,
    // pszRoute, hFile, method): its one function reads no parameters.
    WeNative { module: "DOSCALLS", name: "DosFSCtl",
               handler: |l, _v, _i, a| through(l, &[(a[0], written(room(l, a[0], a[1]))), (a[2], PLACE), (a[7], Span::Str)],
                                              |p| l.dos_fs_ctl(p[0], room(l, a[0], a[1]), p[1], value(a[6]), p[2], value(a[8]), value(a[9]))) },
    WeNative { module: "DOSCALLS", name: "DosDebug",
               handler: |l, _v, _i, a| ApiResult::Normal(if l.read_at::<u32>(GuestPtr::wide(a[0])).is_some() { ERROR_INVALID_FUNCTION } else { ERROR_INVALID_PARAMETER }) },
    WeNative { module: "DOSCALLS", name: "DosQuerySysState",
               handler: |l, _v, _i, a| ApiResult::Normal(l.dos_query_sys_state(value(a[0]), value(a[1]), value(a[2]), value(a[3]), address(l, a[4]), value(a[5]))) },
    // The sub-allocator: a pool in the reservation area is the area's own
    // (`suballoc.rs`), one below 4 GB or in the window the handlers'.
    // DosSubSetMem(pbBase, flag, cb); DosSubAllocMem(pbBase, ppb, cb), the
    // block's address in a pointer's place; DosSubFreeMem(pbBase, pb, cb);
    // DosSubUnsetMem(pbBase).
    WeNative { module: "DOSCALLS", name: "DosSubSetMem",
               handler: |l, _v, _i, a| ApiResult::Normal(match l.ext_of(GuestPtr::wide(a[0])) {
                   Some(_) => l.area_sub_set_mem(a[0], value(a[1]), value(a[2])),
                   None => l.dos_sub_set_mem(address(l, a[0]), value(a[1]), value(a[2])),
               }) },
    WeNative { module: "DOSCALLS", name: "DosSubAllocMem",
               handler: |l, _v, _i, a| match l.ext_of(GuestPtr::wide(a[0])) {
                   Some(_) => ApiResult::Normal(l.area_sub_alloc_mem(a[0], GuestPtr::wide(a[1]), value(a[2]))),
                   None => through(l, &[(a[1], POINTER_PLACE)], |p| raised(l, p[0], |place| l.dos_sub_alloc_mem(address(l, a[0]), place, value(a[2])))),
               } },
    WeNative { module: "DOSCALLS", name: "DosSubFreeMem",
               handler: |l, _v, _i, a| ApiResult::Normal(match l.ext_of(GuestPtr::wide(a[0])) {
                   Some(_) => l.area_sub_free_mem(a[0], a[1], value(a[2])),
                   None => l.dos_sub_free_mem(address(l, a[0]), address(l, a[1]), value(a[2])),
               }) },
    WeNative { module: "DOSCALLS", name: "DosSubUnsetMem",
               handler: |l, _v, _i, a| ApiResult::Normal(match l.ext_of(GuestPtr::wide(a[0])) {
                   Some(_) => l.area_sub_unset_mem(a[0]),
                   None => l.dos_sub_unset_mem(address(l, a[0])),
               }) },
    WeNative { module: "DOSCALLS", name: "DosListIO",
               handler: |l, _v, _i, a| ApiResult::Normal(l.dos_list_io_at(value(a[0]), value(a[1]), GuestPtr::wide(a[2]), false)) },
    WeNative { module: "DOSCALLS", name: "DosListIOL",
               handler: |l, _v, _i, a| ApiResult::Normal(l.dos_list_io_at(value(a[0]), value(a[1]), GuestPtr::wide(a[2]), true)) },
    // DosLoadModule(pszFailName, cbFailName, pszModName, phmod): the
    // handle's place is written after the module's `_DLL_InitTerm` ran,
    // when the call's copies are gone, so a chain is given the place as
    // the program passed it (`we_load_module_result`).
    WeNative { module: "DOSCALLS", name: "DosLoadModule",
               handler: |l, _v, _i, a| {
                   let mut result = None;
                   let refused = low(l, &[(a[0], written(room(l, a[0], a[1]))), (a[2], Span::Str), (a[3], PLACE)], |p| {
                       result = Some(l.dos_load_module(p[0], room(l, a[0], a[1]), p[1], p[2]));
                       NO_ERROR
                   });
                   // No result: a span the copies cannot hold, the handler
                   // never ran. With one the module's initialization goes
                   // on, also when a copy could not be written back.
                   match result {
                       Some(result) => l.we_load_module_result(result, GuestPtr::wide(a[3])),
                       None => ApiResult::Normal(refused),
                   }
               } },
    // Queues (QUECALLS). An element's data is not read: its address goes
    // to the reader as the writer gave it, 64 bits of it.
    WeNative { module: "QUECALLS", name: "DosCreateQueue",
               handler: |l, _v, _i, a| through(l, &[(a[0], PLACE), (a[2], Span::Str)], |p| l.dos_create_queue(p[0], value(a[1]), p[1])) },
    WeNative { module: "QUECALLS", name: "DosOpenQueue",
               handler: |l, _v, _i, a| through(l, &[(a[0], PLACE), (a[1], PLACE), (a[2], Span::Str)], |p| l.dos_open_queue(p[0], p[1], p[2])) },
    WeNative { module: "QUECALLS", name: "DosQueryQueue",
               handler: |l, _v, _i, a| through(l, &[(a[1], PLACE)], |p| l.dos_query_queue(value(a[0]), p[0])) },
    // DosWriteQueue(hq, request, cbData, pbData, priority).
    WeNative { module: "QUECALLS", name: "DosWriteQueue",
               handler: |l, _v, _i, a| ApiResult::Normal(l.write_queue(value(a[0]), value(a[1]), value(a[2]), a[3], value(a[4]))) },
    // DosReadQueue(hq, pRequest, pcbData, ppbuf, element, fWait, pbPriority, hsem).
    WeNative { module: "QUECALLS", name: "DosReadQueue",
               handler: |l, _v, _i, a| ApiResult::Normal(l.read_queue(value(a[0]), value(a[4]), value(a[5]), value(a[7]), &|e| give_element(l, e, a[1], a[2], a[3], a[6]))) },
    // DosPeekQueue(hq, pRequest, pcbData, ppbuf, pElement, fWait, pbPriority, hsem).
    WeNative { module: "QUECALLS", name: "DosPeekQueue",
               handler: |l, _v, _i, a| {
                   let element = GuestPtr::wide(a[4]);
                   let after = l.read_at::<u32>(element).unwrap_or(0);
                   ApiResult::Normal(l.peek_queue(value(a[0]), after, value(a[5]), value(a[7]), &|e| {
                       give_element(l, e, a[1], a[2], a[3], a[6]) && l.write_at::<u32>(element, e.id).is_some()
                   }))
               } },
    // NLS: DosQueryCtryInfo(cb, pcc, pci, pcbActual), DosQueryDBCSEnv(cb,
    // pcc, pBuf), DosMapCase(cb, pcc, pch), DosQueryCollate(cb, pcc, pch,
    // pcch). A table is at most what its kind holds.
    WeNative { module: "NLS", name: "DosQueryCtryInfo",
               handler: |l, _v, _i, a| ApiResult::Normal(l.zeroed_after(GuestPtr::wide(a[2]), value(a[0]), COUNTRYINFO_BYTES, || {
                   let cb = value(a[0]).min(COUNTRYINFO_BYTES);
                   low(l, &[(a[1], read(COUNTRYCODE_BYTES)), (a[2], written(cb)), (a[3], PLACE)], |p| l.dos_query_ctry_info(cb, p[0], p[1], p[2]))
               })) },
    WeNative { module: "NLS", name: "DosQueryDBCSEnv",
               handler: |l, _v, _i, a| through(l, &[(a[1], read(COUNTRYCODE_BYTES)), (a[2], written(value(a[0]).min(NLS_TABLE_BYTES)))],
                                              |p| l.dos_query_dbcs_env(value(a[0]), p[0], p[1])) },
    WeNative { module: "NLS", name: "DosMapCase",
               handler: |l, _v, _i, a| through(l, &[(a[1], read(COUNTRYCODE_BYTES))], |p| l.dos_map_case(value(a[0]), p[0], GuestPtr::wide(a[2]))) },
    WeNative { module: "NLS", name: "DosQueryCollate",
               handler: |l, _v, _i, a| ApiResult::Normal(l.zeroed_after(GuestPtr::wide(a[2]), value(a[0]), NLS_TABLE_BYTES, || {
                   let cb = value(a[0]).min(NLS_TABLE_BYTES);
                   low(l, &[(a[1], read(COUNTRYCODE_BYTES)), (a[2], written(cb)), (a[3], PLACE)], |p| l.dos_query_collate(cb, p[0], p[1], p[2]))
               })) },
    // MSG: DosPutMessage(hf, cbMsg, pBuf); DosQueryMessageCP(pb, cb, pszFile,
    // pcbBuf); DosInsertMessage(pTable, cTable, pszMsg, cbMsg, pBuf, cbBuf,
    // pcbMsg), its table's 8-byte entries read where they are.
    WeNative { module: "MSG", name: "DosPutMessage",
               handler: |l, _v, _i, a| ApiResult::Normal(l.dos_put_message(value(a[0]), value(a[1]), GuestPtr::wide(a[2]))) },
    WeNative { module: "MSG", name: "DosQueryMessageCP",
               handler: |l, _v, _i, a| through(l, &[(a[0], written(value(a[1]).min(MESSAGE_CP_BYTES))), (a[2], Span::Str), (a[3], PLACE)],
                                              |p| l.dos_query_message_cp(p[0], value(a[1]), p[1], p[2])) },
    WeNative { module: "MSG", name: "DosInsertMessage",
               handler: |l, _v, _i, a| {
                   let (count, len, room) = (value(a[1]), value(a[3]), room(l, a[4], a[5]));
                   ApiResult::Normal(message_table(l, a[0], count, |table| {
                       // A longer text is refused before it is read.
                       low(l, &[(a[2], read(len.min(THROUGH_LOW_MAX))), (a[4], written(room)), (a[6], PLACE)], |p| l.dos_insert_message(table, count, p[0], len, p[1], room, p[2]))
                   }))
               } },
    // The program's own help text (`pm_ddf.rs`, ADR-0254). An HDDF is a
    // number, whatever its type says.
    WeNative { module: "HELPMGR", name: "DdfInitialize",
               handler: |l, _v, i, a| ApiResult::Normal(l.ddf_initialize(i, value(a[0]), value(a[1]), value(a[2]))) },
    WeNative { module: "HELPMGR", name: "DdfPara",
               handler: |l, _v, i, a| ApiResult::Normal(l.ddf_para(i, value(a[0]))) },
    WeNative { module: "HELPMGR", name: "DdfSetFormat",
               handler: |l, _v, i, a| ApiResult::Normal(l.ddf_set_format(i, value(a[0]), value(a[1]))) },
    WeNative { module: "HELPMGR", name: "DdfSetTextAlign",
               handler: |l, _v, i, a| ApiResult::Normal(l.ddf_set_text_align(i, value(a[0]), value(a[1]))) },
    WeNative { module: "HELPMGR", name: "DdfSetColor",
               handler: |l, _v, i, a| ApiResult::Normal(l.ddf_set_color(i, value(a[0]), value(a[1]), value(a[2]))) },
    WeNative { module: "HELPMGR", name: "DdfInform",
               handler: |l, _v, i, a| ApiResult::Normal(l.ddf_inform(i, value(a[0]), GuestPtr::wide(a[1]), value(a[2]))) },
    WeNative { module: "HELPMGR", name: "DdfSetFontStyle",
               handler: |l, _v, i, a| ApiResult::Normal(l.ddf_set_font_style(i, value(a[0]), value(a[1]))) },
    WeNative { module: "HELPMGR", name: "DdfHyperText",
               handler: |l, _v, i, a| ApiResult::Normal(l.ddf_hyper_text(i, value(a[0]), GuestPtr::wide(a[1]), GuestPtr::wide(a[2]), value(a[3]))) },
    WeNative { module: "HELPMGR", name: "DdfBeginList",
               handler: |l, _v, i, a| ApiResult::Normal(l.ddf_begin_list(i, value(a[0]), value(a[1]), (value(a[2]), value(a[3])))) },
    WeNative { module: "HELPMGR", name: "DdfListItem",
               handler: |l, _v, i, a| ApiResult::Normal(l.ddf_list_item(i, value(a[0]), GuestPtr::wide(a[1]), GuestPtr::wide(a[2]))) },
    WeNative { module: "HELPMGR", name: "DdfEndList",
               handler: |l, _v, i, a| ApiResult::Normal(l.ddf_end_list(i, value(a[0]))) },
    WeNative { module: "HELPMGR", name: "DdfText",
               handler: |l, _v, i, a| ApiResult::Normal(l.ddf_text(i, value(a[0]), GuestPtr::wide(a[1]))) },
    WeNative { module: "HELPMGR", name: "DdfMetafile",
               handler: |l, _v, i, a| ApiResult::Normal(l.ddf_metafile(i, value(a[0]), value(a[1]), GuestPtr::wide(a[2]))) },
    WeNative { module: "HELPMGR", name: "DdfSetFont",
               handler: |l, _v, i, a| ApiResult::Normal(l.ddf_set_font(i, value(a[0]), GuestPtr::wide(a[1]), (value(a[2]), value(a[3])))) },
    WeNative { module: "HELPMGR", name: "DdfBitmap",
               handler: |l, _v, i, a| ApiResult::Normal(l.ddf_bitmap(i, value(a[0]), value(a[1]), value(a[2]))) },
    // UCONV: UniCreateUconvObject(ucsName, puobj), the object a pointer's
    // place; the conversions' places and buffers at the program's width,
    // read and written where they are (`uconv::Conversion`).
    WeNative { module: "UCONV", name: "UniCreateUconvObject",
               handler: |l, _v, _i, a| through(l, &[(a[0], ucs_string(l, a[0])), (a[1], POINTER_PLACE)],
                                              |p| raised(l, p[1], |place| l.uni_create_uconv_object(p[0], place))) },
    WeNative { module: "UCONV", name: "UniUconvToUcs",
               handler: |l, _v, _i, a| ApiResult::Normal(l.uni_uconv_to_ucs_at(address(l, a[0]), Conversion::wide([a[1], a[2], a[3], a[4], a[5]]))) },
    WeNative { module: "UCONV", name: "UniUconvFromUcs",
               handler: |l, _v, _i, a| ApiResult::Normal(l.uni_uconv_from_ucs_at(address(l, a[0]), Conversion::wide([a[1], a[2], a[3], a[4], a[5]]))) },
    WeNative { module: "UCONV", name: "UniFreeUconvObject", handler: |l, _v, _i, a| ApiResult::Normal(l.uni_free_uconv_object(address(l, a[0]))) },
    WeNative { module: "UCONV", name: "UniMapCpToUcsCp", handler: |l, _v, _i, a| ApiResult::Normal(l.uni_map_cp_to_ucs_cp(value(a[0]), GuestPtr::wide(a[1]), a[2])) },
    WeNative { module: "UCONV", name: "UniQueryUconvObject",
               handler: |l, _v, _i, a| ApiResult::Normal(l.uni_query_uconv_object(address(l, a[0]), GuestPtr::wide(a[1]), a[2], GuestPtr::wide(a[3]), GuestPtr::wide(a[4]), GuestPtr::wide(a[5]))) },
    WeNative { module: "UCONV", name: "UniSetUconvObject", handler: |l, _v, _i, a| ApiResult::Normal(l.uni_set_uconv_object(address(l, a[0]), GuestPtr::wide(a[1]))) },
    WeNative { module: "UCONV", name: "UniStrFromUcs",
               handler: |l, _v, _i, a| ApiResult::Normal(l.uni_str_from_ucs(address(l, a[0]), GuestPtr::wide(a[1]), GuestPtr::wide(a[2]), value(a[3]))) },
    WeNative { module: "UCONV", name: "UniStrToUcs",
               handler: |l, _v, _i, a| ApiResult::Normal(l.uni_str_to_ucs(address(l, a[0]), GuestPtr::wide(a[1]), GuestPtr::wide(a[2]), value(a[3]))) },
    // WrpIoStart(hioq, pReq, cReq, pcStarted); WrpIoCollect(hioq, pRes, cMax, pcGot, msTimeout).
    WeNative { module: "WARPINE", name: "WrpIoStart",
               handler: |l, _v, _i, a| ApiResult::Normal(l.wrp_io_start(value(a[0]), GuestPtr::wide(a[1]), value(a[2]), GuestPtr::wide(a[3]))) },
    WeNative { module: "WARPINE", name: "WrpIoCollect",
               handler: |l, _v, _i, a| ApiResult::Normal(l.wrp_io_collect(value(a[0]), GuestPtr::wide(a[1]), value(a[2]), GuestPtr::wide(a[3]), value(a[4]))) },
    // DosStartSession(psd, pidSession, ppid), whose STARTDATA has pointers;
    // DosSetSession(idSession, psd).
    WeNative { module: "SESMGR", name: "DosStartSession",
               handler: |l, _v, _i, a| ApiResult::Normal(l.dos_start_session(GuestPtr::wide(a[0]), GuestPtr::wide(a[1]), GuestPtr::wide(a[2]))) },
    WeNative { module: "SESMGR", name: "DosSetSession",
               handler: |l, _v, _i, a| ApiResult::Normal(l.dos_set_session(value(a[0]), GuestPtr::wide(a[1]))) },
    // WrpNotifyHost(pNote), whose strings are taken where they are.
    WeNative { module: "WARPINE", name: "WrpNotifyHost", handler: |l, _v, _i, a| ApiResult::Normal(l.wrp_notify_host(GuestPtr::wide(a[0]))) },
];

/// The native entry of call `name` of `module`, if it has one.
pub(crate) fn find(module: &str, name: &str) -> Option<&'static WeNative> {
    WE_NATIVE.iter().find(|n| n.module == module && n.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::constants::{ERROR_INVALID_PARAMETER, NO_ERROR, PAG_COMMIT, PAG_READ, PAG_WRITE, WE_EXT_AREA};
    use crate::loader::guest_ptr::NO_MEMORY;
    use crate::loader::vm_backend::mock::MockVcpu;
    use crate::loader::we_exec::{WeRefused, WeResult};
    use crate::loader::we_structs::{LISTIO, LISTIOL};
    use std::sync::atomic::Ordering;

    /// The calls that answer a pointer that is no memory with
    /// `ERROR_INVALID_PARAMETER` whatever their other arguments.
    const ONLY_REFUSALS: &[&str] = &[
        "DosQuerySysInfo", "DosWrite", "DosQueryExtLIBPATH", "DosOpen", "DosProtectOpen", "DosOpenL", "DosProtectOpenL", "DosSetFilePtrL", "DosProtectSetFilePtrL",
        "DosCreateDir", "DosSetPathInfo", "DosSetFileMode", "DosEditName", "DosProtectWrite", "DosSetFileLocksL",
        "DosProtectSetFileLocksL", "DosDevConfig", "DosAllocSharedMem", "DosGetNamedSharedMem", "DosGetSharedMem", "DosGiveSharedMem", "DosQueryMemState",
        "DosAllocThreadLocalMemory", "DosDelete", "DosForceDelete", "DosDeleteDir", "DosSetCurrentDir", "DosMove", "DosCopy", "DosSearchPath", "DosQueryCurrentDisk", "DosQueryVerify", "DosDupHandle",
        "DosSetFilePtr", "DosProtectSetFilePtr", "DosSetRelMaxFH", "DosSetFileLocks", "DosProtectSetFileLocks", "DosGetInfoSeg", "DosErrClass", "DosGetDateTime", "DosSetDateTime",
        "DosTmrQueryFreq", "DosTmrQueryTime", "DosAsyncTimer", "DosStartTimer", "DosCreatePipe", "DosQueryNPipeSemState", "DosWaitChild",
        "DosWaitThread", "DosQueryCp", "DosSetExtLIBPATH", "DosCreateEventSem", "DosResetEventSem", "DosCreateMutexSem", "DosWaitMuxWaitSem", "DosAddMuxWaitSem",
        "DosEnterMustComplete", "DosExitMustComplete", "DosFreeThreadLocalMemory", "DosDebug",
        "DosListIO", "DosListIOL", "DosCreateQueue", "DosQueryCtryInfo", "DosQueryDBCSEnv", "DosMapCase", "DosQueryCollate", "DosPutMessage",
        "DosSetSession", "WrpNotifyHost",
    ];

    /// Arguments that are an address to ask about (`DosQueryMemState`'s),
    /// and a size in 64 bits beside a good pointer, which any number is.
    const ASKED_ABOUT: &[(&str, usize)] = &[("DosQueryMemState", 0), ("UniMapCpToUcsCp", 2)];

    /// Calls that never read what their pointer names, and answer alike
    /// whatever it is (`DosFreeResource`: resources stay with their module).
    /// The lock calls' cancelling takes no range's bytes either.
    /// `DosFSCtl` is a stub that succeeds; a queue passes its element's
    /// data on unread.
    const NEVER_READ: &[&str] = &["DosFreeResource", "DosCancelLockRequest", "DosCancelLockRequestL", "DosWriteQueue"];

    /// One refusal rule (ADR-0213 addendum 2026-12-19), over every native
    /// call: a pointer that is no memory answers the same wherever it
    /// points, as the handler answers such a pointer below 4 GB: the
    /// address that is none there, one in neither the window nor the
    /// area, and one in the area that no block holds.
    #[test]
    fn a_pointer_that_is_no_memory_fails_as_below_4_gb() {
        let l = crate::loader::Loader::new_mock();
        l.shared.we_program.store(true, Ordering::Relaxed);
        assert!(l.enable_we_pool());
        // Each pointer argument its own 64 KB of committed zeros, so two
        // written spans never overlap.
        const SLICE: u64 = 0x1_0000;
        let mut good = 0u64;
        assert_eq!(l.ext_alloc_mem(NATIVE_ARGS as u64 * SLICE, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { good = v; true }), NO_ERROR);
        // An invalid handle (a pipe's range), level and index; a length
        // inside each slice.
        const VALUE: u64 = 0xFFF0;
        // The last page of all too: nothing may sum past 64 bits there.
        let nowhere = [u64::from(NO_MEMORY), 0x7000_0000_0000, WE_EXT_AREA + l.shared.ext_area.load(Ordering::Acquire) - 0x1000, u64::MAX - 0xFFF];
        let mut vcpu = MockVcpu::new();
        let mut only_refusals = Vec::new();
        for n in WE_NATIVE {
            let c = crate::loader::we_calls::WE_CALLS.iter().find(|c| c.module == n.module && c.name == n.name).expect(n.name);
            // A native call of another kind says first how it answers.
            // (UCONV's calls answer an `int`, a ULS code, 0 for success.)
            let plain = c.result == WeResult::Plain || (c.result == WeResult::Signed && matches!(c.module, "UCONV" | "PMMERGE"));
            // (A PM call answers FALSE.)
            let pm = c.refused == WeRefused::PmFailure;
            assert!((pm || c.refused == WeRefused::Code) && plain && c.narrow_values | c.mparams == 0, "{}", n.name);
            // (`null_only` too: a structure the row left NULL only, which the
            // native entry reads where it is.)
            let pointers: Vec<usize> = (0..usize::from(c.args)).filter(|k| (c.pointers | c.null_only) >> k & 1 != 0).collect();
            // A size in 64 bits is all it takes.
            if pointers.is_empty() { continue; }
            let mut answers = Vec::new();
            for &k in &pointers {
                // An address the call is asked about, not memory it
                // reaches: free pages of the area have a state too.
                if ASKED_ABOUT.contains(&(n.name, k)) { continue; }
                for others_good in [false, true] {
                    let call = |at: u64| {
                        let mut a = [0u64; NATIVE_ARGS];
                        for (j, slot) in a.iter_mut().enumerate().take(usize::from(c.args)) {
                            *slot = if !pointers.contains(&j) { VALUE } else if j == k { at } else if others_good { good + j as u64 * SLICE } else { 0 };
                        }
                        match (n.handler)(&l, &mut vcpu, 1, a) {
                            ApiResult::Normal(rc) => rc,
                            _ => panic!("{}: not a plain result", n.name),
                        }
                    };
                    let rcs = nowhere.map(call);
                    assert!(rcs.iter().all(|&rc| rc == rcs[0]), "{} argument {k} (others good: {others_good}): {rcs:?}", n.name);
                    answers.push(rcs[0]);
                }
            }
            if NEVER_READ.contains(&n.name) { continue; }
            assert!(!answers.is_empty(), "{}: no pointer was tried", n.name);
            if pm {
                assert!(answers.iter().all(|&rc| rc == 0), "{}: a PM call with a pointer that is no memory succeeded", n.name);
                continue;
            }
            assert!(answers.iter().all(|&rc| rc != NO_ERROR), "{}: a call with a pointer that is no memory succeeded", n.name);
            if answers.iter().all(|&rc| rc == ERROR_INVALID_PARAMETER) { only_refusals.push(n.name); }
        }
        // Some calls check their arguments' memory first, as for a 32-bit
        // program (DosQuerySysInfo its indexes with its buffer, DosWrite
        // its buffer before its handle); the others show the handler's
        // own earlier answers coming through (a bad handle, level or pipe
        // before the bad pointer).
        // Pinned, so a call that starts or stops checking its memory
        // first is seen.
        assert_eq!(only_refusals, ONLY_REFUSALS, "calls answering only ERROR_INVALID_PARAMETER");
    }

    /// A loader with a WE program's memory past 4 GB, 64 KB of it
    /// committed in the reservation area.
    fn loader_with_area() -> (crate::loader::Loader, u64) {
        let l = crate::loader::Loader::new_mock();
        l.shared.we_program.store(true, Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let mut at = 0u64;
        assert_eq!(l.ext_alloc_mem(0x1_0000, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { at = v; true }), NO_ERROR);
        assert!(at >= WE_EXT_AREA);
        (l, at)
    }

    fn call(l: &crate::loader::Loader, name: &str, args: &[u64]) -> u32 {
        let mut a = [0u64; NATIVE_ARGS];
        a[..args.len()].copy_from_slice(args);
        match (WE_NATIVE.iter().find(|n| n.name == name).unwrap_or_else(|| panic!("{name}")).handler)(l, &mut MockVcpu::new(), 1, a) {
            ApiResult::Normal(rc) => rc,
            _ => panic!("{name}: not a plain result"),
        }
    }

    /// Round nineteen: an `EAOP2` a WE program passes, with its lists, all
    /// in the reservation area (no copy of the boundary's reached them
    /// there): a query's list is filled where the program has it, a set's
    /// is read from there, and one that is no memory fails the call.
    #[test]
    fn an_eaop2_and_its_lists_in_the_area_are_taken() {
        use crate::loader::vfs::{DriveConfig, EaEntry};
        use crate::loader::vfs_hostdir::HostDirBackend;
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::write(tmp.path().join("a.txt"), b"").unwrap();
        let (l, at) = loader_with_area();
        {
            let mut dm = l.shared.drive_mgr.lock_or_recover();
            dm.set_drive_config(2, DriveConfig { host_path: tmp.path().to_path_buf(), label: "T".into(), read_only: false });
            dm.mount(2, Box::new(HostDirBackend::new(tmp.path().to_path_buf()).unwrap()));
            dm.backend(2).unwrap().set_ea("a.txt", &EaEntry { name: "WANT".into(), value: b"yes".to_vec(), flags: 0 }).unwrap();
        }
        let put = |va: u64, bytes: &[u8]| l.write_bytes_at(GuestPtr::wide(va), bytes).expect("the area's memory");
        let (eaop2, gea, fea, path) = (at, at + 0x100, at + 0x200, at + 0x400);
        put(path, b"C:\\a.txt\0");
        // The lists: a GEA2LIST asking for WANT, and room for the answer.
        let list = |name: &[u8], value: &[u8], full: bool| {
            let mut e = if full { vec![0, 0, 0, 0, 0, name.len() as u8, value.len() as u8, 0] } else { vec![0, 0, 0, 0, name.len() as u8] };
            e.extend_from_slice(name);
            e.push(0);
            e.extend_from_slice(value);
            e.resize(e.len().next_multiple_of(4), 0);
            let mut out = ((e.len() + 4) as u32).to_le_bytes().to_vec();
            out.extend(e);
            out
        };
        put(gea, &list(b"WANT", b"", false));
        const ROOM: u32 = 0x100;
        put(fea, &ROOM.to_le_bytes());
        let mut wide = Vec::new();
        for p in [gea, fea] { wide.extend_from_slice(&p.to_le_bytes()); }
        wide.extend_from_slice(&0xFFFFu32.to_le_bytes());
        put(eaop2, &wide);
        let query = |l: &crate::loader::Loader| call(l, "DosQueryPathInfo", &[path, u64::from(FIL_QUERYEASFROMLIST), eaop2, u64::from(EAOP2.size64)]);
        assert_eq!(query(&l), NO_ERROR);
        let answer = l.read_bytes_at(GuestPtr::wide(fea), ROOM as usize).unwrap();
        let has = |bytes: &[u8], what: &[u8]| bytes.windows(what.len()).any(|w| w == what);
        assert!(has(&answer, b"WANT\0yes"), "the full list, where the program has it: {answer:x?}");
        assert_eq!(l.read_bytes_at(GuestPtr::wide(eaop2), 16).unwrap(), wide[..16], "its list pointers left alone");
        assert_eq!(l.read_at::<u32>(GuestPtr::wide(eaop2 + 16)), Some(0), "the error's offset, written back");
        // One address for both lists (the names', with room for the
        // answer): read whole, then answered there.
        let mut both = list(b"WANT", b"", false);
        both[..4].copy_from_slice(&ROOM.to_le_bytes());
        put(gea, &both);
        let mut same = wide.clone();
        same[8..16].copy_from_slice(&gea.to_le_bytes());
        put(eaop2, &same);
        assert_eq!(query(&l), NO_ERROR);
        assert!(has(&l.read_bytes_at(GuestPtr::wide(gea), ROOM as usize).unwrap(), b"WANT\0yes"), "answered over its own names");
        put(gea, &list(b"WANT", b"", false));
        put(eaop2, &wide);
        // Set from a list there, and asked back.
        put(fea, &list(b"MORE", b"new", true));
        assert_eq!(call(&l, "DosSetPathInfo", &[path, u64::from(FIL_QUERYEASIZE), eaop2, u64::from(EAOP2.size64), 0]), NO_ERROR);
        put(gea, &list(b"MORE", b"", false));
        put(fea, &ROOM.to_le_bytes());
        assert_eq!(query(&l), NO_ERROR);
        assert!(has(&l.read_bytes_at(GuestPtr::wide(fea), ROOM as usize).unwrap(), b"MORE\0new"));
        // No memory: the structure itself, then its answer's list.
        let nowhere = WE_EXT_AREA + l.shared.ext_area.load(Ordering::Acquire) - 0x1000;
        assert_ne!(call(&l, "DosQueryPathInfo", &[path, u64::from(FIL_QUERYEASFROMLIST), nowhere, u64::from(EAOP2.size64)]), NO_ERROR);
        let mut bad = wide.clone();
        bad[8..16].copy_from_slice(&nowhere.to_le_bytes());
        put(eaop2, &bad);
        assert_ne!(query(&l), NO_ERROR, "a list that is no memory");
        // NULL stays NULL: a directory made without attributes.
        put(path, b"C:\\made\0");
        assert_eq!(call(&l, "DosCreateDir", &[path, 0]), NO_ERROR);
        assert!(tmp.path().join("made").is_dir());
    }

    /// Round nineteen: a pointer's place the call writes is 8 bytes of
    /// the program's, whole after the call; a buffer sized by its
    /// length's place is filled there; the area's own pages have a state.
    #[test]
    fn places_and_sized_buffers_in_the_area() {
        let (l, at) = loader_with_area();
        let put = |va: u64, bytes: &[u8]| l.write_bytes_at(GuestPtr::wide(va), bytes).expect("the area's memory");
        // DosAllocThreadLocalMemory(cb, p): the thread-local words' address.
        put(at, &u64::MAX.to_le_bytes());
        assert_eq!(call(&l, "DosAllocThreadLocalMemory", &[1, at]), NO_ERROR);
        assert_eq!(l.read_at::<u64>(GuestPtr::wide(at)), Some(u64::from(crate::loader::constants::TLM_PAGE)), "whole, its upper half cleared");
        // A call that fails and writes nothing leaves the place alone.
        put(at + 8, &u64::MAX.to_le_bytes());
        assert_ne!(call(&l, "DosAllocThreadLocalMemory", &[0x1_0000, at + 8]), NO_ERROR);
        assert_eq!(l.read_at::<u64>(GuestPtr::wide(at + 8)), Some(u64::MAX));
        // Without a length's place nothing says how long the buffer is.
        assert_eq!(call(&l, "DosQueryCurrentDir", &[0, at + 0x400, 0]), ERROR_INVALID_PARAMETER);
        // DosQueryCurrentDir(disk, pBuf, pcbBuf): too short says what it
        // needs, long enough is filled.
        let (buffer, length) = (at + 0x100, at + 0x200);
        put(length, &0u32.to_le_bytes());
        assert_eq!(call(&l, "DosQueryCurrentDir", &[0, buffer, length]), crate::loader::constants::ERROR_BUFFER_OVERFLOW);
        let needed = l.read_at::<u32>(GuestPtr::wide(length)).unwrap();
        assert!(needed >= 1);
        put(buffer, &[0xA5; 8]);
        assert_eq!(call(&l, "DosQueryCurrentDir", &[0, buffer, length]), NO_ERROR);
        assert_eq!(l.read_bytes_at(GuestPtr::wide(buffer), needed as usize).unwrap().last(), Some(&0), "the directory and its NUL");
        // DosQueryMemState(pb, pcb, pflState): committed pages are present.
        put(length, &0x1000u32.to_le_bytes());
        assert_eq!(call(&l, "DosQueryMemState", &[at, length, at + 0x300]), NO_ERROR);
        assert_eq!(l.read_at::<u32>(GuestPtr::wide(at + 0x300)), Some(crate::loader::vmem::mem_state(PAG_COMMIT)));
        assert_eq!(call(&l, "DosQueryMemState", &[at, 0, at + 0x300]), ERROR_INVALID_PARAMETER);
        // A shared block is never in the area: as any address that is none.
        assert_eq!(call(&l, "DosGetSharedMem", &[at, u64::from(PAG_READ)]), call(&l, "DosGetSharedMem", &[u64::from(NO_MEMORY), u64::from(PAG_READ)]));
    }

    /// Round nineteen, second step: the file calls with their names,
    /// places and buffers in the reservation area, by the lengths their
    /// handlers know and no row's marks.
    #[test]
    fn file_calls_take_names_and_buffers_in_the_area() {
        use crate::loader::vfs::DriveConfig;
        use crate::loader::vfs_hostdir::HostDirBackend;
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::write(tmp.path().join("a.txt"), b"three places").unwrap();
        let (l, at) = loader_with_area();
        {
            let mut dm = l.shared.drive_mgr.lock_or_recover();
            dm.set_drive_config(2, DriveConfig { host_path: tmp.path().to_path_buf(), label: "T".into(), read_only: false });
            dm.mount(2, Box::new(HostDirBackend::new(tmp.path().to_path_buf()).unwrap()));
        }
        let put = |va: u64, bytes: &[u8]| l.write_bytes_at(GuestPtr::wide(va), bytes).expect("the area's memory");
        let (from, to, place) = (at, at + 0x100, at + 0x200);
        put(from, b"C:\\a.txt\0");
        put(to, b"C:\\b.txt\0");
        assert_eq!(call(&l, "DosCopy", &[from, to, 0]), NO_ERROR);
        assert_eq!(std::fs::read(tmp.path().join("b.txt")).unwrap(), b"three places");
        put(from, b"C:\\c.txt\0");
        assert_eq!(call(&l, "DosMove", &[to, from]), NO_ERROR);
        assert!(tmp.path().join("c.txt").exists() && !tmp.path().join("b.txt").exists());
        assert_eq!(call(&l, "DosDelete", &[from]), NO_ERROR);
        assert!(!tmp.path().join("c.txt").exists());
        // DosSearchPath(flag, path, name, pBuf, cbBuf): the answer written
        // over the name it was asked with (the buffer at the name: the
        // name is read whole before, round eighteen's review).
        put(from, b"C:\\\0");
        put(to, b"a.txt\0");
        assert_eq!(call(&l, "DosSearchPath", &[0, from, to, to, 64]), NO_ERROR);
        let found = l.read_bytes_at(GuestPtr::wide(to), 9).unwrap();
        assert!(found.eq_ignore_ascii_case(b"C:\\a.txt\0"), "{found:x?}");
        // A place: the current disk and the drive map.
        assert_eq!(call(&l, "DosQueryCurrentDisk", &[place, place + 8]), NO_ERROR);
        assert!(l.read_at::<u32>(GuestPtr::wide(place)).is_some_and(|disk| (1..=26).contains(&disk)));
        // DosSetRelMaxFH(pcbReqCount, pcbCurMaxFH): its count read there,
        // and one that cannot be read is no count of 0.
        put(place, &0u32.to_le_bytes());
        assert_eq!(call(&l, "DosSetRelMaxFH", &[place, place + 8]), NO_ERROR);
        assert!(l.read_at::<u32>(GuestPtr::wide(place + 8)).is_some_and(|max| max > 0));
        assert_eq!(call(&l, "DosSetRelMaxFH", &[u64::from(NO_MEMORY), place + 8]), ERROR_INVALID_PARAMETER);
    }

    /// Round twenty: semaphores with their handles' places and a
    /// muxwait's records in the reservation area, the records' room read
    /// from its count's place there.
    #[test]
    fn semaphores_and_their_records_in_the_area() {
        let (l, at) = loader_with_area();
        let put = |va: u64, bytes: &[u8]| l.write_bytes_at(GuestPtr::wide(va), bytes).expect("the area's memory");
        let word = |va: u64| l.read_at::<u32>(GuestPtr::wide(va)).expect("the area's memory");
        let (event, mux, records, count, attr) = (at, at + 8, at + 0x100, at + 0x200, at + 0x208);
        assert_eq!(call(&l, "DosCreateEventSem", &[0, event, 0, 0]), NO_ERROR);
        let hev = word(event);
        assert_ne!(hev, 0);
        // DosCreateMuxWaitSem(pszName, phmux, cSemRec, pSemRec, flAttr).
        put(records, &hev.to_le_bytes());
        put(records + 4, &7u32.to_le_bytes());
        const DCMW_WAIT_ANY: u64 = 2;
        assert_eq!(call(&l, "DosCreateMuxWaitSem", &[0, mux, 1, records, DCMW_WAIT_ANY]), NO_ERROR);
        // DosQueryMuxWaitSem(hmux, pcSemRec, pSemRec, pflAttr): too little
        // room says how much, enough is filled.
        put(records, &[0; 8]);
        put(count, &0u32.to_le_bytes());
        assert_eq!(call(&l, "DosQueryMuxWaitSem", &[u64::from(word(mux)), count, records, attr]), crate::loader::constants::ERROR_PARAM_TOO_SMALL);
        assert_eq!(word(count), 1);
        assert_eq!(call(&l, "DosQueryMuxWaitSem", &[u64::from(word(mux)), count, records, attr]), NO_ERROR);
        assert_eq!((word(records), word(records + 4)), (hev, 7), "the record, where the program has it");
        // DosQueryEventSem(hev, pulPostCt) and DosTmrQueryTime(pqwTmrTime).
        put(count, &9u32.to_le_bytes());
        assert_eq!(call(&l, "DosQueryEventSem", &[u64::from(hev), count]), NO_ERROR);
        assert_eq!(word(count), 0);
        put(attr, &[0; 8]);
        assert_eq!(call(&l, "DosTmrQueryFreq", &[attr]), NO_ERROR);
        assert_ne!(word(attr), 0);
    }

    /// Round twenty: a queue's element whose data is in the area comes
    /// back with its address whole; a conversion's places and buffers
    /// there move on as below 4 GB; a message's table of 8-byte entries
    /// is read there with its strings.
    #[test]
    fn queues_conversions_and_message_tables_in_the_area() {
        let (l, at) = loader_with_area();
        let put = |va: u64, bytes: &[u8]| l.write_bytes_at(GuestPtr::wide(va), bytes).expect("the area's memory");
        let word = |va: u64| l.read_at::<u32>(GuestPtr::wide(va)).expect("the area's memory");
        let wide = |va: u64| l.read_at::<u64>(GuestPtr::wide(va)).expect("the area's memory");
        // DosCreateQueue(phq, attr, pszName); DosWriteQueue(hq, request,
        // cb, pb, priority); DosPeekQueue / DosReadQueue.
        let (hq, name, data, request, count, place, element, priority) = (at, at + 0x10, at + 0x100, at + 0x200, at + 0x210, at + 0x218, at + 0x220, at + 0x228);
        put(name, b"\\QUEUES\\AREA.QUE\0");
        assert_eq!(call(&l, "DosCreateQueue", &[hq, 0, name]), NO_ERROR);
        let queue = u64::from(word(hq));
        assert_eq!(call(&l, "DosWriteQueue", &[queue, 9, 4, data, 0]), NO_ERROR);
        const NOWAIT: u64 = 1;
        put(count, &[0; 4]);
        assert_eq!(call(&l, "DosCreateEventSem", &[0, count, 0, 0]), NO_ERROR);
        let posted = u64::from(word(count));
        put(place, &[0xFF; 8]);
        put(element, &0u32.to_le_bytes());
        assert_eq!(call(&l, "DosPeekQueue", &[queue, request, count, place, element, NOWAIT, priority, posted]), NO_ERROR);
        assert_eq!((wide(place), word(count), word(request + 4)), (data, 4, 9), "the writer's address, whole");
        assert_ne!(word(element), 0);
        put(place, &[0xFF; 8]);
        assert_eq!(call(&l, "DosReadQueue", &[queue, request, count, place, 0, NOWAIT, priority, posted]), NO_ERROR);
        assert_eq!(wide(place), data);
        assert_eq!(call(&l, "DosReadQueue", &[queue, request, count, place, 0, NOWAIT, priority, posted]), crate::loader::constants::ERROR_QUE_EMPTY);
        // A place that is no memory takes no element off.
        assert_eq!(call(&l, "DosWriteQueue", &[queue, 9, 4, data, 0]), NO_ERROR);
        assert_eq!(call(&l, "DosReadQueue", &[queue, request, count, 0x7000_0000_0000, 0, NOWAIT, priority, posted]), ERROR_INVALID_PARAMETER);
        assert_eq!(call(&l, "DosQueryQueue", &[queue, count]), NO_ERROR);
        assert_eq!(word(count), 1);
        assert_eq!(call(&l, "DosReadQueue", &[queue, request, count, place, 0, NOWAIT, priority, posted]), NO_ERROR);
        // The data's word is not an address to a queue: one that looks
        // like the pool's, or the window's, comes back as it was written.
        for cookie in [u64::from(crate::loader::constants::WE_POOL_BASE) + 0x1000, crate::loader::constants::WE_HIGH_BASE + 0x1000, 7] {
            assert_eq!(call(&l, "DosWriteQueue", &[queue, 9, 0, cookie, 0]), NO_ERROR);
            assert_eq!(call(&l, "DosReadQueue", &[queue, request, count, place, 0, NOWAIT, priority, posted]), NO_ERROR);
            assert_eq!(wide(place), cookie);
        }

        // UniCreateUconvObject(ucsName, puobj), an empty name the process
        // codepage's; UniUconvToUcs(uobj, ppIn, pInLeft, ppOut, pOutLeft, pSubs).
        let (uname, object, input, output, places) = (at + 0x300, at + 0x308, at + 0x400, at + 0x500, at + 0x600);
        put(uname, &[0, 0]);
        put(object, &[0xFF; 8]);
        assert_eq!(call(&l, "UniCreateUconvObject", &[uname, object]), 0);
        let uobj = wide(object);
        assert!(uobj != 0 && uobj <= u64::from(u32::MAX), "the object, its place written whole: {uobj:#x}");
        put(input, b"abc");
        for (i, v) in [input, 3, output, 8, 0xFFFF].into_iter().enumerate() { put(places + 8 * i as u64, &v.to_le_bytes()); }
        let conversion = [uobj, places, places + 8, places + 16, places + 24, places + 32];
        assert_eq!(call(&l, "UniUconvToUcs", &conversion), 0);
        assert_eq!([wide(places), wide(places + 8), wide(places + 16), wide(places + 24), wide(places + 32)], [input + 3, 0, output + 6, 5, 0]);
        assert_eq!(l.read_bytes_at(GuestPtr::wide(output), 6).expect("the area's memory"), b"a\0b\0c\0");
        // And back, from the UniChars just made.
        for (i, v) in [output, 3, input + 0x10, 8, 0xFFFF].into_iter().enumerate() { put(places + 8 * i as u64, &v.to_le_bytes()); }
        assert_eq!(call(&l, "UniUconvFromUcs", &conversion), 0);
        assert_eq!([wide(places), wide(places + 8), wide(places + 16), wide(places + 24)], [output + 6, 0, input + 0x13, 5]);
        assert_eq!(l.read_bytes_at(GuestPtr::wide(input + 0x10), 3).expect("the area's memory"), b"abc");
        // A count past what a `ULONG` holds is no input; room past it is room.
        for (i, v) in [input, 1 << 40, output, 8, 0].into_iter().enumerate() { put(places + 8 * i as u64, &v.to_le_bytes()); }
        assert_ne!(call(&l, "UniUconvToUcs", &conversion), 0);
        assert_eq!(wide(places + 8), 1 << 40, "left as it was");
        for (i, v) in [input, 3, output, 1 << 40, 0].into_iter().enumerate() { put(places + 8 * i as u64, &v.to_le_bytes()); }
        assert_eq!(call(&l, "UniUconvToUcs", &conversion), 0);
        assert_eq!(wide(places + 24), (1 << 40) - 3);
        assert_eq!(call(&l, "UniFreeUconvObject", &[uobj]), 0);

        // DosInsertMessage(pTable, cTable, pszMsg, cbMsg, pBuf, cbBuf, pcbMsg).
        let (table, first, second, message, buffer, length) = (at + 0x700, at + 0x720, at + 0x730, at + 0x740, at + 0x780, at + 0x7F0);
        put(first, b"one\0");
        put(second, b"two\0");
        put(table, &first.to_le_bytes());
        put(table + 8, &second.to_le_bytes());
        put(message, b"%1 and %2");
        assert_eq!(call(&l, "DosInsertMessage", &[table, 2, message, 9, buffer, 64, length]), NO_ERROR);
        assert_eq!(l.read_bytes_at(GuestPtr::wide(buffer), word(length) as usize).expect("the area's memory"), b"one and two");
        // DosMapCase of a buffer longer than a copy may be (1 MB), where
        // it lies; one it cannot write to its end is left as it is.
        const LONG: u64 = 0x18_0000;
        let mut text = 0u64;
        assert_eq!(l.ext_alloc_mem(LONG, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { text = v; true }), NO_ERROR);
        let ends = |at: u64| l.read_bytes_at(GuestPtr::wide(at), 2).expect("the area's memory");
        put(text, b"ab");
        put(text + LONG - 2, b"yz");
        assert_eq!(call(&l, "DosMapCase", &[LONG, 0, text]), NO_ERROR);
        assert_eq!((ends(text), ends(text + LONG - 2)), (b"AB".to_vec(), b"YZ".to_vec()));
        put(text, b"ab");
        assert_eq!(call(&l, "DosMapCase", &[LONG + 0x1000, 0, text]), ERROR_INVALID_PARAMETER);
        assert_eq!(ends(text), b"ab");
        // Room for an answer: told as what a copy holds in the area only.
        let window = crate::loader::constants::WE_HIGH_BASE;
        for (at, told) in [(text, THROUGH_LOW_MAX), (window, 4 * THROUGH_LOW_MAX), (0x2000, 4 * THROUGH_LOW_MAX)] {
            assert_eq!(room(&l, at, u64::from(4 * THROUGH_LOW_MAX)), told, "{at:#x}");
            assert_eq!(room(&l, at, 16), 16);
        }
        // An entry that is no memory fails the call.
        put(table + 8, &0x7000_0000_0000u64.to_le_bytes());
        assert_eq!(call(&l, "DosInsertMessage", &[table, 2, message, 9, buffer, 64, length]), ERROR_INVALID_PARAMETER);
    }

    /// Round twenty's last step: a pool in the area gives blocks there
    /// and ends with its memory; a list's entries are read and answered
    /// in the area; a loaded module's handle goes to a place there, also
    /// when its initialization runs first.
    #[test]
    fn pools_lists_and_module_handles_in_the_area() {
        use crate::loader::constants::{DOSSUB_INIT, ERROR_DOSSUB_CORRUPTED, ERROR_DOSSUB_OVERLAP, ERROR_INVALID_HANDLE, LISTIO_ORDERED, LISTIO_READ, LISTIO_UNORDERED};
        let (l, at) = loader_with_area();
        let put = |va: u64, bytes: &[u8]| l.write_bytes_at(GuestPtr::wide(va), bytes).expect("the area's memory");
        let wide = |va: u64| l.read_at::<u64>(GuestPtr::wide(va)).expect("the area's memory");
        // DosSubSetMem(pbBase, flag, cb), DosSubAllocMem(pbBase, ppb, cb).
        let (pool, place) = (at + 0x1000, at + 0x800);
        let init = u64::from(DOSSUB_INIT);
        assert_eq!(call(&l, "DosSubAllocMem", &[pool, place, 16]), ERROR_DOSSUB_CORRUPTED, "no pool yet");
        assert_eq!(call(&l, "DosSubSetMem", &[pool, init, 0x1000]), NO_ERROR);
        assert_eq!(call(&l, "DosSubSetMem", &[pool + 0x800, init, 0x1000]), ERROR_DOSSUB_OVERLAP);
        assert_eq!(call(&l, "DosSubSetMem", &[at + 0xF000, init, 0x2000]), ERROR_INVALID_PARAMETER, "past the block's end");
        put(place, &[0xFF; 8]);
        assert_eq!(call(&l, "DosSubAllocMem", &[pool, place, 16]), NO_ERROR);
        assert_eq!(wide(place), pool + 64, "the block's address, whole");
        assert_eq!(call(&l, "DosSubAllocMem", &[pool, 0x7000_0000_0000, 16]), ERROR_INVALID_PARAMETER);
        assert_eq!(call(&l, "DosSubAllocMem", &[pool, place, 16]), NO_ERROR);
        assert_eq!(wide(place), pool + 80, "the refused call took no block");
        assert_eq!(call(&l, "DosSubFreeMem", &[pool, pool + 64, 16]), NO_ERROR);
        assert_eq!(call(&l, "DosSubFreeMem", &[pool, at, 16]), ERROR_INVALID_PARAMETER, "a block outside the pool");
        // The pool ends with the memory it lies in, and a pool over two
        // blocks with either of them.
        let mut next = 0u64;
        assert_eq!(l.ext_alloc_mem(0x1_0000, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { next = v; true }), NO_ERROR);
        assert_eq!(next, at + 0x1_0000, "the area's blocks follow one another");
        assert_eq!(call(&l, "DosSubSetMem", &[at + 0xF000, init, 0x2000]), NO_ERROR, "over both blocks");
        assert_eq!(l.ext_free_mem(l.ext_offset(next).expect("in the area")), NO_ERROR);
        l.forget_area_pools();
        assert_eq!(l.shared.suballoc_area.lock_or_recover().keys().copied().collect::<Vec<_>>(), [pool], "the pool over the freed block is gone");
        assert_eq!(l.ext_free_mem(l.ext_offset(at).expect("in the area")), NO_ERROR);
        l.forget_area_pools();
        assert!(l.shared.suballoc_area.lock_or_recover().is_empty());

        // The handler's own sizes are the layouts'.
        use crate::loader::constants::{LISTIOL_SIZE, LISTIO_SIZE};
        assert_eq!([LISTIO.size32, LISTIO.size64, LISTIOL.size32, LISTIOL.size64], [LISTIO_SIZE, LISTIO_SIZE + 4, LISTIOL_SIZE, LISTIOL_SIZE + 4]);
        // DosListIOL(mode, count, pList): two entries of 60 bytes, their
        // handles no files; each gets its code where the program has it.
        let (l, at) = loader_with_area();
        let put = |va: u64, bytes: &[u8]| l.write_bytes_at(GuestPtr::wide(va), bytes).expect("the area's memory");
        let word = |va: u64| l.read_at::<u32>(GuestPtr::wide(va)).expect("the area's memory");
        let (list, buffer) = (at + 0x100, at + 0x1000);
        for i in 0..2u64 {
            let entry = list + i * u64::from(LISTIOL.size64);
            put(entry, &0xFFF0u32.to_le_bytes());
            put(entry + 4, &LISTIO_READ.to_le_bytes());
            put(entry + 16, &(buffer + i * 0x100).to_le_bytes());
            put(entry + 24, &16u32.to_le_bytes());
            put(entry + 28, &[0xEE; 8]);
        }
        assert_eq!(call(&l, "DosListIOL", &[u64::from(LISTIO_UNORDERED), 2, list]), ERROR_INVALID_HANDLE);
        for i in 0..2u64 {
            let entry = list + i * u64::from(LISTIOL.size64);
            assert_eq!((word(entry + 28), word(entry + 32)), (0, ERROR_INVALID_HANDLE), "entry {i}: Actual and RetCode");
            assert_eq!(l.read_at::<u64>(GuestPtr::wide(entry + 16)), Some(buffer + i * 0x100), "its buffer's address kept whole");
        }
        // DosListIO's entries of 56 bytes: the buffer at 12, its count at
        // 20, Actual and RetCode at 24 and 28.
        let short = at + 0x400;
        put(short, &0xFFF0u32.to_le_bytes());
        put(short + 4, &LISTIO_READ.to_le_bytes());
        put(short + 12, &(buffer + 0x800).to_le_bytes());
        put(short + 20, &16u32.to_le_bytes());
        put(short + 24, &[0xEE; 8]);
        assert_eq!(call(&l, "DosListIO", &[u64::from(LISTIO_ORDERED), 1, short]), ERROR_INVALID_HANDLE);
        assert_eq!((word(short + 24), word(short + 28)), (0, ERROR_INVALID_HANDLE));
        assert_eq!(l.read_at::<u64>(GuestPtr::wide(short + 12)), Some(buffer + 0x800));
        // Two reads into one buffer run one after the other, as below
        // 4 GB: each gets its own answer.
        put(list + u64::from(LISTIOL.size64) + 16, &buffer.to_le_bytes());
        assert_eq!(call(&l, "DosListIOL", &[u64::from(LISTIO_ORDERED), 2, list]), ERROR_INVALID_HANDLE);
        assert_eq!(call(&l, "DosListIOL", &[u64::from(LISTIO_ORDERED), 2, 0x7000_0000_0000]), ERROR_INVALID_PARAMETER);

        // DosLoadModule(pszFailName, cbFailName, pszModName, phmod): a
        // built-in module's handle at once.
        let (name, handle) = (at + 0x2000, at + 0x2100);
        put(name, b"UCONV\0");
        put(handle, &[0xFF; 4]);
        assert_eq!(call(&l, "DosLoadModule", &[0, 0, name, handle]), NO_ERROR);
        assert!(word(handle) != 0 && word(handle) != u32::MAX);
        // A chain of initializations is given the place as the program
        // passed it, and writes the handle there when it ends.
        use crate::loader::pm_hook::ChainThen;
        let chain = l.init_chain(0, &[(0x1001, 0x5000)], vec![], ChainThen::LoadModule { hmod: 0x1001, phmod: GuestPtr::narrow(0x3000) });
        let ApiResult::CallChain(chain) = l.we_load_module_result(chain, GuestPtr::wide(handle)) else { panic!("a chain") };
        assert_eq!(chain.then, ChainThen::LoadModule { hmod: 0x1001, phmod: GuestPtr::wide(handle) });
        l.give_module_handle(GuestPtr::wide(handle), 0x1001);
        assert_eq!(word(handle), 0x1001);
    }
}
