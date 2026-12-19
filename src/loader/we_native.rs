//! WE programs' native calls (ADR-0213): registry calls whose handlers take
//! [`GuestPtr`]s, given a WE program's pointers whole, as it passed them.
//! `we_exec` makes them without its copies below 4 GB: the row's marks
//! (`strings`, `buffers`, `fixed`, `arrays`) and the lowering of the
//! pointers are not used, the row giving the argument count, the result's
//! kind and the refusal. The registry's entry makes the same handler's
//! narrow pointers for 32-bit programs.

use super::guest_ptr::{GuestPtr, Span};
use super::vm_backend::VcpuBackend;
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

/// `len` bytes the call writes, or only reads.
fn written(len: u32) -> Span {
    Span::Bytes { len, written: true }
}
fn read(len: u32) -> Span {
    Span::Bytes { len, written: false }
}
/// A `ULONG` the call writes (and may read first).
const PLACE: Span = Span::Bytes { len: 4, written: true };

/// A handler whose insides take 32-bit addresses, given its pointers
/// below 4 GB with the lengths it reads and writes there
/// (`Loader::through_low_all`, ADR-0213 stage 2).
fn through(l: &super::Loader, ptrs: &[(u64, Span)], f: impl FnOnce(&[u32]) -> u32) -> ApiResult {
    let ptrs: Vec<(GuestPtr, Span)> = ptrs.iter().map(|&(p, s)| (GuestPtr::wide(p), s)).collect();
    ApiResult::Normal(l.through_low_all(&ptrs, f))
}

/// DosQueryFSAttach's buffer: as long as its length's place says (0
/// when the place cannot be read: the handler fails the call then). The
/// handler is given that same length in the place's copy, so another
/// thread changing the place meanwhile cannot make it write past the
/// buffer's copy.
fn fs_attach(l: &super::Loader, a: [u64; NATIVE_ARGS]) -> ApiResult {
    let len = l.read_at::<u32>(GuestPtr::wide(a[4])).unwrap_or(0);
    through(l, &[(a[0], Span::Str), (a[3], written(len)), (a[4], PLACE)], |p| {
        if p[2] != 0 && l.guest_write::<u32>(p[2], len).is_none() { return super::constants::ERROR_INVALID_PARAMETER; }
        l.dos_query_fs_attach(p[0], value(a[1]), value(a[2]), p[1], p[2])
    })
}

pub(crate) static WE_NATIVE: &[WeNative] = &[
    // DosQuerySysInfo(iStart, iLast, pBuf, cbBuf).
    WeNative { module: "DOSCALLS", name: "DosQuerySysInfo",
               handler: |l, _v, _i, a| ApiResult::Normal(l.dos_query_sys_info(value(a[0]), value(a[1]), GuestPtr::wide(a[2]), value(a[3]))) },
    // DosRead(hFile, pBuffer, cbRead, pcbActual) / DosWrite.
    WeNative { module: "DOSCALLS", name: "DosRead",
               handler: |l, _v, _i, a| ApiResult::Normal(l.dos_read_at(value(a[0]), GuestPtr::wide(a[1]), value(a[2]), GuestPtr::wide(a[3]))) },
    WeNative { module: "DOSCALLS", name: "DosWrite",
               handler: |l, _v, _i, a| ApiResult::Normal(l.dos_write_at(value(a[0]), GuestPtr::wide(a[1]), value(a[2]), GuestPtr::wide(a[3]))) },
    // Stage 2: DOSCALLS' buffers that were refused past 4 GB.
    // DosQueryModuleName(hmod, cbName, pch); DosQueryExtLIBPATH(psz, flags).
    WeNative { module: "DOSCALLS", name: "DosQueryModuleName",
               handler: |l, _v, _i, a| ApiResult::Normal(l.dos_query_module_name(value(a[0]), value(a[1]), GuestPtr::wide(a[2]))) },
    WeNative { module: "DOSCALLS", name: "DosQueryExtLIBPATH",
               handler: |l, _v, _i, a| ApiResult::Normal(l.dos_query_ext_libpath(GuestPtr::wide(a[0]), value(a[1]))) },
    // DosFindFirst(pszSpec, phdir, flAttribute, pfindbuf, cbBuf, pcFileNames, ulInfoLevel).
    WeNative { module: "DOSCALLS", name: "DosFindFirst",
               handler: |l, _v, _i, a| through(l, &[(a[0], Span::Str), (a[1], PLACE), (a[3], written(value(a[4]))), (a[5], PLACE)],
                                              |p| l.dos_find_first(p[0], p[1], value(a[2]), p[2], value(a[4]), p[3], value(a[6]))) },
    // DosFindNext(hDir, pfindbuf, cbfindbuf, pcFilenames).
    WeNative { module: "DOSCALLS", name: "DosFindNext",
               handler: |l, _v, _i, a| through(l, &[(a[1], written(value(a[2]))), (a[3], PLACE)],
                                              |p| l.dos_find_next(value(a[0]), p[0], value(a[2]), p[1])) },
    // DosQueryFSAttach(pszDeviceName, ulOrdinal, ulFSAInfoLevel, pfsqb, pcbBuffLength).
    WeNative { module: "DOSCALLS", name: "DosQueryFSAttach", handler: |l, _v, _i, a| fs_attach(l, a) },
    // DosTransactNPipe(hpipe, pOutbuf (sent), cbOut, pInbuf (received), cbIn, pcbRead).
    WeNative { module: "DOSCALLS", name: "DosTransactNPipe",
               handler: |l, _v, _i, a| through(l, &[(a[1], read(value(a[2]))), (a[3], written(value(a[4]))), (a[5], PLACE)],
                                              |p| l.dos_transact_npipe(value(a[0]), p[0], value(a[2]), p[1], value(a[4]), p[2])) },
    // DosCallNPipe(pszName, pInbuf (sent), cbIn, pOutbuf (received), cbOut, pcbActual, msec).
    WeNative { module: "DOSCALLS", name: "DosCallNPipe",
               handler: |l, _v, _i, a| through(l, &[(a[0], Span::Str), (a[1], read(value(a[2]))), (a[3], written(value(a[4]))), (a[5], PLACE)],
                                              |p| l.dos_call_npipe(p[0], p[1], value(a[2]), p[2], value(a[4]), p[3], value(a[6]))) },
    // DosPeekNPipe(hpipe, pBuf, cbBuf, pcbActual, pAvail (AVAILDATA, two USHORTs), pState).
    WeNative { module: "DOSCALLS", name: "DosPeekNPipe",
               handler: |l, _v, _i, a| through(l, &[(a[1], written(value(a[2]))), (a[3], PLACE), (a[4], PLACE), (a[5], PLACE)],
                                              |p| l.dos_peek_npipe(value(a[0]), p[0], value(a[2]), p[1], p[2], p[3])) },
];

/// The native entry of call `name` of `module`, if it has one.
pub(crate) fn find(module: &str, name: &str) -> Option<&'static WeNative> {
    WE_NATIVE.iter().find(|n| n.module == module && n.name == name)
}
