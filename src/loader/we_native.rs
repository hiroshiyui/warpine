//! WE programs' native calls (ADR-0213): registry calls whose handlers take
//! [`GuestPtr`]s, given a WE program's pointers whole, as it passed them.
//! `we_exec` makes them without its copies below 4 GB: the row's marks
//! (`strings`, `buffers`, `fixed`, `arrays`) and the lowering of the
//! pointers are not used, the row giving the argument count, the result's
//! kind and the refusal. The registry's entry makes the same handler's
//! narrow pointers for 32-bit programs.

use super::guest_ptr::GuestPtr;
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

pub(crate) static WE_NATIVE: &[WeNative] = &[
    // DosQuerySysInfo(iStart, iLast, pBuf, cbBuf).
    WeNative { module: "DOSCALLS", name: "DosQuerySysInfo",
               handler: |l, _v, _i, a| ApiResult::Normal(l.dos_query_sys_info(value(a[0]), value(a[1]), GuestPtr::wide(a[2]), value(a[3]))) },
    // DosRead(hFile, pBuffer, cbRead, pcbActual) / DosWrite.
    WeNative { module: "DOSCALLS", name: "DosRead",
               handler: |l, _v, _i, a| ApiResult::Normal(l.dos_read_at(value(a[0]), GuestPtr::wide(a[1]), value(a[2]), GuestPtr::wide(a[3]))) },
    WeNative { module: "DOSCALLS", name: "DosWrite",
               handler: |l, _v, _i, a| ApiResult::Normal(l.dos_write_at(value(a[0]), GuestPtr::wide(a[1]), value(a[2]), GuestPtr::wide(a[3]))) },
];

/// The native entry of call `name` of `module`, if it has one.
pub(crate) fn find(module: &str, name: &str) -> Option<&'static WeNative> {
    WE_NATIVE.iter().find(|n| n.module == module && n.name == name)
}
