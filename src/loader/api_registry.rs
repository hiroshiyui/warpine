// SPDX-License-Identifier: GPL-3.0-or-later
//
// API thunk registry: static sorted table of OS/2 API handlers.
//
// Every registered `ApiEntry` maps a flat Warpine ordinal to a handler fn.
// The table is sorted ascending by ordinal, enabling O(log n) binary-search
// dispatch via `find()`.
//
// `args[i]` = guest_read(ESP + 4 + i*4):
//   args[0] = first  stack arg  (ESP+4)
//   args[1] = second stack arg  (ESP+8)
//   …
//   args[8] = ninth  stack arg  (ESP+36)   ← DosDevIOCtl maximum
//
// PMWIN, PMGPI, KBDCALLS, and VIOCALLS are NOT in this registry; they use
// their own sub-dispatchers in api_dispatch.rs.
//
// To add a new API:
//   1. Implement `pub fn dos_xxx(&self, ...) -> u32` in the appropriate file.
//   2. Insert an `ApiEntry` in REGISTRY (keep sorted by ordinal).
//   3. The dispatch and tracing machinery picks it up automatically.

#![allow(clippy::too_many_arguments)]

use tracing::debug;

use super::constants::{SESMGR_BASE, NLS_BASE, MSG_BASE, MDM_BASE, UCONV_BASE, SO32DLL_BASE, TCP32DLL_BASE,
                       PMSHAPI_BASE, HELPMGR_BASE, PMSPL_BASE, PMCTLS_BASE, WARPINE_BASE, PMDRAG_BASE, SOM_BASE,
                       REXX_BASE, REXXAPI_BASE, PMWP_BASE, TCPIP64_BASE, TCPIP32_BASE, OS2IM_BASE, VULKAN_BASE, OPENGL_BASE, EGL_BASE, GLESV2_BASE, LIBUNI_BASE, PMMERGE_BASE,
                       module_base};
use super::spl_records::SplObject;
use super::rexxapi::{Kind, RexxSignal};
use super::ApiResult;
use super::guest_ptr::GuestPtr;
use super::vm_backend::VcpuBackend;

// ── Public types ──────────────────────────────────────────────────────────────

/// A registered OS/2 API thunk entry.
pub struct ApiEntry {
    /// Flat Warpine ordinal (absolute, not module-relative).
    pub ordinal: u32,
    /// Owning DLL name ("DOSCALLS", "QUECALLS", "NLS", "MDM", …).
    pub module: &'static str,
    /// OS/2 API name (e.g. "DosOpen").
    pub name: &'static str,
    /// Number of u32 arguments in the OS/2 API signature.
    pub argc: u8,
    /// Type-erased handler function.
    ///
    /// Parameters:
    /// - `loader`  — `&Loader` for all subsystem managers and guest memory
    /// - `vcpu`    — `&mut dyn VcpuBackend` for APIs that read vCPU registers
    /// - `vcpu_id` — thread ID for APIs with per-thread ownership semantics
    /// - `args`    — pre-read snapshot: `args[i]` = guest stack word i
    pub(crate) handler: fn(&super::Loader, &mut dyn VcpuBackend, u32, [u32; 10]) -> ApiResult,
}

// ── Public functions ──────────────────────────────────────────────────────────

/// A `LONGLONG` argument from its two stack words (low first).
fn longlong(lo: u32, hi: u32) -> i64 {
    ((hi as u64) << 32 | lo as u64) as i64
}

/// Binary-search the registry for a handler by flat ordinal.
/// Returns `None` for ordinals not covered by this registry
/// (e.g., PMWIN/PMGPI/KBDCALLS/VIOCALLS — handled by sub-dispatchers).
#[inline]
pub fn find(ordinal: u32) -> Option<&'static ApiEntry> {
    let exact = |o: u32| REGISTRY.binary_search_by_key(&o, |e| e.ordinal).ok().map(|i| &REGISTRY[i]);
    // TCPIP32's ordinals that SO32DLL / TCP32DLL's entries serve (ADR-0182).
    exact(ordinal).or_else(|| super::tcpip32::forwarded(ordinal).and_then(exact))
}

/// Calls of Warpine's own that ended (ADR-0246 decision 3), by their flat
/// ordinals: no call of the registry any more, so no header declares them and
/// `DosQueryProcAddr` does not find them. A program built with one still
/// loads, and gets [`RETIRED_ANSWER`]. `targets/api_marks.toml` says what
/// replaces each; its ordinal is never given to another call.
const RETIRED: &[(u32, &str)] = &[
    (WARPINE_BASE + 12, "WrpQueryPackageInfo"),
    (WARPINE_BASE + 23, "WrpBusReceive"),
    (WARPINE_BASE + 29, "WrpShowHostNotification"),
    (WARPINE_BASE + 30, "WrpShowHostNotificationIcon"),
    (WARPINE_BASE + 31, "WrpShowHostNotificationEx"),
    (WARPINE_BASE + 33, "WrpIoSubmit"),
    (WARPINE_BASE + 34, "WrpIoWait"),
    (WARPINE_BASE + 44, "WrpSetSessionCountry"),
    (WARPINE_BASE + 45, "WrpIoSubmit2"),
];

/// What a call that ended answers: each of them returned an `APIRET`.
pub const RETIRED_ANSWER: u32 = super::constants::ERROR_NOT_SUPPORTED;

/// The name of the call that ended behind thunk `ordinal`.
pub fn retired(ordinal: u32) -> Option<&'static str> {
    RETIRED.iter().find(|r| r.0 == ordinal).map(|r| r.1)
}

/// The ordinal in WARPINE of the call that ended under `name`.
pub fn retired_by_name(module: &str, name: &str) -> Option<u32> {
    RETIRED.iter().find(|r| module == "WARPINE" && r.1 == name).map(|r| r.0 - WARPINE_BASE)
}

/// Look up an entry by module name and function name (linear search).
/// Used to resolve `ExternalName` LX fixups and `DosQueryProcAddr` by name
/// for registry-based modules. Returns the module's own ordinal (the
/// registry's flat ordinal less the module base — what `resolve_import`
/// takes), `None` if not found.
pub fn find_by_module_and_name(module: &str, name: &str) -> Option<u32> {
    let base = module_base(module)?;
    if module == "TCPIP32" {
        return super::tcpip32::ordinal_by_name(name);
    }
    let found = |same: &dyn Fn(&str) -> bool| REGISTRY.iter()
        .find(|e| e.module == module && same(e.name))
        .map(|e| e.ordinal - base);
    found(&|n| n == name)
        .or_else(|| EXPORT_NAME_ALIASES.iter().find(|a| a.0 == module && a.1 == name).map(|a| a.2))
        .or_else(|| CAPITAL_EXPORTS.contains(&module).then(|| found(&|n| n.eq_ignore_ascii_case(name))).flatten())
}

/// Modules whose exports IBM names in capitals, so a program finds them
/// with `DosQueryProcAddr` by those names (the Apache Portable Runtime
/// loads `SOCKET`, `SELECT`, `SOCK_ERRNO` … from SO32DLL by name). Warpine's
/// own names for them are lower case (the SDK's link names), and both
/// are found. TCP32DLL's capitals are unverified.
const CAPITAL_EXPORTS: &[&str] = &["SO32DLL", "TCP32DLL"];

/// IBM's export names that are not Warpine's name of the same call in
/// another case: (module, name, ordinal). SO32DLL's `SELECT` is TCP/IP
/// 4.0's OS/2-form select (an array of socket numbers, as APR declares it),
/// Warpine's `os2_select` at 12; Warpine's lower-case `select` (100) is
/// the count-and-array `fd_set` one of the SDK (ADR-0173).
const EXPORT_NAME_ALIASES: &[(&str, &str, u32)] = &[("SO32DLL", "SELECT", 12)];

/// Iterate all registered entries (for compatibility reports, tests, etc.).
pub fn all() -> &'static [ApiEntry] {
    REGISTRY
}

// ── Registry table ────────────────────────────────────────────────────────────
//
// INVARIANT: entries must be sorted strictly ascending by `ordinal`.
// Verified by `test_registry_sorted` below.

/// A row of VULKAN's: a WE program's call goes by its own route
/// (`we_exec.rs`), so this one answers a 32-bit program.
const fn vulkan(ordinal: u32, name: &'static str, argc: u8) -> ApiEntry {
    ApiEntry { ordinal: VULKAN_BASE + ordinal, module: "VULKAN", name, argc,
               handler: |_l,_v,_i,_a| ApiResult::Normal(super::vulkan::NOT_FOR_32_BIT) }
}

/// Rows of EGL's and GLESV2's, as VULKAN's: a 32-bit program gets 0, which
/// is EGL_NO_DISPLAY and EGL_FALSE.
const fn egl(ordinal: u32, name: &'static str, argc: u8) -> ApiEntry {
    ApiEntry { ordinal: EGL_BASE + ordinal, module: "EGL", name, argc, handler: |_l,_v,_i,_a| ApiResult::Normal(0) }
}
const fn gles(ordinal: u32, name: &'static str, argc: u8) -> ApiEntry {
    ApiEntry { ordinal: GLESV2_BASE + ordinal, module: "GLESV2", name, argc, handler: |_l,_v,_i,_a| ApiResult::Normal(0) }
}

/// A row of LIBUNI's (ADR-0234): both kinds of programs' calls go to one
/// handler, which knows the call by its name (`libuni.rs`).
const fn libuni(ordinal: u32, name: &'static str, argc: u8) -> ApiEntry {
    ApiEntry { ordinal: LIBUNI_BASE + ordinal, module: "LIBUNI", name, argc, handler: |_l,_v,_i,_a| ApiResult::Normal(0) }
}

/// A row of OPENGL's: both kinds of programs' calls are taken before
/// (`opengl.rs`), since many have more arguments than a row passes.
const fn opengl(ordinal: u32, name: &'static str, argc: u8) -> ApiEntry {
    ApiEntry { ordinal: OPENGL_BASE + ordinal, module: "OPENGL", name, argc, handler: |_l,_v,_i,_a| ApiResult::Normal(0) }
}

static REGISTRY: &[ApiEntry] = &[
    // ── 16-bit shim ordinals (DOSCALLS) ──────────────────────────────────
    ApiEntry { ordinal: 8,   module: "DOSCALLS", name: "DosGetInfoSeg",    argc: 2,
               handler: |l,_v,i,a| ApiResult::Normal(l.dos_get_info_seg(i,a[0],a[1])) },
    ApiEntry { ordinal: 75,  module: "DOSCALLS", name: "DosQueryFileMode16", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_query_file_mode_16(a[0],a[1])) },
    ApiEntry { ordinal: 84,  module: "DOSCALLS", name: "DosSetFileMode",   argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_set_file_mode(a[0],a[1])) },
    ApiEntry { ordinal: 110, module: "DOSCALLS", name: "DosForceDelete",   argc: 1,
               handler: |l,_v,_i,a| { debug!("DosForceDelete stub"); ApiResult::Normal(l.dos_delete(a[0])) } },
    ApiEntry { ordinal: 111, module: "DOSCALLS", name: "DosKillThread",    argc: 1,
               handler: |l,_v,id,a| ApiResult::Normal(l.dos_kill_thread(id,a[0])) },
    ApiEntry { ordinal: 113, module: "DOSCALLS", name: "DosDumpProcess",   argc: 3,
               handler: |l,v,id,a| ApiResult::Normal(l.dos_dump_process(v,id,a[0],a[2])) },

    // ── DOSCALLS — init / control ─────────────────────────────────────────
    ApiEntry { ordinal: 209, module: "DOSCALLS", name: "DosSetMaxFH",      argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_set_max_fh(a[0])) },
    ApiEntry { ordinal: 210, module: "DOSCALLS", name: "DosSetVerify",     argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_set_verify(a[0])) },
    ApiEntry { ordinal: 211, module: "DOSCALLS", name: "DosErrClass", argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_err_class(a[0],a[1],a[2],a[3])) },
    ApiEntry { ordinal: 212, module: "DOSCALLS", name: "DosError",         argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_error(a[0])) },

    // ── DOSCALLS — file metadata ──────────────────────────────────────────
    ApiEntry { ordinal: 218, module: "DOSCALLS", name: "DosSetFileInfo",   argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.plain(a[0],|| l.dos_set_file_info(a[0],a[1],a[2],a[3]))) },
    ApiEntry { ordinal: 219, module: "DOSCALLS", name: "DosSetPathInfo",   argc: 5,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_set_path_info(a[0],a[1],a[2],a[3],a[4])) },

    // ── DOSCALLS — drives / directories ──────────────────────────────────
    ApiEntry { ordinal: 220, module: "DOSCALLS", name: "DosSetDefaultDisk", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_set_default_disk(a[0])) },
    ApiEntry { ordinal: 221, module: "DOSCALLS", name: "DosSetFHState",    argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.plain(a[0],|| l.dos_set_fh_state(a[0],a[1]))) },
    ApiEntry { ordinal: 222, module: "DOSCALLS", name: "DosSetFSInfo",     argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_set_fs_info(a[0],a[1],a[2],a[3])) },
    ApiEntry { ordinal: 223, module: "DOSCALLS", name: "DosQueryPathInfo", argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_query_path_info(a[0],a[1],a[2],a[3])) },
    ApiEntry { ordinal: 224, module: "DOSCALLS", name: "DosQueryHType",    argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_query_h_type(a[0],a[1],a[2])) },
    ApiEntry { ordinal: 225, module: "DOSCALLS", name: "DosQueryVerify",   argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_query_verify(a[0])) },
    ApiEntry { ordinal: 226, module: "DOSCALLS", name: "DosDeleteDir",     argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_delete_dir(a[0])) },
    ApiEntry { ordinal: 227, module: "DOSCALLS", name: "DosScanEnv",       argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_scan_env(a[0],a[1])) },
    // DosSearchPath(flag, pszPathOrName, pszFilename, pBuf, cbBuf) (`modpath.rs`)
    ApiEntry { ordinal: 228, module: "DOSCALLS", name: "DosSearchPath",    argc: 5,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_search_path(a[0],a[1],a[2],a[3],a[4])) },

    // ── DOSCALLS — time / misc ────────────────────────────────────────────
    ApiEntry { ordinal: 229, module: "DOSCALLS", name: "DosSleep",         argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_sleep(a[0])) },
    ApiEntry { ordinal: 230, module: "DOSCALLS", name: "DosGetDateTime",   argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_get_date_time(a[0])) },
    ApiEntry { ordinal: 231, module: "DOSCALLS", name: "DosDevConfig",     argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_dev_config(a[0],a[1])) },
    // DosEnterCritSec / DosExitCritSec: the other threads are kicked out of
    // guest code and held until the section ends (`critsec.rs`).
    ApiEntry { ordinal: 232, module: "DOSCALLS", name: "DosEnterCritSec",  argc: 0,
               handler: |l,_v,id,_a| ApiResult::Normal(l.dos_enter_crit_sec(id)) },
    ApiEntry { ordinal: 233, module: "DOSCALLS", name: "DosExitCritSec",   argc: 0,
               handler: |l,_v,id,_a| ApiResult::Normal(l.dos_exit_crit_sec(id)) },

    // DosExit(action, result): EXIT_THREAD ends the calling thread (the
    // vCPU loop ends it; the last thread ends the process), EXIT_PROCESS
    // runs the exit list (DosExitList) and ends the process.
    ApiEntry { ordinal: 234, module: "DOSCALLS", name: "DosExit",          argc: 2,
               handler: |l,_v,id,a| l.dos_exit(id, a[0], a[1]) },

    // ── DOSCALLS — processes / priorities ────────────────────────────────
    ApiEntry { ordinal: 235, module: "DOSCALLS", name: "DosKillProcess",   argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_kill_process(a[0],a[1])) },
    ApiEntry { ordinal: 236, module: "DOSCALLS", name: "DosSetPriority",   argc: 4,
               handler: |l,_v,id,a| ApiResult::Normal(l.dos_set_priority(id,a[0],a[1],a[2],a[3])) },
    // DosResumeThread / DosSuspendThread: suspend counts (`threads.rs`); a
    // thread spinning in guest code is kicked out of it at once.
    ApiEntry { ordinal: 237, module: "DOSCALLS", name: "DosResumeThread",  argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_resume_thread(a[0])) },
    ApiEntry { ordinal: 238, module: "DOSCALLS", name: "DosSuspendThread", argc: 1,
               handler: |l,_v,id,a| ApiResult::Normal(l.dos_suspend_thread(id,a[0])) },

    // ── DOSCALLS — pipes ──────────────────────────────────────────────────
    ApiEntry { ordinal: 239, module: "DOSCALLS", name: "DosCreatePipe",    argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_create_pipe(a[0],a[1],a[2])) },
    // Named pipes (`npipe_api.rs`).
    ApiEntry { ordinal: 240, module: "DOSCALLS", name: "DosCallNPipe",     argc: 7,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_call_npipe(a[0],a[1],a[2],a[3],a[4],a[5],a[6])) },
    ApiEntry { ordinal: 241, module: "DOSCALLS", name: "DosConnectNPipe",  argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_connect_npipe(a[0])) },
    ApiEntry { ordinal: 242, module: "DOSCALLS", name: "DosDisConnectNPipe", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_disconnect_npipe(a[0])) },
    ApiEntry { ordinal: 243, module: "DOSCALLS", name: "DosCreateNPipe",   argc: 7,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_create_npipe(a[0],a[1],a[2],a[3],a[4],a[5],a[6])) },
    ApiEntry { ordinal: 244, module: "DOSCALLS", name: "DosPeekNPipe",     argc: 6,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_peek_npipe(a[0],a[1],a[2],a[3],a[4],a[5])) },
    ApiEntry { ordinal: 245, module: "DOSCALLS", name: "DosQueryNPHState", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_query_nph_state(a[0],a[1])) },
    ApiEntry { ordinal: 246, module: "DOSCALLS", name: "DosRawReadNPipe",  argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_raw_read_npipe(a[0],a[1],a[2],a[3])) },
    ApiEntry { ordinal: 247, module: "DOSCALLS", name: "DosRawWriteNPipe", argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_raw_write_npipe(a[0],a[1],a[2],a[3])) },
    ApiEntry { ordinal: 248, module: "DOSCALLS", name: "DosQueryNPipeInfo", argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_query_npipe_info(a[0],a[1],a[2],a[3])) },
    ApiEntry { ordinal: 249, module: "DOSCALLS", name: "DosQueryNPipeSemState", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_query_npipe_sem_state(a[0],a[1],a[2])) },
    ApiEntry { ordinal: 250, module: "DOSCALLS", name: "DosSetNPHState",   argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_set_nph_state(a[0],a[1])) },
    ApiEntry { ordinal: 251, module: "DOSCALLS", name: "DosSetNPipeSem",   argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_set_npipe_sem(a[0],a[1],a[2])) },
    ApiEntry { ordinal: 252, module: "DOSCALLS", name: "DosTransactNPipe", argc: 6,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_transact_npipe(a[0],a[1],a[2],a[3],a[4],a[5])) },
    ApiEntry { ordinal: 253, module: "DOSCALLS", name: "DosWaitNPipe",     argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_wait_npipe(a[0],a[1])) },

    // ── DOSCALLS — file I/O ───────────────────────────────────────────────
    ApiEntry { ordinal: 254, module: "DOSCALLS", name: "DosResetBuffer",   argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_reset_buffer(a[0])) },
    ApiEntry { ordinal: 255, module: "DOSCALLS", name: "DosSetCurrentDir", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_set_current_dir(a[0])) },
    // DosSetFilePtr args: hf, ib (signed i32), method, pibNew
    ApiEntry { ordinal: 256, module: "DOSCALLS", name: "DosSetFilePtr",    argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.plain(a[0],|| l.dos_set_file_ptr(a[0],a[1] as i32,a[2],a[3]))) },
    ApiEntry { ordinal: 257, module: "DOSCALLS", name: "DosClose",         argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.plain(a[0],|| l.dos_close(a[0]))) },
    ApiEntry { ordinal: 258, module: "DOSCALLS", name: "DosCopy",          argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_copy(a[0],a[1],a[2])) },
    ApiEntry { ordinal: 259, module: "DOSCALLS", name: "DosDelete",        argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_delete(a[0])) },
    ApiEntry { ordinal: 260, module: "DOSCALLS", name: "DosDupHandle",     argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.plain(a[0],|| l.dos_dup_handle(a[0],a[1]))) },
    ApiEntry { ordinal: 261, module: "DOSCALLS", name: "DosEditName",      argc: 5,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_edit_name(a[0],a[1],a[2],a[3],a[4])) },
    ApiEntry { ordinal: 263, module: "DOSCALLS", name: "DosFindClose",     argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_find_close(a[0])) },
    ApiEntry { ordinal: 264, module: "DOSCALLS", name: "DosFindFirst",     argc: 7,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_find_first(a[0],a[1],a[2],a[3],a[4],a[5],a[6])) },
    ApiEntry { ordinal: 265, module: "DOSCALLS", name: "DosFindNext",      argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_find_next(a[0],a[1],a[2],a[3])) },
    ApiEntry { ordinal: 267, module: "DOSCALLS", name: "DOS16REQUESTVDD",  argc: 3,
               handler: |_l,_v,_i,_a| { debug!("DOS16REQUESTVDD: no DOS sessions"); ApiResult::Normal(super::constants::ERROR_INVALID_FUNCTION) } },
    ApiEntry { ordinal: 270, module: "DOSCALLS", name: "DosCreateDir",     argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_create_dir_with_eas(a[0], a[1])) },
    ApiEntry { ordinal: 271, module: "DOSCALLS", name: "DosMove",          argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_move(a[0],a[1])) },
    ApiEntry { ordinal: 272, module: "DOSCALLS", name: "DosSetFileSize",   argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.plain(a[0],|| l.dos_set_file_size(a[0],a[1]))) },
    // DosOpen: pszName, phf, pulAction, cbFile, ulAttribute, fsOpenFlags, fsOpenMode, peaop2
    ApiEntry { ordinal: 273, module: "DOSCALLS", name: "DosOpen",          argc: 8,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_open_plain(a[0],a[1],a[2],super::doscalls::NewFile { size: i64::from(a[3]), attributes: a[4] },a[5],a[6],a[7])) },
    ApiEntry { ordinal: 274, module: "DOSCALLS", name: "DosQueryCurrentDir",  argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_query_current_dir(a[0],a[1],a[2])) },
    ApiEntry { ordinal: 275, module: "DOSCALLS", name: "DosQueryCurrentDisk", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_query_current_disk(a[0],a[1])) },
    ApiEntry { ordinal: 276, module: "DOSCALLS", name: "DosQueryFHState",  argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.plain(a[0],|| l.dos_query_fh_state(a[0],a[1]))) },
    ApiEntry { ordinal: 277, module: "DOSCALLS", name: "DosQueryFSAttach", argc: 5,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_query_fs_attach(a[0],a[1],a[2],a[3],a[4])) },
    ApiEntry { ordinal: 278, module: "DOSCALLS", name: "DosQueryFSInfo",   argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_query_fs_info(a[0],a[1],a[2],a[3])) },
    ApiEntry { ordinal: 279, module: "DOSCALLS", name: "DosQueryFileInfo", argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.plain(a[0],|| l.dos_query_file_info(a[0],a[1],a[2],a[3]))) },
    ApiEntry { ordinal: 280, module: "DOSCALLS", name: "DosWaitChild",     argc: 5,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_wait_child(a[0],a[1],a[2],a[3],a[4])) },
    ApiEntry { ordinal: 281, module: "DOSCALLS", name: "DosRead",          argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.plain(a[0],|| l.dos_read_at(a[0],GuestPtr::narrow(a[1]),a[2],GuestPtr::narrow(a[3])))) },
    ApiEntry { ordinal: 282, module: "DOSCALLS", name: "DosWrite",         argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.plain(a[0],|| l.dos_write_at(a[0],GuestPtr::narrow(a[1]),a[2],GuestPtr::narrow(a[3])))) },
    ApiEntry { ordinal: 283, module: "DOSCALLS", name: "DosExecPgm",       argc: 7,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_exec_pgm(a[0],a[1],a[2],a[3],a[4],a[5],a[6])) },
    ApiEntry { ordinal: 284, module: "DOSCALLS", name: "DosDevIOCtl",      argc: 9,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_dev_ioctl(a[0],a[1],a[2],a[3],a[4],a[5],a[6],a[7],a[8])) },
    ApiEntry { ordinal: 285, module: "DOSCALLS", name: "DosFSCtl",         argc: 10,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_fs_ctl(a[0],a[1],a[2],a[6],a[7],a[8],a[9])) },
    ApiEntry { ordinal: 286, module: "DOSCALLS", name: "DosBeep",          argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_beep(a[0],a[1])) },

    // ── DOSCALLS — codepage / country ─────────────────────────────────────
    ApiEntry { ordinal: 289, module: "DOSCALLS", name: "DosSetProcessCp",  argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_set_process_cp(a[0])) },
    // DosStopTimer(htimer) (`dostimer.rs`)
    ApiEntry { ordinal: 290, module: "DOSCALLS", name: "DosStopTimer",     argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_stop_timer(a[0])) },
    ApiEntry { ordinal: 291, module: "DOSCALLS", name: "DosQueryCp",       argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_query_cp(a[0],a[1],a[2])) },
    ApiEntry { ordinal: 292, module: "DOSCALLS", name: "DosSetDateTime",   argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_set_date_time(a[0])) },

    // DosExitList(ordercode, pfn): EXLST_EXIT ends the running exit-list
    // routine; the vCPU loop calls the next one (`exitlist.rs`).
    ApiEntry { ordinal: 296, module: "DOSCALLS", name: "DosExitList",      argc: 2,
               handler: |l,_v,id,a| l.dos_exit_list(id, a[0], a[1]) },

    // ── DOSCALLS — memory ─────────────────────────────────────────────────
    ApiEntry { ordinal: 299, module: "DOSCALLS", name: "DosAllocMem",      argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_alloc_mem(a[0],a[1],a[2])) },
    ApiEntry { ordinal: 300, module: "DOSCALLS", name: "DosAllocSharedMem", argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_alloc_shared_mem(a[0],a[1],a[2],a[3])) },
    ApiEntry { ordinal: 301, module: "DOSCALLS", name: "DosGetNamedSharedMem", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_get_named_shared_mem(a[0],a[1],a[2])) },
    ApiEntry { ordinal: 302, module: "DOSCALLS", name: "DosGetSharedMem",  argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_get_shared_mem(a[0],a[1])) },
    ApiEntry { ordinal: 303, module: "DOSCALLS", name: "DosGiveSharedMem", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_give_shared_mem(a[0],a[1],a[2])) },
    ApiEntry { ordinal: 304, module: "DOSCALLS", name: "DosFreeMem",       argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_free_mem(a[0])) },
    ApiEntry { ordinal: 305, module: "DOSCALLS", name: "DosSetMem",        argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_set_mem(a[0],a[1],a[2])) },
    ApiEntry { ordinal: 306, module: "DOSCALLS", name: "DosQueryMem",      argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_query_mem(a[0],a[1],a[2])) },
    ApiEntry { ordinal: 307, module: "DOSCALLS", name: "DosQueryMemState", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_query_mem_state(a[0],a[1],a[2])) },

    // ── DOSCALLS — threading ──────────────────────────────────────────────
    // DosCreateThread: ptid, pfn, param, flags (CREATE_SUSPENDED), cbStack
    ApiEntry { ordinal: 311, module: "DOSCALLS", name: "DosCreateThread",  argc: 5,
               handler: |l,_v,id,a| ApiResult::Normal(l.dos_create_thread(id,a[0],a[1],a[2],a[3],a[4])) },
    // DosGetInfoBlocks: needs live vcpu to read FS.base for TIB address
    ApiEntry { ordinal: 312, module: "DOSCALLS", name: "DosGetInfoBlocks", argc: 2,
               handler: |l,v,_i,a| ApiResult::Normal(l.dos_get_info_blocks(v,a[0],a[1])) },

    // ── DOSCALLS — module loading ─────────────────────────────────────────
    ApiEntry { ordinal: 317, module: "DOSCALLS", name: "DosDebug",         argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(if a[0] != 0 && l.guest_read::<u32>(a[0]).is_some() { super::constants::ERROR_INVALID_FUNCTION } else { super::constants::ERROR_INVALID_PARAMETER }) },
    ApiEntry { ordinal: 318, module: "DOSCALLS", name: "DosLoadModule",    argc: 4,
               handler: |l,_v,_i,a| l.dos_load_module(a[0],a[1],a[2],a[3]) },
    ApiEntry { ordinal: 319, module: "DOSCALLS", name: "DosQueryModuleHandle", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_query_module_handle(a[0],a[1])) },
    // DosQueryModuleName(hmod, cbName, pch) (`modpath.rs`)
    ApiEntry { ordinal: 320, module: "DOSCALLS", name: "DosQueryModuleName", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_query_module_name(a[0],a[1],GuestPtr::narrow(a[2]))) },
    ApiEntry { ordinal: 321, module: "DOSCALLS", name: "DosQueryProcAddr", argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_query_proc_addr(a[0],a[1],a[2],a[3])) },
    ApiEntry { ordinal: 322, module: "DOSCALLS", name: "DosFreeModule",    argc: 1,
               handler: |l,_v,_i,a| l.dos_free_module(a[0]) },
    ApiEntry { ordinal: 323, module: "DOSCALLS", name: "DosQueryAppType",  argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_query_app_type(a[0],a[1])) },

    // ── DOSCALLS — event semaphores ───────────────────────────────────────
    ApiEntry { ordinal: 324, module: "DOSCALLS", name: "DosCreateEventSem", argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_create_event_sem(a[0],a[1],a[2],a[3])) },
    ApiEntry { ordinal: 325, module: "DOSCALLS", name: "DosOpenEventSem",  argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_open_event_sem(a[0],a[1])) },
    ApiEntry { ordinal: 326, module: "DOSCALLS", name: "DosCloseEventSem", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_close_event_sem(a[0])) },
    ApiEntry { ordinal: 327, module: "DOSCALLS", name: "DosResetEventSem", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_reset_event_sem(a[0],a[1])) },
    ApiEntry { ordinal: 328, module: "DOSCALLS", name: "DosPostEventSem",  argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_post_event_sem(a[0])) },
    ApiEntry { ordinal: 329, module: "DOSCALLS", name: "DosWaitEventSem",  argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_wait_event_sem(a[0],a[1])) },
    ApiEntry { ordinal: 330, module: "DOSCALLS", name: "DosQueryEventSem", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_query_event_sem(a[0],a[1])) },

    // ── DOSCALLS — mutex semaphores ───────────────────────────────────────
    ApiEntry { ordinal: 331, module: "DOSCALLS", name: "DosCreateMutexSem", argc: 4,
               handler: |l,_v,id,a| ApiResult::Normal(l.dos_create_mutex_sem(id,a[0],a[1],a[2],a[3])) },
    ApiEntry { ordinal: 332, module: "DOSCALLS", name: "DosOpenMutexSem",  argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_open_mutex_sem(a[0],a[1])) },
    ApiEntry { ordinal: 333, module: "DOSCALLS", name: "DosCloseMutexSem", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_close_mutex_sem(a[0])) },
    ApiEntry { ordinal: 334, module: "DOSCALLS", name: "DosRequestMutexSem", argc: 2,
               handler: |l,_v,id,a| ApiResult::Normal(l.dos_request_mutex_sem(id,a[0],a[1])) },
    ApiEntry { ordinal: 335, module: "DOSCALLS", name: "DosReleaseMutexSem", argc: 1,
               handler: |l,_v,id,a| ApiResult::Normal(l.dos_release_mutex_sem(id,a[0])) },
    ApiEntry { ordinal: 336, module: "DOSCALLS", name: "DosQueryMutexSem", argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_query_mutex_sem(a[0],a[1],a[2],a[3])) },

    // ── DOSCALLS — muxwait semaphores ─────────────────────────────────────
    ApiEntry { ordinal: 337, module: "DOSCALLS", name: "DosCreateMuxWaitSem", argc: 5,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_create_mux_wait_sem(a[0],a[1],a[2],a[3],a[4])) },
    ApiEntry { ordinal: 338, module: "DOSCALLS", name: "DosOpenMuxWaitSem",   argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_open_mux_wait_sem(a[0],a[1])) },
    ApiEntry { ordinal: 339, module: "DOSCALLS", name: "DosCloseMuxWaitSem",  argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_close_mux_wait_sem(a[0])) },
    ApiEntry { ordinal: 340, module: "DOSCALLS", name: "DosWaitMuxWaitSem",   argc: 3,
               handler: |l,_v,id,a| ApiResult::Normal(l.dos_wait_mux_wait_sem(id,a[0],a[1],a[2])) },
    ApiEntry { ordinal: 341, module: "DOSCALLS", name: "DosAddMuxWaitSem",    argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_add_mux_wait_sem(a[0],a[1])) },
    ApiEntry { ordinal: 342, module: "DOSCALLS", name: "DosDeleteMuxWaitSem", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_delete_mux_wait_sem(a[0],a[1])) },
    ApiEntry { ordinal: 343, module: "DOSCALLS", name: "DosQueryMuxWaitSem",  argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_query_mux_wait_sem(a[0],a[1],a[2],a[3])) },

    // ── DOSCALLS — memory suballocation (`suballoc.rs`) ───────────────────
    ApiEntry { ordinal: 344, module: "DOSCALLS", name: "DosSubSetMem",     argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_sub_set_mem(a[0],a[1],a[2])) },
    ApiEntry { ordinal: 345, module: "DOSCALLS", name: "DosSubAllocMem",   argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_sub_alloc_mem(a[0],a[1],a[2])) },
    ApiEntry { ordinal: 346, module: "DOSCALLS", name: "DosSubFreeMem",    argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_sub_free_mem(a[0],a[1],a[2])) },
    ApiEntry { ordinal: 347, module: "DOSCALLS", name: "DosSubUnsetMem",   argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_sub_unset_mem(a[0])) },

    // ── DOSCALLS — system info ────────────────────────────────────────────
    ApiEntry { ordinal: 348, module: "DOSCALLS", name: "DosQuerySysInfo",  argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_query_sys_info(a[0],a[1],GuestPtr::narrow(a[2]),a[3])) },
    ApiEntry { ordinal: 349, module: "DOSCALLS", name: "DosWaitThread",    argc: 2,
               handler: |l,_v,id,a| ApiResult::Normal(l.dos_wait_thread(id,a[0],a[1])) },

    // ── DOSCALLS — timers (`dostimer.rs`) ─────────────────────────────────
    // DosAsyncTimer / DosStartTimer(msec, hsem, phtimer)
    ApiEntry { ordinal: 350, module: "DOSCALLS", name: "DosAsyncTimer",    argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_start_timer(a[0],a[1],a[2],false)) },
    ApiEntry { ordinal: 351, module: "DOSCALLS", name: "DosStartTimer",    argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_start_timer(a[0],a[1],a[2],true)) },

    // ── DOSCALLS — resources ──────────────────────────────────────────────
    ApiEntry { ordinal: 352, module: "DOSCALLS", name: "DosGetResource",   argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_get_resource(a[0],a[1],a[2],a[3])) },
    ApiEntry { ordinal: 353, module: "DOSCALLS", name: "DosFreeResource",  argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_free_resource(a[0])) },

    // ── DOSCALLS — exception handling ─────────────────────────────────────
    ApiEntry { ordinal: 354, module: "DOSCALLS", name: "DosSetExceptionHandler",   argc: 1,
               handler: |l,_v,id,a| ApiResult::Normal(l.dos_set_exception_handler(id,a[0])) },
    ApiEntry { ordinal: 355, module: "DOSCALLS", name: "DosUnsetExceptionHandler", argc: 1,
               handler: |l,_v,id,a| ApiResult::Normal(l.dos_unset_exception_handler(id,a[0])) },
    ApiEntry { ordinal: 356, module: "DOSCALLS", name: "DosRaiseException", argc: 1,
               handler: |l,v,id,a| l.dos_raise_exception(v,id,a[0]) },
    ApiEntry { ordinal: 357, module: "DOSCALLS", name: "DosUnwindException", argc: 3,
               handler: |l,_v,id,a| l.dos_unwind_exception(id,a[0],a[1],a[2]) },

    // ── DOSCALLS — process state / signals ───────────────────────────────
    ApiEntry { ordinal: 360, module: "DOSCALLS", name: "DosQueryModFromEIP", argc: 6,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_query_mod_from_eip(a[0],a[1],a[2],a[3],a[4],a[5])) },
    ApiEntry { ordinal: 362, module: "DOSCALLS", name: "DosTmrQueryFreq", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_tmr_query_freq(a[0])) },
    ApiEntry { ordinal: 363, module: "DOSCALLS", name: "DosTmrQueryTime", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_tmr_query_time(a[0])) },
    ApiEntry { ordinal: 368, module: "DOSCALLS", name: "DosQuerySysState", argc: 6,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_query_sys_state(a[0],a[1],a[2],a[3],a[4],a[5])) },
    ApiEntry { ordinal: 372, module: "DOSCALLS", name: "DosEnumAttribute", argc: 7,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_enum_attribute(a[0],a[1],a[2],a[3],a[4],a[5],a[6])) },
    // Signal exceptions (`signals.rs`): delivered to thread 1's handlers.
    ApiEntry { ordinal: 378, module: "DOSCALLS", name: "DosSetSignalExceptionFocus", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_set_signal_exception_focus(a[0],a[1])) },
    ApiEntry { ordinal: 379, module: "DOSCALLS", name: "DosSendSignalException", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_send_signal_exception(a[0],a[1])) },
    ApiEntry { ordinal: 380, module: "DOSCALLS", name: "DosEnterMustComplete", argc: 1,
               handler: |l,_v,i,a| ApiResult::Normal(l.dos_must_complete(i,a[0],true)) },
    ApiEntry { ordinal: 381, module: "DOSCALLS", name: "DosExitMustComplete",  argc: 1,
               handler: |l,_v,i,a| ApiResult::Normal(l.dos_must_complete(i,a[0],false)) },
    ApiEntry { ordinal: 382, module: "DOSCALLS", name: "DosSetRelMaxFH",   argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_set_rel_max_fh(a[0],a[1])) },
    ApiEntry { ordinal: 415, module: "DOSCALLS", name: "DosShutdown",      argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_shutdown(a[0])) },
    ApiEntry { ordinal: 418, module: "DOSCALLS", name: "DosAcknowledgeSignalException", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_acknowledge_signal_exception(a[0])) },

    // ── DOSCALLS — segment / selector utilities ───────────────────────────
    // DosFlatToSel / DosSelToFlat take their argument in EAX and answer in
    // EAX, as Open Watcom's Far16 thunks call them (`mov eax, esp; call
    // DosFlatToSel`), not on the stack.
    ApiEntry { ordinal: 425, module: "DOSCALLS", name: "DosFlatToSel",     argc: 0,
               handler: |l,v,_i,_a| ApiResult::Normal(l.dos_flat_to_sel(v.get_regs().map_or(0, |r| r.rax as u32))) },
    ApiEntry { ordinal: 426, module: "DOSCALLS", name: "DosSelToFlat",     argc: 0,
               handler: |l,v,_i,_a| ApiResult::Normal(l.dos_sel_to_flat(v.get_regs().map_or(0, |r| r.rax as u32))) },
    ApiEntry { ordinal: 428, module: "DOSCALLS", name: "DosSetFileLocks",  argc: 5,
               handler: |l,_v,_i,a| ApiResult::Normal(l.plain(a[0],|| l.dos_set_file_locks(a[0],a[1],a[2],a[3],a[4]))) },
    ApiEntry { ordinal: 429, module: "DOSCALLS", name: "DosCancelLockRequest", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.plain(a[0],|| l.dos_cancel_lock_request(a[0],a[1],false))) },
    ApiEntry { ordinal: 454, module: "DOSCALLS", name: "DosAllocThreadLocalMemory", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_alloc_thread_local_memory(a[0],a[1])) },
    ApiEntry { ordinal: 455, module: "DOSCALLS", name: "DosFreeThreadLocalMemory", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_free_thread_local_memory(a[0])) },
    ApiEntry { ordinal: 460, module: "DOSCALLS", name: "DosVerifyPidTid", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_verify_pid_tid(a[0],a[1])) },
    ApiEntry { ordinal: 572, module: "DOSCALLS", name: "DosQueryResourceSize", argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_query_resource_size(a[0],a[1],a[2],a[3])) },
    ApiEntry { ordinal: 586, module: "DOSCALLS", name: "DosQueryProcType", argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_query_proc_type(a[0],a[1],a[2],a[3])) },
    ApiEntry { ordinal: 621, module: "DOSCALLS", name: "DosProtectSetFilePtr", argc: 5,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_protect(a[0],a[4],|| l.dos_set_file_ptr(a[0],a[1] as i32,a[2],a[3]))) },
    ApiEntry { ordinal: 636, module: "DOSCALLS", name: "DosProtectEnumAttribute", argc: 8,
               handler: |l,_v,_i,a| ApiResult::Normal(if a[0] == 0 { l.dos_protect(l.guest_read::<u32>(a[1]).unwrap_or(0),a[7],|| l.dos_enum_attribute(a[0],a[1],a[2],a[3],a[4],a[5],a[6])) } else { l.dos_enum_attribute(a[0],a[1],a[2],a[3],a[4],a[5],a[6]) }) },
    ApiEntry { ordinal: 637, module: "DOSCALLS", name: "DosProtectOpen", argc: 9,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_protect_open(a[0],a[1],a[2],super::doscalls::NewFile { size: i64::from(a[3]), attributes: a[4] },a[5],a[6],a[7],a[8])) },
    ApiEntry { ordinal: 638, module: "DOSCALLS", name: "DosProtectClose", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_protect(a[0],a[1],|| l.dos_close(a[0]))) },
    ApiEntry { ordinal: 639, module: "DOSCALLS", name: "DosProtectSetFileLocks", argc: 6,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_protect_set_file_locks(a[0],a[1],a[2],a[3],a[4],a[5])) },

    // ── DOSCALLS — extended LIBPATH ───────────────────────────────────────
    ApiEntry { ordinal: 640, module: "DOSCALLS", name: "DosProtectSetFileSize", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_protect(a[0],a[2],|| l.dos_set_file_size(a[0],a[1]))) },
    ApiEntry { ordinal: 641, module: "DOSCALLS", name: "DosProtectRead", argc: 5,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_protect(a[0],a[4],|| l.dos_read(a[0],a[1],a[2],a[3]))) },
    ApiEntry { ordinal: 642, module: "DOSCALLS", name: "DosProtectWrite", argc: 5,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_protect(a[0],a[4],|| l.dos_write(a[0],a[1],a[2],a[3]))) },
    ApiEntry { ordinal: 643, module: "DOSCALLS", name: "DosProtectSetFileInfo", argc: 5,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_protect(a[0],a[4],|| l.dos_set_file_info(a[0],a[1],a[2],a[3]))) },
    ApiEntry { ordinal: 644, module: "DOSCALLS", name: "DosProtectSetFHState", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_protect(a[0],a[2],|| l.dos_set_fh_state(a[0],a[1]))) },
    ApiEntry { ordinal: 645, module: "DOSCALLS", name: "DosProtectQueryFHState", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_protect(a[0],a[2],|| l.dos_query_fh_state(a[0],a[1]))) },
    ApiEntry { ordinal: 646, module: "DOSCALLS", name: "DosProtectQueryFileInfo", argc: 5,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_protect(a[0],a[4],|| l.dos_query_file_info(a[0],a[1],a[2],a[3]))) },
    ApiEntry { ordinal: 873, module: "DOSCALLS", name: "DosSetExtLIBPATH",   argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_set_ext_libpath(a[0],a[1])) },
    ApiEntry { ordinal: 874, module: "DOSCALLS", name: "DosQueryExtLIBPATH", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_query_ext_libpath(GuestPtr::narrow(a[0]),a[1])) },
    ApiEntry { ordinal: 876, module: "DOSCALLS", name: "DosSysCtl",          argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_sys_ctl(a[0])) },

    // ── DOSCALLS — large files (LONGLONG arguments take two stack words) ──
    ApiEntry { ordinal: 981, module: "DOSCALLS", name: "DosOpenL",          argc: 9,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_open_plain(a[0],a[1],a[2],super::doscalls::NewFile { size: longlong(a[3],a[4]), attributes: a[5] },a[6],a[7],a[8])) },
    ApiEntry { ordinal: 982, module: "DOSCALLS", name: "DosProtectOpenL",   argc: 10,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_protect_open(a[0],a[1],a[2],super::doscalls::NewFile { size: longlong(a[3],a[4]), attributes: a[5] },a[6],a[7],a[8],a[9])) },
    ApiEntry { ordinal: 983, module: "DOSCALLS", name: "DosProtectSetFileLocksL", argc: 6,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_protect(a[0],a[5],|| l.dos_protect_set_file_locks_l(a[0],a[1],a[2],a[3],a[4],a[5]))) },
    ApiEntry { ordinal: 984, module: "DOSCALLS", name: "DosProtectSetFilePtrL", argc: 6,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_protect(a[0],a[5],|| l.dos_set_file_ptr_l(a[0],longlong(a[1],a[2]),a[3],a[4]))) },
    ApiEntry { ordinal: 985, module: "DOSCALLS", name: "DosProtectSetFileSizeL", argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_protect(a[0],a[3],|| l.dos_set_file_size_l(a[0],longlong(a[1],a[2])))) },
    ApiEntry { ordinal: 986, module: "DOSCALLS", name: "DosSetFileLocksL",  argc: 5,
               handler: |l,_v,_i,a| ApiResult::Normal(l.plain(a[0],|| l.dos_set_file_locks_l(a[0],a[1],a[2],a[3],a[4]))) },
    ApiEntry { ordinal: 987, module: "DOSCALLS", name: "DosCancelLockRequestL", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.plain(a[0],|| l.dos_cancel_lock_request(a[0],a[1],true))) },
    ApiEntry { ordinal: 988, module: "DOSCALLS", name: "DosSetFilePtrL",    argc: 5,
               handler: |l,_v,_i,a| ApiResult::Normal(l.plain(a[0],|| l.dos_set_file_ptr_l(a[0],longlong(a[1],a[2]),a[3],a[4]))) },
    ApiEntry { ordinal: 989, module: "DOSCALLS", name: "DosSetFileSizeL",   argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.plain(a[0],|| l.dos_set_file_size_l(a[0],longlong(a[1],a[2])))) },
    ApiEntry { ordinal: 990, module: "DOSCALLS", name: "DosListIOL",        argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_list_io(a[0],a[1],a[2],true)) },
    ApiEntry { ordinal: 996, module: "DOSCALLS", name: "DosListIO",         argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_list_io(a[0],a[1],a[2],false)) },

    // ── QUECALLS (base 1024) ──────────────────────────────────────────────
    ApiEntry { ordinal: 1024 + 9,  module: "QUECALLS", name: "DosReadQueue",   argc: 8,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_read_queue(a[0],a[1],a[2],a[3],a[4],a[5],a[6],a[7])) },
    ApiEntry { ordinal: 1024 + 10, module: "QUECALLS", name: "DosPurgeQueue",  argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_purge_queue(a[0])) },
    ApiEntry { ordinal: 1024 + 11, module: "QUECALLS", name: "DosCloseQueue",  argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_close_queue(a[0])) },
    ApiEntry { ordinal: 1024 + 12, module: "QUECALLS", name: "DosQueryQueue",  argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_query_queue(a[0],a[1])) },
    ApiEntry { ordinal: 1024 + 13, module: "QUECALLS", name: "DosPeekQueue",   argc: 8,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_peek_queue(a[0],a[1],a[2],a[3],a[4],a[5],a[6],a[7])) },
    ApiEntry { ordinal: 1024 + 14, module: "QUECALLS", name: "DosWriteQueue",  argc: 5,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_write_queue(a[0],a[1],a[2],a[3],a[4])) },
    ApiEntry { ordinal: 1024 + 15, module: "QUECALLS", name: "DosOpenQueue",   argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_open_queue(a[0],a[1],a[2])) },
    ApiEntry { ordinal: 1024 + 16, module: "QUECALLS", name: "DosCreateQueue", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_create_queue(a[0],a[1],a[2])) },

    // ── SESMGR — sessions (base SESMGR_BASE = 6144, `sessions.rs`) ───────
    ApiEntry { ordinal: SESMGR_BASE + 37, module: "SESMGR", name: "DosStartSession", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_start_session(GuestPtr::narrow(a[0]),GuestPtr::narrow(a[1]),GuestPtr::narrow(a[2]))) },
    ApiEntry { ordinal: SESMGR_BASE + 38, module: "SESMGR", name: "DosSelectSession", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_select_session(a[0])) },
    ApiEntry { ordinal: SESMGR_BASE + 39, module: "SESMGR", name: "DosSetSession", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_set_session(a[0],GuestPtr::narrow(a[1]))) },
    ApiEntry { ordinal: SESMGR_BASE + 40, module: "SESMGR", name: "DosStopSession", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_stop_session(a[0],a[1])) },

    // ── NLS — National Language Support (base NLS_BASE = 7168) ───────────
    // The 32-bit NLS calls, at the ordinals of the toolkit's <bseord.h>
    // (ORD_DOS32QUERYCTRYINFO … ORD_DOS32QUERYCOLLATE) and os2386.lib.
    ApiEntry { ordinal: NLS_BASE + 5, module: "NLS", name: "DosQueryCtryInfo", argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_query_ctry_info(a[0],a[1],a[2],a[3])) },
    ApiEntry { ordinal: NLS_BASE + 6, module: "NLS", name: "DosQueryDBCSEnv",  argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_query_dbcs_env(a[0],a[1],a[2])) },
    ApiEntry { ordinal: NLS_BASE + 7, module: "NLS", name: "DosMapCase",       argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_map_case(a[0],a[1],GuestPtr::narrow(a[2]))) },
    ApiEntry { ordinal: NLS_BASE + 8, module: "NLS", name: "DosQueryCollate",  argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_query_collate(a[0],a[1],a[2],a[3])) },

    // ── MSG — OS/2 Message DLL (base MSG_BASE = 8192) ────────────────────
    // 32-bit ordinals of Open Watcom's os2386.lib (msgcalls.rs). MSG.6 is
    // DOS32TRUEGETMESSAGE: the library's DosGetMessage (4OS2 uses it)
    // passes the message segment first, then DosGetMessage's arguments.
    ApiEntry { ordinal: MSG_BASE + 4, module: "MSG", name: "DosInsertMessage",  argc: 7,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_insert_message(a[0],a[1],a[2],a[3],a[4],a[5],a[6])) },
    ApiEntry { ordinal: MSG_BASE + 5, module: "MSG", name: "DosPutMessage",     argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_put_message(a[0],a[1],GuestPtr::narrow(a[2]))) },
    ApiEntry { ordinal: MSG_BASE + 6, module: "MSG", name: "DosGetMessage",     argc: 8,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_get_message(a[0],a[1],a[2],a[3],a[4],a[5],a[6],a[7])) },
    ApiEntry { ordinal: MSG_BASE + 8, module: "MSG", name: "DosQueryMessageCP", argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.dos_query_message_cp(a[0],a[1],a[2],a[3])) },

    // ── MDM — MMPM/2 Media Device Manager (base MDM_BASE = 10240) ────────
    ApiEntry { ordinal: MDM_BASE + 1, module: "MDM", name: "mciSendCommand",   argc: 5,
               handler: |l,_v,_i,a| ApiResult::Normal(l.mci_send_command(a[0],a[1],a[2],a[3],a[4])) },
    ApiEntry { ordinal: MDM_BASE + 2, module: "MDM", name: "mciSendString",    argc: 5,
               handler: |l,_v,_i,a| ApiResult::Normal(l.mci_send_string(a[0],a[1],a[2],a[3],a[4])) },
    ApiEntry { ordinal: MDM_BASE + 3, module: "MDM", name: "mciGetErrorString", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.mci_get_error_string(a[0],a[1],a[2])) },
    ApiEntry { ordinal: MDM_BASE + 10, module: "MDM", name: "mciSetSysValue",   argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.mci_set_sys_value(a[0],a[1])) },
    ApiEntry { ordinal: MDM_BASE + 11, module: "MDM", name: "mciQuerySysValue", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.mci_query_sys_value(a[0],a[1])) },
    ApiEntry { ordinal: MDM_BASE + 16, module: "MDM", name: "mciGetDeviceID",   argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.mci_get_device_id(a[0])) },

    // ── UCONV — Unicode conversion (base UCONV_BASE = 12288) ─────────────
    ApiEntry { ordinal: UCONV_BASE + 1, module: "UCONV", name: "UniCreateUconvObject", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.uni_create_uconv_object(a[0],a[1])) },
    ApiEntry { ordinal: UCONV_BASE + 2, module: "UCONV", name: "UniUconvToUcs",        argc: 6,
               handler: |l,_v,_i,a| ApiResult::Normal(l.uni_uconv_to_ucs(a[0],a[1],a[2],a[3],a[4],a[5])) },
    ApiEntry { ordinal: UCONV_BASE + 3, module: "UCONV", name: "UniUconvFromUcs",      argc: 6,
               handler: |l,_v,_i,a| ApiResult::Normal(l.uni_uconv_from_ucs(a[0],a[1],a[2],a[3],a[4],a[5])) },
    ApiEntry { ordinal: UCONV_BASE + 4, module: "UCONV", name: "UniFreeUconvObject",   argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.uni_free_uconv_object(a[0])) },
    ApiEntry { ordinal: UCONV_BASE + 7, module: "UCONV", name: "UniQueryUconvObject", argc: 6,
               handler: |l,_v,_i,a| ApiResult::Normal(l.uni_query_uconv_object(a[0],GuestPtr::narrow(a[1]),a[2].into(),GuestPtr::narrow(a[3]),GuestPtr::narrow(a[4]),GuestPtr::narrow(a[5]))) },
    ApiEntry { ordinal: UCONV_BASE + 8, module: "UCONV", name: "UniSetUconvObject",   argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.uni_set_uconv_object(a[0],GuestPtr::narrow(a[1]))) },
    ApiEntry { ordinal: UCONV_BASE + 10, module: "UCONV", name: "UniMapCpToUcsCp",    argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.uni_map_cp_to_ucs_cp(a[0],GuestPtr::narrow(a[1]),a[2].into())) },
    ApiEntry { ordinal: UCONV_BASE + 11, module: "UCONV", name: "UniStrFromUcs",      argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.uni_str_from_ucs(a[0],GuestPtr::narrow(a[1]),GuestPtr::narrow(a[2]),a[3])) },
    ApiEntry { ordinal: UCONV_BASE + 12, module: "UCONV", name: "UniStrToUcs",        argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.uni_str_to_ucs(a[0],GuestPtr::narrow(a[1]),GuestPtr::narrow(a[2]),a[3])) },

    // ── SO32DLL — OS/2 TCP/IP 4.0 socket calls (base SO32DLL_BASE = 13312) ───
    // Public ordinals (ADR-0173): bitwiseworks libc's import lists of TCP/IP 4.0,
    // the socket calls also in Open Watcom's tcpip32.lib; 100 and up are Warpine's own (ADR-0123).
    ApiEntry { ordinal: SO32DLL_BASE + 1, module: "SO32DLL", name: "accept", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.so_accept(a[0],a[1],a[2])) },
    ApiEntry { ordinal: SO32DLL_BASE + 2, module: "SO32DLL", name: "bind", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.so_bind(a[0],a[1],a[2])) },
    ApiEntry { ordinal: SO32DLL_BASE + 3, module: "SO32DLL", name: "connect", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.so_connect(a[0],a[1],a[2])) },
    ApiEntry { ordinal: SO32DLL_BASE + 4, module: "SO32DLL", name: "gethostid", argc: 0,
               handler: |l,_v,_i,_a| ApiResult::Normal(l.so_gethostid()) },
    ApiEntry { ordinal: SO32DLL_BASE + 5, module: "SO32DLL", name: "getpeername", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.so_getpeername(a[0],a[1],a[2])) },
    ApiEntry { ordinal: SO32DLL_BASE + 6, module: "SO32DLL", name: "getsockname", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.so_getsockname(a[0],a[1],a[2])) },
    ApiEntry { ordinal: SO32DLL_BASE + 7, module: "SO32DLL", name: "getsockopt", argc: 5,
               handler: |l,_v,_i,a| ApiResult::Normal(l.so_getsockopt(a[0],a[1],a[2],a[3],a[4])) },
    ApiEntry { ordinal: SO32DLL_BASE + 8, module: "SO32DLL", name: "ioctl", argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.net_ioctl(a[0],a[1],a[2])) },
    ApiEntry { ordinal: SO32DLL_BASE + 9, module: "SO32DLL", name: "listen", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.so_listen(a[0],a[1])) },
    ApiEntry { ordinal: SO32DLL_BASE + 10, module: "SO32DLL", name: "recv", argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.so_recv(a[0],a[1],a[2],a[3])) },
    ApiEntry { ordinal: SO32DLL_BASE + 11, module: "SO32DLL", name: "recvfrom", argc: 6,
               handler: |l,_v,_i,a| ApiResult::Normal(l.so_recvfrom(a[0],a[1],a[2],a[3],a[4],a[5])) },
    ApiEntry { ordinal: SO32DLL_BASE + 12, module: "SO32DLL", name: "os2_select", argc: 5,
               handler: |l,_v,_i,a| ApiResult::Normal(l.so_os2_select(a[0],a[1],a[2],a[3],a[4])) },
    ApiEntry { ordinal: SO32DLL_BASE + 13, module: "SO32DLL", name: "send", argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.so_send(a[0],a[1],a[2],a[3])) },
    ApiEntry { ordinal: SO32DLL_BASE + 14, module: "SO32DLL", name: "sendto", argc: 6,
               handler: |l,_v,_i,a| ApiResult::Normal(l.so_sendto(a[0],a[1],a[2],a[3],a[4],a[5])) },
    ApiEntry { ordinal: SO32DLL_BASE + 15, module: "SO32DLL", name: "setsockopt", argc: 5,
               handler: |l,_v,_i,a| ApiResult::Normal(l.so_setsockopt(a[0],a[1],a[2],a[3],a[4])) },
    ApiEntry { ordinal: SO32DLL_BASE + 16, module: "SO32DLL", name: "socket", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.so_socket(a[0],a[1],a[2])) },
    ApiEntry { ordinal: SO32DLL_BASE + 17, module: "SO32DLL", name: "soclose", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.so_close(a[0])) },
    ApiEntry { ordinal: SO32DLL_BASE + 18, module: "SO32DLL", name: "so_cancel", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.so_cancel(a[0])) },
    ApiEntry { ordinal: SO32DLL_BASE + 20, module: "SO32DLL", name: "sock_errno", argc: 0,
               handler: |l,_v,_i,_a| ApiResult::Normal(l.so_sock_errno()) },
    ApiEntry { ordinal: SO32DLL_BASE + 21, module: "SO32DLL", name: "recvmsg", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.net_recvmsg(a[0],a[1],a[2])) },
    ApiEntry { ordinal: SO32DLL_BASE + 22, module: "SO32DLL", name: "sendmsg", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.net_sendmsg(a[0],a[1],a[2])) },
    ApiEntry { ordinal: SO32DLL_BASE + 23, module: "SO32DLL", name: "readv", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.net_readv(a[0],a[1],a[2])) },
    ApiEntry { ordinal: SO32DLL_BASE + 24, module: "SO32DLL", name: "writev", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.net_writev(a[0],a[1],a[2])) },
    ApiEntry { ordinal: SO32DLL_BASE + 25, module: "SO32DLL", name: "shutdown", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.so_shutdown(a[0],a[1])) },
    ApiEntry { ordinal: SO32DLL_BASE + 26, module: "SO32DLL", name: "sock_init", argc: 0,
               handler: |l,_v,_i,_a| ApiResult::Normal(l.so_sock_init()) },
    ApiEntry { ordinal: SO32DLL_BASE + 27, module: "SO32DLL", name: "addsockettolist", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.so_set_listed(a[0], false)) },
    ApiEntry { ordinal: SO32DLL_BASE + 28, module: "SO32DLL", name: "removesocketfromlist", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.so_set_listed(a[0], true)) },
    ApiEntry { ordinal: SO32DLL_BASE + 30, module: "SO32DLL", name: "psock_errno", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.so_psock_errno(a[0])) },
    ApiEntry { ordinal: SO32DLL_BASE + 32, module: "SO32DLL", name: "bsdselect", argc: 5,
               handler: |l,_v,_i,a| ApiResult::Normal(l.so_bsdselect(a[0],a[1],a[2],a[3],a[4])) },
    ApiEntry { ordinal: SO32DLL_BASE + 100, module: "SO32DLL", name: "select", argc: 5,
               handler: |l,_v,_i,a| ApiResult::Normal(l.so_select(a[0],a[1],a[2],a[3],a[4])) },
    // ── TCP32DLL — OS/2 TCP/IP 4.0 network utility routines (base TCP32DLL_BASE = 14336)
    // Public ordinals (ADR-0173): bitwiseworks libc's import lists of TCP/IP 4.0,
    // the socket calls also in Open Watcom's tcpip32.lib; 100 and up are Warpine's own (ADR-0123).
    ApiEntry { ordinal: TCP32DLL_BASE + 3, module: "TCP32DLL", name: "lswap", argc: 1,
               handler: |_l,_v,_i,a| ApiResult::Normal(a[0].swap_bytes()) },
    ApiEntry { ordinal: TCP32DLL_BASE + 4, module: "TCP32DLL", name: "bswap", argc: 1,
               handler: |_l,_v,_i,a| ApiResult::Normal(u32::from((a[0] as u16).swap_bytes())) },
    ApiEntry { ordinal: TCP32DLL_BASE + 5, module: "TCP32DLL", name: "inet_addr", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.net_inet_addr(a[0])) },
    ApiEntry { ordinal: TCP32DLL_BASE + 6, module: "TCP32DLL", name: "inet_lnaof", argc: 1,
               handler: |_l,_v,_i,a| ApiResult::Normal(crate::loader::inet_names::split_addr(u32::from_be(a[0])).0) },
    ApiEntry { ordinal: TCP32DLL_BASE + 7, module: "TCP32DLL", name: "inet_netof", argc: 1,
               handler: |_l,_v,_i,a| ApiResult::Normal(crate::loader::inet_names::split_addr(u32::from_be(a[0])).1) },
    ApiEntry { ordinal: TCP32DLL_BASE + 8, module: "TCP32DLL", name: "inet_makeaddr", argc: 2,
               handler: |_l,_v,_i,a| ApiResult::Normal(crate::loader::inet_names::make_addr(a[0], a[1]).to_be()) },
    ApiEntry { ordinal: TCP32DLL_BASE + 9, module: "TCP32DLL", name: "inet_network", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.net_inet_network(a[0])) },
    ApiEntry { ordinal: TCP32DLL_BASE + 10, module: "TCP32DLL", name: "inet_ntoa", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.net_inet_ntoa(a[0])) },
    ApiEntry { ordinal: TCP32DLL_BASE + 11, module: "TCP32DLL", name: "gethostbyname", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.so_gethostbyname(a[0])) },
    ApiEntry { ordinal: TCP32DLL_BASE + 12, module: "TCP32DLL", name: "gethostbyaddr", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.so_gethostbyaddr(a[0],a[1],a[2])) },
    ApiEntry { ordinal: TCP32DLL_BASE + 13, module: "TCP32DLL", name: "getnetbyname", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.net_getnetbyname(a[0])) },
    ApiEntry { ordinal: TCP32DLL_BASE + 14, module: "TCP32DLL", name: "getnetbyaddr", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.net_getnetbyaddr(a[0],a[1])) },
    ApiEntry { ordinal: TCP32DLL_BASE + 15, module: "TCP32DLL", name: "setnetent", argc: 1,
               handler: |l,_v,_i,_a| ApiResult::Normal(l.net_setnetent()) },
    ApiEntry { ordinal: TCP32DLL_BASE + 16, module: "TCP32DLL", name: "endnetent", argc: 0,
               handler: |l,_v,_i,_a| ApiResult::Normal(l.net_endnetent()) },
    ApiEntry { ordinal: TCP32DLL_BASE + 17, module: "TCP32DLL", name: "getnetent", argc: 0,
               handler: |l,_v,_i,_a| ApiResult::Normal(l.net_getnetent()) },
    ApiEntry { ordinal: TCP32DLL_BASE + 18, module: "TCP32DLL", name: "setprotoent", argc: 1,
               handler: |l,_v,_i,_a| ApiResult::Normal(l.net_setprotoent()) },
    ApiEntry { ordinal: TCP32DLL_BASE + 19, module: "TCP32DLL", name: "endprotoent", argc: 0,
               handler: |l,_v,_i,_a| ApiResult::Normal(l.net_setprotoent()) },
    ApiEntry { ordinal: TCP32DLL_BASE + 20, module: "TCP32DLL", name: "getprotoent", argc: 0,
               handler: |l,_v,_i,_a| ApiResult::Normal(l.net_getprotoent()) },
    ApiEntry { ordinal: TCP32DLL_BASE + 21, module: "TCP32DLL", name: "getprotobyname", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.so_getprotobyname(a[0])) },
    ApiEntry { ordinal: TCP32DLL_BASE + 22, module: "TCP32DLL", name: "getprotobynumber", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.so_getprotobynumber(a[0])) },
    ApiEntry { ordinal: TCP32DLL_BASE + 23, module: "TCP32DLL", name: "getservbyport", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.so_getservbyport(a[0],a[1])) },
    ApiEntry { ordinal: TCP32DLL_BASE + 24, module: "TCP32DLL", name: "getservbyname", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.so_getservbyname(a[0],a[1])) },
    ApiEntry { ordinal: TCP32DLL_BASE + 25, module: "TCP32DLL", name: "setservent", argc: 1,
               handler: |l,_v,_i,_a| ApiResult::Normal(l.net_setservent()) },
    ApiEntry { ordinal: TCP32DLL_BASE + 26, module: "TCP32DLL", name: "endservent", argc: 0,
               handler: |l,_v,_i,_a| ApiResult::Normal(l.net_endservent()) },
    ApiEntry { ordinal: TCP32DLL_BASE + 27, module: "TCP32DLL", name: "getservent", argc: 0,
               handler: |l,_v,_i,_a| ApiResult::Normal(l.net_getservent()) },
    ApiEntry { ordinal: TCP32DLL_BASE + 28, module: "TCP32DLL", name: "sethostent", argc: 1,
               handler: |l,_v,_i,_a| ApiResult::Normal(l.net_sethostent()) },
    ApiEntry { ordinal: TCP32DLL_BASE + 29, module: "TCP32DLL", name: "endhostent", argc: 0,
               handler: |l,_v,_i,_a| ApiResult::Normal(l.net_endhostent()) },
    ApiEntry { ordinal: TCP32DLL_BASE + 30, module: "TCP32DLL", name: "gethostent", argc: 0,
               handler: |l,_v,_i,_a| ApiResult::Normal(l.net_gethostent()) },
    ApiEntry { ordinal: TCP32DLL_BASE + 31, module: "TCP32DLL", name: "dn_expand", argc: 5,
               handler: |l,_v,_i,a| ApiResult::Normal(l.net_dn_expand(a[0],a[1],a[2],a[3],a[4])) },
    ApiEntry { ordinal: TCP32DLL_BASE + 32, module: "TCP32DLL", name: "dn_comp", argc: 5,
               handler: |l,_v,_i,a| ApiResult::Normal(l.net_dn_comp(a[0],a[1],a[2],a[3],a[4])) },
    ApiEntry { ordinal: TCP32DLL_BASE + 33, module: "TCP32DLL", name: "dn_skipname", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.net_dn_skipname(a[0],a[1])) },
    ApiEntry { ordinal: TCP32DLL_BASE + 34, module: "TCP32DLL", name: "dn_find", argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.net_dn_find(a[0],a[1],a[2],a[3])) },
    ApiEntry { ordinal: TCP32DLL_BASE + 35, module: "TCP32DLL", name: "_getshort", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.net_get_be(a[0], 2)) },
    ApiEntry { ordinal: TCP32DLL_BASE + 36, module: "TCP32DLL", name: "_getlong", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.net_get_be(a[0], 4)) },
    ApiEntry { ordinal: TCP32DLL_BASE + 37, module: "TCP32DLL", name: "putshort", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.net_put_be(a[0], a[1], 2)) },
    ApiEntry { ordinal: TCP32DLL_BASE + 38, module: "TCP32DLL", name: "putlong", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.net_put_be(a[0], a[1], 4)) },
    ApiEntry { ordinal: TCP32DLL_BASE + 39, module: "TCP32DLL", name: "res_init", argc: 0,
               handler: |l,_v,_i,_a| ApiResult::Normal(l.net_res_init()) },
    ApiEntry { ordinal: TCP32DLL_BASE + 40, module: "TCP32DLL", name: "res_mkquery", argc: 9,
               handler: |l,_v,_i,a| ApiResult::Normal(l.net_res_mkquery(&a)) },
    ApiEntry { ordinal: TCP32DLL_BASE + 41, module: "TCP32DLL", name: "res_send", argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.net_res_send(a[0],a[1],a[2],a[3])) },
    ApiEntry { ordinal: TCP32DLL_BASE + 44, module: "TCP32DLL", name: "gethostname", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.so_gethostname(a[0],a[1])) },
    ApiEntry { ordinal: TCP32DLL_BASE + 51, module: "TCP32DLL", name: "tcp_h_errno", argc: 0,
               handler: |l,_v,i,_a| ApiResult::Normal(l.net_tcp_h_errno(i)) },
    ApiEntry { ordinal: TCP32DLL_BASE + 52, module: "TCP32DLL", name: "res_search", argc: 5,
               handler: |l,_v,_i,a| ApiResult::Normal(l.net_res_search(a[0],a[1],a[2],a[3],a[4])) },
    ApiEntry { ordinal: TCP32DLL_BASE + 53, module: "TCP32DLL", name: "res_query", argc: 5,
               handler: |l,_v,_i,a| ApiResult::Normal(l.net_res_query(a[0],a[1],a[2],a[3],a[4])) },
    ApiEntry { ordinal: TCP32DLL_BASE + 54, module: "TCP32DLL", name: "res_querydomain", argc: 6,
               handler: |l,_v,_i,a| ApiResult::Normal(l.net_res_querydomain(&a)) },
    ApiEntry { ordinal: TCP32DLL_BASE + 100, module: "TCP32DLL", name: "htonl", argc: 1,
               handler: |_l,_v,_i,a| ApiResult::Normal(a[0].swap_bytes()) },
    ApiEntry { ordinal: TCP32DLL_BASE + 101, module: "TCP32DLL", name: "htons", argc: 1,
               handler: |_l,_v,_i,a| ApiResult::Normal(u32::from((a[0] as u16).swap_bytes())) },
    ApiEntry { ordinal: TCP32DLL_BASE + 102, module: "TCP32DLL", name: "ntohl", argc: 1,
               handler: |_l,_v,_i,a| ApiResult::Normal(a[0].swap_bytes()) },
    ApiEntry { ordinal: TCP32DLL_BASE + 103, module: "TCP32DLL", name: "ntohs", argc: 1,
               handler: |_l,_v,_i,a| ApiResult::Normal(u32::from((a[0] as u16).swap_bytes())) },
    // RFC 3493's calls, Warpine's own ordinals (ADR-0181, tcpip_addrinfo.rs).
    ApiEntry { ordinal: TCP32DLL_BASE + 104, module: "TCP32DLL", name: "getaddrinfo", argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.net_getaddrinfo(a[0],a[1],a[2],a[3])) },
    ApiEntry { ordinal: TCP32DLL_BASE + 105, module: "TCP32DLL", name: "freeaddrinfo", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.net_freeaddrinfo(a[0])) },
    ApiEntry { ordinal: TCP32DLL_BASE + 106, module: "TCP32DLL", name: "getnameinfo", argc: 7,
               handler: |l,_v,_i,a| ApiResult::Normal(l.net_getnameinfo(&a)) },
    ApiEntry { ordinal: TCP32DLL_BASE + 107, module: "TCP32DLL", name: "gai_strerror", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.net_gai_strerror(a[0])) },
    ApiEntry { ordinal: TCP32DLL_BASE + 108, module: "TCP32DLL", name: "inet_pton", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.net_inet_pton(a[0],a[1],a[2])) },
    ApiEntry { ordinal: TCP32DLL_BASE + 109, module: "TCP32DLL", name: "inet_ntop", argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.net_inet_ntop(a[0],a[1],a[2],a[3])) },

    // ── PMSHAPI — profiles (base PMSHAPI_BASE = 16384) ───────────────────────
    ApiEntry { ordinal: PMSHAPI_BASE + 101, module: "PMSHAPI", name: "PrfQueryProfileSize",   argc: 4,
               handler: |l,_v,i,a| ApiResult::Normal(l.prf_query_profile_size(i,a[0],a[1],a[2],a[3])) },
    ApiEntry { ordinal: PMSHAPI_BASE + 102, module: "PMSHAPI", name: "PrfOpenProfile",        argc: 2,
               handler: |l,_v,i,a| ApiResult::Normal(l.prf_open_profile(i,a[0],a[1])) },
    ApiEntry { ordinal: PMSHAPI_BASE + 103, module: "PMSHAPI", name: "PrfCloseProfile",       argc: 1,
               handler: |l,_v,i,a| ApiResult::Normal(l.prf_close_profile(i,a[0])) },
    ApiEntry { ordinal: PMSHAPI_BASE + 104, module: "PMSHAPI", name: "PrfRemoveProgram",      argc: 2,
               handler: |l,_v,i,a| ApiResult::Normal(l.prf_remove_program(i,a[0],a[1])) },
    ApiEntry { ordinal: PMSHAPI_BASE + 106, module: "PMSHAPI", name: "PrfDestroyGroup",       argc: 2,
               handler: |l,_v,i,a| ApiResult::Normal(l.prf_remove_program(i,a[0],a[1])) },
    ApiEntry { ordinal: PMSHAPI_BASE + 107, module: "PMSHAPI", name: "PrfQueryProfile",       argc: 2,
               handler: |l,_v,i,a| ApiResult::Normal(l.prf_query_profile(i,a[0],a[1])) },
    ApiEntry { ordinal: PMSHAPI_BASE + 108, module: "PMSHAPI", name: "PrfReset",              argc: 2,
               handler: |l,_v,i,a| ApiResult::Normal(l.prf_reset(i,a[0],a[1])) },
    ApiEntry { ordinal: PMSHAPI_BASE + 109, module: "PMSHAPI", name: "PrfAddProgram",         argc: 3,
               handler: |l,_v,i,a| ApiResult::Normal(l.prf_add_program(i,a[0],a[1],a[2])) },
    ApiEntry { ordinal: PMSHAPI_BASE + 110, module: "PMSHAPI", name: "PrfChangeProgram",      argc: 3,
               handler: |l,_v,i,a| ApiResult::Normal(l.prf_change_program(i,a[0],a[1],a[2])) },
    ApiEntry { ordinal: PMSHAPI_BASE + 111, module: "PMSHAPI", name: "PrfQueryDefinition",    argc: 4,
               handler: |l,_v,i,a| ApiResult::Normal(l.prf_query_definition(i, a[0], a[1], super::we_exec::pointer(2, a[2]), a[3])) },
    ApiEntry { ordinal: PMSHAPI_BASE + 113, module: "PMSHAPI", name: "PrfQueryProgramTitles", argc: 5,
               handler: |l,_v,i,a| ApiResult::Normal(l.prf_query_program_titles(i, a[0], a[1], super::we_exec::pointer(2, a[2]), a[3], a[4])) },
    ApiEntry { ordinal: PMSHAPI_BASE + 114, module: "PMSHAPI", name: "PrfQueryProfileInt",    argc: 4,
               handler: |l,_v,i,a| ApiResult::Normal(l.prf_query_profile_int(i,a[0],a[1],a[2],a[3])) },
    ApiEntry { ordinal: PMSHAPI_BASE + 115, module: "PMSHAPI", name: "PrfQueryProfileString", argc: 6,
               handler: |l,_v,i,a| ApiResult::Normal(l.prf_query_profile_string(i,a[0],a[1],a[2],a[3],super::we_exec::pointer(4, a[4]),a[5])) },
    ApiEntry { ordinal: PMSHAPI_BASE + 116, module: "PMSHAPI", name: "PrfWriteProfileString", argc: 4,
               handler: |l,_v,i,a| ApiResult::Normal(l.prf_write_profile_string(i,a[0],a[1],a[2],a[3])) },
    ApiEntry { ordinal: PMSHAPI_BASE + 117, module: "PMSHAPI", name: "PrfQueryProfileData",   argc: 5,
               handler: |l,_v,i,a| ApiResult::Normal(l.prf_query_profile_data(i,a[0],a[1],a[2],super::we_exec::pointer(3, a[3]),a[4])) },
    ApiEntry { ordinal: PMSHAPI_BASE + 118, module: "PMSHAPI", name: "PrfWriteProfileData",   argc: 5,
               handler: |l,_v,i,a| ApiResult::Normal(l.prf_write_profile_data(i,a[0],a[1],a[2],super::we_exec::pointer(3, a[3]),a[4])) },
    // ── PMSHAPI — starting applications, switch list (pm_startapp.rs, pm_switch.rs) ──
    ApiEntry { ordinal: PMSHAPI_BASE + 119, module: "PMSHAPI", name: "WinStartApp",           argc: 5,
               handler: |l,_v,i,a| ApiResult::Normal(l.win_start_app(i,a[0],a[1],a[2],a[4])) },
    ApiEntry { ordinal: PMSHAPI_BASE + 120, module: "PMSHAPI", name: "WinAddSwitchEntry",     argc: 1,
               handler: |l,_v,i,a| ApiResult::Normal(l.win_add_switch_entry(i,a[0])) },
    ApiEntry { ordinal: PMSHAPI_BASE + 121, module: "PMSHAPI", name: "WinCreateSwitchEntry",  argc: 2,
               handler: |l,_v,i,a| ApiResult::Normal(l.win_add_switch_entry(i,a[1])) },
    ApiEntry { ordinal: PMSHAPI_BASE + 122, module: "PMSHAPI", name: "WinQuerySessionTitle",  argc: 4,
               handler: |l,_v,i,a| ApiResult::Normal(l.win_query_session_title(i,a[1],a[2],a[3])) },
    ApiEntry { ordinal: PMSHAPI_BASE + 123, module: "PMSHAPI", name: "WinChangeSwitchEntry",  argc: 2,
               handler: |l,_v,i,a| ApiResult::Normal(l.win_change_switch_entry(i,a[0],a[1])) },
    ApiEntry { ordinal: PMSHAPI_BASE + 124, module: "PMSHAPI", name: "WinQuerySwitchEntry",   argc: 2,
               handler: |l,_v,i,a| ApiResult::Normal(l.win_query_switch_entry(i,a[0],a[1])) },
    ApiEntry { ordinal: PMSHAPI_BASE + 125, module: "PMSHAPI", name: "WinQuerySwitchHandle",  argc: 2,
               handler: |l,_v,i,a| ApiResult::Normal(l.win_query_switch_handle(i,a[0],a[1])) },
    ApiEntry { ordinal: PMSHAPI_BASE + 126, module: "PMSHAPI", name: "WinQuerySwitchList",    argc: 3,
               handler: |l,_v,i,a| ApiResult::Normal(l.win_query_switch_list(i,a[1],a[2])) },
    ApiEntry { ordinal: PMSHAPI_BASE + 127, module: "PMSHAPI", name: "WinQueryTaskSizePos",   argc: 3,
               handler: |l,_v,i,a| ApiResult::Normal(l.win_query_task_size_pos(i,a[1],a[2])) },
    ApiEntry { ordinal: PMSHAPI_BASE + 128, module: "PMSHAPI", name: "WinQueryTaskTitle",     argc: 3,
               handler: |l,_v,i,a| ApiResult::Normal(l.win_query_session_title(i,a[0],a[1],a[2])) },
    ApiEntry { ordinal: PMSHAPI_BASE + 129, module: "PMSHAPI", name: "WinRemoveSwitchEntry",  argc: 1,
               handler: |l,_v,i,a| ApiResult::Normal(l.win_remove_switch_entry(i,a[0])) },
    ApiEntry { ordinal: PMSHAPI_BASE + 130, module: "PMSHAPI", name: "WinTerminateApp",       argc: 1,
               handler: |l,_v,i,a| ApiResult::Normal(l.win_terminate_app(i,a[0])) },
    ApiEntry { ordinal: PMSHAPI_BASE + 131, module: "PMSHAPI", name: "WinSwitchToProgram",    argc: 1,
               handler: |l,_v,i,a| ApiResult::Normal(l.win_switch_to_program(i,a[0])) },

    // ── HELPMGR — Help Manager (base HELPMGR_BASE = 17408) ───────────────────
    ApiEntry { ordinal: HELPMGR_BASE + 51, module: "HELPMGR", name: "WinCreateHelpInstance",    argc: 2,
               handler: |l,_v,i,a| ApiResult::Normal(l.win_create_help_instance(i,a[0],a[1])) },
    ApiEntry { ordinal: HELPMGR_BASE + 52, module: "HELPMGR", name: "WinDestroyHelpInstance",   argc: 1,
               handler: |l,_v,i,a| ApiResult::Normal(l.win_destroy_help_instance(i,a[0])) },
    ApiEntry { ordinal: HELPMGR_BASE + 53, module: "HELPMGR", name: "WinQueryHelpInstance",     argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.win_query_help_instance(a[0])) },
    ApiEntry { ordinal: HELPMGR_BASE + 54, module: "HELPMGR", name: "WinAssociateHelpInstance", argc: 2,
               handler: |l,_v,i,a| ApiResult::Normal(l.win_associate_help_instance(i,a[0],a[1])) },
    ApiEntry { ordinal: HELPMGR_BASE + 55, module: "HELPMGR", name: "WinLoadHelpTable",         argc: 3,
               handler: |l,_v,i,a| ApiResult::Normal(l.win_load_help_table(i,a[0],a[1],a[2])) },
    ApiEntry { ordinal: HELPMGR_BASE + 56, module: "HELPMGR", name: "WinCreateHelpTable",       argc: 2,
               handler: |l,_v,i,a| ApiResult::Normal(l.win_create_help_table(i,a[0],a[1])) },
    // The program's own help text (pm_ddf.rs, ADR-0254).
    ApiEntry { ordinal: HELPMGR_BASE + 74, module: "HELPMGR", name: "DdfInitialize",            argc: 3,
               handler: |l,_v,i,a| ApiResult::Normal(l.ddf_initialize(i,a[0],a[1],a[2])) },
    ApiEntry { ordinal: HELPMGR_BASE + 75, module: "HELPMGR", name: "DdfPara",                  argc: 1,
               handler: |l,_v,i,a| ApiResult::Normal(l.ddf_para(i,a[0])) },
    ApiEntry { ordinal: HELPMGR_BASE + 76, module: "HELPMGR", name: "DdfSetFormat",             argc: 2,
               handler: |l,_v,i,a| ApiResult::Normal(l.ddf_set_format(i,a[0],a[1])) },
    ApiEntry { ordinal: HELPMGR_BASE + 77, module: "HELPMGR", name: "DdfSetTextAlign",          argc: 2,
               handler: |l,_v,i,a| ApiResult::Normal(l.ddf_set_text_align(i,a[0],a[1])) },
    ApiEntry { ordinal: HELPMGR_BASE + 78, module: "HELPMGR", name: "DdfSetColor",              argc: 3,
               handler: |l,_v,i,a| ApiResult::Normal(l.ddf_set_color(i,a[0],a[1],a[2])) },
    ApiEntry { ordinal: HELPMGR_BASE + 79, module: "HELPMGR", name: "DdfInform",                argc: 3,
               handler: |l,_v,i,a| ApiResult::Normal(l.ddf_inform(i,a[0],GuestPtr::narrow(a[1]),a[2])) },
    ApiEntry { ordinal: HELPMGR_BASE + 80, module: "HELPMGR", name: "DdfSetFontStyle",          argc: 2,
               handler: |l,_v,i,a| ApiResult::Normal(l.ddf_set_font_style(i,a[0],a[1])) },
    ApiEntry { ordinal: HELPMGR_BASE + 81, module: "HELPMGR", name: "DdfHyperText",             argc: 4,
               handler: |l,_v,i,a| ApiResult::Normal(l.ddf_hyper_text(i,a[0],GuestPtr::narrow(a[1]),GuestPtr::narrow(a[2]),a[3])) },
    ApiEntry { ordinal: HELPMGR_BASE + 82, module: "HELPMGR", name: "DdfBeginList",             argc: 4,
               handler: |l,_v,i,a| ApiResult::Normal(l.ddf_begin_list(i,a[0],a[1],(a[2],a[3]))) },
    ApiEntry { ordinal: HELPMGR_BASE + 83, module: "HELPMGR", name: "DdfListItem",              argc: 3,
               handler: |l,_v,i,a| ApiResult::Normal(l.ddf_list_item(i,a[0],GuestPtr::narrow(a[1]),GuestPtr::narrow(a[2]))) },
    ApiEntry { ordinal: HELPMGR_BASE + 84, module: "HELPMGR", name: "DdfEndList",               argc: 1,
               handler: |l,_v,i,a| ApiResult::Normal(l.ddf_end_list(i,a[0])) },
    ApiEntry { ordinal: HELPMGR_BASE + 85, module: "HELPMGR", name: "DdfText",                  argc: 2,
               handler: |l,_v,i,a| ApiResult::Normal(l.ddf_text(i,a[0],GuestPtr::narrow(a[1]))) },
    ApiEntry { ordinal: HELPMGR_BASE + 86, module: "HELPMGR", name: "DdfMetafile",              argc: 3,
               handler: |l,_v,i,a| ApiResult::Normal(l.ddf_metafile(i,a[0],a[1],GuestPtr::narrow(a[2]))) },
    ApiEntry { ordinal: HELPMGR_BASE + 87, module: "HELPMGR", name: "DdfSetFont",               argc: 4,
               handler: |l,_v,i,a| ApiResult::Normal(l.ddf_set_font(i,a[0],GuestPtr::narrow(a[1]),(a[2],a[3]))) },
    ApiEntry { ordinal: HELPMGR_BASE + 88, module: "HELPMGR", name: "DdfBitmap",                argc: 3,
               handler: |l,_v,i,a| ApiResult::Normal(l.ddf_bitmap(i,a[0],a[1],a[2])) },

    // ── PMSPL — the PDF printer's spooler (base PMSPL_BASE = 18432; pmspl.rs) ─
    ApiEntry { ordinal: PMSPL_BASE + 301, module: "PMSPL", name: "SplQmOpen",             argc: 3,
               handler: |l,_v,i,a| ApiResult::Normal(l.spl_qm_open(i,a[1],a[2])) },
    ApiEntry { ordinal: PMSPL_BASE + 302, module: "PMSPL", name: "SplQmStartDoc",         argc: 2,
               handler: |l,_v,i,a| ApiResult::Normal(l.spl_qm_start_doc(i,a[0],a[1])) },
    ApiEntry { ordinal: PMSPL_BASE + 303, module: "PMSPL", name: "SplQmEndDoc",           argc: 1,
               handler: |l,_v,i,a| ApiResult::Normal(l.spl_qm_end_doc(i,a[0])) },
    ApiEntry { ordinal: PMSPL_BASE + 304, module: "PMSPL", name: "SplQmWrite",            argc: 3,
               handler: |l,_v,i,a| ApiResult::Normal(l.spl_qm_write(i,a[0],a[1],GuestPtr::narrow(a[2]))) },
    ApiEntry { ordinal: PMSPL_BASE + 305, module: "PMSPL", name: "SplQmAbort",            argc: 1,
               handler: |l,_v,i,a| ApiResult::Normal(l.spl_qm_close(i,a[0],true)) },
    ApiEntry { ordinal: PMSPL_BASE + 306, module: "PMSPL", name: "SplQmClose",            argc: 1,
               handler: |l,_v,i,a| ApiResult::Normal(l.spl_qm_close(i,a[0],false)) },
    ApiEntry { ordinal: PMSPL_BASE + 308, module: "PMSPL", name: "SplQmAbortDoc",         argc: 1,
               handler: |l,_v,i,a| ApiResult::Normal(l.spl_qm_abort_doc(i,a[0])) },
    ApiEntry { ordinal: PMSPL_BASE + 381, module: "PMSPL", name: "SplQueryDevice",        argc: 6,
               handler: |l,_v,i,a| ApiResult::Normal(l.spl_query(i,SplObject::Device,a[2],a[4],[0,1,3,5].map(|n| GuestPtr::narrow(a[n])))) },
    ApiEntry { ordinal: PMSPL_BASE + 382, module: "PMSPL", name: "SplEnumDevice",         argc: 8,
               handler: |l,_v,_i,a| ApiResult::Normal(l.spl_enum(SplObject::Device,a[1],a[3],[0,2,4,5,6].map(|n| GuestPtr::narrow(a[n])))) },
    ApiEntry { ordinal: PMSPL_BASE + 397, module: "PMSPL", name: "SplQueryQueue",         argc: 6,
               handler: |l,_v,i,a| ApiResult::Normal(l.spl_query(i,SplObject::Queue,a[2],a[4],[0,1,3,5].map(|n| GuestPtr::narrow(a[n])))) },
    ApiEntry { ordinal: PMSPL_BASE + 399, module: "PMSPL", name: "SplEnumQueue",          argc: 8,
               handler: |l,_v,_i,a| ApiResult::Normal(l.spl_enum(SplObject::Queue,a[1],a[3],[0,2,4,5,6].map(|n| GuestPtr::narrow(a[n])))) },
    ApiEntry { ordinal: PMSPL_BASE + 406, module: "PMSPL", name: "SplEnumDriver",         argc: 8,
               handler: |l,_v,_i,a| ApiResult::Normal(l.spl_enum(SplObject::Driver,a[1],a[3],[0,2,4,5,6].map(|n| GuestPtr::narrow(a[n])))) },
    ApiEntry { ordinal: PMSPL_BASE + 407, module: "PMSPL", name: "SplEnumQueueProcessor", argc: 8,
               handler: |l,_v,_i,a| ApiResult::Normal(l.spl_enum(SplObject::QueueProcessor,a[1],a[3],[0,2,4,5,6].map(|n| GuestPtr::narrow(a[n])))) },
    ApiEntry { ordinal: PMSPL_BASE + 408, module: "PMSPL", name: "SplEnumPort",           argc: 8,
               handler: |l,_v,_i,a| ApiResult::Normal(l.spl_enum(SplObject::Port,a[1],a[3],[0,2,4,5,6].map(|n| GuestPtr::narrow(a[n])))) },
    ApiEntry { ordinal: PMSPL_BASE + 441, module: "PMSPL", name: "SplEnumPrinter",        argc: 9,
               handler: |l,_v,_i,a| ApiResult::Normal(l.spl_enum(SplObject::Printer(a[2]),a[1],a[4],[0,3,5,6,7].map(|n| GuestPtr::narrow(a[n])))) },

    // ── PMCTLS — standard dialogs (base PMCTLS_BASE = 19456; pm_filedlg.rs, pm_fontdlg.rs)
    ApiEntry { ordinal: PMCTLS_BASE + 2, module: "PMCTLS", name: "WinFontDlg",         argc: 3,
               handler: |l,_v,i,a| l.win_font_dlg(i,a[0],a[1],a[2]) },
    ApiEntry { ordinal: PMCTLS_BASE + 3, module: "PMCTLS", name: "WinDefFontDlgProc",  argc: 4,
               handler: |l,_v,_i,a| l.font_dlg_message(a[0],a[1],a[2],a[3]) },
    ApiEntry { ordinal: PMCTLS_BASE + 4, module: "PMCTLS", name: "WinFileDlg",         argc: 3,
               handler: |l,_v,i,a| l.win_file_dlg(i,a[0],a[1],a[2]) },
    ApiEntry { ordinal: PMCTLS_BASE + 5, module: "PMCTLS", name: "WinDefFileDlgProc",  argc: 4,
               handler: |l,_v,_i,a| l.file_dlg_message(a[0],a[1],a[2],a[3]) },
    ApiEntry { ordinal: PMCTLS_BASE + 6, module: "PMCTLS", name: "WinFreeFileDlgList", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.win_free_file_dlg_list(a[0])) },
    // The class is always there (pm_circslider.rs); registering it succeeds.
    ApiEntry { ordinal: PMCTLS_BASE + 24, module: "PMCTLS", name: "WinRegisterCircularSlider", argc: 0,
               handler: |_l,_v,_i,_a| ApiResult::Normal(1) },

    // ── WARPINE — Warpine's own extensions (base WARPINE_BASE = 20480; warpine_api.rs)
    ApiEntry { ordinal: WARPINE_BASE + 1, module: "WARPINE", name: "WrpTime64",        argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.wrp_time64(a[0])) },
    ApiEntry { ordinal: WARPINE_BASE + 2, module: "WARPINE", name: "WrpGetDateTime64", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.wrp_get_date_time64(a[0],a[1])) },
    ApiEntry { ordinal: WARPINE_BASE + 3, module: "WARPINE", name: "WrpLocalTime64",   argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.wrp_local_time64(a[0],a[1])) },
    ApiEntry { ordinal: WARPINE_BASE + 4, module: "WARPINE", name: "WrpMakeTime64",    argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.wrp_make_time64(a[0],a[1])) },
    ApiEntry { ordinal: WARPINE_BASE + 5, module: "WARPINE", name: "WrpBuiltinWindowProc", argc: 4,
               handler: |l,_v,_i,a| l.wrp_builtin_window_proc(a[0],a[1],a[2],a[3]) },
    ApiEntry { ordinal: WARPINE_BASE + 6, module: "WARPINE", name: "WrpStartProcess", argc: 0,
               handler: |l,_v,i,_a| l.start_process(i) },
    ApiEntry { ordinal: WARPINE_BASE + 7, module: "WARPINE", name: "WrpRegisterUnwindTables",   argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.wrp_register_unwind_tables(a[0])) },
    ApiEntry { ordinal: WARPINE_BASE + 8, module: "WARPINE", name: "WrpDeregisterUnwindTables", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.wrp_deregister_unwind_tables(a[0])) },
    ApiEntry { ordinal: WARPINE_BASE + 9, module: "WARPINE", name: "WrpQueryUnwindTables",      argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.wrp_query_unwind_tables(a[0],a[1])) },
    ApiEntry { ordinal: WARPINE_BASE + 10, module: "WARPINE", name: "WrpQueryRuntimeBlock",     argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.wrp_query_runtime_block(a[0])) },
    ApiEntry { ordinal: WARPINE_BASE + 11, module: "WARPINE", name: "WrpLoadIcon",              argc: 2,
               handler: |l,_v,i,a| l.wrp_load_icon(i,a[0],a[1]) },
    ApiEntry { ordinal: WARPINE_BASE + 13, module: "WARPINE", name: "WrpLoadPackageIcon",       argc: 2,
               handler: |l,_v,i,a| l.wrp_load_package_icon(i,a[0],a[1]) },
    ApiEntry { ordinal: WARPINE_BASE + 14, module: "WARPINE", name: "WrpQueryPackageSigner",    argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.wrp_query_package_signer(a[0],a[1],a[2])) },
    ApiEntry { ordinal: WARPINE_BASE + 15, module: "WARPINE", name: "WrpBusOpen", argc: 1,
               handler: |l,_v,_i,a| l.wrp_bus_api(15, &a) },
    ApiEntry { ordinal: WARPINE_BASE + 16, module: "WARPINE", name: "WrpBusClose", argc: 1,
               handler: |l,_v,_i,a| l.wrp_bus_api(16, &a) },
    ApiEntry { ordinal: WARPINE_BASE + 17, module: "WARPINE", name: "WrpBusRequestName", argc: 2,
               handler: |l,_v,_i,a| l.wrp_bus_api(17, &a) },
    ApiEntry { ordinal: WARPINE_BASE + 18, module: "WARPINE", name: "WrpBusReleaseName", argc: 2,
               handler: |l,_v,_i,a| l.wrp_bus_api(18, &a) },
    ApiEntry { ordinal: WARPINE_BASE + 19, module: "WARPINE", name: "WrpBusSubscribe", argc: 4,
               handler: |l,_v,_i,a| l.wrp_bus_api(19, &a) },
    ApiEntry { ordinal: WARPINE_BASE + 20, module: "WARPINE", name: "WrpBusUnsubscribe", argc: 4,
               handler: |l,_v,_i,a| l.wrp_bus_api(20, &a) },
    ApiEntry { ordinal: WARPINE_BASE + 21, module: "WARPINE", name: "WrpBusCall", argc: 10,
               handler: |l,_v,_i,a| l.wrp_bus_api(21, &a) },
    ApiEntry { ordinal: WARPINE_BASE + 22, module: "WARPINE", name: "WrpBusEmit", argc: 5,
               handler: |l,_v,_i,a| l.wrp_bus_api(22, &a) },
    ApiEntry { ordinal: WARPINE_BASE + 24, module: "WARPINE", name: "WrpBusReply", argc: 3,
               handler: |l,_v,_i,a| l.wrp_bus_api(24, &a) },
    ApiEntry { ordinal: WARPINE_BASE + 25, module: "WARPINE", name: "WrpBusReplyError", argc: 4,
               handler: |l,_v,_i,a| l.wrp_bus_api(25, &a) },
    ApiEntry { ordinal: WARPINE_BASE + 26, module: "WARPINE", name: "WrpBusSetWindow", argc: 2,
               handler: |l,_v,_i,a| l.wrp_bus_api(26, &a) },
    ApiEntry { ordinal: WARPINE_BASE + 27, module: "WARPINE", name: "WrpBusFreeAny", argc: 1,
               handler: |l,_v,_i,a| l.wrp_bus_api(27, &a) },
    ApiEntry { ordinal: WARPINE_BASE + 28, module: "WARPINE", name: "WrpBusQueryCallerAccess", argc: 4,
               handler: |l,_v,_i,a| l.wrp_bus_api(28, &a) },
    ApiEntry { ordinal: WARPINE_BASE + 32, module: "WARPINE", name: "WrpIoOpenQueue", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.wrp_io_open_queue(a[0],a[1],a[2])) },
    ApiEntry { ordinal: WARPINE_BASE + 35, module: "WARPINE", name: "WrpIoCloseQueue", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.wrp_io_close_queue(a[0])) },
    // A Workplace object handle for libwps, reserved under the user
    // profile's cross-process lock (ADR-0130 addendum).
    ApiEntry { ordinal: WARPINE_BASE + 36, module: "WARPINE", name: "WrpWpsReserveHandle", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.wrp_wps_reserve_handle(a[0], a[1])) },
    ApiEntry { ordinal: WARPINE_BASE + 37, module: "WARPINE", name: "WrpSetDesktopWindow", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.wrp_set_desktop_window(a[0])) },
    ApiEntry { ordinal: WARPINE_BASE + 38, module: "WARPINE", name: "WrpQueryPipeClient", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.wrp_query_pipe_client(a[0], a[1], a[2])) },
    ApiEntry { ordinal: WARPINE_BASE + 39, module: "WARPINE", name: "WrpSetTaskbarWindow", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.wrp_set_taskbar_window(a[0], a[1], a[2])) },
    ApiEntry { ordinal: WARPINE_BASE + 40, module: "WARPINE", name: "WrpLoadModuleIcon", argc: 2,
               handler: |l,_v,i,a| l.wrp_load_module_icon(i, a[0], a[1]) },
    ApiEntry { ordinal: WARPINE_BASE + 41, module: "WARPINE", name: "WrpBusEmitTo", argc: 6,
               handler: |l,_v,_i,a| l.wrp_bus_api(41, &a) },
    ApiEntry { ordinal: WARPINE_BASE + 42, module: "WARPINE", name: "WrpQueryCallbackCaller", argc: 3,
               handler: |_l,_v,_i,a| ApiResult::CallbackFrames(super::callback_leave::CallbackQuery::Caller { cfa: a[0], peip: super::we_exec::pointer(1, a[1]), pesp: super::we_exec::pointer(2, a[2]) }) },
    ApiEntry { ordinal: WARPINE_BASE + 43, module: "WARPINE", name: "WrpLeaveCallback", argc: 1,
               handler: |_l,_v,_i,a| ApiResult::CallbackFrames(super::callback_leave::CallbackQuery::Leave { cfa: a[0] }) },
    // The Workplace Shell records a file the user picked for a package
    // (ADR-0211 decision 3: the file portal's grant).
    ApiEntry { ordinal: WARPINE_BASE + 46, module: "WARPINE", name: "WrpGrantFile", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.wrp_grant_file(a[0],a[1],a[2])) },
    // What the user changed of a package's grants, for System Setup.
    ApiEntry { ordinal: WARPINE_BASE + 47, module: "WARPINE", name: "WrpQueryPackageGrants", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.wrp_query_package_grants(a[0],a[1],a[2])) },
    // The memory calls with 64-bit sizes (ADR-0210 addendum 2026-12-20):
    // a 32-bit program's here; a WE program's are `we_wide_memory_call`'s.
    ApiEntry { ordinal: WARPINE_BASE + 48, module: "WARPINE", name: "WrpAllocMem", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.wrp_alloc_mem(a[0],a[1],a[2])) },
    ApiEntry { ordinal: WARPINE_BASE + 49, module: "WARPINE", name: "WrpSetMem", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.wrp_set_mem(a[0],a[1],a[2])) },
    ApiEntry { ordinal: WARPINE_BASE + 50, module: "WARPINE", name: "WrpQueryMem", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.wrp_query_mem(a[0],a[1],a[2])) },
    ApiEntry { ordinal: WARPINE_BASE + 51, module: "WARPINE", name: "WrpQueryHostLocale", argc: 0,
               handler: |_l,_v,_i,_a| ApiResult::Normal(super::locale::host_given(&|n| std::env::var_os(n).is_some_and(|v| !v.is_empty()))) },

    // Where the Shell's Task Bar shows a frame's button (ADR-0216).
    ApiEntry { ordinal: WARPINE_BASE + 52, module: "WARPINE", name: "WrpSetTaskbarButtonRect", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.wrp_set_taskbar_button_rect(a[0], a[1])) },
    // What a window takes of an input method (ADR-0215 stage 4).
    ApiEntry { ordinal: WARPINE_BASE + 53, module: "WARPINE", name: "WrpSetWindowInputType", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.wrp_set_window_input_type(a[0], a[1])) },
    // The user's input methods, for System Setup (ADR-0215 stage 5).
    ApiEntry { ordinal: WARPINE_BASE + 54, module: "WARPINE", name: "WrpApplyInputMethods", argc: 0,
               handler: |l,_v,_i,_a| ApiResult::Normal(l.wrp_apply_input_methods()) },
    ApiEntry { ordinal: WARPINE_BASE + 55, module: "WARPINE", name: "WrpClearEngineData", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.wrp_clear_engine_data(a[0])) },
    ApiEntry { ordinal: WARPINE_BASE + 56, module: "WARPINE", name: "WrpQueryEngineLanguages", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.wrp_query_engine_languages(a[0], a[1], a[2])) },
    // The session's locale, by aspect (ADR-0233).
    ApiEntry { ordinal: WARPINE_BASE + 57, module: "WARPINE", name: "WrpSetSessionLocale", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.wrp_set_session_locale(a[0])) },
    ApiEntry { ordinal: WARPINE_BASE + 58, module: "WARPINE", name: "WrpQueryLocale", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.wrp_query_locale(a[0], a[1], a[2])) },
    ApiEntry { ordinal: WARPINE_BASE + 59, module: "WARPINE", name: "WrpQueryLocaleInfo", argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.wrp_query_locale_info(a[0], a[1], a[2], a[3])) },
    // The program's languages (ADR-0236).
    ApiEntry { ordinal: WARPINE_BASE + 60, module: "WARPINE", name: "WrpQueryLanguages", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.wrp_query_languages(a[0], a[1], a[2])) },
    // Which Warpine it is (ADR-0245).
    ApiEntry { ordinal: WARPINE_BASE + 61, module: "WARPINE", name: "WrpQueryVersion", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.wrp_query_version(a[0])) },
    // Asynchronous I/O before 1.0 (ADR-0246).
    ApiEntry { ordinal: WARPINE_BASE + 62, module: "WARPINE", name: "WrpIoStart", argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.wrp_io_start(a[0], GuestPtr::narrow(a[1]), a[2], GuestPtr::narrow(a[3]))) },
    ApiEntry { ordinal: WARPINE_BASE + 63, module: "WARPINE", name: "WrpIoCollect", argc: 5,
               handler: |l,_v,_i,a| ApiResult::Normal(l.wrp_io_collect(a[0], GuestPtr::narrow(a[1]), a[2], GuestPtr::narrow(a[3]), a[4])) },
    ApiEntry { ordinal: WARPINE_BASE + 64, module: "WARPINE", name: "WrpNotifyHost", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.wrp_notify_host(GuestPtr::narrow(a[0]))) },
    ApiEntry { ordinal: WARPINE_BASE + 65, module: "WARPINE", name: "WrpQueryPackage", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.wrp_query_package(a[0],a[1])) },
    ApiEntry { ordinal: WARPINE_BASE + 66, module: "WARPINE", name: "WrpBusGetMessage", argc: 4,
               handler: |l,_v,_i,a| l.wrp_bus_api(66, &a) },
    // A thread's own end (ADR-0248).
    ApiEntry { ordinal: WARPINE_BASE + 67, module: "WARPINE", name: "WrpAtThreadEnd", argc: 2,
               handler: |l,_v,id,a| ApiResult::Normal(l.wrp_at_thread_end(id, a[0], u64::from(a[1]))) },

    // ── PMDRAG — drag and drop (base PMDRAG_BASE = 21504; pm_drag.rs, ADR-0045)
    ApiEntry { ordinal: PMDRAG_BASE + 32, module: "PMDRAG", name: "DrgAccessDraginfo",          argc: 1,
               handler: |l,_v,i,a| l.drg_access_draginfo(i,a[0]) },
    ApiEntry { ordinal: PMDRAG_BASE + 33, module: "PMDRAG", name: "DrgAddStrHandle",            argc: 1,
               handler: |l,_v,i,a| l.drg_add_str_handle(i,a[0]) },
    ApiEntry { ordinal: PMDRAG_BASE + 34, module: "PMDRAG", name: "DrgAllocDraginfo",           argc: 1,
               handler: |l,_v,i,a| l.drg_alloc_draginfo(i,a[0]) },
    ApiEntry { ordinal: PMDRAG_BASE + 35, module: "PMDRAG", name: "DrgAllocDragtransfer",       argc: 1,
               handler: |l,_v,i,a| l.drg_alloc_dragtransfer(i,a[0]) },
    ApiEntry { ordinal: PMDRAG_BASE + 36, module: "PMDRAG", name: "DrgDeleteDraginfoStrHandles", argc: 1,
               handler: |l,_v,i,a| l.drg_delete_draginfo_str_handles(i,a[0]) },
    ApiEntry { ordinal: PMDRAG_BASE + 37, module: "PMDRAG", name: "DrgDeleteStrHandle",         argc: 1,
               handler: |l,_v,i,a| l.drg_delete_str_handle(i,a[0]) },
    ApiEntry { ordinal: PMDRAG_BASE + 38, module: "PMDRAG", name: "DrgDrag",                    argc: 6,
               handler: |l,_v,i,a| l.drg_drag(i,a[0],a[1],a[2],a[3],a[4]) },
    ApiEntry { ordinal: PMDRAG_BASE + 39, module: "PMDRAG", name: "DrgFreeDraginfo",            argc: 1,
               handler: |l,_v,i,a| l.drg_free_draginfo(i,a[0]) },
    ApiEntry { ordinal: PMDRAG_BASE + 40, module: "PMDRAG", name: "DrgFreeDragtransfer",        argc: 1,
               handler: |l,_v,i,a| l.drg_free_dragtransfer(i,a[0]) },
    ApiEntry { ordinal: PMDRAG_BASE + 41, module: "PMDRAG", name: "DrgGetPS",                   argc: 1,
               handler: |l,_v,i,a| l.drg_get_ps(i,a[0]) },
    ApiEntry { ordinal: PMDRAG_BASE + 42, module: "PMDRAG", name: "DrgPostTransferMsg",         argc: 6,
               handler: |l,_v,i,a| { l.drg_transfer_reset(a[1],a[2]);
                   l.drg_transfer_to_other(i,&a,true).unwrap_or_else(|| l.drg_post(i,a[0],a[1],a[2],a[3])) } },
    ApiEntry { ordinal: PMDRAG_BASE + 43, module: "PMDRAG", name: "DrgPushDraginfo",            argc: 2,
               handler: |l,_v,i,a| l.drg_push_draginfo(i,a[0],a[1]) },
    ApiEntry { ordinal: PMDRAG_BASE + 44, module: "PMDRAG", name: "DrgQueryDragitem",           argc: 4,
               handler: |l,_v,i,a| l.drg_copy_item(i,a[0],a[2],a[1],a[3],false) },
    ApiEntry { ordinal: PMDRAG_BASE + 45, module: "PMDRAG", name: "DrgQueryDragitemCount",      argc: 1,
               handler: |l,_v,i,a| l.drg_query_dragitem_count(i,a[0]) },
    ApiEntry { ordinal: PMDRAG_BASE + 46, module: "PMDRAG", name: "DrgQueryDragitemPtr",        argc: 2,
               handler: |l,_v,i,a| l.drg_query_dragitem_ptr(i,a[0],a[1]) },
    ApiEntry { ordinal: PMDRAG_BASE + 47, module: "PMDRAG", name: "DrgQueryNativeRMF",          argc: 3,
               handler: |l,_v,i,a| l.drg_query_native_rmf(i,a[0],Some((a[1],a[2]))) },
    ApiEntry { ordinal: PMDRAG_BASE + 48, module: "PMDRAG", name: "DrgQueryNativeRMFLen",       argc: 1,
               handler: |l,_v,i,a| l.drg_query_native_rmf(i,a[0],None) },
    ApiEntry { ordinal: PMDRAG_BASE + 49, module: "PMDRAG", name: "DrgQueryStrName",            argc: 3,
               handler: |l,_v,i,a| l.drg_query_str_name(i,a[0],a[1],a[2]) },
    ApiEntry { ordinal: PMDRAG_BASE + 50, module: "PMDRAG", name: "DrgQueryStrNameLen",         argc: 1,
               handler: |l,_v,i,a| l.drg_query_str_name_len(i,a[0]) },
    ApiEntry { ordinal: PMDRAG_BASE + 51, module: "PMDRAG", name: "DrgQueryTrueType",           argc: 3,
               handler: |l,_v,i,a| l.drg_query_true_type(i,a[0],Some((a[1],a[2]))) },
    ApiEntry { ordinal: PMDRAG_BASE + 52, module: "PMDRAG", name: "DrgQueryTrueTypeLen",        argc: 1,
               handler: |l,_v,i,a| l.drg_query_true_type(i,a[0],None) },
    ApiEntry { ordinal: PMDRAG_BASE + 53, module: "PMDRAG", name: "DrgReleasePS",               argc: 1,
               handler: |l,_v,i,a| l.drg_release_ps(i,a[0]) },
    ApiEntry { ordinal: PMDRAG_BASE + 54, module: "PMDRAG", name: "DrgSendTransferMsg",         argc: 4,
               handler: |l,_v,i,a| { l.drg_transfer_reset(a[1],a[2]);
                   l.drg_transfer_to_other(i,&a,false).unwrap_or_else(|| l.win_send_msg(i,a[0],a[1],a[2].into(),a[3].into())) } },
    ApiEntry { ordinal: PMDRAG_BASE + 55, module: "PMDRAG", name: "DrgSetDragPointer",          argc: 2,
               handler: |l,_v,i,a| l.drg_set_drag_pointer(i,a[0],a[1]) },
    ApiEntry { ordinal: PMDRAG_BASE + 56, module: "PMDRAG", name: "DrgSetDragImage",            argc: 4,
               handler: |l,_v,i,a| l.drg_set_drag_image(i,a[0],a[1],a[2]) },
    ApiEntry { ordinal: PMDRAG_BASE + 57, module: "PMDRAG", name: "DrgSetDragitem",             argc: 4,
               handler: |l,_v,i,a| l.drg_copy_item(i,a[0],a[1],a[2],a[3],true) },
    ApiEntry { ordinal: PMDRAG_BASE + 58, module: "PMDRAG", name: "DrgVerifyNativeRMF",         argc: 2,
               handler: |l,_v,i,a| l.drg_verify_native_rmf(i,a[0],a[1]) },
    ApiEntry { ordinal: PMDRAG_BASE + 59, module: "PMDRAG", name: "DrgVerifyRMF",               argc: 3,
               handler: |l,_v,i,a| l.drg_verify_rmf(i,a[0],a[1],a[2]) },
    ApiEntry { ordinal: PMDRAG_BASE + 60, module: "PMDRAG", name: "DrgVerifyTrueType",          argc: 2,
               handler: |l,_v,i,a| l.drg_verify_type(i,a[0],a[1],true) },
    ApiEntry { ordinal: PMDRAG_BASE + 61, module: "PMDRAG", name: "DrgVerifyType",              argc: 2,
               handler: |l,_v,i,a| l.drg_verify_type(i,a[0],a[1],false) },
    ApiEntry { ordinal: PMDRAG_BASE + 62, module: "PMDRAG", name: "DrgVerifyTypeSet",           argc: 4,
               handler: |l,_v,i,a| l.drg_verify_type_set(i,a[0],a[1],a[2],a[3]) },
    ApiEntry { ordinal: PMDRAG_BASE + 65, module: "PMDRAG", name: "DrgDragFiles",               argc: 9,
               handler: |l,_v,i,a| l.drg_drag_files(i,&a) },
    ApiEntry { ordinal: PMDRAG_BASE + 66, module: "PMDRAG", name: "DrgAcceptDroppedFiles",      argc: 5,
               handler: |l,_v,i,a| l.drg_accept_dropped_files(i,a[0],a[1],a[2],a[3]) },
    ApiEntry { ordinal: PMDRAG_BASE + 67, module: "PMDRAG", name: "DrgLazyDrag",                argc: 5,
               handler: |l,_v,i,a| l.drg_lazy_drag(i,a[0],a[1]) },
    ApiEntry { ordinal: PMDRAG_BASE + 68, module: "PMDRAG", name: "DrgCancelLazyDrag",          argc: 0,
               handler: |l,_v,i,_a| l.drg_cancel_lazy_drag(i) },
    ApiEntry { ordinal: PMDRAG_BASE + 69, module: "PMDRAG", name: "DrgLazyDrop",                argc: 3,
               handler: |l,_v,i,a| l.drg_lazy_drop(i,a[0],a[1],a[2]) },
    ApiEntry { ordinal: PMDRAG_BASE + 70, module: "PMDRAG", name: "DrgQueryDraginfoPtr",        argc: 1,
               handler: |l,_v,_i,a| l.drg_query_draginfo_ptr(a[0]) },
    ApiEntry { ordinal: PMDRAG_BASE + 71, module: "PMDRAG", name: "DrgQueryDraginfoPtrFromHwnd", argc: 1,
               handler: |l,_v,_i,a| l.drg_query_draginfo_from_hwnd(a[0]) },
    ApiEntry { ordinal: PMDRAG_BASE + 72, module: "PMDRAG", name: "DrgQueryDraginfoPtrFromDragitem", argc: 1,
               handler: |l,_v,i,a| l.drg_info_from_item(i,a[0]) },
    ApiEntry { ordinal: PMDRAG_BASE + 73, module: "PMDRAG", name: "DrgQueryDragStatus",         argc: 0,
               handler: |l,_v,_i,_a| l.drg_query_drag_status() },
    ApiEntry { ordinal: PMDRAG_BASE + 74, module: "PMDRAG", name: "DrgReallocDraginfo",         argc: 2,
               handler: |l,_v,i,a| l.drg_realloc_draginfo(i,a[0],a[1]) },
    // ── SOM: the SOM runtime kernel (som.rs, ADR-0059, ADR-0070). Ordinals 1–47 are
    // IBM's SOM 1.0 exports as osFree lists them (osfree-project/osfree, SOM/som/makefile,
    // BSD-3-Clause); 3072 and up are Warpine's own. ──
    ApiEntry { ordinal: SOM_BASE + 1, module: "SOM", name: "SOMCalloc", argc: 0,
               handler: |_l,_v,_i,_a| ApiResult::Normal(0) },  // data: resolve_import gives its address
    ApiEntry { ordinal: SOM_BASE + 2, module: "SOM", name: "SOMClassCClassData", argc: 0,
               handler: |_l,_v,_i,_a| ApiResult::Normal(0) },  // data: resolve_import gives its address
    ApiEntry { ordinal: SOM_BASE + 3, module: "SOM", name: "SOMClassClassData", argc: 0,
               handler: |_l,_v,_i,_a| ApiResult::Normal(0) },  // data: resolve_import gives its address
    ApiEntry { ordinal: SOM_BASE + 4, module: "SOM", name: "SOMClassInitFuncName", argc: 0,
               handler: |_l,_v,_i,_a| ApiResult::Normal(0) },  // data: resolve_import gives its address
    ApiEntry { ordinal: SOM_BASE + 5, module: "SOM", name: "SOMClassMgrCClassData", argc: 0,
               handler: |_l,_v,_i,_a| ApiResult::Normal(0) },  // data: resolve_import gives its address
    ApiEntry { ordinal: SOM_BASE + 6, module: "SOM", name: "SOMClassMgrClassData", argc: 0,
               handler: |_l,_v,_i,_a| ApiResult::Normal(0) },  // data: resolve_import gives its address
    ApiEntry { ordinal: SOM_BASE + 7, module: "SOM", name: "SOMClassMgrObject", argc: 0,
               handler: |_l,_v,_i,_a| ApiResult::Normal(0) },  // data: resolve_import gives its address
    ApiEntry { ordinal: SOM_BASE + 8, module: "SOM", name: "SOMDeleteModule", argc: 0,
               handler: |_l,_v,_i,_a| ApiResult::Normal(0) },  // data: resolve_import gives its address
    ApiEntry { ordinal: SOM_BASE + 9, module: "SOM", name: "SOMError", argc: 0,
               handler: |_l,_v,_i,_a| ApiResult::Normal(0) },  // data: resolve_import gives its address
    ApiEntry { ordinal: SOM_BASE + 10, module: "SOM", name: "SOMFree", argc: 0,
               handler: |_l,_v,_i,_a| ApiResult::Normal(0) },  // data: resolve_import gives its address
    ApiEntry { ordinal: SOM_BASE + 11, module: "SOM", name: "SOMLoadModule", argc: 0,
               handler: |_l,_v,_i,_a| ApiResult::Normal(0) },  // data: resolve_import gives its address
    ApiEntry { ordinal: SOM_BASE + 12, module: "SOM", name: "SOMMalloc", argc: 0,
               handler: |_l,_v,_i,_a| ApiResult::Normal(0) },  // data: resolve_import gives its address
    ApiEntry { ordinal: SOM_BASE + 13, module: "SOM", name: "SOMObjectCClassData", argc: 0,
               handler: |_l,_v,_i,_a| ApiResult::Normal(0) },  // data: resolve_import gives its address
    ApiEntry { ordinal: SOM_BASE + 14, module: "SOM", name: "SOMObjectClassData", argc: 0,
               handler: |_l,_v,_i,_a| ApiResult::Normal(0) },  // data: resolve_import gives its address
    ApiEntry { ordinal: SOM_BASE + 15, module: "SOM", name: "SOMOutCharRoutine", argc: 0,
               handler: |_l,_v,_i,_a| ApiResult::Normal(0) },  // data: resolve_import gives its address
    ApiEntry { ordinal: SOM_BASE + 16, module: "SOM", name: "SOMRealloc", argc: 0,
               handler: |_l,_v,_i,_a| ApiResult::Normal(0) },  // data: resolve_import gives its address
    ApiEntry { ordinal: SOM_BASE + 17, module: "SOM", name: "SOM_AssertLevel", argc: 0,
               handler: |_l,_v,_i,_a| ApiResult::Normal(0) },  // data: resolve_import gives its address
    ApiEntry { ordinal: SOM_BASE + 18, module: "SOM", name: "SOM_TraceLevel", argc: 0,
               handler: |_l,_v,_i,_a| ApiResult::Normal(0) },  // data: resolve_import gives its address
    ApiEntry { ordinal: SOM_BASE + 19, module: "SOM", name: "SOM_WarnLevel", argc: 0,
               handler: |_l,_v,_i,_a| ApiResult::Normal(0) },  // data: resolve_import gives its address
    ApiEntry { ordinal: SOM_BASE + 20, module: "SOM", name: "SOMClassMgrNewClass", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,20,&a) },
    ApiEntry { ordinal: SOM_BASE + 21, module: "SOM", name: "SOMClassNewClass", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,21,&a) },
    ApiEntry { ordinal: SOM_BASE + 22, module: "SOM", name: "SOMObjectNewClass", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,22,&a) },
    ApiEntry { ordinal: SOM_BASE + 23, module: "SOM", name: "somAssert", argc: 5,
               handler: |l,_v,i,a| l.som_call(i,23,&a) },
    ApiEntry { ordinal: SOM_BASE + 24, module: "SOM", name: "somBeginPersistentIds", argc: 0,
               handler: |l,_v,i,a| l.som_call(i,24,&a) },
    ApiEntry { ordinal: SOM_BASE + 25, module: "SOM", name: "somCheckArgs", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,25,&a) },
    ApiEntry { ordinal: SOM_BASE + 26, module: "SOM", name: "somCheckId", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,26,&a) },
    ApiEntry { ordinal: SOM_BASE + 27, module: "SOM", name: "somCompareIds", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,27,&a) },
    ApiEntry { ordinal: SOM_BASE + 28, module: "SOM", name: "somConstructClass", argc: 4,
               handler: |l,_v,i,a| l.som_call(i,28,&a) },
    ApiEntry { ordinal: SOM_BASE + 29, module: "SOM", name: "somEndPersistentIds", argc: 0,
               handler: |l,_v,i,a| l.som_call(i,29,&a) },
    ApiEntry { ordinal: SOM_BASE + 30, module: "SOM", name: "somEnvironmentNew", argc: 0,
               handler: |l,_v,i,a| l.som_call(i,30,&a) },
    ApiEntry { ordinal: SOM_BASE + 31, module: "SOM", name: "somIdFromString", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,31,&a) },
    ApiEntry { ordinal: SOM_BASE + 32, module: "SOM", name: "somLPrintf", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,32,&a) },
    ApiEntry { ordinal: SOM_BASE + 33, module: "SOM", name: "somParentResolve", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,33,&a) },
    ApiEntry { ordinal: SOM_BASE + 34, module: "SOM", name: "somPrefixLevel", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,34,&a) },
    ApiEntry { ordinal: SOM_BASE + 35, module: "SOM", name: "somPrintf", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,35,&a) },
    ApiEntry { ordinal: SOM_BASE + 36, module: "SOM", name: "somRegisterId", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,36,&a) },
    ApiEntry { ordinal: SOM_BASE + 37, module: "SOM", name: "somResolve", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,37,&a) },
    ApiEntry { ordinal: SOM_BASE + 38, module: "SOM", name: "somSaveMetrics", argc: 0,
               handler: |l,_v,i,a| l.som_call(i,38,&a) },
    ApiEntry { ordinal: SOM_BASE + 39, module: "SOM", name: "somSetExpectedIds", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,39,&a) },
    ApiEntry { ordinal: SOM_BASE + 40, module: "SOM", name: "somStringFromId", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,40,&a) },
    ApiEntry { ordinal: SOM_BASE + 41, module: "SOM", name: "somTest", argc: 5,
               handler: |l,_v,i,a| l.som_call(i,41,&a) },
    ApiEntry { ordinal: SOM_BASE + 42, module: "SOM", name: "somTestCls", argc: 4,
               handler: |l,_v,i,a| l.som_call(i,42,&a) },
    ApiEntry { ordinal: SOM_BASE + 43, module: "SOM", name: "somTotalRegIds", argc: 0,
               handler: |l,_v,i,a| l.som_call(i,43,&a) },
    ApiEntry { ordinal: SOM_BASE + 44, module: "SOM", name: "somUniqueKey", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,44,&a) },
    ApiEntry { ordinal: SOM_BASE + 45, module: "SOM", name: "somVprintf", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,45,&a) },
    ApiEntry { ordinal: SOM_BASE + 46, module: "SOM", name: "somWriteMetrics", argc: 0,
               handler: |l,_v,i,a| l.som_call(i,46,&a) },
    ApiEntry { ordinal: SOM_BASE + 47, module: "SOM", name: "somDataResolve", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,47,&a) },
    ApiEntry { ordinal: SOM_BASE + 3072, module: "SOM", name: "somResolveByName", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,3072,&a) },
    ApiEntry { ordinal: SOM_BASE + 3073, module: "SOM", name: "somClassResolve", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,3073,&a) },
    ApiEntry { ordinal: SOM_BASE + 3074, module: "SOM", name: "somGetGlobalEnvironment", argc: 0,
               handler: |l,_v,i,a| l.som_call(i,3074,&a) },
    ApiEntry { ordinal: SOM_BASE + 3075, module: "SOM", name: "somIsObj", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,3075,&a) },
    ApiEntry { ordinal: SOM_BASE + 3076, module: "SOM", name: "somSetOutChar", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,3076,&a) },
    ApiEntry { ordinal: SOM_BASE + 3077, module: "SOM", name: "somParentNumResolve", argc: 3,
               handler: |l,_v,i,a| l.som_call(i,3077,&a) },
    ApiEntry { ordinal: SOM_BASE + 3078, module: "SOM", name: "somBuildClass", argc: 4,
               handler: |l,_v,i,a| l.som_call(i,3078,&a) },
    ApiEntry { ordinal: SOM_BASE + 3079, module: "SOM", name: "somDataResolveChk", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,3079,&a) },
    ApiEntry { ordinal: SOM_BASE + 3080, module: "SOM", name: "WrpSomMalloc", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,3080,&a) },
    ApiEntry { ordinal: SOM_BASE + 3081, module: "SOM", name: "WrpSomCalloc", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,3081,&a) },
    ApiEntry { ordinal: SOM_BASE + 3082, module: "SOM", name: "WrpSomRealloc", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,3082,&a) },
    ApiEntry { ordinal: SOM_BASE + 3083, module: "SOM", name: "WrpSomFree", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,3083,&a) },
    ApiEntry { ordinal: SOM_BASE + 3084, module: "SOM", name: "WrpSomMetaclassFor", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,3084,&a) },
    ApiEntry { ordinal: SOM_BASE + 3085, module: "SOM", name: "WrpSomLoadModule", argc: 6,
               handler: |l,_v,i,a| l.som_call(i,3085,&a) },
    ApiEntry { ordinal: SOM_BASE + 3086, module: "SOM", name: "WrpSomDeleteModule", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,3086,&a) },
    ApiEntry { ordinal: SOM_BASE + 3087, module: "SOM", name: "WrpSomError", argc: 3,
               handler: |l,_v,i,a| l.som_call(i,3087,&a) },
    ApiEntry { ordinal: SOM_BASE + 3088, module: "SOM", name: "WrpSomOutChar", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,3088,&a) },
    ApiEntry { ordinal: SOM_BASE + 3089, module: "SOM", name: "WrpSomClassInitFuncName", argc: 0,
               handler: |l,_v,i,a| l.som_call(i,3089,&a) },
    ApiEntry { ordinal: SOM_BASE + 3090, module: "SOM", name: "WrpSomDataExport", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,3090,&a) },
    ApiEntry { ordinal: SOM_BASE + 3091, module: "SOM", name: "WrpSomInitCtrlNew", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,3091,&a) },
    ApiEntry { ordinal: SOM_BASE + 3092, module: "SOM", name: "WrpSomInitCtrlFree", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,3092,&a) },
    ApiEntry { ordinal: SOM_BASE + 3093, module: "SOM", name: "WrpSomInitWalk", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,3093,&a) },
    ApiEntry { ordinal: SOM_BASE + 3094, module: "SOM", name: "WrpSomDestructWalk", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,3094,&a) },
    ApiEntry { ordinal: SOM_BASE + 3095, module: "SOM", name: "WrpSomSetDirectInitClasses", argc: 3,
               handler: |l,_v,i,a| l.som_call(i,3095,&a) },
    ApiEntry { ordinal: SOM_BASE + 3096, module: "SOM", name: "somSetException", argc: 4,
               handler: |l,_v,i,a| l.som_call(i,3096,&a) },
    ApiEntry { ordinal: SOM_BASE + 3097, module: "SOM", name: "somExceptionId", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,3097,&a) },
    ApiEntry { ordinal: SOM_BASE + 3098, module: "SOM", name: "somExceptionValue", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,3098,&a) },
    ApiEntry { ordinal: SOM_BASE + 3099, module: "SOM", name: "somExceptionFree", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,3099,&a) },
    ApiEntry { ordinal: SOM_BASE + 3100, module: "SOM", name: "somMainProgram", argc: 0,
               handler: |l,_v,i,a| l.som_call(i,3100,&a) },
    ApiEntry { ordinal: SOM_BASE + 3101, module: "SOM", name: "somEnvironmentEnd", argc: 0,
               handler: |l,_v,i,a| l.som_call(i,3101,&a) },
    ApiEntry { ordinal: SOM_BASE + 3102, module: "SOM", name: "somApply", argc: 4,
               handler: |l,_v,i,a| l.som_call(i,3102,&a) },
    ApiEntry { ordinal: SOM_BASE + 3103, module: "SOM", name: "somVaBuf_create", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,3103,&a) },
    ApiEntry { ordinal: SOM_BASE + 3104, module: "SOM", name: "somVaBuf_add", argc: 3,
               handler: |l,_v,i,a| l.som_call(i,3104,&a) },
    ApiEntry { ordinal: SOM_BASE + 3105, module: "SOM", name: "somVaBuf_get_valist", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,3105,&a) },
    ApiEntry { ordinal: SOM_BASE + 3106, module: "SOM", name: "somVaBuf_destroy", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,3106,&a) },
    ApiEntry { ordinal: SOM_BASE + 3107, module: "SOM", name: "somvalistGetTarget", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,3107,&a) },
    ApiEntry { ordinal: SOM_BASE + 3108, module: "SOM", name: "somvalistSetTarget", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,3108,&a) },
    // TypeCodeNew is variadic: it reads its own arguments from the stack
    // (ADR-0128).
    ApiEntry { ordinal: SOM_BASE + 3109, module: "SOM", name: "TypeCodeNew", argc: 1,
               handler: |l,v,_i,_a| {
                   let args = v.get_regs().ok().map_or(0, |r| (r.rsp as u32).wrapping_add(4));
                   ApiResult::Normal(if args == 4 { 0 } else { l.tc_new(args) })
               } },
    ApiEntry { ordinal: SOM_BASE + 3110, module: "SOM", name: "TypeCode_alignment", argc: 2,
               handler: |l,_v,i,a| l.tc_call(i,3110,&a) },
    ApiEntry { ordinal: SOM_BASE + 3111, module: "SOM", name: "TypeCode_copy", argc: 2,
               handler: |l,_v,i,a| l.tc_call(i,3111,&a) },
    ApiEntry { ordinal: SOM_BASE + 3112, module: "SOM", name: "TypeCode_equal", argc: 3,
               handler: |l,_v,i,a| l.tc_call(i,3112,&a) },
    ApiEntry { ordinal: SOM_BASE + 3113, module: "SOM", name: "TypeCode_free", argc: 2,
               handler: |l,_v,i,a| l.tc_call(i,3113,&a) },
    ApiEntry { ordinal: SOM_BASE + 3114, module: "SOM", name: "TypeCode_kind", argc: 2,
               handler: |l,_v,i,a| l.tc_call(i,3114,&a) },
    ApiEntry { ordinal: SOM_BASE + 3115, module: "SOM", name: "TypeCode_param_count", argc: 2,
               handler: |l,_v,i,a| l.tc_call(i,3115,&a) },
    ApiEntry { ordinal: SOM_BASE + 3116, module: "SOM", name: "WrpTypeCode_parameter", argc: 4,
               handler: |l,_v,i,a| l.tc_call(i,3116,&a) },
    ApiEntry { ordinal: SOM_BASE + 3117, module: "SOM", name: "TypeCode_print", argc: 2,
               handler: |l,_v,i,a| l.tc_call(i,3117,&a) },
    ApiEntry { ordinal: SOM_BASE + 3118, module: "SOM", name: "TypeCode_setAlignment", argc: 3,
               handler: |l,_v,i,a| l.tc_call(i,3118,&a) },
    ApiEntry { ordinal: SOM_BASE + 3119, module: "SOM", name: "TypeCode_size", argc: 2,
               handler: |l,_v,i,a| l.tc_call(i,3119,&a) },
    ApiEntry { ordinal: SOM_BASE + 3120, module: "SOM", name: "WrpTypeCodeConstant", argc: 1,
               handler: |l,_v,i,a| l.tc_call(i,3120,&a) },
    ApiEntry { ordinal: SOM_BASE + 3121, module: "SOM", name: "WrpTypeCodeNewV", argc: 1,
               handler: |l,_v,i,a| l.tc_call(i,3121,&a) },
    // somLPrintf with a va_list, for the WE SDK's varargs somLPrintf (ADR-0189).
    ApiEntry { ordinal: SOM_BASE + 3122, module: "SOM", name: "WrpSomVLPrintf", argc: 3,
               handler: |l,_v,i,a| l.som_call(i,3122,&a) },
    ApiEntry { ordinal: SOM_BASE + 3198, module: "SOM", name: "WrpSomMethodNotImplemented", argc: 0,
               handler: |l,_v,i,a| l.som_call(i,3198,&a) },
    ApiEntry { ordinal: SOM_BASE + 3199, module: "SOM", name: "WrpSomMethodError", argc: 0,
               handler: |l,_v,i,a| l.som_call(i,3199,&a) },
    ApiEntry { ordinal: SOM_BASE + 3200, module: "SOM", name: "WrpSOMObject_somInit", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,3200,&a) },
    ApiEntry { ordinal: SOM_BASE + 3201, module: "SOM", name: "WrpSOMObject_somUninit", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,3201,&a) },
    ApiEntry { ordinal: SOM_BASE + 3202, module: "SOM", name: "WrpSOMObject_somFree", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,3202,&a) },
    ApiEntry { ordinal: SOM_BASE + 3203, module: "SOM", name: "WrpSOMObject_somGetClass", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,3203,&a) },
    ApiEntry { ordinal: SOM_BASE + 3204, module: "SOM", name: "WrpSOMObject_somGetClassName", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,3204,&a) },
    ApiEntry { ordinal: SOM_BASE + 3205, module: "SOM", name: "WrpSOMObject_somGetSize", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,3205,&a) },
    ApiEntry { ordinal: SOM_BASE + 3206, module: "SOM", name: "WrpSOMObject_somIsA", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,3206,&a) },
    ApiEntry { ordinal: SOM_BASE + 3207, module: "SOM", name: "WrpSOMObject_somIsInstanceOf", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,3207,&a) },
    ApiEntry { ordinal: SOM_BASE + 3208, module: "SOM", name: "WrpSOMObject_somRespondsTo", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,3208,&a) },
    ApiEntry { ordinal: SOM_BASE + 3209, module: "SOM", name: "WrpSOMObject_somPrintSelf", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,3209,&a) },
    ApiEntry { ordinal: SOM_BASE + 3210, module: "SOM", name: "WrpSOMObject_somDumpSelf", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,3210,&a) },
    ApiEntry { ordinal: SOM_BASE + 3211, module: "SOM", name: "WrpSOMObject_somDumpSelfInt", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,3211,&a) },
    ApiEntry { ordinal: SOM_BASE + 3212, module: "SOM", name: "WrpSOMObject_somDefaultInit", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,3212,&a) },
    ApiEntry { ordinal: SOM_BASE + 3213, module: "SOM", name: "WrpSOMObject_somDestruct", argc: 3,
               handler: |l,_v,i,a| l.som_call(i,3213,&a) },
    ApiEntry { ordinal: SOM_BASE + 3214, module: "SOM", name: "WrpSOMObject_somDefaultCopyInit", argc: 3,
               handler: |l,_v,i,a| l.som_call(i,3214,&a) },
    ApiEntry { ordinal: SOM_BASE + 3215, module: "SOM", name: "WrpSOMObject_somDefaultConstCopyInit", argc: 3,
               handler: |l,_v,i,a| l.som_call(i,3215,&a) },
    ApiEntry { ordinal: SOM_BASE + 3216, module: "SOM", name: "WrpSOMObject_somDefaultVCopyInit", argc: 3,
               handler: |l,_v,i,a| l.som_call(i,3216,&a) },
    ApiEntry { ordinal: SOM_BASE + 3217, module: "SOM", name: "WrpSOMObject_somDefaultConstVCopyInit", argc: 3,
               handler: |l,_v,i,a| l.som_call(i,3217,&a) },
    ApiEntry { ordinal: SOM_BASE + 3218, module: "SOM", name: "WrpSOMObject_somDefaultAssign", argc: 3,
               handler: |l,_v,i,a| l.som_call(i,3218,&a) },
    ApiEntry { ordinal: SOM_BASE + 3219, module: "SOM", name: "WrpSOMObject_somDefaultConstAssign", argc: 3,
               handler: |l,_v,i,a| l.som_call(i,3219,&a) },
    ApiEntry { ordinal: SOM_BASE + 3220, module: "SOM", name: "WrpSOMObject_somDefaultVAssign", argc: 3,
               handler: |l,_v,i,a| l.som_call(i,3220,&a) },
    ApiEntry { ordinal: SOM_BASE + 3221, module: "SOM", name: "WrpSOMObject_somDefaultConstVAssign", argc: 3,
               handler: |l,_v,i,a| l.som_call(i,3221,&a) },
    ApiEntry { ordinal: SOM_BASE + 3222, module: "SOM", name: "WrpSOMObject_somCastObj", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,3222,&a) },
    ApiEntry { ordinal: SOM_BASE + 3223, module: "SOM", name: "WrpSOMObject_somResetObj", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,3223,&a) },
    ApiEntry { ordinal: SOM_BASE + 3224, module: "SOM", name: "WrpSOMObject_somDispatch", argc: 4,
               handler: |l,_v,i,a| l.som_call(i,3224,&a) },
    ApiEntry { ordinal: SOM_BASE + 3225, module: "SOM", name: "WrpSOMObject_somClassDispatch", argc: 5,
               handler: |l,_v,i,a| l.som_call(i,3225,&a) },
    ApiEntry { ordinal: SOM_BASE + 3226, module: "SOM", name: "WrpSOMObject_somDispatchV", argc: 4,
               handler: |l,_v,i,a| l.som_call(i,3226,&a) },
    ApiEntry { ordinal: SOM_BASE + 3227, module: "SOM", name: "WrpSOMObject_somDispatchL", argc: 4,
               handler: |l,_v,i,a| l.som_call(i,3227,&a) },
    ApiEntry { ordinal: SOM_BASE + 3228, module: "SOM", name: "WrpSOMObject_somDispatchA", argc: 4,
               handler: |l,_v,i,a| l.som_call(i,3228,&a) },
    ApiEntry { ordinal: SOM_BASE + 3300, module: "SOM", name: "WrpSOMClass_somNew", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,3300,&a) },
    ApiEntry { ordinal: SOM_BASE + 3301, module: "SOM", name: "WrpSOMClass_somNewNoInit", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,3301,&a) },
    ApiEntry { ordinal: SOM_BASE + 3302, module: "SOM", name: "WrpSOMClass_somGetName", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,3302,&a) },
    ApiEntry { ordinal: SOM_BASE + 3303, module: "SOM", name: "WrpSOMClass_somGetParent", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,3303,&a) },
    ApiEntry { ordinal: SOM_BASE + 3304, module: "SOM", name: "WrpSOMClass_somGetInstanceSize", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,3304,&a) },
    ApiEntry { ordinal: SOM_BASE + 3305, module: "SOM", name: "WrpSOMClass_somGetInstancePartSize", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,3305,&a) },
    ApiEntry { ordinal: SOM_BASE + 3306, module: "SOM", name: "WrpSOMClass_somGetInstanceToken", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,3306,&a) },
    ApiEntry { ordinal: SOM_BASE + 3307, module: "SOM", name: "WrpSOMClass_somGetNumMethods", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,3307,&a) },
    ApiEntry { ordinal: SOM_BASE + 3308, module: "SOM", name: "WrpSOMClass_somGetNumStaticMethods", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,3308,&a) },
    ApiEntry { ordinal: SOM_BASE + 3309, module: "SOM", name: "WrpSOMClass_somDescendedFrom", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,3309,&a) },
    ApiEntry { ordinal: SOM_BASE + 3310, module: "SOM", name: "WrpSOMClass_somInitClass", argc: 7,
               handler: |l,_v,i,a| l.som_call(i,3310,&a) },
    ApiEntry { ordinal: SOM_BASE + 3311, module: "SOM", name: "WrpSOMClass_somAddStaticMethod", argc: 6,
               handler: |l,_v,i,a| l.som_call(i,3311,&a) },
    ApiEntry { ordinal: SOM_BASE + 3312, module: "SOM", name: "WrpSOMClass_somOverrideSMethod", argc: 3,
               handler: |l,_v,i,a| l.som_call(i,3312,&a) },
    ApiEntry { ordinal: SOM_BASE + 3313, module: "SOM", name: "WrpSOMClass_somClassReady", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,3313,&a) },
    ApiEntry { ordinal: SOM_BASE + 3314, module: "SOM", name: "WrpSOMClass_somGetMethodToken", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,3314,&a) },
    ApiEntry { ordinal: SOM_BASE + 3315, module: "SOM", name: "WrpSOMClass_somSupportsMethod", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,3315,&a) },
    // somInitMIClass takes eleven words: its minor version is the 11th.
    ApiEntry { ordinal: SOM_BASE + 3316, module: "SOM", name: "WrpSOMClass_somInitMIClass", argc: 11,
               handler: |l,v,_i,a| {
                   let minor = v.get_regs().ok().and_then(|r| l.guest_read::<u32>((r.rsp as u32).wrapping_add(4 + 4 * 10))).unwrap_or(0);
                   ApiResult::Normal(l.som_init_mi_class(&a, minor))
               } },
    ApiEntry { ordinal: SOM_BASE + 3317, module: "SOM", name: "WrpSOMClass_somCheckVersion", argc: 3,
               handler: |l,_v,i,a| l.som_call(i,3317,&a) },
    ApiEntry { ordinal: SOM_BASE + 3318, module: "SOM", name: "WrpSOMClass_somGetVersionNumbers", argc: 3,
               handler: |l,_v,i,a| l.som_call(i,3318,&a) },
    ApiEntry { ordinal: SOM_BASE + 3319, module: "SOM", name: "WrpSOMClass_somGetClassMtab", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,3319,&a) },
    ApiEntry { ordinal: SOM_BASE + 3320, module: "SOM", name: "WrpSOMClass_somGetInstanceOffset", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,3320,&a) },
    ApiEntry { ordinal: SOM_BASE + 3321, module: "SOM", name: "WrpSOMClass_somFindMethod", argc: 3,
               handler: |l,_v,i,a| l.som_call(i,3321,&a) },
    ApiEntry { ordinal: SOM_BASE + 3322, module: "SOM", name: "WrpSOMClass_somFindMethodOk", argc: 3,
               handler: |l,_v,i,a| l.som_call(i,3322,&a) },
    ApiEntry { ordinal: SOM_BASE + 3323, module: "SOM", name: "WrpSOMClass_somFindSMethod", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,3323,&a) },
    ApiEntry { ordinal: SOM_BASE + 3324, module: "SOM", name: "WrpSOMClass_somFindSMethodOk", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,3324,&a) },
    ApiEntry { ordinal: SOM_BASE + 3325, module: "SOM", name: "WrpSOMClass_somLookupMethod", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,3325,&a) },
    ApiEntry { ordinal: SOM_BASE + 3326, module: "SOM", name: "WrpSOMClass_somAllocate", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,3326,&a) },
    ApiEntry { ordinal: SOM_BASE + 3327, module: "SOM", name: "WrpSOMClass_somDeallocate", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,3327,&a) },
    ApiEntry { ordinal: SOM_BASE + 3328, module: "SOM", name: "WrpSOMClass_somRenew", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,3328,&a) },
    ApiEntry { ordinal: SOM_BASE + 3329, module: "SOM", name: "WrpSOMClass_somRenewNoInit", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,3329,&a) },
    ApiEntry { ordinal: SOM_BASE + 3330, module: "SOM", name: "WrpSOMClass_somRenewNoZero", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,3330,&a) },
    ApiEntry { ordinal: SOM_BASE + 3331, module: "SOM", name: "WrpSOMClass_somRenewNoInitNoZero", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,3331,&a) },
    ApiEntry { ordinal: SOM_BASE + 3332, module: "SOM", name: "WrpSOMClass_somGetMemberToken", argc: 3,
               handler: |l,_v,i,a| l.som_call(i,3332,&a) },
    ApiEntry { ordinal: SOM_BASE + 3333, module: "SOM", name: "WrpSOMClass_somGetMethodIndex", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,3333,&a) },
    ApiEntry { ordinal: SOM_BASE + 3334, module: "SOM", name: "WrpSOMClass_somGetNthMethodInfo", argc: 3,
               handler: |l,_v,i,a| l.som_call(i,3334,&a) },
    ApiEntry { ordinal: SOM_BASE + 3335, module: "SOM", name: "WrpSOMClass_somGetMethodData", argc: 3,
               handler: |l,_v,i,a| l.som_call(i,3335,&a) },
    ApiEntry { ordinal: SOM_BASE + 3336, module: "SOM", name: "WrpSOMClass_somGetNthMethodData", argc: 3,
               handler: |l,_v,i,a| l.som_call(i,3336,&a) },
    ApiEntry { ordinal: SOM_BASE + 3337, module: "SOM", name: "WrpSOMClass_somGetMethodDescriptor", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,3337,&a) },
    ApiEntry { ordinal: SOM_BASE + 3338, module: "SOM", name: "WrpSOMClass_somGetParents", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,3338,&a) },
    ApiEntry { ordinal: SOM_BASE + 3339, module: "SOM", name: "WrpSOMClass__get_somInstanceDataOffsets", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,3339,&a) },
    ApiEntry { ordinal: SOM_BASE + 3340, module: "SOM", name: "WrpSOMClass_somAddDynamicMethod", argc: 5,
               handler: |l,_v,i,a| l.som_call(i,3340,&a) },
    ApiEntry { ordinal: SOM_BASE + 3341, module: "SOM", name: "WrpSOMClass_somSetClassData", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,3341,&a) },
    ApiEntry { ordinal: SOM_BASE + 3342, module: "SOM", name: "WrpSOMClass_somGetClassData", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,3342,&a) },
    ApiEntry { ordinal: SOM_BASE + 3400, module: "SOM", name: "WrpSOMClassMgr_somFindClass", argc: 4,
               handler: |l,_v,i,a| l.som_call(i,3400,&a) },
    ApiEntry { ordinal: SOM_BASE + 3401, module: "SOM", name: "WrpSOMClassMgr_somClassFromId", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,3401,&a) },
    ApiEntry { ordinal: SOM_BASE + 3402, module: "SOM", name: "WrpSOMClassMgr_somRegisterClass", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,3402,&a) },
    ApiEntry { ordinal: SOM_BASE + 3403, module: "SOM", name: "WrpSOMClassMgr_somFindClsInFile", argc: 5,
               handler: |l,_v,i,a| l.som_call(i,3403,&a) },
    ApiEntry { ordinal: SOM_BASE + 3404, module: "SOM", name: "WrpSOMClassMgr_somLocateClassFile", argc: 4,
               handler: |l,_v,i,a| l.som_call(i,3404,&a) },
    ApiEntry { ordinal: SOM_BASE + 3405, module: "SOM", name: "WrpSOMClassMgr_somLoadClassFile", argc: 5,
               handler: |l,_v,i,a| l.som_call(i,3405,&a) },
    ApiEntry { ordinal: SOM_BASE + 3406, module: "SOM", name: "WrpSOMClassMgr_somUnregisterClass", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,3406,&a) },
    ApiEntry { ordinal: SOM_BASE + 3407, module: "SOM", name: "WrpSOMClassMgr_somUnloadClassFile", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,3407,&a) },
    ApiEntry { ordinal: SOM_BASE + 3408, module: "SOM", name: "WrpSOMClassMgr_somGetInitFunction", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,3408,&a) },
    ApiEntry { ordinal: SOM_BASE + 3409, module: "SOM", name: "WrpSOMClassMgr_somGetRelatedClasses", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,3409,&a) },
    ApiEntry { ordinal: SOM_BASE + 3410, module: "SOM", name: "WrpSOMClassMgr_somSubstituteClass", argc: 3,
               handler: |l,_v,i,a| l.som_call(i,3410,&a) },
    ApiEntry { ordinal: SOM_BASE + 3411, module: "SOM", name: "WrpSOMClassMgr_somMergeInto", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,3411,&a) },
    // A sequence returned by value: the caller's buffer comes first.
    ApiEntry { ordinal: SOM_BASE + 3412, module: "SOM", name: "WrpSOMClassMgr__get_somRegisteredClasses", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,3412,&a) },
    ApiEntry { ordinal: SOM_BASE + 3413, module: "SOM", name: "WrpSOMClassMgr__get_somInterfaceRepository", argc: 1,
               handler: |l,_v,i,a| l.som_call(i,3413,&a) },
    ApiEntry { ordinal: SOM_BASE + 3414, module: "SOM", name: "WrpSOMClassMgr__set_somInterfaceRepository", argc: 2,
               handler: |l,_v,i,a| l.som_call(i,3414,&a) },
    // ── REXX / REXXAPI — the REXX API (rexxapi.rs, ADR-0085) ─────────────────
    ApiEntry { ordinal: REXX_BASE + 1, module: "REXX", name: "RexxStart", argc: 9,
               handler: |l,_v,i,a| l.rexx_start(i,a) },
    ApiEntry { ordinal: REXX_BASE + 2, module: "REXX", name: "RexxVariablePool", argc: 1,
               handler: |l,_v,i,a| ApiResult::Normal(l.rexx_variable_pool(i,a[0])) },
    ApiEntry { ordinal: REXX_BASE + 3, module: "REXX", name: "RexxSetHalt", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.rexx_signal(a[0],a[1],RexxSignal::Halt)) },
    ApiEntry { ordinal: REXX_BASE + 4, module: "REXX", name: "RexxSetTrace", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.rexx_signal(a[0],a[1],RexxSignal::TraceOn)) },
    ApiEntry { ordinal: REXX_BASE + 5, module: "REXX", name: "RexxResetTrace", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.rexx_signal(a[0],a[1],RexxSignal::TraceOff)) },
    ApiEntry { ordinal: REXXAPI_BASE + 1, module: "REXXAPI", name: "RexxCreateQueue", argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.rexx_create_queue(a[0],a[1],a[2],a[3])) },
    ApiEntry { ordinal: REXXAPI_BASE + 2, module: "REXXAPI", name: "RexxDeleteQueue", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.rexx_delete_queue(a[0])) },
    ApiEntry { ordinal: REXXAPI_BASE + 3, module: "REXXAPI", name: "RexxAddQueue", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.rexx_add_queue(a[0],a[1],a[2])) },
    ApiEntry { ordinal: REXXAPI_BASE + 4, module: "REXXAPI", name: "RexxPullQueue", argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.rexx_pull_queue(a[0],a[1],a[2],a[3])) },
    ApiEntry { ordinal: REXXAPI_BASE + 5, module: "REXXAPI", name: "RexxQueryQueue", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.rexx_query_queue(a[0],a[1])) },
    ApiEntry { ordinal: REXXAPI_BASE + 6, module: "REXXAPI", name: "RexxRegisterSubcomDll", argc: 5,
               handler: |l,_v,_i,a| ApiResult::Normal(l.rexx_register_dll(Kind::Subcom,a[0],a[1],a[2],a[3])) },
    ApiEntry { ordinal: REXXAPI_BASE + 7, module: "REXXAPI", name: "RexxRegisterSubcomExe", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.rexx_register_exe(Kind::Subcom,a[0],a[1],a[2])) },
    ApiEntry { ordinal: REXXAPI_BASE + 8, module: "REXXAPI", name: "RexxQuerySubcom", argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.rexx_query(Kind::Subcom,a[0],a[2],a[3])) },
    ApiEntry { ordinal: REXXAPI_BASE + 9, module: "REXXAPI", name: "RexxDeregisterSubcom", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.rexx_deregister(Kind::Subcom,a[0])) },
    ApiEntry { ordinal: REXXAPI_BASE + 11, module: "REXXAPI", name: "RexxRegisterExitDll", argc: 5,
               handler: |l,_v,_i,a| ApiResult::Normal(l.rexx_register_dll(Kind::Exit,a[0],a[1],a[2],a[3])) },
    ApiEntry { ordinal: REXXAPI_BASE + 12, module: "REXXAPI", name: "RexxRegisterExitExe", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.rexx_register_exe(Kind::Exit,a[0],a[1],a[2])) },
    ApiEntry { ordinal: REXXAPI_BASE + 13, module: "REXXAPI", name: "RexxDeregisterExit", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.rexx_deregister(Kind::Exit,a[0])) },
    ApiEntry { ordinal: REXXAPI_BASE + 14, module: "REXXAPI", name: "RexxQueryExit", argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.rexx_query(Kind::Exit,a[0],a[2],a[3])) },
    ApiEntry { ordinal: REXXAPI_BASE + 17, module: "REXXAPI", name: "RexxRegisterFunctionDll", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.rexx_register_dll(Kind::Function,a[0],a[1],a[2],0)) },
    ApiEntry { ordinal: REXXAPI_BASE + 18, module: "REXXAPI", name: "RexxRegisterFunctionExe", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.rexx_register_exe(Kind::Function,a[0],a[1],0)) },
    ApiEntry { ordinal: REXXAPI_BASE + 19, module: "REXXAPI", name: "RexxDeregisterFunction", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.rexx_deregister(Kind::Function,a[0])) },
    ApiEntry { ordinal: REXXAPI_BASE + 20, module: "REXXAPI", name: "RexxQueryFunction", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.rexx_query(Kind::Function,a[0],0,0)) },
    ApiEntry { ordinal: REXXAPI_BASE + 22, module: "REXXAPI", name: "RexxAddMacro", argc: 3,
               handler: |l,_v,_i,_a| ApiResult::Normal(l.rexx_macro_space("RexxAddMacro")) },
    ApiEntry { ordinal: REXXAPI_BASE + 23, module: "REXXAPI", name: "RexxDropMacro", argc: 1,
               handler: |l,_v,_i,_a| ApiResult::Normal(l.rexx_macro_space("RexxDropMacro")) },
    ApiEntry { ordinal: REXXAPI_BASE + 24, module: "REXXAPI", name: "RexxClearMacroSpace", argc: 0,
               handler: |l,_v,_i,_a| ApiResult::Normal(l.rexx_macro_space("RexxClearMacroSpace")) },
    ApiEntry { ordinal: REXXAPI_BASE + 25, module: "REXXAPI", name: "RexxLoadMacroSpace", argc: 3,
               handler: |l,_v,_i,_a| ApiResult::Normal(l.rexx_macro_space("RexxLoadMacroSpace")) },
    ApiEntry { ordinal: REXXAPI_BASE + 26, module: "REXXAPI", name: "RexxQueryMacro", argc: 2,
               handler: |l,_v,_i,_a| ApiResult::Normal(l.rexx_macro_space("RexxQueryMacro")) },
    ApiEntry { ordinal: REXXAPI_BASE + 27, module: "REXXAPI", name: "RexxReorderMacro", argc: 2,
               handler: |l,_v,_i,_a| ApiResult::Normal(l.rexx_macro_space("RexxReorderMacro")) },
    ApiEntry { ordinal: REXXAPI_BASE + 28, module: "REXXAPI", name: "RexxSaveMacroSpace", argc: 3,
               handler: |l,_v,_i,_a| ApiResult::Normal(l.rexx_macro_space("RexxSaveMacroSpace")) },

    // ── PMWP — the Workplace Shell (window positions, pm_winutil.rs; objects, pmwp_objects.rs) ──
    ApiEntry { ordinal: PMWP_BASE + 200, module: "PMWP", name: "WinRegisterObjectClass", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.win_register_object_class(a[0],a[1])) },
    ApiEntry { ordinal: PMWP_BASE + 201, module: "PMWP", name: "WinDeregisterObjectClass", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.win_deregister_object_class(a[0])) },
    ApiEntry { ordinal: PMWP_BASE + 205, module: "PMWP", name: "WinEnumObjectClasses", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.win_enum_object_classes(a[0],a[1])) },
    ApiEntry { ordinal: PMWP_BASE + 207, module: "PMWP", name: "WinStoreWindowPos", argc: 3,
               handler: |l,_v,i,a| ApiResult::Normal(l.win_store_window_pos(i,a[0],a[1],a[2])) },
    ApiEntry { ordinal: PMWP_BASE + 208, module: "PMWP", name: "WinRestoreWindowPos", argc: 3,
               handler: |l,_v,i,a| ApiResult::Normal(l.win_restore_window_pos(i,a[0],a[1],a[2])) },
    ApiEntry { ordinal: PMWP_BASE + 209, module: "PMWP", name: "WinLoadFileIcon", argc: 2,
               handler: |l,_v,i,a| l.win_load_file_icon(i,a[0],a[1]) },
    ApiEntry { ordinal: PMWP_BASE + 210, module: "PMWP", name: "WinSetFileIcon", argc: 2,
               handler: |l,_v,i,a| l.win_set_file_icon(i,a[0],a[1]) },
    ApiEntry { ordinal: PMWP_BASE + 216, module: "PMWP", name: "WinFreeFileIcon", argc: 1,
               handler: |l,_v,i,a| l.win_free_file_icon(i,a[0]) },
    ApiEntry { ordinal: PMWP_BASE + 219, module: "PMWP", name: "WinReplaceObjectClass", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.win_replace_object_class(a[0],a[1],a[2])) },
    ApiEntry { ordinal: PMWP_BASE + 250, module: "PMWP", name: "WinSetObjectData", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.win_set_object_data(a[0],a[1])) },
    ApiEntry { ordinal: PMWP_BASE + 251, module: "PMWP", name: "WinDestroyObject", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.win_destroy_object(a[0])) },
    ApiEntry { ordinal: PMWP_BASE + 252, module: "PMWP", name: "WinQueryObject", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.win_query_object(a[0])) },
    ApiEntry { ordinal: PMWP_BASE + 263, module: "PMWP", name: "WinQueryObjectPath", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.win_query_object_path(a[0],a[1],a[2])) },
    ApiEntry { ordinal: PMWP_BASE + 281, module: "PMWP", name: "WinCreateObject", argc: 5,
               handler: |l,_v,_i,a| ApiResult::Normal(l.win_create_object(a[0],a[1],a[2],a[3],a[4])) },
    ApiEntry { ordinal: PMWP_BASE + 285, module: "PMWP", name: "WinSaveObject", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.win_save_object(a[0],a[1])) },
    ApiEntry { ordinal: PMWP_BASE + 286, module: "PMWP", name: "WinOpenObject", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.win_open_object(a[0],a[1],a[2])) },
    ApiEntry { ordinal: PMWP_BASE + 287, module: "PMWP", name: "WinMoveObject", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.win_move_object(a[0],a[1],a[2])) },
    ApiEntry { ordinal: PMWP_BASE + 288, module: "PMWP", name: "WinCopyObject", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.win_copy_object(a[0],a[1],a[2])) },
    ApiEntry { ordinal: PMWP_BASE + 289, module: "PMWP", name: "WinCreateShadow", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.win_create_shadow(a[0],a[1],a[2])) },
    // ── TCPIP64 — WE programs' sockets (ADR-0181, tcpip64.rs; Warpine's own ordinals) ──
    ApiEntry { ordinal: TCPIP64_BASE + 1, module: "TCPIP64", name: "tcpip64_socket", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.tcpip64_call(1, a)) },
    ApiEntry { ordinal: TCPIP64_BASE + 2, module: "TCPIP64", name: "tcpip64_bind", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.tcpip64_call(2, a)) },
    ApiEntry { ordinal: TCPIP64_BASE + 3, module: "TCPIP64", name: "tcpip64_connect", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.tcpip64_call(3, a)) },
    ApiEntry { ordinal: TCPIP64_BASE + 4, module: "TCPIP64", name: "tcpip64_listen", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.tcpip64_call(4, a)) },
    ApiEntry { ordinal: TCPIP64_BASE + 5, module: "TCPIP64", name: "tcpip64_accept", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.tcpip64_call(5, a)) },
    ApiEntry { ordinal: TCPIP64_BASE + 6, module: "TCPIP64", name: "tcpip64_send", argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.tcpip64_call(6, a)) },
    ApiEntry { ordinal: TCPIP64_BASE + 7, module: "TCPIP64", name: "tcpip64_recv", argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.tcpip64_call(7, a)) },
    ApiEntry { ordinal: TCPIP64_BASE + 8, module: "TCPIP64", name: "tcpip64_sendto", argc: 6,
               handler: |l,_v,_i,a| ApiResult::Normal(l.tcpip64_call(8, a)) },
    ApiEntry { ordinal: TCPIP64_BASE + 9, module: "TCPIP64", name: "tcpip64_recvfrom", argc: 6,
               handler: |l,_v,_i,a| ApiResult::Normal(l.tcpip64_call(9, a)) },
    ApiEntry { ordinal: TCPIP64_BASE + 10, module: "TCPIP64", name: "tcpip64_shutdown", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.tcpip64_call(10, a)) },
    ApiEntry { ordinal: TCPIP64_BASE + 11, module: "TCPIP64", name: "tcpip64_close", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.tcpip64_call(11, a)) },
    ApiEntry { ordinal: TCPIP64_BASE + 12, module: "TCPIP64", name: "tcpip64_getsockname", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.tcpip64_call(12, a)) },
    ApiEntry { ordinal: TCPIP64_BASE + 13, module: "TCPIP64", name: "tcpip64_getpeername", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.tcpip64_call(13, a)) },
    ApiEntry { ordinal: TCPIP64_BASE + 14, module: "TCPIP64", name: "tcpip64_getsockopt", argc: 5,
               handler: |l,_v,_i,a| ApiResult::Normal(l.tcpip64_call(14, a)) },
    ApiEntry { ordinal: TCPIP64_BASE + 15, module: "TCPIP64", name: "tcpip64_setsockopt", argc: 5,
               handler: |l,_v,_i,a| ApiResult::Normal(l.tcpip64_call(15, a)) },
    ApiEntry { ordinal: TCPIP64_BASE + 16, module: "TCPIP64", name: "tcpip64_poll", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.tcpip64_call(16, a)) },
    ApiEntry { ordinal: TCPIP64_BASE + 17, module: "TCPIP64", name: "tcpip64_select", argc: 5,
               handler: |l,_v,_i,a| ApiResult::Normal(l.tcpip64_call(17, a)) },
    ApiEntry { ordinal: TCPIP64_BASE + 18, module: "TCPIP64", name: "tcpip64_ioctl", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.tcpip64_call(18, a)) },
    ApiEntry { ordinal: TCPIP64_BASE + 19, module: "TCPIP64", name: "tcpip64_getaddrinfo", argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.tcpip64_call(19, a)) },
    ApiEntry { ordinal: TCPIP64_BASE + 20, module: "TCPIP64", name: "tcpip64_freeaddrinfo", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.tcpip64_call(20, a)) },
    ApiEntry { ordinal: TCPIP64_BASE + 21, module: "TCPIP64", name: "tcpip64_getnameinfo", argc: 7,
               handler: |l,_v,_i,a| ApiResult::Normal(l.tcpip64_call(21, a)) },
    ApiEntry { ordinal: TCPIP64_BASE + 22, module: "TCPIP64", name: "tcpip64_gai_strerror", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.tcpip64_call(22, a)) },
    ApiEntry { ordinal: TCPIP64_BASE + 23, module: "TCPIP64", name: "tcpip64_inet_pton", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.tcpip64_call(23, a)) },
    ApiEntry { ordinal: TCPIP64_BASE + 24, module: "TCPIP64", name: "tcpip64_inet_ntop", argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.tcpip64_call(24, a)) },
    ApiEntry { ordinal: TCPIP64_BASE + 25, module: "TCPIP64", name: "tcpip64_gethostname", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.tcpip64_call(25, a)) },
    ApiEntry { ordinal: TCPIP64_BASE + 26, module: "TCPIP64", name: "tcpip64_if_nametoindex", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.tcpip64_call(26, a)) },
    ApiEntry { ordinal: TCPIP64_BASE + 27, module: "TCPIP64", name: "tcpip64_if_indextoname", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.tcpip64_call(27, a)) },
    ApiEntry { ordinal: TCPIP64_BASE + 28, module: "TCPIP64", name: "tcpip64_sock_errno", argc: 0,
               handler: |l,_v,_i,a| ApiResult::Normal(l.tcpip64_call(28, a)) },
    // ── TCPIP32 — TCP/IP 4.21's own calls (ADR-0182, tcpip32.rs); the rest
    // of its ordinals are served by SO32DLL / TCP32DLL's entries (`find`).
    ApiEntry { ordinal: TCPIP32_BASE + 35, module: "TCPIP32", name: "tcpip32_set_errno", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.tcpip32_set_errno(a[0])) },
    ApiEntry { ordinal: TCPIP32_BASE + 151, module: "TCPIP32", name: "tcpip32_tcp_h_errno1", argc: 0,
               handler: |l,_v,i,_a| ApiResult::Normal(l.tcpip32_tcp_h_errno1(i)) },
    ApiEntry { ordinal: TCPIP32_BASE + 200, module: "TCPIP32", name: "tcpip32_os2_ioctl", argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.tcpip32_os2_ioctl(a[0],a[1],a[2],a[3])) },
    ApiEntry { ordinal: TCPIP32_BASE + 201, module: "TCPIP32", name: "tcpip32_TCPFDIsSet", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.tcpip32_fd_isset(a[0],a[1])) },
    ApiEntry { ordinal: TCPIP32_BASE + 208, module: "TCPIP32", name: "tcpip32_herror", argc: 1,
               handler: |l,_v,i,a| ApiResult::Normal(l.tcpip32_herror(i,a[0])) },
    ApiEntry { ordinal: TCPIP32_BASE + 209, module: "TCPIP32", name: "tcpip32_hstrerror", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.tcpip32_hstrerror(a[0])) },
    ApiEntry { ordinal: TCPIP32_BASE + 245, module: "TCPIP32", name: "tcpip32_gethostbyname2", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.tcpip32_gethostbyname2(a[0],a[1])) },
    ApiEntry { ordinal: TCPIP32_BASE + 246, module: "TCPIP32", name: "tcpip32_inet_aton", argc: 2,
               handler: |l,_v,_i,a| ApiResult::Normal(l.net_inet_aton(a[0],a[1])) },
    ApiEntry { ordinal: TCPIP32_BASE + 247, module: "TCPIP32", name: "tcpip32_inet_neta", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.tcpip32_inet_neta(a[0],a[1],a[2])) },
    ApiEntry { ordinal: TCPIP32_BASE + 248, module: "TCPIP32", name: "tcpip32_inet_net_ntop", argc: 5,
               handler: |l,_v,_i,a| ApiResult::Normal(l.tcpip32_inet_net_ntop(a[0],a[1],a[2],a[3],a[4])) },
    ApiEntry { ordinal: TCPIP32_BASE + 249, module: "TCPIP32", name: "tcpip32_inet_net_pton", argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.tcpip32_inet_net_pton(a[0],a[1],a[2],a[3])) },
    ApiEntry { ordinal: TCPIP32_BASE + 252, module: "TCPIP32", name: "tcpip32_inet_nsap_addr", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.tcpip32_inet_nsap_addr(a[0],a[1],a[2])) },
    ApiEntry { ordinal: TCPIP32_BASE + 253, module: "TCPIP32", name: "tcpip32_inet_nsap_ntoa", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.tcpip32_inet_nsap_ntoa(a[0],a[1],a[2])) },
    ApiEntry { ordinal: TCPIP32_BASE + 254, module: "TCPIP32", name: "tcpip32_socketpair", argc: 4,
               handler: |l,_v,_i,a| ApiResult::Normal(l.tcpip32_socketpair(a[0],a[1],a[2],a[3])) },
    ApiEntry { ordinal: TCPIP32_BASE + 255, module: "TCPIP32", name: "tcpip32_sock_strerror", argc: 1,
               handler: |l,_v,_i,a| ApiResult::Normal(l.tcpip32_sock_strerror(a[0])) },
    ApiEntry { ordinal: TCPIP32_BASE + 256, module: "TCPIP32", name: "tcpip32_accept_and_recv", argc: 8,
               handler: |l,_v,_i,a| ApiResult::Normal(l.tcpip32_accept_and_recv(a[0],a[1],a[2],a[3],a[4],a[5],a[6],a[7])) },
    ApiEntry { ordinal: TCPIP32_BASE + 257, module: "TCPIP32", name: "tcpip32_send_file", argc: 3,
               handler: |l,_v,_i,a| ApiResult::Normal(l.tcpip32_send_file(a[0],a[1],a[2])) },
    // The input method calls (im32.rs, ADR-0215 stage 4).
    ApiEntry { ordinal: OS2IM_BASE + 101, module: "OS2IM", name: "ImAssociateInstance", argc: 3,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 101, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 102, module: "OS2IM", name: "ImCreateInstance", argc: 1,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 102, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 103, module: "OS2IM", name: "ImDestroyInstance", argc: 1,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 103, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 104, module: "OS2IM", name: "ImGetInstance", argc: 2,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 104, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 105, module: "OS2IM", name: "ImQueryDefaultIMWindow", argc: 2,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 105, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 106, module: "OS2IM", name: "ImReleaseInstance", argc: 2,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 106, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 107, module: "OS2IM", name: "ImEnumRegisterWord", argc: 6,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 107, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 108, module: "OS2IM", name: "ImQueryRegisterWordType", argc: 3,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 108, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 109, module: "OS2IM", name: "ImRegisterWord", argc: 4,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 109, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 110, module: "OS2IM", name: "ImDeregisterWord", argc: 4,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 110, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 111, module: "OS2IM", name: "ImShowIMEDlg", argc: 3,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 111, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 112, module: "OS2IM", name: "ImEscape", argc: 3,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 112, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 113, module: "OS2IM", name: "ImQueryCandidateList", argc: 4,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 113, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 114, module: "OS2IM", name: "ImQueryCandidateWindowPos", argc: 2,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 114, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 115, module: "OS2IM", name: "ImSetCandidateWindowPos", argc: 2,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 115, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 116, module: "OS2IM", name: "ImQueryConversionFont", argc: 2,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 116, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 117, module: "OS2IM", name: "ImSetConversionFont", argc: 2,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 117, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 118, module: "OS2IM", name: "ImGetConversionString", argc: 4,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 118, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 119, module: "OS2IM", name: "ImSetConversionString", argc: 6,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 119, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 120, module: "OS2IM", name: "ImQueryConversionWindowPos", argc: 2,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 120, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 121, module: "OS2IM", name: "ImSetConversionWindowPos", argc: 2,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 121, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 122, module: "OS2IM", name: "ImGetResultString", argc: 4,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 122, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 123, module: "OS2IM", name: "ImQueryInfoMsg", argc: 4,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 123, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 124, module: "OS2IM", name: "ImQueryStatusWindowPos", argc: 3,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 124, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 125, module: "OS2IM", name: "ImSetStatusWindowPos", argc: 2,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 125, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 126, module: "OS2IM", name: "ImConvertString", argc: 5,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 126, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 127, module: "OS2IM", name: "ImQueryIMMode", argc: 3,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 127, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 128, module: "OS2IM", name: "ImSetIMMode", argc: 3,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 128, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 129, module: "OS2IM", name: "ImQueryIMEInfo", argc: 3,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 129, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 130, module: "OS2IM", name: "ImQueryIMEProperty", argc: 3,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 130, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 131, module: "OS2IM", name: "ImRequestIME", argc: 4,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 131, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 132, module: "OS2IM", name: "ImIsIMEMessage", argc: 5,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 132, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 135, module: "OS2IM", name: "ImQueryIMEList", argc: 3,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 135, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 136, module: "OS2IM", name: "ImQueryCurrentIME", argc: 2,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 136, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 137, module: "OS2IM", name: "ImSetCurrentIME", argc: 3,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 137, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 138, module: "OS2IM", name: "ImSetIMEListOrder", argc: 4,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 138, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 139, module: "OS2IM", name: "ImQueryMsgQueueProperty", argc: 2,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 139, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 140, module: "OS2IM", name: "ImSetMsgQueueProperty", argc: 2,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 140, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 141, module: "OS2IM", name: "ImQueryConversionAngle", argc: 2,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 141, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 142, module: "OS2IM", name: "ImQueryConversionFontSize", argc: 2,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 142, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 143, module: "OS2IM", name: "ImSetConversionAngle", argc: 2,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 143, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 144, module: "OS2IM", name: "ImSetConversionFontSize", argc: 2,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 144, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 145, module: "OS2IM", name: "ImShowStatusWindow", argc: 2,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 145, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 146, module: "OS2IM", name: "ImQueryIMEID", argc: 2,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 146, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 147, module: "OS2IM", name: "ImQueryDefaultIME", argc: 2,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 147, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 148, module: "OS2IM", name: "ImSetDefaultIME", argc: 2,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 148, a)) },
    ApiEntry { ordinal: OS2IM_BASE + 149, module: "OS2IM", name: "ImGetStatusString", argc: 4,
               handler: |l,_v,i,a| ApiResult::Normal(l.im_call(i, 149, a)) },
    // ── VULKAN — WE programs' Vulkan (ADR-0217, vulkan.rs; Warpine's own ordinals) ──
    vulkan(1, "vkCreateInstance", 3),
    vulkan(2, "vkDestroyInstance", 2),
    vulkan(3, "vkEnumeratePhysicalDevices", 3),
    vulkan(4, "vkGetPhysicalDeviceFeatures", 2),
    vulkan(5, "vkGetPhysicalDeviceFormatProperties", 3),
    vulkan(6, "vkGetPhysicalDeviceProperties", 2),
    vulkan(7, "vkGetPhysicalDeviceQueueFamilyProperties", 3),
    vulkan(8, "vkGetPhysicalDeviceMemoryProperties", 2),
    vulkan(9, "vkGetInstanceProcAddr", 2),
    vulkan(10, "vkGetDeviceProcAddr", 2),
    vulkan(11, "vkCreateDevice", 4),
    vulkan(12, "vkDestroyDevice", 2),
    vulkan(13, "vkEnumerateInstanceVersion", 1),
    vulkan(14, "vkEnumerateInstanceExtensionProperties", 3),
    vulkan(15, "vkEnumerateInstanceLayerProperties", 2),
    vulkan(16, "vkEnumerateDeviceExtensionProperties", 4),
    vulkan(17, "vkEnumerateDeviceLayerProperties", 3),
    vulkan(18, "vkGetDeviceQueue", 4),
    vulkan(19, "vkQueueSubmit", 4),
    vulkan(20, "vkQueueWaitIdle", 1),
    vulkan(21, "vkDeviceWaitIdle", 1),
    vulkan(22, "vkCreateFence", 4),
    vulkan(23, "vkDestroyFence", 3),
    vulkan(24, "vkResetFences", 3),
    vulkan(25, "vkGetFenceStatus", 2),
    vulkan(26, "vkWaitForFences", 5),
    vulkan(27, "vkCreateSemaphore", 4),
    vulkan(28, "vkDestroySemaphore", 3),
    vulkan(29, "vkCreateCommandPool", 4),
    vulkan(30, "vkDestroyCommandPool", 3),
    vulkan(31, "vkResetCommandPool", 3),
    vulkan(32, "vkAllocateCommandBuffers", 3),
    vulkan(33, "vkFreeCommandBuffers", 4),
    vulkan(34, "vkBeginCommandBuffer", 2),
    vulkan(35, "vkEndCommandBuffer", 1),
    vulkan(36, "vkResetCommandBuffer", 2),
    vulkan(37, "vkCmdPipelineBarrier", 10),
    vulkan(38, "vkCmdClearColorImage", 6),
    vulkan(39, "vkCreatePMSurfaceWRP", 4),
    vulkan(40, "vkDestroySurfaceKHR", 3),
    vulkan(41, "vkGetPhysicalDeviceSurfaceSupportKHR", 4),
    vulkan(42, "vkGetPhysicalDeviceSurfaceCapabilitiesKHR", 3),
    vulkan(43, "vkGetPhysicalDeviceSurfaceFormatsKHR", 4),
    vulkan(44, "vkGetPhysicalDeviceSurfacePresentModesKHR", 4),
    vulkan(45, "vkCreateSwapchainKHR", 4),
    vulkan(46, "vkDestroySwapchainKHR", 3),
    vulkan(47, "vkGetSwapchainImagesKHR", 4),
    vulkan(48, "vkAcquireNextImageKHR", 6),
    vulkan(49, "vkQueuePresentKHR", 2),
    vulkan(50, "vkGetPhysicalDeviceFeatures2", 2),
    vulkan(51, "vkGetPhysicalDeviceProperties2", 2),
    vulkan(52, "vkGetPhysicalDeviceFormatProperties2", 3),
    vulkan(53, "vkGetPhysicalDeviceImageFormatProperties", 7),
    vulkan(54, "vkGetPhysicalDeviceImageFormatProperties2", 3),
    vulkan(55, "vkGetPhysicalDeviceQueueFamilyProperties2", 3),
    vulkan(56, "vkGetPhysicalDeviceMemoryProperties2", 2),
    vulkan(57, "vkGetPhysicalDeviceExternalBufferProperties", 3),
    vulkan(58, "vkGetPhysicalDeviceExternalFenceProperties", 3),
    vulkan(59, "vkGetPhysicalDeviceExternalSemaphoreProperties", 3),
    vulkan(60, "vkGetPhysicalDeviceToolProperties", 3),
    vulkan(61, "vkGetDeviceQueue2", 3),
    vulkan(62, "vkAllocateMemory", 4),
    vulkan(63, "vkFreeMemory", 3),
    vulkan(64, "vkMapMemory", 6),
    vulkan(65, "vkUnmapMemory", 2),
    vulkan(66, "vkFlushMappedMemoryRanges", 3),
    vulkan(67, "vkInvalidateMappedMemoryRanges", 3),
    vulkan(68, "vkGetDeviceMemoryCommitment", 3),
    vulkan(69, "vkCreateBuffer", 4),
    vulkan(70, "vkDestroyBuffer", 3),
    vulkan(71, "vkGetBufferMemoryRequirements", 3),
    vulkan(72, "vkBindBufferMemory", 4),
    vulkan(73, "vkGetBufferMemoryRequirements2", 3),
    vulkan(74, "vkBindBufferMemory2", 3),
    vulkan(75, "vkGetDeviceBufferMemoryRequirements", 3),
    vulkan(76, "vkCreateBufferView", 4),
    vulkan(77, "vkDestroyBufferView", 3),
    vulkan(78, "vkCmdCopyBuffer", 5),
    vulkan(79, "vkCmdFillBuffer", 5),
    vulkan(80, "vkCmdUpdateBuffer", 5),
    vulkan(81, "vkCreateImage", 4),
    vulkan(82, "vkDestroyImage", 3),
    vulkan(83, "vkGetImageMemoryRequirements", 3),
    vulkan(84, "vkBindImageMemory", 4),
    vulkan(85, "vkGetImageMemoryRequirements2", 3),
    vulkan(86, "vkBindImageMemory2", 3),
    vulkan(87, "vkGetDeviceImageMemoryRequirements", 3),
    vulkan(88, "vkGetImageSubresourceLayout", 4),
    vulkan(89, "vkCreateImageView", 4),
    vulkan(90, "vkDestroyImageView", 3),
    vulkan(91, "vkCreateSampler", 4),
    vulkan(92, "vkDestroySampler", 3),
    vulkan(93, "vkCreateSamplerYcbcrConversion", 4),
    vulkan(94, "vkDestroySamplerYcbcrConversion", 3),
    vulkan(95, "vkCmdCopyImage", 7),
    vulkan(96, "vkCmdBlitImage", 8),
    vulkan(97, "vkCmdCopyBufferToImage", 6),
    vulkan(98, "vkCmdCopyImageToBuffer", 6),
    vulkan(99, "vkCmdClearDepthStencilImage", 6),
    vulkan(100, "vkCmdResolveImage", 7),
    vulkan(101, "vkCreateEvent", 4),
    vulkan(102, "vkDestroyEvent", 3),
    vulkan(103, "vkGetEventStatus", 2),
    vulkan(104, "vkSetEvent", 2),
    vulkan(105, "vkResetEvent", 2),
    vulkan(106, "vkCmdSetEvent", 3),
    vulkan(107, "vkCmdResetEvent", 3),
    vulkan(108, "vkCmdWaitEvents", 11),
    vulkan(109, "vkCreateQueryPool", 4),
    vulkan(110, "vkDestroyQueryPool", 3),
    vulkan(111, "vkGetQueryPoolResults", 8),
    vulkan(112, "vkResetQueryPool", 4),
    vulkan(113, "vkCmdResetQueryPool", 4),
    vulkan(114, "vkCmdBeginQuery", 4),
    vulkan(115, "vkCmdEndQuery", 3),
    vulkan(116, "vkCmdWriteTimestamp", 4),
    vulkan(117, "vkCmdCopyQueryPoolResults", 8),
    vulkan(118, "vkGetSemaphoreCounterValue", 3),
    vulkan(119, "vkWaitSemaphores", 3),
    vulkan(120, "vkSignalSemaphore", 2),
    vulkan(121, "vkTrimCommandPool", 3),
    vulkan(122, "vkQueueSubmit2", 4),
    vulkan(123, "vkCmdPipelineBarrier2", 2),
    vulkan(124, "vkCmdSetEvent2", 3),
    vulkan(125, "vkCmdResetEvent2", 3),
    vulkan(126, "vkCmdWaitEvents2", 4),
    vulkan(127, "vkCmdWriteTimestamp2", 4),
    vulkan(128, "vkCmdCopyBuffer2", 2),
    vulkan(129, "vkCmdCopyImage2", 2),
    vulkan(130, "vkCmdCopyBufferToImage2", 2),
    vulkan(131, "vkCmdCopyImageToBuffer2", 2),
    vulkan(132, "vkCmdBlitImage2", 2),
    vulkan(133, "vkCmdResolveImage2", 2),
    vulkan(134, "vkCreatePrivateDataSlot", 4),
    vulkan(135, "vkDestroyPrivateDataSlot", 3),
    vulkan(136, "vkSetPrivateData", 5),
    vulkan(137, "vkGetPrivateData", 5),
    vulkan(138, "vkCreateShaderModule", 4),
    vulkan(139, "vkDestroyShaderModule", 3),
    vulkan(140, "vkCreatePipelineCache", 4),
    vulkan(141, "vkDestroyPipelineCache", 3),
    vulkan(142, "vkGetPipelineCacheData", 4),
    vulkan(143, "vkMergePipelineCaches", 4),
    vulkan(144, "vkCreatePipelineLayout", 4),
    vulkan(145, "vkDestroyPipelineLayout", 3),
    vulkan(146, "vkCreateComputePipelines", 6),
    vulkan(147, "vkDestroyPipeline", 3),
    vulkan(148, "vkCreateDescriptorSetLayout", 4),
    vulkan(149, "vkDestroyDescriptorSetLayout", 3),
    vulkan(150, "vkGetDescriptorSetLayoutSupport", 3),
    vulkan(151, "vkCreateDescriptorPool", 4),
    vulkan(152, "vkDestroyDescriptorPool", 3),
    vulkan(153, "vkResetDescriptorPool", 3),
    vulkan(154, "vkAllocateDescriptorSets", 3),
    vulkan(155, "vkFreeDescriptorSets", 4),
    vulkan(156, "vkUpdateDescriptorSets", 5),
    vulkan(157, "vkCreateDescriptorUpdateTemplate", 4),
    vulkan(158, "vkDestroyDescriptorUpdateTemplate", 3),
    vulkan(159, "vkUpdateDescriptorSetWithTemplate", 4),
    vulkan(160, "vkCmdBindPipeline", 3),
    vulkan(161, "vkCmdBindDescriptorSets", 8),
    vulkan(162, "vkCmdPushConstants", 6),
    vulkan(163, "vkCmdDispatch", 4),
    vulkan(164, "vkCmdDispatchIndirect", 3),
    vulkan(165, "vkCmdDispatchBase", 7),
    vulkan(166, "vkCmdExecuteCommands", 3),
    vulkan(167, "vkGetBufferDeviceAddress", 2),
    vulkan(168, "vkGetBufferOpaqueCaptureAddress", 2),
    vulkan(169, "vkGetDeviceMemoryOpaqueCaptureAddress", 2),
    vulkan(170, "vkCreateRenderPass", 4),
    vulkan(171, "vkDestroyRenderPass", 3),
    vulkan(172, "vkGetRenderAreaGranularity", 3),
    vulkan(173, "vkCreateFramebuffer", 4),
    vulkan(174, "vkDestroyFramebuffer", 3),
    vulkan(175, "vkCreateGraphicsPipelines", 6),
    vulkan(176, "vkCmdBeginRenderPass", 3),
    vulkan(177, "vkCmdNextSubpass", 2),
    vulkan(178, "vkCmdEndRenderPass", 1),
    vulkan(179, "vkCmdSetViewport", 4),
    vulkan(180, "vkCmdSetScissor", 4),
    vulkan(181, "vkCmdSetLineWidth", 2),
    vulkan(182, "vkCmdSetDepthBias", 4),
    vulkan(183, "vkCmdSetBlendConstants", 2),
    vulkan(184, "vkCmdSetDepthBounds", 3),
    vulkan(185, "vkCmdSetStencilCompareMask", 3),
    vulkan(186, "vkCmdSetStencilWriteMask", 3),
    vulkan(187, "vkCmdSetStencilReference", 3),
    vulkan(188, "vkCmdBindIndexBuffer", 4),
    vulkan(189, "vkCmdBindVertexBuffers", 5),
    vulkan(190, "vkCmdDraw", 5),
    vulkan(191, "vkCmdDrawIndexed", 6),
    vulkan(192, "vkCmdDrawIndirect", 5),
    vulkan(193, "vkCmdDrawIndexedIndirect", 5),
    vulkan(194, "vkCmdClearAttachments", 5),
    vulkan(195, "vkCmdDrawIndirectCount", 7),
    vulkan(196, "vkCmdDrawIndexedIndirectCount", 7),
    vulkan(197, "vkCreateRenderPass2", 4),
    vulkan(198, "vkCmdBeginRenderPass2", 3),
    vulkan(199, "vkCmdNextSubpass2", 3),
    vulkan(200, "vkCmdEndRenderPass2", 2),
    vulkan(201, "vkCmdBeginRendering", 2),
    vulkan(202, "vkCmdEndRendering", 1),
    vulkan(203, "vkCmdSetCullMode", 2),
    vulkan(204, "vkCmdSetFrontFace", 2),
    vulkan(205, "vkCmdSetPrimitiveTopology", 2),
    vulkan(206, "vkCmdSetViewportWithCount", 3),
    vulkan(207, "vkCmdSetScissorWithCount", 3),
    vulkan(208, "vkCmdBindVertexBuffers2", 7),
    vulkan(209, "vkCmdSetDepthTestEnable", 2),
    vulkan(210, "vkCmdSetDepthWriteEnable", 2),
    vulkan(211, "vkCmdSetDepthCompareOp", 2),
    vulkan(212, "vkCmdSetDepthBoundsTestEnable", 2),
    vulkan(213, "vkCmdSetStencilTestEnable", 2),
    vulkan(214, "vkCmdSetStencilOp", 6),
    vulkan(215, "vkCmdSetRasterizerDiscardEnable", 2),
    vulkan(216, "vkCmdSetDepthBiasEnable", 2),
    vulkan(217, "vkCmdSetPrimitiveRestartEnable", 2),
    // ── OPENGL — OpenGL 1.1, GLU and PGL (ADR-0217, opengl.rs) ──
    opengl(1, "gluTessBeginContour", 1),
    opengl(2, "glAreTexturesResident", 3),
    opengl(3, "gluQuadricOrientation", 2),
    opengl(4, "pglReleaseFrontBitmap", 1),
    opengl(5, "glEvalMesh1", 3),
    opengl(6, "glEvalMesh2", 5),
    opengl(7, "gluGetNurbsProperty", 3),
    opengl(8, "glPrioritizeTextures", 3),
    opengl(9, "glTexImage1D", 8),
    opengl(10, "glTexImage2D", 9),
    opengl(11, "glTexCoord1d", 2),
    opengl(12, "glTexCoord1f", 1),
    opengl(13, "glTexCoord1i", 1),
    opengl(14, "glTexCoord2d", 4),
    opengl(15, "glTexCoord2f", 2),
    opengl(16, "glTexCoord2i", 2),
    opengl(17, "glTexCoord1s", 1),
    opengl(18, "glTexCoord3d", 6),
    opengl(19, "glTexCoord3f", 3),
    opengl(20, "glTexCoord3i", 3),
    opengl(21, "glTexCoord2s", 2),
    opengl(22, "glTexCoord4d", 8),
    opengl(23, "glTexCoord4f", 4),
    opengl(24, "glTexCoord4i", 4),
    opengl(25, "glTexCoord3s", 3),
    opengl(26, "glMapGrid1d", 5),
    opengl(27, "glMapGrid2d", 10),
    opengl(28, "glTexCoord4s", 4),
    opengl(29, "glMapGrid1f", 3),
    opengl(30, "glMapGrid2f", 6),
    opengl(31, "glAlphaFunc", 2),
    opengl(32, "glIsEnabled", 1),
    opengl(33, "glBlendFunc", 2),
    opengl(34, "glNormal3bv", 1),
    opengl(35, "glNormal3dv", 1),
    opengl(36, "glDepthFunc", 1),
    opengl(37, "glEdgeFlagv", 1),
    opengl(38, "glNormal3fv", 1),
    opengl(39, "glClipPlane", 2),
    opengl(40, "glNormal3iv", 1),
    opengl(41, "glDrawBuffer", 1),
    opengl(42, "glFrontFace", 1),
    opengl(43, "glTexCoord1dv", 1),
    opengl(44, "glTexCoord1fv", 1),
    opengl(45, "glTexCoord1iv", 1),
    opengl(46, "glTexCoord2dv", 1),
    opengl(47, "glTexCoord2fv", 1),
    opengl(48, "glTexCoord2iv", 1),
    opengl(49, "glTexCoord1sv", 1),
    opengl(50, "glTexCoord3dv", 1),
    opengl(51, "glDepthMask", 1),
    opengl(52, "glTexCoord3fv", 1),
    opengl(53, "glTexCoord3iv", 1),
    opengl(54, "glReadBuffer", 1),
    opengl(55, "glTexCoord2sv", 1),
    opengl(56, "glNormal3sv", 1),
    opengl(57, "glTexCoord4dv", 1),
    opengl(58, "glTexCoord4fv", 1),
    opengl(59, "glTexCoord4iv", 1),
    opengl(60, "glTexCoord3sv", 1),
    opengl(61, "glClearIndex", 1),
    opengl(62, "glTexCoord4sv", 1),
    opengl(63, "glMaterialf", 3),
    opengl(64, "gluDeleteNurbsRenderer", 1),
    opengl(65, "gluEndCurve", 1),
    opengl(66, "glShadeModel", 1),
    opengl(67, "glMateriali", 3),
    opengl(68, "glColorMask", 4),
    opengl(69, "glPopAttrib", 0),
    opengl(70, "glDepthRange", 4),
    opengl(71, "glColor3ubv", 1),
    opengl(72, "glColor4ubv", 1),
    opengl(73, "glVertex2dv", 1),
    opengl(74, "glVertex3dv", 1),
    opengl(75, "glVertex4dv", 1),
    opengl(76, "glGetDoublev", 2),
    opengl(77, "glVertex2fv", 1),
    opengl(78, "glVertex3fv", 1),
    opengl(79, "glRenderMode", 1),
    opengl(80, "glCallLists", 3),
    opengl(81, "glVertex4fv", 1),
    opengl(82, "glColor3uiv", 1),
    opengl(83, "glColor4uiv", 1),
    opengl(84, "glVertex2iv", 1),
    opengl(85, "glVertex3iv", 1),
    opengl(86, "glStencilOp", 3),
    opengl(87, "glVertex4iv", 1),
    opengl(88, "glIndexMask", 1),
    opengl(89, "glGetString", 1),
    opengl(90, "gluPwlCurve", 5),
    opengl(91, "glClearAccum", 4),
    opengl(92, "glGetLightfv", 3),
    opengl(93, "glGetFloatv", 2),
    opengl(94, "glInitNames", 0),
    opengl(95, "glLineWidth", 1),
    opengl(96, "glClearColor", 4),
    opengl(97, "glGetLightiv", 3),
    opengl(98, "glColor3usv", 1),
    opengl(99, "glIsTexture", 1),
    opengl(100, "glColor4usv", 1),
    opengl(101, "glPopMatrix", 0),
    opengl(102, "glPixelZoom", 2),
    opengl(103, "glVertex2sv", 1),
    opengl(104, "glVertex3sv", 1),
    opengl(105, "glVertex4sv", 1),
    opengl(106, "glDrawArrays", 3),
    opengl(107, "gluCylinder", 9),
    opengl(108, "glPushAttrib", 1),
    opengl(109, "glMatrixMode", 1),
    opengl(110, "glMaterialfv", 3),
    opengl(111, "glEvalCoord1d", 2),
    opengl(112, "glEvalCoord2d", 4),
    opengl(113, "glClearDepth", 2),
    opengl(114, "glEvalPoint1", 1),
    opengl(115, "glEvalCoord1f", 1),
    opengl(116, "glEvalPoint2", 2),
    opengl(117, "glEvalCoord2f", 2),
    opengl(118, "glPixelMapfv", 3),
    opengl(119, "glPointSize", 1),
    opengl(120, "glMaterialiv", 3),
    opengl(121, "glDrawPixels", 5),
    opengl(122, "glReadPixels", 7),
    opengl(123, "gluBeginTrim", 1),
    opengl(124, "glCopyPixels", 5),
    opengl(125, "gluUnProject", 12),
    opengl(126, "glTranslated", 6),
    opengl(127, "glTranslatef", 3),
    opengl(128, "glPushMatrix", 0),
    opengl(129, "glGetTexImage", 5),
    opengl(130, "glGetBooleanv", 2),
    opengl(131, "gluScaleImage", 9),
    opengl(132, "glStencilMask", 1),
    opengl(133, "glGetIntegerv", 2),
    opengl(134, "gluDeleteMesh", 0),
    opengl(135, "pglConfigList", 0),
    opengl(136, "glLightModelf", 2),
    opengl(137, "gluGetString", 1),
    opengl(138, "glGetTexGendv", 3),
    opengl(139, "glLightModeli", 2),
    opengl(140, "glGetTexGenfv", 3),
    opengl(141, "glGetTexGeniv", 3),
    opengl(142, "glLoadMatrixd", 1),
    opengl(143, "glLoadMatrixf", 1),
    opengl(144, "pglIsIndirect", 2),
    opengl(145, "gluEndSurface", 1),
    opengl(146, "gluDeleteTess", 1),
    opengl(147, "glGetPointerv", 2),
    opengl(148, "glStencilFunc", 3),
    opengl(149, "glDeleteLists", 2),
    opengl(150, "glRasterPos2d", 4),
    opengl(151, "glRasterPos3d", 6),
    opengl(152, "glRasterPos4d", 8),
    opengl(153, "glRasterPos2f", 2),
    opengl(154, "glRasterPos3f", 3),
    opengl(155, "glRasterPos4f", 4),
    opengl(156, "glGetTexEnvfv", 3),
    opengl(157, "glRasterPos2i", 2),
    opengl(158, "glRasterPos3i", 3),
    opengl(159, "glRasterPos4i", 4),
    opengl(160, "glGetTexEnviv", 3),
    opengl(161, "glGenTextures", 2),
    opengl(162, "glMultMatrixd", 1),
    opengl(163, "glPolygonMode", 2),
    opengl(164, "glMultMatrixf", 1),
    opengl(165, "glLineStipple", 2),
    opengl(166, "glRasterPos2s", 2),
    opengl(167, "glBindTexture", 2),
    opengl(168, "glRasterPos3s", 3),
    opengl(169, "glRasterPos4s", 4),
    opengl(170, "gluBeginCurve", 1),
    opengl(171, "glPixelStoref", 2),
    opengl(172, "gluEndPolygon", 1),
    opengl(173, "glPixelStorei", 2),
    opengl(174, "gluNurbsCurve", 7),
    opengl(175, "gluPickMatrix", 9),
    opengl(176, "glPixelMapuiv", 3),
    opengl(177, "glPixelMapusv", 3),
    opengl(178, "gluNewQuadric", 0),
    opengl(179, "gluTessNormal", 7),
    opengl(180, "glPassThrough", 1),
    opengl(181, "glEvalCoord1dv", 1),
    opengl(182, "glEvalCoord2dv", 1),
    opengl(183, "glEvalCoord1fv", 1),
    opengl(184, "glEvalCoord2fv", 1),
    opengl(185, "gluTessVertex", 3),
    opengl(186, "pglInternalGetCharBitmap", 0),
    opengl(187, "glDrawElements", 4),
    opengl(188, "glClearStencil", 1),
    opengl(189, "glGetClipPlane", 2),
    opengl(190, "glSelectBuffer", 2),
    opengl(191, "glGetTexLevelParameterfv", 4),
    opengl(192, "glLightModelfv", 2),
    opengl(193, "pglSwapBuffers", 2),
    opengl(194, "glLightModeliv", 2),
    opengl(195, "glArrayElement", 1),
    opengl(196, "glGetTexLevelParameteriv", 4),
    opengl(197, "glColorPointer", 4),
    opengl(198, "pglMakeCurrent", 3),
    opengl(199, "gluLoadSamplingMatrices", 4),
    opengl(200, "glLoadIdentity", 0),
    opengl(201, "gluPartialDisk", 11),
    opengl(202, "glIndexPointer", 3),
    opengl(203, "glRasterPos2dv", 1),
    opengl(204, "glRasterPos3dv", 1),
    opengl(205, "glRasterPos4dv", 1),
    opengl(206, "glRasterPos2fv", 1),
    opengl(207, "glRasterPos3fv", 1),
    opengl(208, "glRasterPos4fv", 1),
    opengl(209, "glRasterPos2iv", 1),
    opengl(210, "glRasterPos3iv", 1),
    opengl(211, "glRasterPos4iv", 1),
    opengl(212, "glRasterPos2sv", 1),
    opengl(213, "glRasterPos3sv", 1),
    opengl(214, "glRasterPos4sv", 1),
    opengl(215, "gluPerspective", 8),
    opengl(216, "gluErrorString", 1),
    opengl(217, "pglCopyContext", 4),
    opengl(218, "gluNextContour", 2),
    opengl(219, "glEnd", 0),
    opengl(220, "glCopyTexImage1D", 7),
    opengl(221, "glCopyTexImage2D", 8),
    opengl(222, "glFeedbackBuffer", 3),
    opengl(223, "glTexSubImage1D", 7),
    opengl(224, "glTexSubImage2D", 9),
    opengl(225, "pglSelectColorIndexPalette", 3),
    opengl(226, "glColorMaterial", 2),
    opengl(227, "glFogf", 2),
    opengl(228, "glTexParameterf", 3),
    opengl(229, "glFogi", 2),
    opengl(230, "glGetMaterialfv", 3),
    opengl(231, "glTexParameteri", 3),
    opengl(232, "pglChooseConfig", 2),
    opengl(233, "glGetMaterialiv", 3),
    opengl(234, "gluNurbsCallback", 3),
    opengl(235, "glNormalPointer", 3),
    opengl(236, "gluBeginSurface", 1),
    opengl(237, "glHint", 2),
    opengl(238, "glGetPixelMapfv", 2),
    opengl(239, "gluNurbsSurface", 11),
    opengl(240, "glTexParameterfv", 3),
    opengl(241, "gluTessCallback", 3),
    opengl(242, "glTexParameteriv", 3),
    opengl(243, "gluBeginPolygon", 1),
    opengl(244, "glPolygonOffset", 2),
    opengl(245, "pglCreateContext", 4),
    opengl(246, "pglQueryConfigs", 1),
    opengl(247, "glGetPixelMapuiv", 2),
    opengl(248, "glVertexPointer", 4),
    opengl(249, "pglQueryVersion", 3),
    opengl(250, "glPixelTransferf", 2),
    opengl(251, "glPixelTransferi", 2),
    opengl(252, "glDeleteTextures", 2),
    opengl(253, "gluDeleteQuadric", 1),
    opengl(254, "glGetPixelMapusv", 2),
    opengl(255, "gluBuild1DMipmaps", 6),
    opengl(256, "gluBuild2DMipmaps", 7),
    opengl(257, "gluQuadricNormals", 2),
    opengl(258, "glEdgeFlagPointer", 2),
    opengl(259, "glPolygonStipple", 1),
    opengl(260, "gluNurbsProperty", 3),
    opengl(261, "gluTessProperty", 4),
    opengl(262, "pglDestroyContext", 2),
    opengl(263, "glPopClientAttrib", 0),
    opengl(264, "gluTessEndContour", 1),
    opengl(265, "gluQuadricTexture", 2),
    opengl(266, "glTexCoordPointer", 4),
    opengl(267, "gluTessEndPolygon", 1),
    opengl(268, "gluQuadricCallback", 3),
    opengl(269, "glMap1d", 8),
    opengl(270, "glMap2d", 14),
    opengl(271, "glMap1f", 6),
    opengl(272, "glMap2f", 10),
    opengl(273, "pglGrabFrontBitmap", 3),
    opengl(274, "glPushClientAttrib", 1),
    opengl(275, "glBegin", 1),
    opengl(276, "glClear", 1),
    opengl(277, "glAccum", 2),
    opengl(278, "pglUsePMBitmapFont", 5),
    opengl(279, "pglQueryCapability", 1),
    opengl(280, "glBitmap", 7),
    opengl(281, "glFlush", 0),
    opengl(282, "glEnable", 1),
    opengl(283, "glRectd", 8),
    opengl(284, "glFogfv", 2),
    opengl(285, "glRectf", 4),
    opengl(286, "glFogiv", 2),
    opengl(287, "glRecti", 4),
    opengl(288, "pglNoop", 0),
    opengl(289, "glOrtho", 12),
    opengl(290, "glScaled", 6),
    opengl(291, "glScalef", 3),
    opengl(292, "gluDisk", 7),
    opengl(293, "glFinish", 0),
    opengl(294, "glRectdv", 2),
    opengl(295, "glRects", 4),
    opengl(296, "glRectfv", 2),
    opengl(297, "glIndexd", 2),
    opengl(298, "glIndexf", 1),
    opengl(299, "glDisable", 1),
    opengl(300, "glIndexi", 1),
    opengl(301, "glLightf", 3),
    opengl(302, "glLighti", 3),
    opengl(303, "glIsList", 1),
    opengl(304, "glIndexs", 1),
    opengl(305, "glRectiv", 2),
    opengl(306, "gluGetTessProperty", 3),
    opengl(307, "glRectsv", 2),
    opengl(308, "glColor3b", 3),
    opengl(309, "glColor4b", 4),
    opengl(310, "glColor3d", 6),
    opengl(311, "glColor4d", 8),
    opengl(312, "glLogicOp", 1),
    opengl(313, "glColor3f", 3),
    opengl(314, "glColor4f", 4),
    opengl(315, "glColor3i", 3),
    opengl(316, "glEndList", 0),
    opengl(317, "glColor4i", 4),
    opengl(318, "glColor3s", 3),
    opengl(319, "glColor4s", 4),
    opengl(320, "glPopName", 0),
    opengl(321, "glTexGend", 4),
    opengl(322, "glTexGenf", 3),
    opengl(323, "glTexGeni", 3),
    opengl(324, "gluSphere", 5),
    opengl(325, "glIndexub", 1),
    opengl(326, "glNewList", 2),
    opengl(327, "pglWaitGL", 1),
    opengl(328, "glIndexdv", 1),
    opengl(329, "glIndexfv", 1),
    opengl(330, "pglWaitPM", 1),
    opengl(331, "glIndexiv", 1),
    opengl(332, "glLightfv", 3),
    opengl(333, "glLightiv", 3),
    opengl(334, "glIndexsv", 1),
    opengl(335, "glRotated", 8),
    opengl(336, "glTexEnvf", 3),
    opengl(337, "glRotatef", 4),
    opengl(338, "glTexEnvi", 3),
    opengl(339, "glFrustum", 12),
    opengl(340, "gluLookAt", 18),
    opengl(341, "glScissor", 4),
    opengl(342, "glCopyTexSubImage1D", 6),
    opengl(343, "glCopyTexSubImage2D", 8),
    opengl(344, "glNormal3b", 3),
    opengl(345, "glNormal3d", 6),
    opengl(346, "glEdgeFlag", 1),
    opengl(347, "glNormal3f", 3),
    opengl(348, "glNormal3i", 3),
    opengl(349, "glCullFace", 1),
    opengl(350, "glNormal3s", 3),
    opengl(351, "glEnableClientState", 1),
    opengl(352, "glColor3ub", 3),
    opengl(353, "glColor4ub", 4),
    opengl(354, "glGetMapdv", 3),
    opengl(355, "glGetMapfv", 3),
    opengl(356, "glGetMapiv", 3),
    opengl(357, "glVertex2d", 4),
    opengl(358, "glVertex3d", 6),
    opengl(359, "glLoadName", 1),
    opengl(360, "glVertex4d", 8),
    opengl(361, "glVertex2f", 2),
    opengl(362, "glVertex3f", 3),
    opengl(363, "glVertex4f", 4),
    opengl(364, "glListBase", 1),
    opengl(365, "glColor3ui", 3),
    opengl(366, "glColor4ui", 4),
    opengl(367, "gluOrtho2D", 8),
    opengl(368, "glVertex2i", 2),
    opengl(369, "glVertex3i", 3),
    opengl(370, "glVertex4i", 4),
    opengl(371, "glColor3bv", 1),
    opengl(372, "glColor4bv", 1),
    opengl(373, "glColor3dv", 1),
    opengl(374, "glColor4dv", 1),
    opengl(375, "glCallList", 1),
    opengl(376, "glColor3fv", 1),
    opengl(377, "glColor4fv", 1),
    opengl(378, "gluQuadricDrawStyle", 2),
    opengl(379, "glColor3iv", 1),
    opengl(380, "glColor4iv", 1),
    opengl(381, "glColor3us", 3),
    opengl(382, "glColor4us", 4),
    opengl(383, "pglUseFont", 7),
    opengl(384, "glGenLists", 1),
    opengl(385, "glVertex2s", 2),
    opengl(386, "glVertex3s", 3),
    opengl(387, "glColor3sv", 1),
    opengl(388, "glColor4sv", 1),
    opengl(389, "glVertex4s", 4),
    opengl(390, "glDisableClientState", 1),
    opengl(391, "glPushName", 1),
    opengl(392, "glGetError", 0),
    opengl(393, "glTexGendv", 3),
    opengl(394, "glTexGenfv", 3),
    opengl(395, "glGetPolygonStipple", 1),
    opengl(396, "glTexGeniv", 3),
    opengl(397, "glIndexubv", 1),
    opengl(398, "pglGetCurrentWindow", 1),
    opengl(399, "glGetTexParameterfv", 3),
    opengl(400, "glGetTexParameteriv", 3),
    opengl(401, "gluProject", 12),
    opengl(402, "gluEndTrim", 1),
    opengl(403, "glTexEnvfv", 3),
    opengl(404, "glTexEnviv", 3),
    opengl(405, "glInterleavedArrays", 3),
    opengl(406, "gluNewNurbsRenderer", 0),
    opengl(407, "gluTessBeginPolygon", 2),
    opengl(408, "pglGetCurrentContext", 1),
    opengl(409, "glViewport", 4),
    opengl(410, "gluNewTess", 0),

    // ── EGL — EGL 1.5 for WE programs (ADR-0217, egl.rs) ──
    egl(1, "eglChooseConfig", 5),
    egl(2, "eglCopyBuffers", 3),
    egl(3, "eglCreateContext", 4),
    egl(4, "eglCreatePbufferSurface", 3),
    egl(5, "eglCreatePixmapSurface", 4),
    egl(6, "eglCreateWindowSurface", 4),
    egl(7, "eglDestroyContext", 2),
    egl(8, "eglDestroySurface", 2),
    egl(9, "eglGetConfigAttrib", 4),
    egl(10, "eglGetConfigs", 4),
    egl(11, "eglGetCurrentDisplay", 0),
    egl(12, "eglGetCurrentSurface", 1),
    egl(13, "eglGetDisplay", 1),
    egl(14, "eglGetError", 0),
    egl(15, "eglGetProcAddress", 1),
    egl(16, "eglInitialize", 3),
    egl(17, "eglMakeCurrent", 4),
    egl(18, "eglQueryContext", 4),
    egl(19, "eglQueryString", 2),
    egl(20, "eglQuerySurface", 4),
    egl(21, "eglSwapBuffers", 2),
    egl(22, "eglTerminate", 1),
    egl(23, "eglWaitGL", 0),
    egl(24, "eglWaitNative", 1),
    egl(25, "eglBindTexImage", 3),
    egl(26, "eglReleaseTexImage", 3),
    egl(27, "eglSurfaceAttrib", 4),
    egl(28, "eglSwapInterval", 2),
    egl(29, "eglBindAPI", 1),
    egl(30, "eglQueryAPI", 0),
    egl(31, "eglCreatePbufferFromClientBuffer", 5),
    egl(32, "eglReleaseThread", 0),
    egl(33, "eglWaitClient", 0),
    egl(34, "eglGetCurrentContext", 0),
    egl(35, "eglCreateSync", 3),
    egl(36, "eglDestroySync", 2),
    egl(37, "eglClientWaitSync", 4),
    egl(38, "eglGetSyncAttrib", 4),
    egl(39, "eglCreateImage", 5),
    egl(40, "eglDestroyImage", 2),
    egl(41, "eglGetPlatformDisplay", 3),
    egl(42, "eglCreatePlatformWindowSurface", 4),
    egl(43, "eglCreatePlatformPixmapSurface", 4),
    egl(44, "eglWaitSync", 3),

    // ── GLESV2 — OpenGL ES 2.0 to 3.2 for WE programs (ADR-0217, gles.rs) ──
    gles(1, "glActiveTexture", 1),
    gles(2, "glAttachShader", 2),
    gles(3, "glBindAttribLocation", 3),
    gles(4, "glBindBuffer", 2),
    gles(5, "glBindFramebuffer", 2),
    gles(6, "glBindRenderbuffer", 2),
    gles(7, "glBindTexture", 2),
    gles(8, "glBlendColor", 4),
    gles(9, "glBlendEquation", 1),
    gles(10, "glBlendEquationSeparate", 2),
    gles(11, "glBlendFunc", 2),
    gles(12, "glBlendFuncSeparate", 4),
    gles(13, "glBufferData", 4),
    gles(14, "glBufferSubData", 4),
    gles(15, "glCheckFramebufferStatus", 1),
    gles(16, "glClear", 1),
    gles(17, "glClearColor", 4),
    gles(18, "glClearDepthf", 1),
    gles(19, "glClearStencil", 1),
    gles(20, "glColorMask", 4),
    gles(21, "glCompileShader", 1),
    gles(22, "glCompressedTexImage2D", 8),
    gles(23, "glCompressedTexSubImage2D", 9),
    gles(24, "glCopyTexImage2D", 8),
    gles(25, "glCopyTexSubImage2D", 8),
    gles(26, "glCreateProgram", 0),
    gles(27, "glCreateShader", 1),
    gles(28, "glCullFace", 1),
    gles(29, "glDeleteBuffers", 2),
    gles(30, "glDeleteFramebuffers", 2),
    gles(31, "glDeleteProgram", 1),
    gles(32, "glDeleteRenderbuffers", 2),
    gles(33, "glDeleteShader", 1),
    gles(34, "glDeleteTextures", 2),
    gles(35, "glDepthFunc", 1),
    gles(36, "glDepthMask", 1),
    gles(37, "glDepthRangef", 2),
    gles(38, "glDetachShader", 2),
    gles(39, "glDisable", 1),
    gles(40, "glDisableVertexAttribArray", 1),
    gles(41, "glDrawArrays", 3),
    gles(42, "glDrawElements", 4),
    gles(43, "glEnable", 1),
    gles(44, "glEnableVertexAttribArray", 1),
    gles(45, "glFinish", 0),
    gles(46, "glFlush", 0),
    gles(47, "glFramebufferRenderbuffer", 4),
    gles(48, "glFramebufferTexture2D", 5),
    gles(49, "glFrontFace", 1),
    gles(50, "glGenBuffers", 2),
    gles(51, "glGenerateMipmap", 1),
    gles(52, "glGenFramebuffers", 2),
    gles(53, "glGenRenderbuffers", 2),
    gles(54, "glGenTextures", 2),
    gles(55, "glGetActiveAttrib", 7),
    gles(56, "glGetActiveUniform", 7),
    gles(57, "glGetAttachedShaders", 4),
    gles(58, "glGetAttribLocation", 2),
    gles(59, "glGetBooleanv", 2),
    gles(60, "glGetBufferParameteriv", 3),
    gles(61, "glGetError", 0),
    gles(62, "glGetFloatv", 2),
    gles(63, "glGetFramebufferAttachmentParameteriv", 4),
    gles(64, "glGetIntegerv", 2),
    gles(65, "glGetProgramiv", 3),
    gles(66, "glGetProgramInfoLog", 4),
    gles(67, "glGetRenderbufferParameteriv", 3),
    gles(68, "glGetShaderiv", 3),
    gles(69, "glGetShaderInfoLog", 4),
    gles(70, "glGetShaderPrecisionFormat", 4),
    gles(71, "glGetShaderSource", 4),
    gles(72, "glGetString", 1),
    gles(73, "glGetTexParameterfv", 3),
    gles(74, "glGetTexParameteriv", 3),
    gles(75, "glGetUniformfv", 3),
    gles(76, "glGetUniformiv", 3),
    gles(77, "glGetUniformLocation", 2),
    gles(78, "glGetVertexAttribfv", 3),
    gles(79, "glGetVertexAttribiv", 3),
    gles(80, "glGetVertexAttribPointerv", 3),
    gles(81, "glHint", 2),
    gles(82, "glIsBuffer", 1),
    gles(83, "glIsEnabled", 1),
    gles(84, "glIsFramebuffer", 1),
    gles(85, "glIsProgram", 1),
    gles(86, "glIsRenderbuffer", 1),
    gles(87, "glIsShader", 1),
    gles(88, "glIsTexture", 1),
    gles(89, "glLineWidth", 1),
    gles(90, "glLinkProgram", 1),
    gles(91, "glPixelStorei", 2),
    gles(92, "glPolygonOffset", 2),
    gles(93, "glReadPixels", 7),
    gles(94, "glReleaseShaderCompiler", 0),
    gles(95, "glRenderbufferStorage", 4),
    gles(96, "glSampleCoverage", 2),
    gles(97, "glScissor", 4),
    gles(98, "glShaderBinary", 5),
    gles(99, "glShaderSource", 4),
    gles(100, "glStencilFunc", 3),
    gles(101, "glStencilFuncSeparate", 4),
    gles(102, "glStencilMask", 1),
    gles(103, "glStencilMaskSeparate", 2),
    gles(104, "glStencilOp", 3),
    gles(105, "glStencilOpSeparate", 4),
    gles(106, "glTexImage2D", 9),
    gles(107, "glTexParameterf", 3),
    gles(108, "glTexParameterfv", 3),
    gles(109, "glTexParameteri", 3),
    gles(110, "glTexParameteriv", 3),
    gles(111, "glTexSubImage2D", 9),
    gles(112, "glUniform1f", 2),
    gles(113, "glUniform1fv", 3),
    gles(114, "glUniform1i", 2),
    gles(115, "glUniform1iv", 3),
    gles(116, "glUniform2f", 3),
    gles(117, "glUniform2fv", 3),
    gles(118, "glUniform2i", 3),
    gles(119, "glUniform2iv", 3),
    gles(120, "glUniform3f", 4),
    gles(121, "glUniform3fv", 3),
    gles(122, "glUniform3i", 4),
    gles(123, "glUniform3iv", 3),
    gles(124, "glUniform4f", 5),
    gles(125, "glUniform4fv", 3),
    gles(126, "glUniform4i", 5),
    gles(127, "glUniform4iv", 3),
    gles(128, "glUniformMatrix2fv", 4),
    gles(129, "glUniformMatrix3fv", 4),
    gles(130, "glUniformMatrix4fv", 4),
    gles(131, "glUseProgram", 1),
    gles(132, "glValidateProgram", 1),
    gles(133, "glVertexAttrib1f", 2),
    gles(134, "glVertexAttrib1fv", 2),
    gles(135, "glVertexAttrib2f", 3),
    gles(136, "glVertexAttrib2fv", 2),
    gles(137, "glVertexAttrib3f", 4),
    gles(138, "glVertexAttrib3fv", 2),
    gles(139, "glVertexAttrib4f", 5),
    gles(140, "glVertexAttrib4fv", 2),
    gles(141, "glVertexAttribPointer", 6),
    gles(142, "glViewport", 4),
    gles(143, "glReadBuffer", 1),
    gles(144, "glDrawRangeElements", 6),
    gles(145, "glTexImage3D", 10),
    gles(146, "glTexSubImage3D", 11),
    gles(147, "glCopyTexSubImage3D", 9),
    gles(148, "glCompressedTexImage3D", 9),
    gles(149, "glCompressedTexSubImage3D", 11),
    gles(150, "glGenQueries", 2),
    gles(151, "glDeleteQueries", 2),
    gles(152, "glIsQuery", 1),
    gles(153, "glBeginQuery", 2),
    gles(154, "glEndQuery", 1),
    gles(155, "glGetQueryiv", 3),
    gles(156, "glGetQueryObjectuiv", 3),
    gles(157, "glUnmapBuffer", 1),
    gles(158, "glGetBufferPointerv", 3),
    gles(159, "glDrawBuffers", 2),
    gles(160, "glUniformMatrix2x3fv", 4),
    gles(161, "glUniformMatrix3x2fv", 4),
    gles(162, "glUniformMatrix2x4fv", 4),
    gles(163, "glUniformMatrix4x2fv", 4),
    gles(164, "glUniformMatrix3x4fv", 4),
    gles(165, "glUniformMatrix4x3fv", 4),
    gles(166, "glBlitFramebuffer", 10),
    gles(167, "glRenderbufferStorageMultisample", 5),
    gles(168, "glFramebufferTextureLayer", 5),
    gles(169, "glMapBufferRange", 4),
    gles(170, "glFlushMappedBufferRange", 3),
    gles(171, "glBindVertexArray", 1),
    gles(172, "glDeleteVertexArrays", 2),
    gles(173, "glGenVertexArrays", 2),
    gles(174, "glIsVertexArray", 1),
    gles(175, "glGetIntegeri_v", 3),
    gles(176, "glBeginTransformFeedback", 1),
    gles(177, "glEndTransformFeedback", 0),
    gles(178, "glBindBufferRange", 5),
    gles(179, "glBindBufferBase", 3),
    gles(180, "glTransformFeedbackVaryings", 4),
    gles(181, "glGetTransformFeedbackVarying", 7),
    gles(182, "glVertexAttribIPointer", 5),
    gles(183, "glGetVertexAttribIiv", 3),
    gles(184, "glGetVertexAttribIuiv", 3),
    gles(185, "glVertexAttribI4i", 5),
    gles(186, "glVertexAttribI4ui", 5),
    gles(187, "glVertexAttribI4iv", 2),
    gles(188, "glVertexAttribI4uiv", 2),
    gles(189, "glGetUniformuiv", 3),
    gles(190, "glGetFragDataLocation", 2),
    gles(191, "glUniform1ui", 2),
    gles(192, "glUniform2ui", 3),
    gles(193, "glUniform3ui", 4),
    gles(194, "glUniform4ui", 5),
    gles(195, "glUniform1uiv", 3),
    gles(196, "glUniform2uiv", 3),
    gles(197, "glUniform3uiv", 3),
    gles(198, "glUniform4uiv", 3),
    gles(199, "glClearBufferiv", 3),
    gles(200, "glClearBufferuiv", 3),
    gles(201, "glClearBufferfv", 3),
    gles(202, "glClearBufferfi", 4),
    gles(203, "glGetStringi", 2),
    gles(204, "glCopyBufferSubData", 5),
    gles(205, "glGetUniformIndices", 4),
    gles(206, "glGetActiveUniformsiv", 5),
    gles(207, "glGetUniformBlockIndex", 2),
    gles(208, "glGetActiveUniformBlockiv", 4),
    gles(209, "glGetActiveUniformBlockName", 5),
    gles(210, "glUniformBlockBinding", 3),
    gles(211, "glDrawArraysInstanced", 4),
    gles(212, "glDrawElementsInstanced", 5),
    gles(213, "glFenceSync", 2),
    gles(214, "glIsSync", 1),
    gles(215, "glDeleteSync", 1),
    gles(216, "glClientWaitSync", 3),
    gles(217, "glWaitSync", 3),
    gles(218, "glGetInteger64v", 2),
    gles(219, "glGetSynciv", 5),
    gles(220, "glGetInteger64i_v", 3),
    gles(221, "glGetBufferParameteri64v", 3),
    gles(222, "glGenSamplers", 2),
    gles(223, "glDeleteSamplers", 2),
    gles(224, "glIsSampler", 1),
    gles(225, "glBindSampler", 2),
    gles(226, "glSamplerParameteri", 3),
    gles(227, "glSamplerParameteriv", 3),
    gles(228, "glSamplerParameterf", 3),
    gles(229, "glSamplerParameterfv", 3),
    gles(230, "glGetSamplerParameteriv", 3),
    gles(231, "glGetSamplerParameterfv", 3),
    gles(232, "glVertexAttribDivisor", 2),
    gles(233, "glBindTransformFeedback", 2),
    gles(234, "glDeleteTransformFeedbacks", 2),
    gles(235, "glGenTransformFeedbacks", 2),
    gles(236, "glIsTransformFeedback", 1),
    gles(237, "glPauseTransformFeedback", 0),
    gles(238, "glResumeTransformFeedback", 0),
    gles(239, "glGetProgramBinary", 5),
    gles(240, "glProgramBinary", 4),
    gles(241, "glProgramParameteri", 3),
    gles(242, "glInvalidateFramebuffer", 3),
    gles(243, "glInvalidateSubFramebuffer", 7),
    gles(244, "glTexStorage2D", 5),
    gles(245, "glTexStorage3D", 6),
    gles(246, "glGetInternalformativ", 5),
    gles(247, "glDispatchCompute", 3),
    gles(248, "glDispatchComputeIndirect", 1),
    gles(249, "glDrawArraysIndirect", 2),
    gles(250, "glDrawElementsIndirect", 3),
    gles(251, "glFramebufferParameteri", 3),
    gles(252, "glGetFramebufferParameteriv", 3),
    gles(253, "glGetProgramInterfaceiv", 4),
    gles(254, "glGetProgramResourceIndex", 3),
    gles(255, "glGetProgramResourceName", 6),
    gles(256, "glGetProgramResourceiv", 8),
    gles(257, "glGetProgramResourceLocation", 3),
    gles(258, "glUseProgramStages", 3),
    gles(259, "glActiveShaderProgram", 2),
    gles(260, "glCreateShaderProgramv", 3),
    gles(261, "glBindProgramPipeline", 1),
    gles(262, "glDeleteProgramPipelines", 2),
    gles(263, "glGenProgramPipelines", 2),
    gles(264, "glIsProgramPipeline", 1),
    gles(265, "glGetProgramPipelineiv", 3),
    gles(266, "glProgramUniform1i", 3),
    gles(267, "glProgramUniform2i", 4),
    gles(268, "glProgramUniform3i", 5),
    gles(269, "glProgramUniform4i", 6),
    gles(270, "glProgramUniform1ui", 3),
    gles(271, "glProgramUniform2ui", 4),
    gles(272, "glProgramUniform3ui", 5),
    gles(273, "glProgramUniform4ui", 6),
    gles(274, "glProgramUniform1f", 3),
    gles(275, "glProgramUniform2f", 4),
    gles(276, "glProgramUniform3f", 5),
    gles(277, "glProgramUniform4f", 6),
    gles(278, "glProgramUniform1iv", 4),
    gles(279, "glProgramUniform2iv", 4),
    gles(280, "glProgramUniform3iv", 4),
    gles(281, "glProgramUniform4iv", 4),
    gles(282, "glProgramUniform1uiv", 4),
    gles(283, "glProgramUniform2uiv", 4),
    gles(284, "glProgramUniform3uiv", 4),
    gles(285, "glProgramUniform4uiv", 4),
    gles(286, "glProgramUniform1fv", 4),
    gles(287, "glProgramUniform2fv", 4),
    gles(288, "glProgramUniform3fv", 4),
    gles(289, "glProgramUniform4fv", 4),
    gles(290, "glProgramUniformMatrix2fv", 5),
    gles(291, "glProgramUniformMatrix3fv", 5),
    gles(292, "glProgramUniformMatrix4fv", 5),
    gles(293, "glProgramUniformMatrix2x3fv", 5),
    gles(294, "glProgramUniformMatrix3x2fv", 5),
    gles(295, "glProgramUniformMatrix2x4fv", 5),
    gles(296, "glProgramUniformMatrix4x2fv", 5),
    gles(297, "glProgramUniformMatrix3x4fv", 5),
    gles(298, "glProgramUniformMatrix4x3fv", 5),
    gles(299, "glValidateProgramPipeline", 1),
    gles(300, "glGetProgramPipelineInfoLog", 4),
    gles(301, "glBindImageTexture", 7),
    gles(302, "glGetBooleani_v", 3),
    gles(303, "glMemoryBarrier", 1),
    gles(304, "glMemoryBarrierByRegion", 1),
    gles(305, "glTexStorage2DMultisample", 6),
    gles(306, "glGetMultisamplefv", 3),
    gles(307, "glSampleMaski", 2),
    gles(308, "glGetTexLevelParameteriv", 4),
    gles(309, "glGetTexLevelParameterfv", 4),
    gles(310, "glBindVertexBuffer", 4),
    gles(311, "glVertexAttribFormat", 5),
    gles(312, "glVertexAttribIFormat", 4),
    gles(313, "glVertexAttribBinding", 2),
    gles(314, "glVertexBindingDivisor", 2),
    gles(315, "glBlendBarrier", 0),
    gles(316, "glCopyImageSubData", 15),
    gles(317, "glDebugMessageControl", 6),
    gles(318, "glDebugMessageInsert", 6),
    gles(319, "glDebugMessageCallback", 2),
    gles(320, "glGetDebugMessageLog", 8),
    gles(321, "glPushDebugGroup", 4),
    gles(322, "glPopDebugGroup", 0),
    gles(323, "glObjectLabel", 4),
    gles(324, "glGetObjectLabel", 5),
    gles(325, "glObjectPtrLabel", 3),
    gles(326, "glGetObjectPtrLabel", 4),
    gles(327, "glGetPointerv", 2),
    gles(328, "glEnablei", 2),
    gles(329, "glDisablei", 2),
    gles(330, "glBlendEquationi", 2),
    gles(331, "glBlendEquationSeparatei", 3),
    gles(332, "glBlendFunci", 3),
    gles(333, "glBlendFuncSeparatei", 5),
    gles(334, "glColorMaski", 5),
    gles(335, "glIsEnabledi", 2),
    gles(336, "glDrawElementsBaseVertex", 5),
    gles(337, "glDrawRangeElementsBaseVertex", 7),
    gles(338, "glDrawElementsInstancedBaseVertex", 6),
    gles(339, "glFramebufferTexture", 4),
    gles(340, "glPrimitiveBoundingBox", 8),
    gles(341, "glGetGraphicsResetStatus", 0),
    gles(342, "glReadnPixels", 8),
    gles(343, "glGetnUniformfv", 4),
    gles(344, "glGetnUniformiv", 4),
    gles(345, "glGetnUniformuiv", 4),
    gles(346, "glMinSampleShading", 1),
    gles(347, "glPatchParameteri", 2),
    gles(348, "glTexParameterIiv", 3),
    gles(349, "glTexParameterIuiv", 3),
    gles(350, "glGetTexParameterIiv", 3),
    gles(351, "glGetTexParameterIuiv", 3),
    gles(352, "glSamplerParameterIiv", 3),
    gles(353, "glSamplerParameterIuiv", 3),
    gles(354, "glGetSamplerParameterIiv", 3),
    gles(355, "glGetSamplerParameterIuiv", 3),
    gles(356, "glTexBuffer", 3),
    gles(357, "glTexBufferRange", 5),
    gles(358, "glTexStorage3DMultisample", 7),

    // ── LIBUNI — locales and characters (ADR-0234, libuni.rs) ────────────
    libuni(1, "UniQueryXdigit", 2),
    libuni(2, "UniQuerySpace", 2),
    libuni(3, "UniQueryPrint", 2),
    libuni(4, "UniQueryGraph", 2),
    libuni(5, "UniQueryCntrl", 2),
    libuni(6, "UniQueryAlpha", 2),
    libuni(7, "UniFreeAttrObject", 1),
    libuni(8, "UniQueryCharAttr", 2),
    libuni(9, "UniQueryUpper", 2),
    libuni(10, "UniQueryPunct", 2),
    libuni(11, "UniQueryLower", 2),
    libuni(12, "UniQueryDigit", 2),
    libuni(13, "UniQueryBlank", 2),
    libuni(14, "UniQueryAlnum", 2),
    libuni(15, "UniScanForAttr", 5),
    libuni(16, "UniCreateAttrObject", 3),
    libuni(17, "UniCreateTransformObject", 3),
    libuni(18, "UniFreeTransformObject", 1),
    libuni(19, "UniQueryLocaleObject", 4),
    libuni(20, "UniCreateLocaleObject", 3),
    libuni(21, "UniFreeLocaleObject", 1),
    libuni(22, "UniFreeMem", 1),
    libuni(28, "UniFreeLocaleInfo", 1),
    libuni(29, "UniQueryLocaleInfo", 2),
    libuni(30, "UniQueryLocaleItem", 3),
    libuni(31, "UniStrcat", 2),
    libuni(32, "UniStrchr", 2),
    libuni(33, "UniStrcmp", 2),
    libuni(34, "UniStrcmpi", 3),
    libuni(35, "UniStrcoll", 3),
    libuni(36, "UniStrcpy", 2),
    libuni(37, "UniStrcspn", 2),
    // And as many doubles as its format asks for.
    libuni(38, "UniStrfmon", 4),
    libuni(39, "UniStrftime", 5),
    libuni(40, "UniStrlen", 1),
    libuni(41, "UniStrncat", 3),
    libuni(42, "UniStrncmp", 3),
    libuni(43, "UniStrncmpi", 4),
    libuni(44, "UniStrncpy", 3),
    libuni(45, "UniStrpbrk", 2),
    libuni(46, "UniStrptime", 4),
    libuni(47, "UniStrrchr", 2),
    libuni(48, "UniStrspn", 2),
    libuni(49, "UniStrstr", 2),
    libuni(50, "UniStrtod", 4),
    libuni(51, "UniStrtol", 5),
    libuni(52, "UniStrtoul", 5),
    libuni(53, "UniStrxfrm", 4),
    libuni(54, "UniLocaleStrToToken", 3),
    libuni(55, "UniLocaleTokenToStr", 3),
    libuni(56, "UniTransformStr", 5),
    libuni(57, "UniTransLower", 2),
    libuni(58, "UniTransUpper", 2),
    libuni(59, "UniTolower", 1),
    libuni(60, "UniToupper", 1),
    libuni(61, "UniStrupr", 1),
    libuni(62, "UniStrlwr", 1),
    libuni(63, "UniStrtok", 2),
    libuni(67, "UniMapCtryToLocale", 3),
    libuni(71, "UniQueryChar", 2),
    libuni(74, "UniQueryAttr", 1),
    libuni(75, "UniQueryStringType", 4),
    libuni(76, "UniQueryCharType", 1),
    libuni(77, "UniQueryNumericValue", 1),
    libuni(78, "UniQueryCharTypeTable", 2),
    libuni(156, "UniQueryLocaleValue", 3),
    libuni(157, "UniQueryLocaleList", 3),
    libuni(158, "UniQueryLanguageName", 3),
    libuni(159, "UniQueryCountryName", 3),
    // ── PMMERGE — the colours of controls (pm_ctlcolor.rs)
    ApiEntry { ordinal: PMMERGE_BASE + 5470, module: "PMMERGE", name: "WinQueryControlColors", argc: 5,
               handler: |l,_v,i,a| l.win_query_control_colors(i,[a[0],a[1],a[2],a[3]],GuestPtr::narrow(a[4])) },
    ApiEntry { ordinal: PMMERGE_BASE + 5471, module: "PMMERGE", name: "WinSetControlColors", argc: 5,
               handler: |l,_v,i,a| l.win_set_control_colors(i,[a[0],a[1],a[2],a[3]],GuestPtr::narrow(a[4])) },
];

// ── Compatibility report ──────────────────────────────────────────────────────

/// Stubs: handlers that do nothing, most of them saying it succeeded.
/// These are maintained manually alongside the registry entries above.
const STUB_ORDINALS: &[u32] = &[
    267,  // DOS16REQUESTVDD (an error)
    285,  // DosFSCtl: one function (else an error)
    317,  // DosDebug (an error)
    415,  // DosShutdown (an error)
    284,  // DosDevIOCtl: no device has a function (an error)
    368,  // DosQuerySysState (an error)
    // SOM entries no source describes (metrics).
    SOM_BASE + 38,  // somSaveMetrics
    SOM_BASE + 46,  // somWriteMetrics
    // The REXX macro space is not there (ADR-0085).
    REXXAPI_BASE + 22, REXXAPI_BASE + 23, REXXAPI_BASE + 24, REXXAPI_BASE + 25,
    REXXAPI_BASE + 26, REXXAPI_BASE + 27, REXXAPI_BASE + 28,
    // Words to register, dialogs, private calls and a program's own strings:
    // no engine offers them (im32.rs).
    OS2IM_BASE + 107, OS2IM_BASE + 109, OS2IM_BASE + 110, OS2IM_BASE + 111, OS2IM_BASE + 112,
    OS2IM_BASE + 119, OS2IM_BASE + 126,
    // Palettes of PGL, whose contexts draw no colour indices, and what is
    // described nowhere (ADR-0217).
    OPENGL_BASE + 134, OPENGL_BASE + 135, OPENGL_BASE + 186, OPENGL_BASE + 225, OPENGL_BASE + 288,
];

/// The one entry that is no call of the def: Warpine starts programs there
/// itself (`WARPINE.6`).
const START_THUNK: (&str, &str) = ("WARPINE", "WrpStartProcess");

/// VIOCALLS ordinals of `viocalls.rs`, `vio_lvb.rs` and `vio_fullscreen.rs`.
const VIOCALLS_ORDINALS: u32 = 53;
/// KBDCALLS ordinals of `kbdcalls.rs`.
const KBDCALLS_ORDINALS: u32 = 20;
/// MOUCALLS ordinals of `moucalls.rs`.
const MOUCALLS_ORDINALS: u32 = 27;
/// PMWIN ordinals dispatched by `pm_win.rs` and `pm_winutil.rs` (checked
/// against their `N => { // WinName(` arms by a test).
const PMWIN_ORDINALS: u32 = 238;
/// PMGPI ordinals dispatched by `pm_gpi.rs`, `pm_region.rs`, `pm_area.rs`,
/// `pm_text.rs`, `pmspl.rs`, `pm_coords.rs`, `pm_psstate.rs`, `pm_palette.rs`, `pm_metafile.rs`, `pm_segment.rs`, `pm_drawctl.rs`, `pm_marker.rs`, `pm_setids.rs`, `pm_color.rs` and `pm_image.rs` (checked against
/// their arms by a test), of which `PMGPI_STUBS` are stubs (`GpiLoadFonts`,
/// `GpiLoadPublicFonts`, `GpiUnloadPublicFonts`).
const PMGPI_ORDINALS: u32 = 238;
const PMGPI_STUBS: u32 = 3;

/// Ordinals handled by the sub-dispatchers rather than the registry.
const SUB_DISPATCHER_ORDINALS: u32 =
    VIOCALLS_ORDINALS + KBDCALLS_ORDINALS + MOUCALLS_ORDINALS + PMWIN_ORDINALS + PMGPI_ORDINALS;

/// Generate a human-readable OS/2 API compatibility report.
///
/// Sections:
/// 1. Per-module table of all registry entries (implemented vs. stub), with
///    what each promises (ADR-0243): the module's mark, and a call's own
///    where it differs
/// 2. Sub-dispatcher summaries for VIOCALLS, KBDCALLS, MOUCALLS, PMWIN, PMGPI
/// 3. Aggregate statistics
pub fn compat_report() -> String {
    use std::collections::BTreeMap;
    let mut out = String::new();

    out.push_str("Warpine OS/2 API Compatibility Report\n");
    out.push_str("======================================\n\n");

    // Group registry entries by module (BTreeMap for stable alphabetical order)
    let mut by_module: BTreeMap<&str, Vec<&ApiEntry>> = BTreeMap::new();
    for entry in REGISTRY {
        by_module.entry(entry.module).or_default().push(entry);
    }

    let marks = super::api_marks::parse(super::api_marks::MARKS).expect("targets/api_marks.toml, checked by a test");
    let of_module = |module: &str| marks.iter().find(|t| t.name == module);
    let mark = |module: &str| of_module(module).and_then(|t| t.mark).map_or("", |m| m.word());
    let own_mark = |module: &str, call: &str| match of_module(module).and_then(|t| t.of(call)) {
        _ if (module, call) == START_THUNK => "  private: where a program with DLLs starts".to_owned(),
        Some((m, why)) if !why.is_empty() => format!("  {}: {why}", m.word()),
        _ => String::new(),
    };

    // A sub-dispatcher's calls are not listed: those of another mark are.
    let others = |module: &str| of_module(module).map_or(String::new(), |t| t.entries.iter()
        .map(|e| format!("    {}  {}: {}\n", e.name, e.mark.word(), e.why)).collect());

    let mut total_impl  = 0u32;
    let mut total_stubs = 0u32;

    for (module, entries) in &by_module {
        let module_stubs = entries.iter().filter(|e| STUB_ORDINALS.contains(&e.ordinal)).count();
        let module_impl  = entries.len() - module_stubs;
        out.push_str(&format!(
            "{module}  ({} implemented, {} stub), {}\n",
            module_impl, module_stubs, mark(module)
        ));
        if *module == "TCPIP32" { out.push_str("  (its other ordinals are calls of SO32DLL and TCP32DLL)\n"); }
        for e in entries {
            let tag = if STUB_ORDINALS.contains(&e.ordinal) { "[stub]" } else { "      " };
            out.push_str(&format!("  {tag}  [{:>4}]  {}{}\n", e.ordinal, e.name, own_mark(module, e.name)));
        }
        if *module == "WARPINE" {
            for (ordinal, name) in RETIRED { out.push_str(&format!("  [gone]  [{ordinal:>4}]  {name}{}\n", own_mark(module, name))); }
        }
        out.push('\n');
        total_impl  += module_impl  as u32;
        total_stubs += module_stubs as u32;
    }

    // Sub-dispatcher summaries
    out.push_str("Sub-dispatchers (separate from registry)\n");
    out.push_str("----------------------------------------\n");
    out.push_str(&format!("  VIOCALLS   {VIOCALLS_ORDINALS} implemented, {}  (VioWrtTTY, VioGetMode, VioSetMode, VioSetCurPos, \
                  VioGetCurPos, VioScrollUp, VioScrollDn, VioWrtCharStrAtt, VioWrtCellStr, VioWrtNCell, \
                  VioWrtNAttr, VioReadCellStr, VioSetCurType, VioGetCurType, VioGetConfig, VioGetAnsi, VioSetAnsi, \
                  VioCheckCharType, VioWrtCharStr, VioWrtNChar, VioReadCharStr, VioScrollLf, VioScrollRt, \
                  VioGetCp, VioPopUp, VioEndPopUp, VioScrLock, VioScrUnLock, VioGetState, \
                  VioSetState, VioSetCp, VioGetBuf, VioShowBuf, VioGetPhysBuf, \
                  VioSavRedrawWait, VioSavRedrawUndo, VioModeWait, VioModeUndo, VioGetFont, VioSetFont, \
                  VioRegister, VioDeRegister, VioGlobalReg, VioPrtSc, VioPrtScToggle, \
                  VioCreatePS, VioDestroyPS, VioAssociate, VioShowPS, VioGetOrg, VioSetOrg, \
                  VioGetDeviceCellSize, VioSetDeviceCellSize)\n", mark("VIOCALLS")));
    out.push_str(&others("VIOCALLS"));
    out.push_str(&format!("  KBDCALLS   {KBDCALLS_ORDINALS} implemented, {}  (KbdCharIn, KbdStringIn, KbdGetStatus, KbdSetStatus, KbdPeek, \
                  KbdFlushBuffer, KbdXlate, KbdGetCp, KbdSetCp, KbdGetHWID, KbdSetHWID, KbdOpen, KbdClose, KbdGetFocus, KbdFreeFocus, KbdSynch, \
                  KbdRegister, KbdDeRegister, KbdSetCustXt, KbdSetFgnd)\n", mark("KBDCALLS")));
    out.push_str(&others("KBDCALLS"));
    out.push_str(&format!("  MOUCALLS   {MOUCALLS_ORDINALS} implemented, {}  (MouOpen, MouClose, MouReadEventQue, MouFlushQue, \
                  MouGetNumQueEl, MouGet/SetPtrPos, MouGetNumButtons, MouGetNumMickeys, \
                  MouGet/SetDevStatus, MouGet/SetEventMask, MouGet/SetScaleFact, \
                  MouDrawPtr, MouRemovePtr, MouGet/SetPtrShape, MouSynch, MouRegister, MouDeRegister, \
                  MouGet/SetHotKey, MouGet/SetThreshold, MouInitReal)\n", mark("MOUCALLS")));
    out.push_str(&others("MOUCALLS"));
    out.push_str(&format!("  PMWIN     {PMWIN_ORDINALS} implemented, {}  (WinInitialize, message queues, hooks, broadcasts, window mgmt, \
                  input, paint, timers, menus, dialogs, controls, clipboard, resources, regions, atoms, DDE)\n", mark("PMWIN")));
    out.push_str(&others("PMWIN"));
    out.push_str(&format!("  PMGPI     {} implemented, {PMGPI_STUBS} stub, {}  (presentation spaces, colour and mix, \
                  lines, boxes, arcs, text, text layout and character attributes, logical fonts, font metrics, bitmaps, regions, clipping, \
                  areas, paths, curves, transforms, save / restore)\n", PMGPI_ORDINALS - PMGPI_STUBS, mark("PMGPI")));
    out.push_str(&others("PMGPI"));
    out.push('\n');

    // Aggregate statistics
    let registry_total = REGISTRY.len() as u32;
    out.push_str("Summary\n");
    out.push_str("-------\n");
    out.push_str(&format!("  Registry entries:  {registry_total}\n"));
    out.push_str(&format!("    Implemented:     {total_impl}\n"));
    out.push_str(&format!("    Stub (no-op):    {total_stubs}\n"));
    out.push_str(&format!("  Sub-dispatchers:   {SUB_DISPATCHER_ORDINALS} ordinals (VIOCALLS + KBDCALLS + MOUCALLS + PMWIN + PMGPI)\n"));
    out.push_str(&format!(
        "  Grand total:       {} API entry points covered\n",
        registry_total + SUB_DISPATCHER_ORDINALS
    ));

    out
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    /// SO32DLL's exports by IBM's capital names (APR's lookups) and by
    /// Warpine's own: SELECT is the OS/2-form select at 12, select the
    /// SDK's at 100; other modules stay exact.
    #[test]
    fn so32dll_exports_are_found_by_ibms_capital_names() {
        assert_eq!(find_by_module_and_name("SO32DLL", "SOCKET"), Some(16));
        assert_eq!(find_by_module_and_name("SO32DLL", "socket"), Some(16));
        assert_eq!(find_by_module_and_name("SO32DLL", "SOCK_ERRNO"), Some(20));
        assert_eq!(find_by_module_and_name("SO32DLL", "SELECT"), Some(12));
        assert_eq!(find_by_module_and_name("SO32DLL", "select"), Some(100));
        assert_eq!(find_by_module_and_name("SO32DLL", "WRITEV"), Some(24));
        assert_eq!(find_by_module_and_name("TCP32DLL", "INET_ADDR"), Some(5));
        assert_eq!(find_by_module_and_name("DOSCALLS", "DOSEXIT"), None, "other modules: exact names");
        assert_eq!(find_by_module_and_name("SO32DLL", "NOSUCHCALL"), None);
    }
    use crate::loader::api_trace;

    // ── compat_report ────────────────────────────────────────────────────────

    #[test]
    fn test_compat_report_structure() {
        let report = super::compat_report();
        // Must contain the header
        assert!(report.contains("Warpine OS/2 API Compatibility Report"),
            "missing header");
        // Must list all four registry modules
        assert!(report.contains("DOSCALLS"), "missing DOSCALLS section");
        assert!(report.contains("QUECALLS"), "missing QUECALLS section");
        assert!(report.contains("NLS"),      "missing NLS section");
        assert!(report.contains("MDM"),      "missing MDM section");
        // Must mention all four sub-dispatchers
        assert!(report.contains("VIOCALLS"), "missing VIOCALLS");
        assert!(report.contains("KBDCALLS"), "missing KBDCALLS");
        assert!(report.contains("MOUCALLS"), "missing MOUCALLS");
        assert!(report.contains("PMWIN"),    "missing PMWIN");
        assert!(report.contains("PMGPI"),    "missing PMGPI");
        // Spot-check a known implemented and a known stub API name
        assert!(report.contains("DosOpen"),        "DosOpen missing");
        assert!(report.contains("DosCreateNPipe"), "DosCreateNPipe missing");
        assert!(report.contains("[stub]"),         "no stubs marked");
        // Summary section present
        assert!(report.contains("Grand total:"), "missing summary");
        let total = REGISTRY.len() as u32 + super::SUB_DISPATCHER_ORDINALS;
        assert!(report.contains(&format!("{total} API entry points")), "wrong grand total");
    }

    #[test]
    fn test_compat_report_stub_count() {
        let report = super::compat_report();
        // Count only registry-section stub lines, which are formatted as
        // "  [stub]  [ordinal]  Name" — prefix with two spaces + "[stub]".
        let stub_lines = report.lines()
            .filter(|l| l.trim_start().starts_with("[stub]"))
            .count();
        assert_eq!(stub_lines, super::STUB_ORDINALS.len(),
            "stub count in report ({stub_lines}) != STUB_ORDINALS len ({})",
            super::STUB_ORDINALS.len());
    }

    /// The manual's summary table is this report's: a row for each module,
    /// and the total (the program list stood there as stubs for weeks).
    #[test]
    fn the_manuals_summary_has_the_reports_counts() {
        let manual = include_str!("../../doc/reference_manual.md");
        let table = manual.split_once("| Module | Dispatch |").expect("the summary table").1;
        let rows: Vec<Vec<&str>> = table.lines().skip(2).take_while(|l| l.starts_with('|'))
            .map(|l| l.split('|').map(|c| c.trim().trim_matches('*')).collect()).collect();
        let count = |module: &str, entries: usize, stubs: usize| {
            let row = rows.iter().find(|r| r[1].split(' ').next() == Some(module)).unwrap_or_else(|| panic!("no row for {module}"));
            assert_eq!(row[3..6], [(entries - stubs).to_string(), stubs.to_string(), entries.to_string()], "{module}");
        };
        let modules: std::collections::BTreeSet<&str> = REGISTRY.iter().map(|e| e.module).collect();
        for module in &modules {
            let of = REGISTRY.iter().filter(|e| e.module == *module);
            count(module, of.clone().count(), of.filter(|e| super::STUB_ORDINALS.contains(&e.ordinal)).count());
        }
        for (module, n, stubs) in [("VIOCALLS", super::VIOCALLS_ORDINALS, 0), ("KBDCALLS", super::KBDCALLS_ORDINALS, 0), ("MOUCALLS", super::MOUCALLS_ORDINALS, 0),
                                   ("PMWIN", super::PMWIN_ORDINALS, 0), ("PMGPI", super::PMGPI_ORDINALS, super::PMGPI_STUBS)] {
            count(module, n as usize, stubs as usize);
        }
        count("Total", REGISTRY.len() + super::SUB_DISPATCHER_ORDINALS as usize, super::STUB_ORDINALS.len() + super::PMGPI_STUBS as usize);
        assert_eq!(rows.len(), modules.len() + 6, "a row for a module that is not there");
    }

    /// Distinct ordinals of the `N => {` arms followed by a `// ApiName(`
    /// comment, the form every PM sub-dispatcher arm takes.
    fn dispatched_ordinals(sources: &[&str]) -> std::collections::BTreeSet<u32> {
        let mut ords = std::collections::BTreeSet::new();
        for src in sources {
            let lines: Vec<&str> = src.lines().map(str::trim).collect();
            for pair in lines.windows(2) {
                let Some(ord) = pair[0].strip_suffix(" => {").and_then(|o| o.parse::<u32>().ok())
                    else { continue };
                let Some(rest) = pair[1].strip_prefix("// ") else { continue };
                if rest.starts_with(|c: char| c.is_ascii_uppercase()) {
                    ords.insert(ord);
                }
            }
        }
        ords
    }

    #[test]
    fn test_compat_report_pm_counts_match_the_dispatchers() {
        let win = dispatched_ordinals(&[include_str!("pm_win.rs"), include_str!("pm_winutil.rs")]);
        assert_eq!(win.len() as u32, super::PMWIN_ORDINALS, "PMWIN_ORDINALS is stale");
        let gpi = dispatched_ordinals(&[include_str!("pm_gpi.rs"), include_str!("pm_region.rs"),
                                        include_str!("pm_area.rs"), include_str!("pm_text.rs"),
                                        include_str!("pmspl.rs"), include_str!("pm_coords.rs"),
                                        include_str!("pm_psstate.rs"), include_str!("pm_attrs.rs"), include_str!("pm_palette.rs"),
                                        include_str!("pm_segment.rs"), include_str!("pm_drawctl.rs"), include_str!("pm_marker.rs"),
                                        include_str!("pm_setids.rs"), include_str!("pm_color.rs"), include_str!("pm_image.rs")]);
        assert_eq!(gpi.len() as u32, super::PMGPI_ORDINALS, "PMGPI_ORDINALS is stale");
        // build.rs's name tables (DosQueryProcAddr by name) list the same calls.
        let names = |m| super::super::descriptors::pm_dispatched(m).expect("a PM table")
            .iter().map(|&(_, o)| o).collect::<std::collections::BTreeSet<u32>>();
        assert_eq!(names("PMWIN"), win, "PMWIN name table");
        assert_eq!(names("PMGPI"), gpi, "PMGPI name table");
    }

    /// The calls that ended are those marked so, under their own ordinals,
    /// and no call of the registry (ADR-0246).
    #[test]
    fn what_is_marked_retired_has_ended() {
        use super::super::api_marks::{parse, Mark, MARKS};
        let tables = parse(MARKS).unwrap();
        let mut marked: Vec<&str> = tables.iter().flat_map(|t| &t.entries).filter(|e| e.mark == Mark::Retired).map(|e| e.name).collect();
        let mut ended: Vec<&str> = super::RETIRED.iter().map(|r| r.1).collect();
        marked.sort_unstable();
        ended.sort_unstable();
        assert_eq!(marked, ended);
        let def = include_str!("../../targets/os2api.def");
        for &(ordinal, name) in super::RETIRED {
            assert!(super::find(ordinal).is_none() && super::find_by_module_and_name("WARPINE", name).is_none(), "{name}");
            let line = format!("WARPINE.{} ", ordinal - super::WARPINE_BASE);
            assert!(def.lines().any(|l| l.starts_with(&line) && l.split_whitespace().nth(1) == Some(name)), "{line}{name}: not in the def");
        }
    }

    /// What a call promises (ADR-0243): the module's mark beside its
    /// counts, a call's own where it has one.
    #[test]
    fn the_report_says_what_each_call_promises() {
        let report = super::compat_report();
        let line = |name: &str| report.lines().find(|l| l.contains(name)).unwrap_or_else(|| panic!("no {name}"));
        assert!(line("SOM  (").ends_with("provisional"), "{}", line("SOM  ("));
        assert!(line("  DosDebug").ends_with("DosDebug  provisional: a stub"));
        assert!(line("  DosOpen").ends_with("DosOpen"), "as its module");
        assert!(line("  WrpAllocMem").ends_with("stable: memory"));
        assert!(line("  WrpStartProcess").contains("private"));
        for module in ["VIOCALLS", "KBDCALLS", "MOUCALLS", "PMWIN", "PMGPI"] {
            assert!(report.lines().any(|l| l.trim_start().starts_with(module) && l.contains(", stable  (")), "{module}");
        }
        assert!(line("    GpiLoadFonts").ends_with("GpiLoadFonts  provisional: a stub"), "a sub-dispatcher's");
        assert!(line("  UniStrcoll").contains("stable: "), "carried by the C library");
    }

    #[test]
    fn test_compat_report_marks_only_no_op_stubs() {
        // SEH works: DosRaiseException / DosUnwindException are not stubs.
        for ord in [356, 357] {
            assert!(!super::STUB_ORDINALS.contains(&ord), "ordinal {ord} is implemented");
        }
        let report = super::compat_report();
        assert!(report.contains("DOSCALLS  (173 implemented, 6 stub), stable"), "{report}");
        // The program list is built (WPProgram objects), all six calls of it.
        assert!(report.contains("PMSHAPI  (29 implemented, 0 stub), stable"), "{report}");
    }

    // ── registry ─────────────────────────────────────────────────────────────

    #[test]
    fn test_registry_sorted() {
        for w in REGISTRY.windows(2) {
            assert!(
                w[0].ordinal < w[1].ordinal,
                "Registry not sorted ascending: ordinal {} ({}) must be < {} ({})",
                w[0].ordinal, w[0].name, w[1].ordinal, w[1].name
            );
        }
    }

    #[test]
    fn test_registry_no_duplicates() {
        // With a sorted slice, duplicates are adjacent
        for w in REGISTRY.windows(2) {
            assert_ne!(
                w[0].ordinal, w[1].ordinal,
                "Duplicate ordinal {} ({}) in registry",
                w[0].ordinal, w[0].name
            );
        }
    }

    /// For every registry entry where api_trace has a non-"?" name, the names
    /// must agree.  This is a consistency regression guard.
    #[test]
    fn test_registry_names_match_api_trace() {
        for entry in REGISTRY {
            let traced = api_trace::ordinal_to_name(entry.ordinal);
            if traced != "?" {
                assert_eq!(
                    traced, entry.name,
                    "Name mismatch for ordinal {}: registry={:?}, api_trace={:?}",
                    entry.ordinal, entry.name, traced
                );
            }
        }
    }

    #[test]
    fn test_registry_modules_match_api_trace() {
        for entry in REGISTRY {
            let traced_mod = api_trace::module_for_ordinal(entry.ordinal);
            assert_eq!(
                traced_mod, entry.module,
                "Module mismatch for ordinal {} ({}): registry={:?}, api_trace={:?}",
                entry.ordinal, entry.name, entry.module, traced_mod
            );
        }
    }

    #[test]
    fn test_find_known_ordinals() {
        let e = find(273).expect("DosOpen missing from registry");
        assert_eq!(e.name, "DosOpen");
        assert_eq!(e.module, "DOSCALLS");

        let e = find(282).expect("DosWrite missing from registry");
        assert_eq!(e.name, "DosWrite");

        let e = find(1024 + 16).expect("DosCreateQueue missing from registry");
        assert_eq!(e.name, "DosCreateQueue");
        assert_eq!(e.module, "QUECALLS");

        // NLS ordinals as in <bseord.h> (ORD_DOS32QUERYCTRYINFO = 5 …).
        for (ord, name) in [(5, "DosQueryCtryInfo"), (6, "DosQueryDBCSEnv"),
                            (7, "DosMapCase"), (8, "DosQueryCollate")] {
            let e = find(NLS_BASE + ord).unwrap_or_else(|| panic!("{name} missing from registry"));
            assert_eq!(e.name, name);
            assert_eq!(e.module, "NLS");
        }
        // DOSCALLS 373 is DosQueryDOSProperty (not implemented), not an NLS call.
        assert!(find(373).is_none());
        // DOSCALLS 397 is no DOSCALLS export at all (<bseord.h>); DosQueryCtryInfo is NLS 5.
        assert!(find(397).is_none());

        let e = find(MDM_BASE + 1).expect("mciSendCommand missing from registry");
        assert_eq!(e.name, "mciSendCommand");
        assert_eq!(e.module, "MDM");
    }

    #[test]
    fn test_find_unknown_ordinals() {
        assert!(find(0).is_none());          // not registered
        assert!(find(2048).is_none());        // PMWIN — handled by sub-dispatcher
        assert!(find(u32::MAX).is_none());
    }

    /// Every ordinal listed in the existing dispatch regression guard must
    /// have a registry entry so dispatch behaviour is preserved exactly.
    #[test]
    fn test_all_previously_dispatched_ordinals_present() {
        let expected: &[u32] = &[
            256, 257, 259, 271, 226, 270, 273, 281, 282, 229, 311, 234, 239,
            312, 283, 280, 235, 264, 265, 263, 223, 255, 274, 275, 220, 278,
            299, 304, 324, 326, 328, 329, 331, 333, 334, 335, 337, 339, 340,
            323, 342, 349, 352, 353, 572, 212, 209, 286, 354, 355, 356, 418,
            368, 378, 380, 381, 300, 301, 302, 305, 306, 291, 289, 318,
            322, 319, 321, 317, 258, 261, 279, 267, 219, 276, 277, 284, 231,
            325, 332, 230, 348, 382, 272, 260, 254, 210, 225, 292, 218, 285,
            357, 372, 428, 639, 415, 425, 426, 241, 243, 250, 221, 224, 110,
            8, 75, 84,
        ];
        for &ord in expected {
            assert!(
                find(ord).is_some(),
                "Ordinal {} ({}) missing from registry",
                ord,
                api_trace::ordinal_to_name(ord)
            );
        }
    }
}
