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
        // Written best effort: a place that cannot be written is the
        // handler's to fail, after its checks of the name (one refusal rule).
        if p[2] != 0 { let _ = l.guest_write::<u32>(p[2], len); }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::constants::{ERROR_INVALID_PARAMETER, NO_ERROR, PAG_COMMIT, PAG_READ, PAG_WRITE, WE_EXT_AREA};
    use crate::loader::guest_ptr::NO_MEMORY;
    use crate::loader::vm_backend::mock::MockVcpu;
    use crate::loader::we_exec::{WeRefused, WeResult};
    use std::sync::atomic::Ordering;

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
        assert_eq!(l.ext_alloc_mem((NATIVE_ARGS as u64 * SLICE) as u32, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { good = v; true }), NO_ERROR);
        // An invalid handle (a pipe's range), level and index; a length
        // inside each slice.
        const VALUE: u64 = 0xFFF0;
        let nowhere = [u64::from(NO_MEMORY), 0x7000_0000_0000, WE_EXT_AREA + l.shared.ext_area.load(Ordering::Acquire) - 0x1000];
        let mut vcpu = MockVcpu::new();
        let mut only_refusals = Vec::new();
        for n in WE_NATIVE {
            let c = crate::loader::we_calls::WE_CALLS.iter().find(|c| c.module == n.module && c.name == n.name).expect(n.name);
            // A native call of another kind says first how it answers.
            assert!(c.refused == WeRefused::Code && c.result == WeResult::Plain && c.narrow_values | c.mparams == 0, "{}", n.name);
            let pointers: Vec<usize> = (0..usize::from(c.args)).filter(|k| c.pointers >> k & 1 != 0).collect();
            let mut answers = Vec::new();
            for &k in &pointers {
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
            assert!(answers.iter().all(|&rc| rc != NO_ERROR), "{}: a call with a pointer that is no memory succeeded", n.name);
            if answers.iter().all(|&rc| rc == ERROR_INVALID_PARAMETER) { only_refusals.push(n.name); }
        }
        // The others show the handler's own earlier answers coming
        // through (a bad handle, level or pipe before the bad pointer).
        // These two check their arguments' memory first, as for a 32-bit
        // program: DosQuerySysInfo its indexes with its buffer, DosWrite
        // its buffer before its handle.
        assert_eq!(only_refusals, ["DosQuerySysInfo", "DosWrite"], "calls answering only ERROR_INVALID_PARAMETER");
    }
}
