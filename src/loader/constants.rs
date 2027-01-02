// SPDX-License-Identifier: GPL-3.0-or-later

pub const MAGIC_API_BASE: u64 = 0x01000000;
pub const EXIT_TRAP_ADDR: u32 = 0x010003FF;
pub const CALLBACK_RET_TRAP: u32 = 0x010003FE;
/// The return address of an exception handler Warpine calls (dispatch
/// and unwind, ADR-0110): a callback return like `CALLBACK_RET_TRAP`, but
/// one an unwinder can recognise, so that it steps from the handler into
/// the context it was called for (its CONTEXTRECORD argument).
pub const XCPT_RET_TRAP: u32 = 0x010003FD;
pub const DYNAMIC_ALLOC_BASE: u32 = 0x02000000; // 32MB
/// Size of the guest's memory (guest physical = linear; no paging).
pub const GUEST_MEM_SIZE: u32 = 0x1000_0000; // 256 MB
/// WE programs' high memory (ADR-0187): a pool of guest-physical memory of
/// a WE process alone, its second memory slot, placed at 1 GB, past the
/// 256 MB the 32-bit layout uses; WE's page tables map it at
/// `WE_HIGH_BASE` (4 GB) and up, never at its own addresses. It ends at
/// 3.75 GB, the most below 4 GB a 32-bit guest-physical address reaches,
/// leaving the top 256 MB where a PC's devices and APIC live (ADR-0203
/// addendum 2026-12-18, the larger pool).
pub const WE_POOL_BASE: u32 = 0x4000_0000;
pub const WE_POOL_SIZE: u32 = 0xB000_0000; // 2.75 GB
pub const WE_POOL_END: u32 = WE_POOL_BASE + WE_POOL_SIZE;
/// The pool's page tables, at its top (supervisor-only, protected): one
/// 4 KB table for each 2 MB of the pool, and before them the two page
/// directories the window's PDPT entries lead to.
pub const WE_POOL_TABLES: u32 = WE_POOL_END - WE_POOL_SIZE / 512;
/// One directory a gigabyte of the pool, the last one partly used.
pub const WE_POOL_DIRECTORIES: u32 = WE_POOL_SIZE.div_ceil(1 << 30);
pub const WE_POOL_DIRS: u32 = WE_POOL_TABLES - WE_POOL_DIRECTORIES * 0x1000;
/// WE's memory past 4 GB (ADR-0203 addendum 2026-12-18, ADR-0210): its
/// frames, 3 GB of guest-physical memory at 4 GB, handed to pages when
/// touched; its address space, the reservation area at `WE_EXT_AREA`
/// (512 GB, the PML4's second entry), larger than its frames, so a
/// program reserves more than it commits (ADR-0210 stage 5).
pub const WE_EXT_BASE: u64 = 0x1_0000_0000;
pub const WE_EXT_SIZE: u32 = 0xC000_0000; // 3 GB of frames
/// More frames than those (ADR-0210 addendum 2026-12-22): regions of 4 GB
/// each, a KVM slot of its own, from guest-physical 16 GB (past the first
/// slot's tables) in order, each added when a commit first needs it, as far
/// as the process's frames may reach (`SharedState::ext_frames`).
pub const WE_EXT_MORE_BASE: u64 = 0x4_0000_0000;
pub const WE_EXT_MORE_SIZE: u64 = 0x1_0000_0000;
pub const WE_EXT_MORE_REGIONS: u32 = 128;
/// How much memory the frames are unless the host's settings say otherwise
/// (`[high-memory] frames`, `WARPINE_HIGH_MEMORY_FRAMES`), and the most a
/// host may set: as much as the largest area has addresses for. How far the
/// regions go is a question of the machine's physical addresses too
/// (`we_ext::frames_within`, ADR-0242).
pub const WE_EXT_FRAMES_DEFAULT: u64 = WE_EXT_SIZE as u64;
pub const WE_EXT_FRAMES_MAX: u64 = 512 << 30;
/// The physical address bits a program's CPU has when its CPUID names no
/// width: KVM's answer, and what every x86-64 processor has at least.
/// Regions past them have the width named (`we_ext::phys_bits_for`).
pub const PHYS_BITS_UNNAMED: u8 = 36;
const _: () = assert!(WE_EXT_FRAMES_MAX <= WE_EXT_SIZE as u64 + WE_EXT_MORE_REGIONS as u64 * WE_EXT_MORE_SIZE);
pub const WE_EXT_AREA: u64 = 0x80_0000_0000; // 512 GB
/// The area's size unless the host's settings say otherwise (`[high-memory]
/// area`, `WARPINE_HIGH_MEMORY_AREA`): 64 GB of address space.
pub const WE_EXT_AREA_DEFAULT: u64 = 0x10_0000_0000;
/// The largest area a host may set, the whole PML4 entry: 512 GB. The
/// tables' part of the slot is laid out for it, used only as far as the
/// process's area reaches.
pub const WE_EXT_AREA_MAX: u64 = 0x80_0000_0000;
/// Where a WE program's mapped graphics memory lies that it shares with
/// its graphics process (ADR-0217, stage 5): 4 GB of guest-physical
/// addresses between the first slot's tables and the added frames, a KVM
/// slot of its own, added when it is first needed. Files are mapped in it,
/// and the area's entries lead to them.
pub const WE_SHARED_BASE: u64 = 0x3_0000_0000;
pub const WE_SHARED_SIZE: u64 = 0x1_0000_0000;
const _: () = assert!(WE_EXT_TABLES + WE_EXT_TABLES_SIZE as u64 <= WE_SHARED_BASE && WE_SHARED_BASE + WE_SHARED_SIZE <= WE_EXT_MORE_BASE);
/// A gigabyte, the unit the area's size is set in (one directory each).
pub const WE_EXT_AREA_UNIT: u64 = 1 << 30;
/// Its page tables (one 4 KB table for each 2 MB of the area), its
/// directories (one a gigabyte) and the PDPT every WE thread's PML4 entry
/// 1 leads to, in the same slot right past the frames: no guest address
/// maps them, so only the MMU and Warpine's own writes reach them
/// (ADR-0210, tables on demand). A table is in use only while its 2 MB
/// holds a frame.
pub const WE_EXT_TABLES: u64 = WE_EXT_BASE + WE_EXT_SIZE as u64;
pub const WE_EXT_DIRECTORIES: u32 = (WE_EXT_AREA_MAX >> 30) as u32;
pub const WE_EXT_DIRS: u64 = WE_EXT_TABLES + WE_EXT_AREA_MAX / 512;
pub const WE_EXT_PDPT: u64 = WE_EXT_DIRS + WE_EXT_DIRECTORIES as u64 * 0x1000;
/// The tables', directories' and PDPT's part of the slot, in whole 2 MB.
pub const WE_EXT_TABLES_SIZE: u32 = ((WE_EXT_AREA_MAX / 512) as u32 + (WE_EXT_DIRECTORIES + 1) * 0x1000).next_multiple_of(1 << 21);
const _: () = assert!(WE_EXT_TABLES + WE_EXT_TABLES_SIZE as u64 <= WE_EXT_MORE_BASE);
/// The pool's allocatable part: below its own directories.
pub const WE_POOL_ALLOC_END: u32 = WE_POOL_DIRS;
/// Where WE's page tables map the pool: guest address `WE_HIGH_BASE + n`
/// is the pool's byte `n` (ADR-0187).
pub const WE_HIGH_BASE: u64 = 0x1_0000_0000;
/// The shared arena: the top of every Warpine process's guest memory, the
/// same host memory in all processes of a session (`shared_arena.rs`,
/// ADR-0049). Private allocations stay below it.
pub const SHARED_ARENA_BASE: u32 = 0x0E00_0000;
pub const SHARED_ARENA_SIZE: u32 = 0x0200_0000; // 32 MB
/// The threads' PDPTs, one 4 KB page each, supervisor-only, just below
/// the shared arena (ADR-0131 addendum): a page of its own per PDPT, which
/// nothing else uses and nothing writes while its thread runs. 16 MB: a
/// page for each of a process's 4096 paging blocks (ADR-0115 2026-12-08
/// addendum).
pub const PDPT_AREA_BASE: u32 = SHARED_ARENA_BASE - PDPT_AREA_SIZE;
pub const PDPT_AREA_SIZE: u32 = 0x0100_0000; // 16 MB
/// More paging blocks, supervisor-only, below the PDPT area (ADR-0115
/// 2026-12-08 addendum): taken from the top of the allocator so a process
/// can have as many threads as `THREADS=` allows (4095).
pub const PAGING_HIGH_BASE: u32 = PDPT_AREA_BASE - PAGING_HIGH_SIZE;
pub const PAGING_HIGH_SIZE: u32 = 0x0380_0000; // 56 MB
/// The end of private allocations (`MemoryManager`): 120 MB from
/// `DYNAMIC_ALLOC_BASE`.
pub const DYNAMIC_ALLOC_END: u32 = PAGING_HIGH_BASE;
/// The access flags `DosGetSharedMem` / `DosGetNamedSharedMem` /
/// `DosGiveSharedMem` take.
pub const SHARED_ACCESS_FLAGS: u32 = PAG_READ | PAG_WRITE | PAG_EXECUTE | PAG_GUARD;
const _: () = assert!(SHARED_ARENA_BASE as u64 + SHARED_ARENA_SIZE as u64 == GUEST_MEM_SIZE as u64);
const _: () = assert!(SHARED_ARENA_BASE.is_multiple_of(4096) && SHARED_ARENA_BASE > DYNAMIC_ALLOC_BASE);

pub const PMWIN_BASE: u32 = 2048;
pub const PMGPI_BASE: u32 = 3072;
pub const KBDCALLS_BASE: u32 = 4096;
pub const VIOCALLS_BASE: u32 = 5120;
pub const SESMGR_BASE: u32 = 6144;
pub const NLS_BASE: u32 = 7168;
pub const MSG_BASE: u32 = 8192;
pub const MDM_BASE: u32 = 10240;
pub const UCONV_BASE: u32    = 12288;
pub const SO32DLL_BASE: u32  = 13312; // 13 * 1024
pub const TCP32DLL_BASE: u32 = 14336; // 14 * 1024
pub const MOUCALLS_BASE: u32 = 15360; // 15 * 1024
pub const PMSHAPI_BASE: u32  = 16384; // 16 * 1024 — profiles (Prf*)
pub const HELPMGR_BASE: u32  = 17408; // 17 * 1024 — Help Manager
pub const PMSPL_BASE: u32    = 18432; // 18 * 1024 — spooler (Spl*), no queues
pub const PMCTLS_BASE: u32   = 19456; // 19 * 1024 — standard file / font dialogs
/// Warpine's own extensions (`WARPINE.DLL`: 64-bit time, `warpine_api.rs`).
pub const WARPINE_BASE: u32  = 20480; // 20 * 1024
/// Drag and drop (`Drg*`, `pm_drag.rs`).
/// `WARPINE.5`: the window procedure of the built-in classes.
pub const WRP_BUILTIN_WINDOW_PROC: u32 = 5;
/// `WARPINE.6`: where a program starts when DLLs it imports have
/// `_DLL_InitTerm` routines to run first (`warpine_api.rs`).
pub const WRP_START_PROCESS: u32 = 6;
pub const PMDRAG_BASE: u32   = 21504; // 21 * 1024
/// The SOM runtime kernel (`SOM.DLL`, `som.rs`).
pub const SOM_BASE: u32      = 22528; // 22 * 1024
/// Ordinals of the SOM module: wider than the others, so IBM's ordinals
/// and Warpine's own both fit (ADR-0070).
pub const SOM_ORDINALS: u32  = 4096;
/// REXX's interpreter API (`REXX.DLL`: RexxStart, RexxVariablePool …;
/// `rexxapi.rs`, ADR-0085).
pub const REXX_BASE: u32     = SOM_BASE + SOM_ORDINALS; // 26624
/// REXX's registration and queue API (`REXXAPI.DLL`).
pub const REXXAPI_BASE: u32  = REXX_BASE + 1024; // 27648
/// The Workplace Shell's PMWP.DLL: so far only WinStoreWindowPos and
/// WinRestoreWindowPos (`pm_winutil.rs`, ADR-0086).
pub const PMWP_BASE: u32     = REXXAPI_BASE + 1024; // 28672
/// TCPIP64, WE programs' socket module (ADR-0181, `tcpip64.rs`): the
/// POSIX / RFC 3493 interface, Warpine's own ordinals.
pub const TCPIP64_BASE: u32  = PMWP_BASE + 1024; // 29696
/// TCPIP32, TCP/IP 4.21's socket module (ADR-0182, `tcpip32.rs`): Open
/// Watcom's `tcpip32.lib` imports, served by SO32DLL / TCP32DLL's handlers.
pub const TCPIP32_BASE: u32  = TCPIP64_BASE + 1024; // 30720
/// OS2IM, the input method calls of OS/2's DBCS editions (ADR-0215 stage 4,
/// `im32.rs`).
pub const OS2IM_BASE: u32    = TCPIP32_BASE + 1024; // 31744
/// VULKAN, WE programs' Vulkan (ADR-0217, `vulkan.rs`).
pub const VULKAN_BASE: u32   = OS2IM_BASE + 1024; // 32768
/// OPENGL: OpenGL 1.1, GLU and PGL (ADR-0217, `opengl.rs`).
pub const OPENGL_BASE: u32   = VULKAN_BASE + 1024; // 33792
/// EGL and GLESV2, WE programs' OpenGL ES (ADR-0217, `egl.rs`, `gles.rs`).
pub const EGL_BASE: u32      = OPENGL_BASE + 1024; // 34816
pub const GLESV2_BASE: u32   = EGL_BASE + 1024; // 35840
/// LIBUNI, locales and characters (ADR-0234, `libuni.rs`).
pub const LIBUNI_BASE: u32   = GLESV2_BASE + 1024; // 36864
/// PMMERGE, where Warp 4 has PM's calls itself: those no other module has
/// a public ordinal for (`pm_ctlcolor.rs`).
pub const PMMERGE_BASE: u32  = LIBUNI_BASE + 1024; // 37888
/// Its ordinals go past 5000.
pub const PMMERGE_ORDINALS: u32 = 6144;
/// The thunks of what programs import and Warpine does not have, one each
/// (ADR-0245, `missing.rs`).
pub const MISSING_BASE: u32  = PMMERGE_BASE + PMMERGE_ORDINALS; // 44032
pub const MISSING_SLOTS: u32 = 4096;
pub const STUB_AREA_SIZE: u32 = MISSING_BASE + MISSING_SLOTS; // 48128
/// QUECALLS ordinals follow DOSCALLS' 1024.
pub const QUECALLS_BASE: u32 = 1024;
/// QUECALLS's 16-bit entry points (in the 16-bit thunk tile's DOSCALLS
/// range, past its ordinals): offsets below this from `QUECALLS_BASE`.
pub const QUECALLS_16: u32 = 64;
/// PMSHAPI's 16-bit entry points in the 16-bit thunk tile (between MSG's
/// and MDM's ranges).
pub const PMSHAPI16_BASE: u32 = 9216;
pub const PMSHAPI_16: u32 = 128;
/// OS/2 1.x's `OS2SM` (the switch list's module in Open Watcom's 16-bit
/// `os2.lib`) in the 16-bit thunk tile, after PMSHAPI's.
pub const OS2SM16_BASE: u32 = PMSHAPI16_BASE + PMSHAPI_16;
pub const OS2SM_16: u32 = 128;

/// The ordinal base of a built-in module in the stub area: the import
/// `MODULE.n` is the INT 3 stub at `MAGIC_API_BASE + base + n`, and the
/// registry keys it as `base + n`. `None` for other modules. Module names
/// are matched in any case, as OS/2's are (bitwiseworks' LIBCN0.DLL
/// imports `doscalls`).
pub fn module_base(module: &str) -> Option<u32> {
    Some(match module.to_ascii_uppercase().as_str() {
        "DOSCALLS" => 0,
        "QUECALLS" => QUECALLS_BASE,
        "PMWIN"    => PMWIN_BASE,
        "PMGPI"    => PMGPI_BASE,
        "KBDCALLS" => KBDCALLS_BASE,
        "VIOCALLS" => VIOCALLS_BASE,
        "SESMGR"   => SESMGR_BASE,
        "NLS"      => NLS_BASE,
        "MSG"      => MSG_BASE,
        "MDM"      => MDM_BASE,
        "UCONV"    => UCONV_BASE,
        "SO32DLL"  => SO32DLL_BASE,
        "TCP32DLL" => TCP32DLL_BASE,
        "MOUCALLS" => MOUCALLS_BASE,
        "PMSHAPI"  => PMSHAPI_BASE,
        "HELPMGR"  => HELPMGR_BASE,
        "PMSPL"    => PMSPL_BASE,
        "PMCTLS"   => PMCTLS_BASE,
        "WARPINE"  => WARPINE_BASE,
        "PMDRAG"   => PMDRAG_BASE,
        "SOM"      => SOM_BASE,
        "REXX"     => REXX_BASE,
        "REXXAPI"  => REXXAPI_BASE,
        "PMWP"     => PMWP_BASE,
        "TCPIP64"  => TCPIP64_BASE,
        "TCPIP32"  => TCPIP32_BASE,
        "OS2IM"    => OS2IM_BASE,
        "VULKAN"   => VULKAN_BASE,
        "OPENGL"   => OPENGL_BASE,
        "EGL"      => EGL_BASE,
        "GLESV2"   => GLESV2_BASE,
        "LIBUNI"   => LIBUNI_BASE,
        "PMMERGE"  => PMMERGE_BASE,
        _ => return None,
    })
}

// Compile-time bounds checks: each module range is 1024 ordinals wide,
// except SOM (SOM_ORDINALS) and PMMERGE (PMMERGE_ORDINALS); the missing imports' follow.
const _: () = assert!(TCP32DLL_BASE + 1024 <= MOUCALLS_BASE);
const _: () = assert!(MOUCALLS_BASE + 1024 <= PMSHAPI_BASE);
const _: () = assert!(PMSHAPI_BASE + 1024 <= HELPMGR_BASE);
const _: () = assert!(HELPMGR_BASE + 1024 <= PMSPL_BASE);
const _: () = assert!(PMSPL_BASE + 1024 <= PMCTLS_BASE);
const _: () = assert!(PMCTLS_BASE + 1024 <= WARPINE_BASE);
const _: () = assert!(WARPINE_BASE + 1024 <= PMDRAG_BASE);
const _: () = assert!(PMDRAG_BASE + 1024 <= SOM_BASE);
const _: () = assert!(SOM_BASE + SOM_ORDINALS <= REXX_BASE);
const _: () = assert!(REXX_BASE + 1024 <= REXXAPI_BASE);
const _: () = assert!(REXXAPI_BASE + 1024 <= PMWP_BASE);
const _: () = assert!(PMWP_BASE + 1024 <= TCPIP64_BASE);
const _: () = assert!(TCPIP64_BASE + 1024 <= TCPIP32_BASE);
const _: () = assert!(TCPIP32_BASE + 1024 <= OS2IM_BASE);
const _: () = assert!(OS2IM_BASE + 1024 <= VULKAN_BASE);
const _: () = assert!(VULKAN_BASE + 1024 <= OPENGL_BASE);
const _: () = assert!(OPENGL_BASE + 1024 <= EGL_BASE);
const _: () = assert!(EGL_BASE + 1024 <= GLESV2_BASE);
const _: () = assert!(GLESV2_BASE + 1024 <= LIBUNI_BASE);
const _: () = assert!(LIBUNI_BASE + 1024 <= PMMERGE_BASE);
const _: () = assert!(PMMERGE_BASE + PMMERGE_ORDINALS <= MISSING_BASE);
// The INT 3 stub area must not reach the dynamic allocation pool.
const _: () = assert!(MAGIC_API_BASE + STUB_AREA_SIZE as u64 <= DYNAMIC_ALLOC_BASE as u64);
// A Far16 call addresses its stub with a 16-bit offset.
const _: () = assert!(STUB_AREA_SIZE <= u16::MAX as u32);

// ── The system area (ADR-0094) ───────────────────────────────────────────────
// Warpine's own structures — GDT, IDT and its handlers, thread 1's TIB and
// the PIB, the thread-local page — live between the API thunks and the
// allocator, never where a program's objects go ([`EXE_AREA_START`] ..
// [`EXE_AREA_END`]). They were below 1 MB, inside a large program's data.
pub const SYSTEM_AREA_BASE: u32 = 0x0180_0000;
/// Bytes of the system area: the GDT, IDT, TIB, PIB, environment and
/// thread-local pages (128 KB), then the two information segments, a 64 KB
/// tile each (`infoseg.rs`).
pub const SYSTEM_AREA_SIZE: u32 = 0x0004_0000;
/// Where an EXE's objects may lie: from 64 KB (page 0 and OS/2's low
/// 64 KB stay out) up to the API thunks.
pub const EXE_AREA_START: u32 = 0x0001_0000;
/// The FS window (ADR-0110): right after the system area, a page each
/// 32-bit thread's tables map to its own TIB's page. Selector 0x18 has
/// this base, so a program that reloads FS (Open Watcom's `longjmp`
/// does) still reaches its TIB, as with OS/2's per-thread TIB selector.
pub const FS_WINDOW: u32 = SYSTEM_AREA_BASE + SYSTEM_AREA_SIZE;
const _: () = assert!(FS_WINDOW >> 22 == TLM_PAGE >> 22 && FS_WINDOW.is_multiple_of(PAGE_SIZE)
                      && FS_WINDOW + PAGE_SIZE <= DYNAMIC_ALLOC_BASE);
/// The ring-0 window (ADR-0113): the page after the FS window, which each
/// 32-bit thread's tables map to its own ring-0 page. The page starts with
/// the thread's task-state segment (TR's base); the rest is the stack an
/// interrupt or exception from ring 3 switches to.
pub const RING0_WINDOW: u32 = FS_WINDOW + PAGE_SIZE;
const _: () = assert!(RING0_WINDOW >> 22 == TLM_PAGE >> 22 && RING0_WINDOW + PAGE_SIZE <= DYNAMIC_ALLOC_BASE);
/// The top of a thread's ring-0 stack (the TSS's ESP0).
pub const RING0_STACK_TOP: u32 = RING0_WINDOW + PAGE_SIZE;
/// A 32-bit task-state segment without an I/O permission bitmap (Intel
/// SDM vol. 3, 8.2.1): its size, and the offsets of ESP0, SS0 and the
/// I/O map base. A map base at the TSS's size means no bitmap, so ring 3
/// may use no I/O port.
pub const TSS_SIZE: u32 = 104;
pub const TSS_ESP0_OFFSET: u32 = 4;
pub const TSS_SS0_OFFSET: u32 = 8;
pub const TSS_IOMAP_OFFSET: u32 = 102;
const _: () = assert!(TSS_SIZE < PAGE_SIZE / 2);
pub const EXE_AREA_END: u32 = MAGIC_API_BASE as u32;

// GDT tiling: 16-bit segment descriptors covering the guest address space
// so that 16:16 (selector:offset) addressing works for OS/2 16-bit thunks.
pub const GDT_BASE: u32 = SYSTEM_AREA_BASE;
// GDT layout:
//   [0] null, [1] 32-bit code (0x08), [2] 32-bit data (0x10), [3] FS data (0x18),
//   [4] 16-bit data alias (0x20, base=0, limit=0xFFFF) — used for SS in 16-bit mode,
//   [5] 16-bit code alias (0x28, base=0, limit=0xFFFF) — Far16 thunk entry (JMP FAR 0x0028:xxxx),
//   [6..2053] 16-bit code tiles — execute/read, for 32-bit programs' 16:16 code,
//   [2054..2056] ring-0 code, ring-0 data, the TSS (ADR-0113),
//   [2057] the LDT (ADR-0134).
// 16-bit data and every 16-bit selector handed out are LDT tiles with OS/2's arithmetic (ADR-0134).
pub const TILE_SIZE: u32 = 0x10000;             // 64KB per tile
/// The selectors of a 32-bit thread's flat code and data and of its TIB
/// (GDT 1, 2 and 3 at RPL 3, `ring.rs`; the TIB's is FS, ADR-0110).
pub const FLAT_CODE_SEL: u16 = 0x0B;
pub const FLAT_DATA_SEL: u16 = 0x13;
pub const TIB_SEL: u16 = 0x1B;
/// DOSCALLS 419, `DOS32TIB` (the Toolkit's `bseord.h`: `ORD_DOS32TIB`):
/// an absolute symbol, not a call; its value is the TIB's selector
/// (bitwiseworks LIBCn's `dos-data.imp` imports it as data and loads it
/// into FS to read the TIB).
pub const DOSCALLS_DOS32TIB: u32 = 419;
/// DOSCALLS 216 and 217, `DosLocalInfo` and `DosGlobalInfo` (the
/// Toolkit's `bseord.h`: `ORD_DOSLOCALINFO`, `ORD_DOSGLOBALINFO`):
/// absolute symbols too (LIBCn's `dos-data.imp` imports them as data),
/// the selectors of the local and global information segments.
pub const DOSCALLS_DOSLOCALINFO: u32 = 216;
pub const DOSCALLS_DOSGLOBALINFO: u32 = 217;
pub const NUM_TILES: u32 = 4096;                // 256MB / 64KB: the LDT's entries
// Code tiles: execute/read descriptors over the first 128 MB, for 16:16
// far JMP/CALL fixups into 32-bit programs' executable objects.
pub const NUM_CODE_TILES: u32 = 2048;           // 128MB / 64KB
pub const TILED_CODE_START_INDEX: u32 = 6;      // GDT[6]
pub const TILED_CODE_START: u32 = TILED_CODE_START_INDEX * 8;
// Ring-0 descriptors after the code tiles (ADR-0113): code and data for
// the exception stubs and their stack, and each thread's TSS (TR).
pub const KERNEL_CODE_INDEX: u32 = TILED_CODE_START_INDEX + NUM_CODE_TILES; // GDT[2054]
pub const KERNEL_CODE_SEL: u16 = (KERNEL_CODE_INDEX * 8) as u16;
pub const KERNEL_DATA_SEL: u16 = KERNEL_CODE_SEL + 8;
pub const TSS_SEL: u16 = KERNEL_DATA_SEL + 8;
/// The LDT's system descriptor (ADR-0134); every vCPU's LDTR.
pub const LDT_SEL: u16 = TSS_SEL + 8;
// 6 fixed + 2048 code tiles + 3 ring-0 + the LDT = 2058
pub const GDT_ENTRY_COUNT: u32 = 6 + NUM_CODE_TILES + 3 + 1;
const _: () = assert!(LDT_SEL as u32 / 8 + 1 == GDT_ENTRY_COUNT);
pub const GDT_SIZE: u32 = GDT_ENTRY_COUNT * 8;  // 16464 bytes
/// The LDT (ADR-0134): one 16-bit descriptor per 64 KB tile of guest
/// memory, tile `i` at entry `i`, supervisor-only between the GDT and the
/// IDT.
pub const LDT_BASE: u32 = SYSTEM_AREA_BASE + 0x5000;
pub const LDT_SIZE: u32 = NUM_TILES * 8;        // 32 KB
const _: () = assert!(GDT_BASE + GDT_SIZE <= LDT_BASE && LDT_BASE + LDT_SIZE <= SYSTEM_AREA_BASE + 0xD000);
/// A selector's table-indicator bit: set for an LDT selector.
pub const SELECTOR_TI: u16 = 4;
/// The LDT tile selector of linear address `addr` (OS/2's tiling:
/// `((addr >> 16) << 3) | 7`, RPL 3).
pub const fn ldt_selector(addr: u32) -> u16 {
    (((addr >> 16) << 3) | 7) as u16
}
/// The linear address of 16:16 `sel:off` when `sel` is an LDT tile
/// selector (`None` otherwise).
pub const fn ldt_flat(sel: u16, off: u16) -> Option<u32> {
    if sel & SELECTOR_TI == 0 || (sel >> 3) as u32 >= NUM_TILES { return None; }
    Some(((sel as u32 >> 3) << 16) + off as u32)
}
// The IDT after the GDT (which ends at SYSTEM_AREA_BASE + 0xC048).
pub const IDT_BASE: u32 = SYSTEM_AREA_BASE + 0xD000;
pub const IDT_HANDLER_BASE: u32 = SYSTEM_AREA_BASE + 0xD800;
const _: () = assert!(GDT_BASE + GDT_SIZE <= IDT_BASE);

// The 16-bit thunk tile (`far16.rs`)
pub const FAR16_THUNK_BASE: u32 = 0x00F00000;     // 16-bit API thunk stubs at 15MB
pub const FAR16_THUNK_TILE_INDEX: u32 = FAR16_THUNK_BASE / TILE_SIZE; // tile 240
// The thunk tile's LDT selector (ADR-0134): its descriptor is code,
// as CALL FAR needs.
pub const FAR16_THUNK_SELECTOR: u16 = ldt_selector(FAR16_THUNK_BASE); // 0x0787

// OS/2 WM_ message constants
pub const WM_CREATE: u32 = 0x0001;
/// Sent to a window being destroyed (`WinDestroyWindow`), after it has been
/// hidden and before its children are destroyed.
pub const WM_DESTROY: u32 = 0x0002;
/// A window whose class has `CS_MOVENOTIFY` moved (pmwin.h: 0x0006).
pub const WM_MOVE: u32 = 0x0006;
pub const WM_SIZE: u32 = 0x0007;
/// A window's parameters (text, control data, presentation parameters)
/// set or asked through its procedure (ADR-0209): mp1 a `WNDPARAMS`.
pub const WM_SETWINDOWPARAMS: u32 = 0x000A;
pub const WM_QUERYWINDOWPARAMS: u32 = 0x000B;
/// `WNDPARAMS.fsStatus`: the members a call names.
pub const WPM_TEXT: u32 = 0x0001;
pub const WPM_CTLDATA: u32 = 0x0002;
pub const WPM_PRESPARAMS: u32 = 0x0004;
pub const WPM_CCHTEXT: u32 = 0x0008;
pub const WPM_CBCTLDATA: u32 = 0x0010;
pub const WPM_CBPRESPARAMS: u32 = 0x0020;
/// First message number free for applications.
pub const WM_USER: u32 = 0x1000;
/// Sent to a frame after frame controls were added or removed; mp1 = the
/// `FCF_*` flags of those controls.
pub const WM_UPDATEFRAME: u32 = 0x0042;
/// Identity of a frame's menu-bar window (`WinLoadMenu`, `WinCreateMenu`).
pub const FID_MENU: u32 = 0x8005;
/// Identity of a frame's client window (`<pmwin.h>`).
pub const FID_CLIENT: u32 = 0x8008;
/// Frame formatting messages (`<pmwin.h>`, pm_frame.rs): mp1 = `SWP`
/// array, mp2 = client `RECTL`; the count of frame-control `SWP`s; mp1 =
/// `RECTL`, mp2 = TRUE when it is the frame rectangle.
pub const WM_FORMATFRAME: u32 = 0x0041;
pub const WM_QUERYFRAMECTLCOUNT: u32 = 0x0059;
/// A frame's move or size with the pointer (`<pmwin.h>`): mp1 the `TF_*`
/// flags; `WinDefWindowProc` asks `WM_QUERYTRACKINFO`, then tracks
/// (ADR-0089 phase 2).
pub const WM_TRACKFRAME: u32 = 0x0045;
/// A frame's tracking limits: mp1 the `TF_*` flags, mp2 a `PTRACKINFO`
/// the frame fills (`<pmwin.h>`).
pub const WM_QUERYTRACKINFO: u32 = 0x004C;
/// A frame's icon: set (mp1 = HPOINTER) and query (<pmwin.h>).
pub const WM_SETICON: u32 = 0x0047;
pub const WM_QUERYICON: u32 = 0x0048;
pub const WM_CALCFRAMERECT: u32 = 0x0053;
pub const WM_PAINT: u32 = 0x0023;
pub const WM_TIMER: u32 = 0x0024;
pub const WM_CLOSE: u32 = 0x0029;
/// Sent before a session ends: save the program's state (pm.h).
pub const WM_SAVEAPPLICATION: u32 = 0x003E;
pub const WM_QUIT: u32 = 0x002A;
pub const WM_MOUSEMOVE: u32 = 0x0070;
pub const WM_NULL: u32 = 0x0000;
// The accelerator messages (`pm_accel.rs`).
pub const WM_SETACCELTABLE: u32 = 0x0049;
pub const WM_QUERYACCELTABLE: u32 = 0x004A;
pub const WM_TRANSLATEACCEL: u32 = 0x004B;
pub const WM_BUTTON1DOWN: u32 = 0x0071;
pub const WM_BUTTON1UP: u32 = 0x0072;
/// The second press of a double click (instead of a second `WM_BUTTON1DOWN`).
pub const WM_BUTTON1DBLCLK: u32 = 0x0073;
pub const WM_BUTTON2DOWN: u32 = 0x0074;
pub const WM_BUTTON2UP: u32 = 0x0075;
pub const WM_BUTTON2DBLCLK: u32 = 0x0076;
pub const WM_BUTTON3DOWN: u32 = 0x0077;
pub const WM_BUTTON3UP: u32 = 0x0078;
pub const WM_BUTTON3DBLCLK: u32 = 0x0079;
// What the operator does with the pointing device beyond single presses
// (`gui/gestures.rs`, ADR-0249), and what is asked for with it.
pub const WM_CHORD: u32 = 0x0410;
pub const WM_BUTTON1MOTIONSTART: u32 = 0x0411;
pub const WM_BUTTON1MOTIONEND: u32 = 0x0412;
pub const WM_BUTTON1CLICK: u32 = 0x0413;
pub const WM_BUTTON2MOTIONSTART: u32 = 0x0414;
pub const WM_BUTTON2MOTIONEND: u32 = 0x0415;
pub const WM_BUTTON2CLICK: u32 = 0x0416;
pub const WM_BUTTON3MOTIONSTART: u32 = 0x0417;
pub const WM_BUTTON3MOTIONEND: u32 = 0x0418;
pub const WM_BUTTON3CLICK: u32 = 0x0419;
pub const WM_SINGLESELECT: u32 = 0x0422;
pub const WM_OPEN: u32 = 0x0423;
pub const WM_TEXTEDIT: u32 = 0x0426;
pub const WM_BEGINSELECT: u32 = 0x0427;
pub const WM_ENDSELECT: u32 = 0x0428;
pub const WM_COMMAND: u32 = 0x0020;
pub const WM_CHAR: u32 = 0x007A;
pub const WM_ENABLE: u32 = 0x0004;

// OS/2 WC_LISTBOX messages (LM_*)
pub const LM_INSERTITEM:     u32 = 0x0161;
pub const LM_QUERYITEMCOUNT: u32 = 0x0160;
pub const LIT_END:           u32 = 0xFFFF_FFFF; // insert at end of list
/// mp1 = item index (`LIT_NONE` deselects everything), mp2 = TRUE to select.
pub const LM_SELECTITEM:     u32 = 0x0164;
/// mp1 = index to search after (`LIT_FIRST` from the top); returns the
/// selected index or `LIT_NONE`.
pub const LM_QUERYSELECTION: u32 = 0x0165;
/// mp1 = item index; returns the number of items left.
pub const LM_DELETEITEM:     u32 = 0x0163;
/// Removes every item; returns TRUE.
pub const LM_DELETEALL:      u32 = 0x016e;
/// `LM_QUERYSELECTION` index asking for the item with the cursor.
pub const LIT_CURSOR: i32 = -4;
/// List box style: a click or Space toggles one item, keeping the others.
pub const LS_MULTIPLESEL: u32 = 0x0001;
/// List box style: Shift selects ranges and Ctrl+click toggles items.
pub const LS_EXTENDEDSEL: u32 = 0x0010;
/// The items scroll sideways; a part of an item is shown (`pm_listscroll.rs`).
pub const LS_HORZSCROLL:  u32 = 0x0008;
pub const LS_NOADJUSTPOS: u32 = 0x0004;
/// "No item": `LM_QUERYSELECTION` result and `LM_SELECTITEM` deselect-all index.
pub const LIT_NONE:  i32 = -1;
/// `LM_QUERYSELECTION` start index meaning "search from the first item".
pub const LIT_FIRST: i32 = -1;

// List box notification codes (high word of WM_CONTROL mp1); mp2 = list box HWND.
pub const LN_SELECT:    u32 = 1;
pub const LN_SETFOCUS:  u32 = 2;
pub const LN_KILLFOCUS: u32 = 3;
/// Enter pressed in, or an item double-clicked.
pub const LN_ENTER:     u32 = 5;

// Entry field notification codes (high word of WM_CONTROL mp1); mp2 = field HWND.
pub const EN_SETFOCUS:  u32 = 0x0001;
pub const EN_KILLFOCUS: u32 = 0x0002;
pub const EN_CHANGE:    u32 = 0x0004;
pub const EN_SCROLL:    u32 = 0x0008;
pub const EN_MEMERROR:  u32 = 0x0010;
/// The text limit refuses what was typed or pasted; TRUE tries it again.
pub const EN_OVERFLOW:  u32 = 0x0020;

/// Entry field style: the text can be selected and copied but not changed.
pub const ES_READONLY: u32 = 0x0000_0020;
/// `<pmwin.h>` entry field styles: scroll as typed past the edge, and a
/// margin round the text.
pub const ES_AUTOSCROLL: u32 = 0x0000_0004;
pub const ES_MARGIN: u32 = 0x0000_0008;
/// Entry field style: a character that fills the field at its end acts as
/// the Tab key too.
pub const ES_AUTOTAB: u32 = 0x0000_0010;
/// Entry field style: made as large as its text takes where its size was -1.
pub const ES_AUTOSIZE: u32 = 0x0000_0200;
/// Entry field style: an asterisk is shown for each character (a password;
/// *PM Reference*, `WC_ENTRYFIELD`), and the host's input method is told
/// so (ADR-0197 addendum 2026-12-16).
pub const ES_UNREADABLE: u32 = 0x0000_0080;
/// MLE style: the text can be selected and copied but not changed.
pub const MLS_READONLY: u32 = 0x0000_0010;
/// MLE style: lines wider than the control wrap at word boundaries.
pub const MLS_WORDWRAP: u32 = 0x0000_0001;
/// MLE style: a vertical scroll bar at the right.
pub const MLS_VSCROLL: u32 = 0x0000_0004;
/// MLE style: a horizontal scroll bar at the bottom.
pub const MLS_HSCROLL: u32 = 0x0000_0008;
/// MLE style: the view scrolls no further than the last line at its
/// bottom; without it the last line can scroll up to the top.
pub const MLS_LIMITVSCROLL: u32 = 0x0000_0080;
/// The MLE passes the Tab key on to its owner instead of taking it into its
/// text (`MLS_IGNORETAB`).
pub const MLS_IGNORETAB: u32 = 0x0000_0020;
/// Nothing is undone.
pub const MLS_DISABLEUNDO: u32 = 0x0000_0040;

// WC_ENTRYFIELD messages (EM_*, <pmwin.h>)
pub const EM_QUERYSEL: u32 = 0x0141;
pub const EM_SETSEL:   u32 = 0x0142;
pub const EM_CUT:      u32 = 0x0144;
pub const EM_COPY:     u32 = 0x0145;
pub const EM_CLEAR:    u32 = 0x0146;
pub const EM_PASTE:    u32 = 0x0147;
/// The first character shown: asked, and set (mp1 = its offset, a SHORT).
pub const EM_QUERYFIRSTCHAR: u32 = 0x0148;
pub const EM_SETFIRSTCHAR:   u32 = 0x0149;
/// Returns TRUE when the field is read-only.
pub const EM_QUERYREADONLY: u32 = 0x014a;
/// mp1 = TRUE for read-only; returns the previous state.
pub const EM_SETREADONLY:   u32 = 0x014b;

/// The first and last `EM_*` message.
pub const EM_QUERYCHANGED:  u32 = 0x0140;
pub const EM_SETINSERTMODE: u32 = 0x014c;
/// The insert mode was changed with the Insert key (`pm_fieldtext.rs`).
pub const EN_INSERTMODETOGGLE: u32 = 0x0040;
/// Which characters an entry field takes (`pm_fieldtext.rs`).
#[cfg(test)]
pub const ES_ANY:   u32 = 0x0000;
pub const ES_SBCS:  u32 = 0x1000;
pub const ES_DBCS:  u32 = 0x2000;
pub const ES_MIXED: u32 = 0x3000;
/// mp1 = the most bytes of text (`EM_SETTEXTLIMIT`); returns TRUE.
pub const EM_SETTEXTLIMIT: u32 = 0x0143;
/// Entry field styles: text alignment (`ES_LEFT` is 0).
pub const ES_LEFT: u32 = 0;
pub const ES_CENTER: u32 = 0x0000_0001;
pub const ES_RIGHT:  u32 = 0x0000_0002;

// More WC_LISTBOX messages (LM_*, <pmwin.h>).
pub const LM_SETTOPINDEX:         u32 = 0x0162;
pub const LM_SETITEMTEXT:         u32 = 0x0166;
pub const LM_QUERYITEMTEXTLENGTH: u32 = 0x0167;
/// mp1 = MPFROM2SHORT(index, cchMax), mp2 = buffer; returns the length.
pub const LM_QUERYITEMTEXT:       u32 = 0x0168;
pub const LM_SETITEMHANDLE:       u32 = 0x0169;
pub const LM_QUERYITEMHANDLE:     u32 = 0x016a;
/// mp1 = MPFROM2SHORT(LSS_* flags, index to start after), mp2 = string.
pub const LM_SEARCHSTRING:        u32 = 0x016b;
pub const LM_SETITEMHEIGHT:       u32 = 0x016c;
pub const LM_QUERYTOPINDEX:       u32 = 0x016d;
/// mp1 = `PLBOXINFO`, mp2 = an array of string pointers, or NULL for empty
/// items; returns how many were inserted.
pub const LM_INSERTMULTITEMS:     u32 = 0x016f;
pub const LM_SETITEMWIDTH:        u32 = 0x0660;
/// `LM_*` error results.
pub const LIT_ERROR: i32 = -3;
pub const LIT_MEMERROR: i32 = -2;
/// `LM_INSERTITEM` positions: in ascending / descending order.
pub const LIT_SORTASCENDING: i32 = -2;
pub const LIT_SORTDESCENDING: i32 = -3;
/// `LM_SEARCHSTRING` flags.
pub const LSS_SUBSTRING:     u32 = 1;
pub const LSS_PREFIX:        u32 = 2;
pub const LSS_CASESENSITIVE: u32 = 4;
/// List box style: the owner draws the items (`WM_MEASUREITEM`, `WM_DRAWITEM`).
pub const LS_OWNERDRAW: u32 = 0x0002;
/// List box notification: the list is about to scroll.
pub const LN_SCROLL: u32 = 4;

// Owner drawing (<pmwin.h>).
/// Sent to the owner to draw an item: mp1 = control id, mp2 = `POWNERITEM`.
pub const WM_DRAWITEM:    u32 = 0x0036;
/// Sent to the owner for an item's size: mp1 = control id, mp2 = item
/// index (list box) or `POWNERITEM` (menu); returns the height.
pub const WM_MEASUREITEM: u32 = 0x0037;
/// `WM_CONTROL` code of a `BS_USERBUTTON` that needs painting; mp2 =
/// `PUSERBUTTON`.
pub const BN_PAINT:     u32 = 3;
/// `WM_CONTROL` code for the second click of a double click on a user or
/// radio button.
pub const BN_DBLCLICKED: u32 = 2;
/// `USERBUTTON.fsState` bits.
pub const BDS_HILITED:  u32 = 0x0100;
pub const BDS_DISABLED: u32 = 0x0200;
pub const BDS_DEFAULT:  u32 = 0x0400;
/// Size of `USERBUTTON` (hwnd, hps, fsState, fsStateOld) in bytes.
pub const USERBUTTON_SIZE: u32 = 16;

// Combination boxes (WC_COMBOBOX, <pmwin.h>).
pub const CBS_SIMPLE:       u32 = 1;
pub const CBS_DROPDOWN:     u32 = 2;
pub const CBS_DROPDOWNLIST: u32 = 4;
/// mp1 = TRUE to show the list; returns TRUE when its state changed.
pub const CBM_SHOWLIST:      u32 = 0x0170;
/// mp1 = TRUE to highlight the entry field; returns TRUE when changed.
pub const CBM_HILITE:        u32 = 0x0171;
pub const CBM_ISLISTSHOWING: u32 = 0x0172;
/// Ids of a combination box's list box and entry field.
pub const CBID_LIST: u32 = 0x029A;
pub const CBID_EDIT: u32 = 0x029B;
/// Combination box notifications (high word of `WM_CONTROL` mp1; mp2 =
/// the combination box).
pub const CBN_EFCHANGE: u32 = 1;
pub const CBN_EFSCROLL: u32 = 2;
pub const CBN_MEMERROR: u32 = 3;
pub const CBN_LBSELECT: u32 = 4;
pub const CBN_LBSCROLL: u32 = 5;
pub const CBN_SHOWLIST: u32 = 6;
pub const CBN_ENTER:    u32 = 7;

// Spin buttons (WC_SPINBUTTON, <pmstddlg.h>).
pub const SPBS_NUMERICONLY:  u32 = 0x0000_0001;
pub const SPBS_READONLY:     u32 = 0x0000_0002;
pub const SPBS_JUSTRIGHT:    u32 = 0x0000_0004;
pub const SPBS_JUSTLEFT:     u32 = 0x0000_0008;
pub const SPBS_JUSTCENTER:   u32 = 0x0000_000C;
pub const SPBS_MASTER:       u32 = 0x0000_0010;
pub const SPBS_NOBORDER:     u32 = 0x0000_0020;
pub const SPBS_PADWITHZEROS: u32 = 0x0000_0080;
pub const SPBS_FASTSPIN:     u32 = 0x0000_0100;
pub const SPBN_UPARROW:   u32 = 0x20A;
pub const SPBN_DOWNARROW: u32 = 0x20B;
pub const SPBN_ENDSPIN:   u32 = 0x20C;
pub const SPBN_CHANGE:    u32 = 0x20D;
pub const SPBN_SETFOCUS:  u32 = 0x20E;
pub const SPBN_KILLFOCUS: u32 = 0x20F;
pub const SPBM_OVERRIDESETLIMITS: u32 = 0x200;
pub const SPBM_QUERYLIMITS:       u32 = 0x201;
pub const SPBM_SETTEXTLIMIT:      u32 = 0x202;
pub const SPBM_SPINUP:            u32 = 0x203;
pub const SPBM_SPINDOWN:          u32 = 0x204;
pub const SPBM_QUERYVALUE:        u32 = 0x205;
pub const SPBM_SETARRAY:          u32 = 0x206;
pub const SPBM_SETLIMITS:         u32 = 0x207;
pub const SPBM_SETCURRENTVALUE:   u32 = 0x208;
pub const SPBM_SETMASTER:         u32 = 0x209;
/// `SPBM_QUERYVALUE` update modes (high word of mp2).
pub const SPBQ_UPDATEIFVALID: u32 = 0;
pub const SPBQ_ALWAYSUPDATE:  u32 = 1;
pub const SPBQ_DONOTUPDATE:   u32 = 3;

// Circular sliders (WC_CIRCULARSLIDER, <pmstddlg.h> INCL_WINCIRCULARSLIDER).
pub const CSM_QUERYRANGE:           u32 = 0x053D;
pub const CSM_SETRANGE:             u32 = 0x053E;
pub const CSM_QUERYVALUE:           u32 = 0x053F;
pub const CSM_SETVALUE:             u32 = 0x0540;
pub const CSM_QUERYRADIUS:          u32 = 0x0541;
pub const CSM_SETINCREMENT:         u32 = 0x0542;
pub const CSM_QUERYINCREMENT:       u32 = 0x0543;
pub const CSM_SETBITMAPDATA:        u32 = 0x0544;
pub const CSN_SETFOCUS:             u32 = 0x0548;
pub const CSN_CHANGED:              u32 = 0x0549;
pub const CSN_TRACKING:             u32 = 0x054A;
pub const CSN_QUERYBACKGROUNDCOLOR: u32 = 0x054B;
pub const CSS_NOBUTTON:          u32 = 0x0001;
pub const CSS_NOTEXT:            u32 = 0x0002;
pub const CSS_NONUMBER:          u32 = 0x0004;
pub const CSS_POINTSELECT:       u32 = 0x0008;
pub const CSS_360:               u32 = 0x0010;
pub const CSS_MIDPOINT:          u32 = 0x0020;
pub const CSS_PROPORTIONALTICKS: u32 = 0x0040;
pub const CSS_NOTICKS:           u32 = 0x0080;
pub const CSS_CIRCULARVALUE:     u32 = 0x0100;

// Sliders (WC_SLIDER, <pmstddlg.h> INCL_WINSTDSLIDER).
pub const SLS_HORIZONTAL:      u32 = 0x0000_0000;
pub const SLS_VERTICAL:        u32 = 0x0000_0001;
pub const SLS_CENTER:          u32 = 0x0000_0000;
pub const SLS_BOTTOM:          u32 = 0x0000_0002;
pub const SLS_TOP:             u32 = 0x0000_0004;
pub const SLS_LEFT:            u32 = 0x0000_0002;
pub const SLS_RIGHT:           u32 = 0x0000_0004;
pub const SLS_SNAPTOINCREMENT: u32 = 0x0000_0008;
pub const SLS_BUTTONSBOTTOM:   u32 = 0x0000_0010;
pub const SLS_BUTTONSTOP:      u32 = 0x0000_0020;
pub const SLS_BUTTONSLEFT:     u32 = 0x0000_0010;
pub const SLS_BUTTONSRIGHT:    u32 = 0x0000_0020;
pub const SLS_OWNERDRAW:       u32 = 0x0000_0040;
pub const SLS_READONLY:        u32 = 0x0000_0080;
pub const SLS_RIBBONSTRIP:     u32 = 0x0000_0100;
pub const SLS_HOMEBOTTOM:      u32 = 0x0000_0000;
pub const SLS_HOMETOP:         u32 = 0x0000_0200;
pub const SLS_HOMELEFT:        u32 = 0x0000_0000;
pub const SLS_HOMERIGHT:       u32 = 0x0000_0200;
pub const SLS_PRIMARYSCALE1:   u32 = 0x0000_0000;
pub const SLS_PRIMARYSCALE2:   u32 = 0x0000_0400;
/// `SLM_*SLIDERINFO` attributes (mp1 = MPFROM2SHORT(type, arm position type)).
pub const SMA_SCALE1:              u32 = 0x0001;
pub const SMA_SCALE2:              u32 = 0x0002;
pub const SMA_SHAFTDIMENSIONS:     u32 = 0x0000;
pub const SMA_SHAFTPOSITION:       u32 = 0x0001;
pub const SMA_SLIDERARMDIMENSIONS: u32 = 0x0002;
pub const SMA_SLIDERARMPOSITION:   u32 = 0x0003;
pub const SMA_RANGEVALUE:          u32 = 0x0000;
pub const SMA_INCREMENTVALUE:      u32 = 0x0001;
pub const SMA_SETALLTICKS:         u32 = 0xFFFF;
/// Owner-drawn slider parts (`OWNERITEM.idItem` of `WM_DRAWITEM`).
pub const SDA_RIBBONSTRIP: u32 = 0x0001;
pub const SDA_SLIDERSHAFT: u32 = 0x0002;
pub const SDA_BACKGROUND:  u32 = 0x0003;
pub const SDA_SLIDERARM:   u32 = 0x0004;
pub const SLDERR_INVALID_PARAMETERS: i32 = -1;
pub const SLM_ADDDETENT:       u32 = 0x0369;
pub const SLM_QUERYDETENTPOS:  u32 = 0x036a;
pub const SLM_QUERYSCALETEXT:  u32 = 0x036b;
pub const SLM_QUERYSLIDERINFO: u32 = 0x036c;
pub const SLM_QUERYTICKPOS:    u32 = 0x036d;
pub const SLM_QUERYTICKSIZE:   u32 = 0x036e;
pub const SLM_REMOVEDETENT:    u32 = 0x036f;
pub const SLM_SETSCALETEXT:    u32 = 0x0370;
pub const SLM_SETSLIDERINFO:   u32 = 0x0371;
pub const SLM_SETTICKSIZE:     u32 = 0x0372;
pub const SLN_CHANGE:      u32 = 1;
pub const SLN_SLIDERTRACK: u32 = 2;
pub const SLN_SETFOCUS:    u32 = 3;
pub const SLN_KILLFOCUS:   u32 = 4;
/// `SLDCDATA` (pCtlData of a WC_SLIDER): `cbSize` (ULONG), then
/// `usScale1Increments`, `usScale1Spacing`, `usScale2Increments`,
/// `usScale2Spacing` (USHORTs) at these byte offsets.
pub const SLDCDATA_SCALE1_INCREMENTS: usize = 4;
pub const SLDCDATA_SCALE1_SPACING:    usize = 6;
pub const SLDCDATA_SCALE2_INCREMENTS: usize = 8;
pub const SLDCDATA_SCALE2_SPACING:    usize = 10;
/// Size of `SLDCDATA`.
pub const SLDCDATA_SIZE: usize = 12;

// Value sets (WC_VALUESET, <pmstddlg.h> INCL_WINSTDVALSET).
pub const VS_BITMAP:       u32 = 0x0001;
pub const VS_ICON:         u32 = 0x0002;
pub const VS_TEXT:         u32 = 0x0004;
pub const VS_RGB:          u32 = 0x0008;
pub const VS_COLORINDEX:   u32 = 0x0010;
pub const VS_BORDER:       u32 = 0x0020;
pub const VS_ITEMBORDER:   u32 = 0x0040;
pub const VS_SCALEBITMAPS: u32 = 0x0080;
pub const VS_RIGHTTOLEFT:  u32 = 0x0100;
pub const VS_OWNERDRAW:    u32 = 0x0200;
pub const VIA_BITMAP:     u16 = 0x0001;
pub const VIA_ICON:       u16 = 0x0002;
pub const VIA_TEXT:       u16 = 0x0004;
pub const VIA_RGB:        u16 = 0x0008;
pub const VIA_COLORINDEX: u16 = 0x0010;
pub const VIA_OWNERDRAW:  u16 = 0x0020;
pub const VIA_DISABLED:   u16 = 0x0040;
pub const VIA_DRAGGABLE:  u16 = 0x0080;
pub const VIA_DROPONABLE: u16 = 0x0100;
pub const VMA_ITEMSIZE:    u32 = 0x0001;
pub const VMA_ITEMSPACING: u32 = 0x0002;
/// Owner-drawn value set parts (`OWNERITEM.idItem` of `WM_DRAWITEM`).
pub const VDA_ITEM:           u32 = 0x0001;
pub const VDA_ITEMBACKGROUND: u32 = 0x0002;
pub const VDA_SURROUNDING:    u32 = 0x0003;
pub const VDA_BACKGROUND:     u32 = 0x0004;
pub const VSERR_INVALID_PARAMETERS: i32 = -1;
pub const VM_QUERYITEM:         u32 = 0x0375;
pub const VM_QUERYITEMATTR:     u32 = 0x0376;
pub const VM_QUERYMETRICS:      u32 = 0x0377;
pub const VM_QUERYSELECTEDITEM: u32 = 0x0378;
pub const VM_SELECTITEM:        u32 = 0x0379;
pub const VM_SETITEM:           u32 = 0x037a;
pub const VM_SETITEMATTR:       u32 = 0x037b;
pub const VM_SETMETRICS:        u32 = 0x037c;
pub const VN_SELECT:    u32 = 120;
pub const VN_ENTER:     u32 = 121;
pub const VN_DRAGLEAVE: u32 = 122;
pub const VN_DRAGOVER:  u32 = 123;
pub const VN_DROP:      u32 = 124;
/// Drop help asked over the value set (mp2 → a `VSDRAGINFO`).
pub const VN_DROPHELP:  u32 = 125;
pub const VN_INITDRAG:  u32 = 126;
pub const VN_SETFOCUS:  u32 = 127;
pub const VN_KILLFOCUS: u32 = 128;
pub const VN_HELP:      u32 = 129;
/// `VSCDATA` (pCtlData of a WC_VALUESET): `cbSize` (ULONG), then
/// `usRowCount`, `usColumnCount` (USHORTs) at these byte offsets.
pub const VSCDATA_ROW_COUNT:    usize = 4;
pub const VSCDATA_COLUMN_COUNT: usize = 6;
/// Size of `VSCDATA`.
pub const VSCDATA_SIZE: usize = 8;
/// A text query's structure (`VSTEXT`, mp2 of `VM_QUERYITEM` for a text
/// item; the notebook's `BOOKTEXT`): the buffer's pointer, then its length
/// at this byte offset in a 32-bit program's, and in a WE program's after
/// its 8-byte pointer.
pub const TEXT_QUERY_LEN: u64 = 4;
pub const TEXT_QUERY_LEN_WE: u64 = 8;

// WC_MLE messages (MLM_*) and MLM_QUERYSEL modes (MLFQS_*, <pmwin.h>)
pub const MLM_SETSEL:   u32 = 0x01ca;
pub const MLM_QUERYSEL: u32 = 0x01cb;
/// mp1 = TRUE to wrap lines at word boundaries (`MLS_WORDWRAP`).
pub const MLM_SETWRAP:   u32 = 0x01b4;
/// Returns TRUE when word wrap is on.
pub const MLM_QUERYWRAP: u32 = 0x01b5;
pub const MLM_CUT:      u32 = 0x01d8;
pub const MLM_COPY:     u32 = 0x01d9;
pub const MLM_PASTE:    u32 = 0x01da;
pub const MLM_CLEAR:    u32 = 0x01db;
/// mp1 = TRUE for read-only; returns the previous state.
pub const MLM_SETREADONLY:   u32 = 0x01b8;
pub const MLM_SETTEXTLIMIT:  u32 = 0x01b0;
pub const MLM_QUERYTEXTLIMIT: u32 = 0x01b1;
pub const MLM_QUERYCHANGED: u32 = 0x01ba;
pub const MLM_SETCHANGED:   u32 = 0x01bb;
pub const MLM_QUERYTEXTLENGTH: u32 = 0x01c0;
pub const MLM_DELETE:       u32 = 0x01c6;
pub const MLM_INSERT:       u32 = 0x01c9;
pub const MLM_QUERYUNDO:    u32 = 0x01cd;
pub const MLM_UNDO:         u32 = 0x01ce;
pub const MLM_RESETUNDO:    u32 = 0x01cf;
pub const MLM_SEARCH:       u32 = 0x01de;
/// The number of lines (display rows with word wrap).
pub const MLM_QUERYLINECOUNT: u32 = 0x01bc;
/// mp1 the line (-1: the cursor's); its first character's insertion point.
pub const MLM_CHARFROMLINE:   u32 = 0x01bd;
/// mp1 an insertion point (-1: the cursor); the line it is in.
pub const MLM_LINEFROMCHAR:   u32 = 0x01be;
/// mp1 an insertion point (-1: the cursor); the length of its line.
pub const MLM_QUERYLINELENGTH: u32 = 0x01bf;
/// The insertion point of the first character in view.
pub const MLM_QUERYFIRSTCHAR: u32 = 0x01d6;
/// mp1 an insertion point: its line scrolls to the top of the view.
pub const MLM_SETFIRSTCHAR:   u32 = 0x01d7;
/// `MLM_SEARCH`'s flags.
pub const MLFSEARCH_CASESENSITIVE: u32 = 0x1;
pub const MLFSEARCH_SELECTMATCH:   u32 = 0x2;
pub const MLFSEARCH_CHANGEALL:     u32 = 0x4;
/// Returns TRUE when the MLE is read-only.
pub const MLM_QUERYREADONLY: u32 = 0x01b9;
/// The MLE's transfer, format, tab and refresh messages (Open Watcom's
/// `pmwin.h`, the PM Reference's `MLM_*` pages; `pm_mle.rs`).
pub const MLM_SETFORMATRECT:         u32 = 0x01b2;
pub const MLM_QUERYFORMATRECT:       u32 = 0x01b3;
pub const MLM_SETTABSTOP:            u32 = 0x01b6;
pub const MLM_QUERYTABSTOP:          u32 = 0x01b7;
pub const MLM_FORMAT:                u32 = 0x01c1;
pub const MLM_SETIMPORTEXPORT:       u32 = 0x01c2;
pub const MLM_IMPORT:                u32 = 0x01c3;
pub const MLM_EXPORT:                u32 = 0x01c4;
pub const MLM_QUERYFORMATLINELENGTH: u32 = 0x01c7;
pub const MLM_QUERYFORMATTEXTLENGTH: u32 = 0x01c8;
pub const MLM_QUERYSELTEXT:          u32 = 0x01cc;
pub const MLM_ENABLEREFRESH:         u32 = 0x01dc;
pub const MLM_DISABLEREFRESH:        u32 = 0x01dd;
pub const MLM_QUERYIMPORTEXPORT:     u32 = 0x01df;
/// mp1 a `FATTRS` (NULL: the system font): the MLE's font.
pub const MLM_SETFONT:               u32 = 0x01d1;
/// mp1 a `FATTRS` filled with the MLE's font; TRUE for the system font.
pub const MLM_QUERYFONT:             u32 = 0x01d0;
/// mp1 a colour, mp2 `MLE_INDEX` / `MLE_RGB`; the previous colour.
pub const MLM_SETTEXTCOLOR:          u32 = 0x01d2;
pub const MLM_QUERYTEXTCOLOR:        u32 = 0x01d3;
pub const MLM_SETBACKCOLOR:          u32 = 0x01d4;
pub const MLM_QUERYBACKCOLOR:        u32 = 0x01d5;
/// The colour modes of the MLE colour messages: a colour index or RGB.
pub const MLE_INDEX: u32 = 0;
pub const MLE_RGB: u32 = 1;
/// `MLM_FORMAT`'s formats: line ends CR LF, LF, CR LF with soft line
/// breaks CR CR LF; rich text (refused).
pub const MLFIE_CFTEXT:  u32 = 0;
pub const MLFIE_NOTRANS: u32 = 1;
pub const MLFIE_WINFMT:  u32 = 2;
pub const MLFIE_RTF:     u32 = 3;
/// `MLM_SETFORMATRECT`'s flags.
pub const MLFFMTRECT_LIMITHORZ:   u32 = 1;
pub const MLFFMTRECT_LIMITVERT:   u32 = 2;
pub const MLFFMTRECT_MATCHWINDOW: u32 = 4;
pub const MLFQS_MINMAXSEL: u32 = 0;
pub const MLFQS_MINSEL:    u32 = 1;
pub const MLFQS_MAXSEL:    u32 = 2;
pub const MLFQS_ANCHORSEL: u32 = 3;
pub const MLFQS_CURSORSEL: u32 = 4;

// MLE notification codes (high word of WM_CONTROL mp1).
/// Typing would take an MLE's text past its format rectangle's height
/// (`MLFFMTRECT_LIMITVERT`); mp2 the pels it overflows by.
pub const MLN_PIXVERTOVERFLOW: u32 = 0x0003;
/// Typing would take an MLE's line past its format rectangle's width
/// (`MLFFMTRECT_LIMITHORZ` without word wrap); mp2 the pels it overflows by.
pub const MLN_PIXHORZOVERFLOW: u32 = 0x0002;
/// An action other than a key stroke (a message, a resize) would take an
/// MLE's text past its format rectangle's limits or its text limit; mp2
/// points to an `MLEOVERFLOW`.
pub const MLN_OVERFLOW:  u32 = 0x0001;
/// A key stroke would take an MLE's text past its text limit; mp2 the
/// bytes that do not fit.
pub const MLN_TEXTOVERFLOW: u32 = 0x0004;
pub const MLN_VSCROLL:   u32 = 0x0005;
pub const MLN_HSCROLL:   u32 = 0x0006;
pub const MLN_CHANGE:    u32 = 0x0007;
pub const MLN_SETFOCUS:  u32 = 0x0008;
pub const MLN_KILLFOCUS: u32 = 0x0009;
/// A mouse message in a margin; mp2 points to an `MLEMARGSTRUCT`.
pub const MLN_MARGIN:    u32 = 0x000A;
/// `MLM_SEARCH` came to the point mp2.
pub const MLN_SEARCHPAUSE: u32 = 0x000B;
/// A text longer than an MLE holds was refused.
pub const MLN_MEMERROR:  u32 = 0x000C;
/// A change is too large to be undone.
pub const MLN_UNDOOVERFLOW: u32 = 0x000D;
/// A Cut or Copy failed; mp2 the reason (`MLFCPBD_*`).
pub const MLN_CLPBDFAIL: u32 = 0x000F;
/// More text than the clipboard takes; any other failure. No public header
/// has their numbers: Warpine's own.
pub const MLFCPBD_TOOMUCHTEXT: u32 = 1;
pub const MLFCPBD_CLPBDERROR:  u32 = 2;
// MLEMARGSTRUCT.afMargins.
pub const MLFMARGIN_LEFT:   u32 = 1;
pub const MLFMARGIN_BOTTOM: u32 = 2;
pub const MLFMARGIN_RIGHT:  u32 = 3;
pub const MLFMARGIN_TOP:    u32 = 4;
// MLEOVERFLOW.afErrInd: what an MLN_OVERFLOW was caused by.
/// The window's resizing (a format rectangle following the window).
pub const MLFEFR_RESIZE:    u32 = 0x01;
/// A tab stop change (refused).
pub const MLFEFR_TABSTOP:   u32 = 0x02;
/// A font change (refused).
pub const MLFEFR_FONT:      u32 = 0x04;
/// A text change by a message past a format rectangle limit (refused).
pub const MLFEFR_TEXT:      u32 = 0x08;
/// A word-wrap change (refused).
pub const MLFEFR_WORDWRAP:  u32 = 0x10;
/// A text change by a message past the text limit (refused).
pub const MLFETL_TEXTBYTES: u32 = 0x20;

// WM_CHAR packing (CHRMSG in <pmwin.h>):
//   mp1 = fs (KC_* flags, low word) | cRepeat << 16 | scancode << 24
//   mp2 = chr (low word) | vkey (VK_*, high word)
pub const WM_CHAR_REPEAT_SHIFT:   u32 = 16;
pub const WM_CHAR_SCANCODE_SHIFT: u32 = 24;
pub const WM_CHAR_VKEY_SHIFT:     u32 = 16;

// KC_* flags for WM_CHAR message (MP1 low word)
pub const KC_CHAR:       u32 = 0x0001; // character code in MP2 low word is valid
pub const KC_VIRTUALKEY: u32 = 0x0002; // virtual key code in MP2 high word is valid
pub const KC_SCANCODE:   u32 = 0x0004; // hardware scan code in MP1 bits 24-31 is valid
pub const KC_SHIFT:      u32 = 0x0008; // shift key held
pub const KC_CTRL:       u32 = 0x0010; // Ctrl key held
pub const KC_ALT:        u32 = 0x0020; // Alt key held
pub const KC_KEYUP:      u32 = 0x0040; // key-release event
pub const KC_PREVDOWN:   u32 = 0x0080; // key was already down (auto-repeat)
pub const KC_LONEKEY:    u32 = 0x0100; // key pressed without any other key

// VK_* virtual key codes for WM_CHAR MP2 high word
pub const VK_BACKSPACE:  u32 = 0x05;
pub const VK_TAB:        u32 = 0x06;
pub const VK_BACKTAB:    u32 = 0x07; // Shift+Tab
pub const VK_NEWLINE:    u32 = 0x08; // main Enter key
pub const VK_ESC:        u32 = 0x0f;
pub const VK_SPACE:      u32 = 0x10;
pub const VK_PAGEUP:     u32 = 0x11;
pub const VK_PAGEDOWN:   u32 = 0x12;
pub const VK_END:        u32 = 0x13;
pub const VK_HOME:       u32 = 0x14;
pub const VK_LEFT:       u32 = 0x15;
pub const VK_UP:         u32 = 0x16;
pub const VK_RIGHT:      u32 = 0x17;
pub const VK_DOWN:       u32 = 0x18;
pub const VK_INSERT:     u32 = 0x1a;
pub const VK_DELETE:     u32 = 0x1b;
pub const VK_SCRLLOCK:   u32 = 0x1c;
pub const VK_NUMLOCK:    u32 = 0x1d;
pub const VK_ENTER:      u32 = 0x1e; // keypad Enter
pub const VK_F1:         u32 = 0x20;
pub const VK_F2:         u32 = 0x21;
pub const VK_F3:         u32 = 0x22;
pub const VK_F4:         u32 = 0x23;
pub const VK_F5:         u32 = 0x24;
pub const VK_F6:         u32 = 0x25;
pub const VK_F7:         u32 = 0x26;
pub const VK_F8:         u32 = 0x27;
pub const VK_F9:         u32 = 0x28;
pub const VK_F10:        u32 = 0x29;
pub const VK_F11:        u32 = 0x2a;
pub const VK_F12:        u32 = 0x2b;

// Clipboard format constants (CF_*)
pub const CF_TEXT:   u32 = 1;
pub const CF_BITMAP: u32 = 2;
pub const CF_METAFILE: u32 = 5;
/// `WinSetClipbrdData`'s format information: the data is a handle.
pub const CF_DSPTEXT: u32 = 3;
pub const CF_DSPBITMAP: u32 = 4;
pub const CF_DSPMETAFILE: u32 = 6;
pub const CF_PALETTE: u32 = 9;
pub const CFI_OWNERFREE: u32 = 0x0001;
pub const CFI_OWNERDISPLAY: u32 = 0x0002;
pub const CFI_HANDLE: u32 = 0x0200;
pub const CFI_POINTER: u32 = 0x0400;

// Thread 1's TIB, the PIB and the environment page, in the system area
// (ADR-0094); 16-bit code reaches them through the tiled selectors.
pub const TIB_BASE: u32 = SYSTEM_AREA_BASE + 0x1_0000;
pub const PIB_BASE: u32 = SYSTEM_AREA_BASE + 0x1_1000;
/// `pib_pchenv`: offset of the environment pointer in the PIB.
pub const PIB_ENV_OFFSET: u32 = 0x10;
pub const ENV_ADDR: u32 = SYSTEM_AREA_BASE + 0x1_2000;
/// The thread-local memory page (`paging.rs`, ADR-0088): the same linear
/// address in every 32-bit thread, each thread's page tables mapping it to
/// the thread's own page.
pub const TLM_PAGE: u32 = SYSTEM_AREA_BASE + 0x1_F000;
/// The runtime block in each thread's thread-local page (ADR-0107): words
/// every module of a process shares per thread, for the languages'
/// run-time libraries (`WrpQueryRuntimeBlock`), past the words
/// `DosAllocThreadLocalMemory` hands out. Zero when a thread starts.
pub const RUNTIME_BLOCK: u32 = TLM_PAGE + 0x800;
/// Size of the runtime block in bytes.
pub const RUNTIME_BLOCK_SIZE: u32 = 64;
const _: () = assert!(RUNTIME_BLOCK + RUNTIME_BLOCK_SIZE <= TLM_PAGE + PAGE_SIZE);
/// A 4 KB page.
pub const PAGE_SIZE: u32 = 4096;
const _: () = assert!(IDT_HANDLER_BASE < TIB_BASE && TLM_PAGE > ENV_ADDR);
const _: () = assert!(TLM_PAGE.is_multiple_of(PAGE_SIZE) && SYSTEM_AREA_BASE.is_multiple_of(PAGE_SIZE));
const _: () = assert!(TLM_PAGE + PAGE_SIZE <= SYSTEM_AREA_BASE + SYSTEM_AREA_SIZE);
// The system area lies between the API thunks and the allocator, outside
// every program's area.
const _: () = assert!(MAGIC_API_BASE + STUB_AREA_SIZE as u64 <= SYSTEM_AREA_BASE as u64);
const _: () = assert!(SYSTEM_AREA_BASE + SYSTEM_AREA_SIZE <= DYNAMIC_ALLOC_BASE);
const _: () = assert!(EXE_AREA_END as u64 <= MAGIC_API_BASE && EXE_AREA_START < EXE_AREA_END);

// SWP flags for WinSetWindowPos
pub const SWP_SIZE: u32 = 0x0001;
pub const SWP_MOVE: u32 = 0x0002;
pub const SWP_ZORDER: u32 = 0x0004;
pub const SWP_SHOW: u32 = 0x0008;
pub const SWP_HIDE: u32 = 0x0010;
pub const SWP_NOREDRAW: u32 = 0x0020;
pub const SWP_NOADJUST: u32 = 0x0040;
pub const SWP_ACTIVATE: u32 = 0x0080;
pub const SWP_DEACTIVATE: u32 = 0x0100;
pub const SWP_MINIMIZE: u32 = 0x0400;
pub const SWP_MAXIMIZE: u32 = 0x0800;
pub const SWP_RESTORE: u32 = 0x1000;
/// A frame that stays where it is when its owner moves.
pub const FCF_NOMOVEWITHOWNER: u32 = 0x0000_2000;

// Pseudo window handles (<pmwin.h>): HWND_TOP / HWND_BOTTOM are the Z-order
// sentinels used with SWP_ZORDER in WinSetWindowPos.
pub const HWND_TOP: u32          = 3; // Place window at the top of Z-order
pub const HWND_BOTTOM: u32       = 4; // Place window at the bottom of Z-order
pub const HWND_DESKTOP: u32      = 1; // PM desktop pseudo-handle (origin of coordinate space)
pub const HWND_OBJECT: u32       = 2; // Parent of object windows (never shown)
pub const HWND_THREADCAPTURE: u32 = 5; // WinSetCapture: capture to the calling thread

// ── FCF_* frame creation flags (flCreateFlags in WinCreateStdWindow) ─────────
// Values match OS/2 Warp 4 Toolkit <pmwin.h>.
pub const FCF_TITLEBAR:      u32 = 0x0000_0001; // draw title bar chrome
pub const FCF_SYSMENU:       u32 = 0x0000_0002; // system menu icon in title bar
pub const FCF_MENU:          u32 = 0x0000_0004; // load/attach a menu bar
pub const FCF_SIZEBORDER:    u32 = 0x0000_0008; // resize border (SB_*)
pub const FCF_MINBUTTON:     u32 = 0x0000_0010; // minimize button
pub const FCF_MAXBUTTON:     u32 = 0x0000_0020; // maximize button
pub const FCF_MINMAX:        u32 = 0x0000_0030; // min + max buttons
pub const FCF_VERTSCROLL:    u32 = 0x0000_0040; // vertical scroll bar
pub const FCF_HORZSCROLL:    u32 = 0x0000_0080; // horizontal scroll bar
pub const FCF_DLGBORDER:     u32 = 0x0000_0100; // dialog border (thicker, no resize)
pub const FCF_BORDER:        u32 = 0x0000_0200; // thin single-pixel border
pub const FCF_SHELLPOSITION: u32 = 0x0000_0400; // let shell determine initial position
pub const FCF_TASKLIST:      u32 = 0x0000_0800; // appear in task list / window list
pub const FCF_NOBYTEALIGN:   u32 = 0x0000_1000; // don't byte-align window position
pub const FCF_ICON:          u32 = 0x0000_4000; // title bar icon (requires hmod resource)
pub const FCF_ACCELTABLE:    u32 = 0x0000_8000; // load accelerator table from hmod
pub const FCF_SYSMODAL:      u32 = 0x0001_0000; // system-modal frame
pub const FCF_HIDEBUTTON:    u32 = 0x0100_0000; // hide button (in place of the minimize button)
pub const FCF_HIDEMAX:       u32 = 0x0100_0020; // hide + maximize buttons
pub const FCF_STANDARD:      u32 = 0x0000_CC3F; // FCF_TITLEBAR|SYSMENU|MENU|SIZEBORDER|MINMAX|SHELLPOSITION|TASKLIST|ICON|ACCELTABLE

// ── GPI return values and colour sentinels (<pmgpi.h>) ───────────────────────
pub const GPI_ERROR: u32 = 0;
pub const GPI_OK:    u32 = 1;
/// `GpiQueryPel` result for a point outside the drawing surface.
pub const CLR_NOINDEX: i32 = -254;
/// `GpiQueryColor` / `GpiQueryBackColor` error result.
pub const CLR_ERROR: i32 = -255;
/// Default colour-table entry that is pure black (no 0–15 index is).
pub const CLR_BLACK: i32 = -1;
/// Default colour-table entry that is pure white.
pub const CLR_WHITE: i32 = -2;
/// The last of the default colour table's indices 1–15 (`CLR_BLUE` …).
pub const CLR_PALEGRAY: i32 = 15;

pub const GPI_ALTERROR: i32 = -1;
/// Default colour value (`GpiSetColor`), and the default background index.
pub const CLR_DEFAULT: i32 = -3;
/// Every colour plane one, and zero.
pub const CLR_TRUE: i32 = -4;
pub const CLR_FALSE: i32 = -5;
pub const CLR_BACKGROUND: u32 = 0;
/// `GpiSetBitmap` / `GpiLoadBitmap` error handle.
pub const HBM_ERROR: u32 = 0xFFFF_FFFF;
/// `GpiSetBitmapBits` / `GpiQueryBitmapBits` error result.
pub const BMB_ERROR: i32 = -1;
/// `GpiCreateBitmap` flOptions: initialise the bitmap from the given data.
pub const CBM_INIT: u32 = 4;
/// `GpiCreatePS` flOptions: associate the presentation space with the DC.
pub const GPIA_ASSOC: u32 = 0x4000;
/// Bitmap compression (`ulCompression` of BITMAPINFOHEADER2). The RLE
/// formats are decoded; `BCA_HUFFMAN1D` is not supported.
pub const BCA_UNCOMP: u32 = 0;
pub const BCA_RLE8:   u32 = 1;
pub const BCA_RLE4:   u32 = 2;
pub const BCA_RLE24:  u32 = 4;
/// Bitmap file types (`usType` of BITMAPFILEHEADER / BITMAPARRAYFILEHEADER).
pub const BFT_BMAP: u16 = 0x4d42;        // "BM"
pub const BFT_BITMAPARRAY: u16 = 0x4142; // "BA"

// ── Raster operations (GpiBitBlt lRop), <pmgpi.h> ────────────────────────────
// Ternary ROPs: bit (P<<2 | S<<1 | D) of the code is the result for that
// combination of pattern P, source S and destination D.
pub const ROP_SRCCOPY:    u32 = 0x00CC;
pub const ROP_SRCPAINT:   u32 = 0x00EE;
pub const ROP_SRCAND:     u32 = 0x0088;
pub const ROP_SRCINVERT:  u32 = 0x0066;
pub const ROP_NOTSRCCOPY: u32 = 0x0033;
pub const ROP_PATCOPY:    u32 = 0x00F0;
pub const ROP_PATINVERT:  u32 = 0x005A;
pub const ROP_DSTINVERT:  u32 = 0x0055;
pub const ROP_ZERO:       u32 = 0x0000;
pub const ROP_ONE:        u32 = 0x00FF;

// ── LCOL / LCOLF / QLCT (GpiCreateLogColorTable), <pmgpi.h> ──────────────────
pub const LCOL_RESET:      u32 = 0x0001;
pub const LCOLF_DEFAULT:   u32 = 0;
pub const LCOLF_INDRGB:    u32 = 1;
pub const LCOLF_CONSECRGB: u32 = 2;
pub const LCOLF_RGB:       u32 = 3;
pub const LCOLOPT_INDEX:   u32 = 2;
pub const QLCT_RGB:        i32 = -2;
pub const QLCT_NOTLOADED:  i32 = -1;
/// Upper bound on colour-table entries read or written per call, and on a
/// presentation space's logical colour table in all (Warpine's bound).
pub const MAX_LOG_COLOR_ENTRIES: u32 = 4096;

// ── LINETYPE_* (GpiSetLineType), <pmgpi.h> ───────────────────────────────────
pub const LINETYPE_DEFAULT:       u32 = 0;
pub const LINETYPE_DOT:           u32 = 1;
pub const LINETYPE_SHORTDASH:     u32 = 2;
pub const LINETYPE_DASHDOT:       u32 = 3;
pub const LINETYPE_DOUBLEDOT:     u32 = 4;
pub const LINETYPE_LONGDASH:      u32 = 5;
pub const LINETYPE_DASHDOUBLEDOT: u32 = 6;
pub const LINETYPE_SOLID:         u32 = 7;
pub const LINETYPE_INVISIBLE:     u32 = 8;
pub const LINETYPE_ALTERNATE:     u32 = 9;
pub const LINETYPE_ERROR:         i32 = -1;

// ── PATSYM_* (GpiSetPattern), <pmgpi.h> ──────────────────────────────────────
pub const PATSYM_ERROR:     i32 = -1;
pub const PATSYM_DEFAULT:   u32 = 0;
pub const PATSYM_DENSE1:    u32 = 1;
pub const PATSYM_DENSE8:    u32 = 8;
pub const PATSYM_VERT:      u32 = 9;
pub const PATSYM_HORIZ:     u32 = 10;
pub const PATSYM_DIAG1:     u32 = 11;
pub const PATSYM_DIAG2:     u32 = 12;
pub const PATSYM_DIAG3:     u32 = 13;
pub const PATSYM_DIAG4:     u32 = 14;
pub const PATSYM_NOSHADE:   u32 = 15;
pub const PATSYM_SOLID:     u32 = 16;
pub const PATSYM_HALFTONE:  u32 = 17;
pub const PATSYM_HATCH:     u32 = 18;
pub const PATSYM_DIAGHATCH: u32 = 19;
pub const PATSYM_BLANK:     u32 = 64;
/// The highest symbol of a pattern or marker set.
pub const MAX_SYMBOL:       u32 = 255;

// ── MARKSYM_* (GpiSetMarker), <pmgpi.h> ──────────────────────────────────────
pub const MARKSYM_DEFAULT: u32 = 0;
pub const MARKSYM_CROSS:   u32 = 1;
pub const MARKSYM_PLUS:    u32 = 2;
pub const MARKSYM_DIAMOND: u32 = 3;
pub const MARKSYM_SQUARE:  u32 = 4;
pub const MARKSYM_SIXPOINTSTAR:   u32 = 5;
pub const MARKSYM_EIGHTPOINTSTAR: u32 = 6;
pub const MARKSYM_SOLIDDIAMOND:   u32 = 7;
pub const MARKSYM_SOLIDSQUARE:    u32 = 8;
pub const MARKSYM_DOT:     u32 = 9;
pub const MARKSYM_SMALLCIRCLE:    u32 = 10;
pub const MARKSYM_BLANK:   u32 = 64;

// ── Local identifiers of fonts and bitmaps, <pmgpi.h> ────────────────────────
pub const LCID_DEFAULT: u32 = 0;
pub const LCID_FIRST:   u32 = 1;
pub const LCID_LAST:    u32 = 254;
/// `GpiDeleteSetId` deletes every one.
pub const LCID_ALL:     u32 = u32::MAX;

// ── Line widths (GpiSetLineWidth / GpiSetLineWidthGeom), <pmgpi.h> ───────────
/// Cosmetic widths are FIXED multiples of the normal width (one pel here).
pub const LINEWIDTH_DEFAULT:   u32 = 0;
pub const LINEWIDTH_NORMAL:    u32 = 0x0001_0000;
pub const LINEWIDTH_THICK:     u32 = 0x0002_0000;
pub const LINEWIDTH_ERROR:     i32 = -1;
pub const LINEWIDTHGEOM_ERROR: i32 = -1;

// ── Geometric line ends and joins (GpiSetLineEnd / GpiSetLineJoin), <pmgpi.h>
pub const LINEEND_ERROR:    i32 = -1;
pub const LINEEND_DEFAULT:  u32 = 0;
pub const LINEEND_FLAT:     u32 = 1;
pub const LINEEND_SQUARE:   u32 = 2;
pub const LINEEND_ROUND:    u32 = 3;
pub const LINEJOIN_ERROR:   i32 = -1;
pub const LINEJOIN_DEFAULT: u32 = 0;
pub const LINEJOIN_BEVEL:   u32 = 1;
pub const LINEJOIN_ROUND:   u32 = 2;
pub const LINEJOIN_MITRE:   u32 = 3;

// ── GpiBox / GpiFullArc lControl, <pmgpi.h> ──────────────────────────────────
pub const DRO_FILL:        u32 = 1;
pub const DRO_OUTLINE:     u32 = 2;
pub const DRO_OUTLINEFILL: u32 = 3;

// ── Presentation-space options, state and transforms, <pmgpi.h> ──────────────
// GpiCreatePS / GpiSetPS / GpiQueryPS flOptions: page units (PS_UNITS),
// coordinate format (PS_FORMAT), type (PS_TYPE), association (PS_ASSOCIATE).
pub const PU_ARBITRARY: u32 = 0x0004;
pub const PU_PELS:      u32 = 0x0008;
pub const PU_LOMETRIC:  u32 = 0x000C;
pub const PU_HIMETRIC:  u32 = 0x0010;
pub const PU_LOENGLISH: u32 = 0x0014;
pub const PU_HIENGLISH: u32 = 0x0018;
pub const PU_TWIPS:     u32 = 0x001C;
pub const GPIF_DEFAULT: u32 = 0;
pub const GPIF_SHORT:   u32 = 0x0100;
pub const GPIF_LONG:    u32 = 0x0200;
pub const GPIT_NORMAL:  u32 = 0;
pub const GPIT_MICRO:   u32 = 0x1000;
/// Drawing modes (`GpiSetDrawingMode`, `<pmgpi.h>`; ADR-0201).
pub const DM_DRAW:          u32 = 1;
pub const DM_RETAIN:        u32 = 2;
pub const DM_DRAWANDRETAIN: u32 = 3;
/// Segment attributes (`GpiSetInitialSegmentAttrs`, `<pmgpi.h>`).
pub const ATTR_DETECTABLE:      u32 = 1;
pub const ATTR_VISIBLE:         u32 = 2;
pub const ATTR_CHAINED:         u32 = 6;
pub const ATTR_DYNAMIC:         u32 = 8;
pub const ATTR_FASTCHAIN:       u32 = 9;
pub const ATTR_PROP_DETECTABLE: u32 = 10;
pub const ATTR_PROP_VISIBLE:    u32 = 11;
/// `GpiSetSegmentPriority`'s order.
pub const LOWER_PRI:  i32 = -1;
pub const HIGHER_PRI: i32 = 1;
/// Attribute modes (`GpiSetAttrMode`).
pub const AM_PRESERVE:   u32 = 0;
pub const AM_NOPRESERVE: u32 = 1;
/// Draw controls (`GpiSetDrawControl`) and their values.
pub const DCTL_ERASE:     u32 = 1;
pub const DCTL_DISPLAY:   u32 = 2;
pub const DCTL_BOUNDARY:  u32 = 3;
pub const DCTL_DYNAMIC:   u32 = 4;
pub const DCTL_CORRELATE: u32 = 5;
pub const DCTL_OFF:       u32 = 0;
pub const DCTL_ON:        u32 = 1;
/// The "stop draw" condition (`GpiSetStopDraw`).
pub const SDW_OFF: u32 = 0;
pub const SDW_ON:  u32 = 1;
pub const GPIA_NOASSOC: u32 = 0;
pub const PS_UNITS:     u32 = 0x00FC;
pub const PS_FORMAT:    u32 = 0x0F00;
pub const PS_TYPE:      u32 = 0x1000;
pub const PS_MODE:      u32 = 0x2000;
pub const PS_ASSOCIATE: u32 = 0x4000;
pub const PS_NORESET:   u32 = 0x8000;
// GpiResetPS flOptions.
pub const GRES_ATTRS:    u32 = 0x0001;
pub const GRES_SEGMENTS: u32 = 0x0002;
pub const GRES_ALL:      u32 = 0x0004;
// GpiSetAttrs / GpiQueryAttrs primitive types and attribute masks.
pub const PRIM_LINE:   u32 = 1;
pub const PRIM_CHAR:   u32 = 2;
pub const PRIM_MARKER: u32 = 3;
pub const PRIM_AREA:   u32 = 4;
pub const PRIM_IMAGE:  u32 = 5;
pub const LBB_COLOR:         u32 = 0x0001;
pub const LBB_BACK_COLOR:    u32 = 0x0002;
pub const LBB_MIX_MODE:      u32 = 0x0004;
pub const LBB_BACK_MIX_MODE: u32 = 0x0008;
pub const LBB_WIDTH:         u32 = 0x0010;
pub const LBB_GEOM_WIDTH:    u32 = 0x0020;
pub const LBB_TYPE:          u32 = 0x0040;
pub const LBB_END:           u32 = 0x0080;
pub const LBB_JOIN:          u32 = 0x0100;
pub const CBB_COLOR:         u32 = 0x0001;
pub const CBB_BACK_COLOR:    u32 = 0x0002;
pub const CBB_MIX_MODE:      u32 = 0x0004;
pub const CBB_BACK_MIX_MODE: u32 = 0x0008;
pub const CBB_SET:           u32 = 0x0010;
pub const CBB_MODE:          u32 = 0x0020;
pub const CBB_BOX:           u32 = 0x0040;
pub const CBB_ANGLE:         u32 = 0x0080;
pub const CBB_SHEAR:         u32 = 0x0100;
pub const CBB_DIRECTION:     u32 = 0x0200;
pub const CBB_TEXT_ALIGN:    u32 = 0x0400;
pub const CBB_EXTRA:         u32 = 0x0800;
pub const CBB_BREAK_EXTRA:   u32 = 0x1000;
pub const MBB_COLOR:         u32 = 0x0001;
pub const MBB_BACK_COLOR:    u32 = 0x0002;
pub const MBB_MIX_MODE:      u32 = 0x0004;
pub const MBB_BACK_MIX_MODE: u32 = 0x0008;
pub const MBB_SET:           u32 = 0x0010;
pub const MBB_SYMBOL:        u32 = 0x0020;
pub const MBB_BOX:           u32 = 0x0040;
pub const ABB_COLOR:         u32 = 0x0001;
pub const ABB_BACK_COLOR:    u32 = 0x0002;
pub const ABB_MIX_MODE:      u32 = 0x0004;
pub const ABB_BACK_MIX_MODE: u32 = 0x0008;
pub const ABB_SET:           u32 = 0x0010;
pub const ABB_SYMBOL:        u32 = 0x0020;
pub const ABB_REF_POINT:     u32 = 0x0040;
pub const IBB_COLOR:         u32 = 0x0001;
pub const IBB_BACK_COLOR:    u32 = 0x0002;
pub const IBB_MIX_MODE:      u32 = 0x0004;
pub const IBB_BACK_MIX_MODE: u32 = 0x0008;
// GpiConvert coordinate spaces and transform-matrix options.
pub const CVTC_WORLD:       u32 = 1;
pub const CVTC_MODEL:       u32 = 2;
pub const CVTC_DEFAULTPAGE: u32 = 3;
pub const CVTC_PAGE:        u32 = 4;
pub const CVTC_DEVICE:      u32 = 5;
pub const TRANSFORM_REPLACE: u32 = 0;
pub const TRANSFORM_ADD:     u32 = 1;
pub const TRANSFORM_PREEMPT: u32 = 2;
// Errors of these calls.
pub const PMERR_INV_COORD_SPACE:         u32 = 0x205A;
pub const PMERR_INV_GRAPHICS_FIELD:      u32 = 0x207A;
pub const PMERR_INV_ID:                  u32 = 0x2081;
pub const PMERR_INV_MATRIX_ELEMENT:      u32 = 0x209B;
pub const PMERR_INV_OR_INCOMPAT_OPTIONS: u32 = 0x20A9;
pub const PMERR_INV_PAGE_VIEWPORT:       u32 = 0x20AD;
pub const PMERR_INV_PRIMITIVE_TYPE:      u32 = 0x20B9;
pub const PMERR_INV_PS_SIZE:             u32 = 0x20BA;
pub const PMERR_INV_RESET_OPTIONS:       u32 = 0x20C2;
pub const PMERR_INV_TRANSFORM_TYPE:      u32 = 0x20D0;
pub const PMERR_INV_VIEWING_LIMITS:      u32 = 0x20D2;
pub const PMERR_UNSUPPORTED_ATTR:        u32 = 0x2109;
pub const PMERR_INV_BACKGROUND_COL_ATTR: u32 = 0x2044;
pub const PMERR_INV_BACKGROUND_MIX_ATTR: u32 = 0x2045;
pub const PMERR_INV_CHAR_SET_ATTR:       u32 = 0x204F;
pub const PMERR_INV_COLOR_ATTR:          u32 = 0x2053;
pub const PMERR_INV_GEOM_LINE_WIDTH_ATTR: u32 = 0x2078;
pub const PMERR_INV_LINE_END_ATTR:       u32 = 0x2093;
pub const PMERR_INV_LINE_JOIN_ATTR:      u32 = 0x2094;
pub const PMERR_INV_LINE_TYPE_ATTR:      u32 = 0x2095;
pub const PMERR_INV_LINE_WIDTH_ATTR:     u32 = 0x2096;
pub const PMERR_INV_MARKER_SET_ATTR:     u32 = 0x2099;
pub const PMERR_INV_MARKER_SYMBOL_ATTR:  u32 = 0x209A;
pub const PMERR_INV_MIX_ATTR:            u32 = 0x20A3;
pub const PMERR_INV_PATTERN_ATTR:        u32 = 0x20B0;

// ── Device contexts (<pmdev.h>) ──────────────────────────────────────────────
pub const OD_INFO:   u32 = 6;
pub const OD_MEMORY: u32 = 8;
pub const DEV_ERROR: u32 = 0;
pub const DEV_OK:    u32 = 1;
pub const CAPS_FAMILY:                u32 = 0;
pub const CAPS_WIDTH:                 u32 = 4;
pub const CAPS_HEIGHT:                u32 = 5;
pub const CAPS_WIDTH_IN_CHARS:        u32 = 6;
pub const CAPS_HEIGHT_IN_CHARS:       u32 = 7;
pub const CAPS_HORIZONTAL_RESOLUTION: u32 = 8;
pub const CAPS_VERTICAL_RESOLUTION:   u32 = 9;
pub const CAPS_CHAR_WIDTH:            u32 = 10;
pub const CAPS_CHAR_HEIGHT:           u32 = 11;
pub const CAPS_COLORS:                u32 = 14;
pub const CAPS_COLOR_PLANES:          u32 = 15;
pub const CAPS_COLOR_BITCOUNT:        u32 = 16;
pub const CAPS_MOUSE_BUTTONS:         u32 = 18;
pub const CAPS_BITMAP_FORMATS:        u32 = 23;
pub const CAPS_MARKER_HEIGHT:         u32 = 25;
pub const CAPS_MARKER_WIDTH:          u32 = 26;
pub const CAPS_ADDITIONAL_GRAPHICS:   u32 = 32;
/// In `CAPS_ADDITIONAL_GRAPHICS`: the default markers take the size of the
/// marker box.
pub const CAPS_SCALED_DEFAULT_MARKERS: u32 = 0x40;
pub const CAPS_PHYS_COLORS:           u32 = 33;
pub const CAPS_COLOR_INDEX:           u32 = 34;
pub const CAPS_RASTER_CAPS:           u32 = 24;
/// Number of CAPS_* entries `DevQueryCaps` reports (indices 0..).
pub const CAPS_COUNT: u32 = 42;

// ── DBM_* (WinDrawBitmap fl), <pmwin.h> ──────────────────────────────────────
pub const DBM_INVERT:  u32 = 0x0001;
pub const DBM_HALFTONE: u32 = 0x0002;
pub const DBM_STRETCH: u32 = 0x0004;
pub const DBM_IMAGEATTRS: u32 = 0x0008;
pub const DBM_XOR:     u32 = 0x0010;

// ── FM_* foreground mix modes (GpiSetMix), <pmgpi.h> ─────────────────────────
// Each combines the source (current colour) S with the destination pel D.
pub const FM_DEFAULT:     u32 = 0;  // = FM_OVERPAINT
pub const FM_OR:          u32 = 1;  // S | D
pub const FM_OVERPAINT:   u32 = 2;  // S
pub const FM_XOR:         u32 = 4;  // S ^ D
pub const FM_LEAVEALONE:  u32 = 5;  // D
pub const FM_AND:         u32 = 6;  // S & D
pub const FM_SUBTRACT:    u32 = 7;  // !S & D
pub const FM_MASKSRCNOT:  u32 = 8;  // S & !D
pub const FM_ZERO:        u32 = 9;  // 0
pub const FM_NOTMERGESRC: u32 = 10; // !(S | D)
pub const FM_NOTXORSRC:   u32 = 11; // !(S ^ D)
pub const FM_INVERT:      u32 = 12; // !D
pub const FM_MERGESRCNOT: u32 = 13; // S | !D
pub const FM_NOTCOPYSRC:  u32 = 14; // !S
pub const FM_MERGENOTSRC: u32 = 15; // !S | D
pub const FM_NOTMASKSRC:  u32 = 16; // !(S & D)
pub const FM_ONE:         u32 = 17; // all ones (white)

// ── BM_* background mix modes (GpiSetBackMix), <pmgpi.h> ─────────────────────
// BM_DEFAULT..BM_ONE share the FM_* values; two more are background-only.
pub const BM_DEFAULT:         u32 = 0;
pub const BM_LEAVEALONE:      u32 = 5;
pub const BM_ONE:             u32 = 17;
pub const BM_SRCTRANSPARENT:  u32 = 18;
pub const BM_DESTTRANSPARENT: u32 = 19;

/// Window positions are clamped to ± this and sizes to `0..=` this when a
/// guest sets them (`WinSetWindowPos`, `WinCreateWindow`), far beyond any
/// desktop, so geometry arithmetic (`x + cx`) cannot overflow.
pub const MAX_WINDOW_COORD: i32 = 1 << 20;

// Mock handle constants
pub const MOCK_HAB: u32 = 0x1234;

// OS/2 error codes
pub const NO_ERROR: u32 = 0;
pub const ERROR_FILE_NOT_FOUND: u32 = 2;
pub const ERROR_PATH_NOT_FOUND: u32 = 3;
pub const ERROR_ACCESS_DENIED: u32 = 5;
pub const ERROR_WRITE_PROTECT: u32 = 19;
pub const ERROR_NOT_SUPPORTED: u32 = 50;
pub const ERROR_BUSY: u32 = 170;
pub const ERROR_INVALID_HANDLE: u32 = 6;
pub const ERROR_INVALID_ACCESS: u32 = 12;
pub const ERROR_NOT_ENOUGH_MEMORY: u32 = 8;
pub const ERROR_INVALID_DRIVE: u32 = 15;
pub const ERROR_INVALID_FUNCTION: u32 = 1;
/// A failure without a code of its own (bseerr.h): the system message
/// bus's error a callee answered (ADR-0166).
pub const ERROR_GEN_FAILURE: u32 = 31;
/// A name in use (bseerr.h): a bus name owned by another (ADR-0166).
pub const ERROR_DUP_NAME: u32 = 52;
pub const ERROR_NEGATIVE_SEEK: u32 = 131;
/// `DosSetFileLocks`: another handle holds the range, or there is nothing
/// to lock or unlock.
pub const ERROR_LOCK_VIOLATION: u32 = 33;
/// `DosDupHandle` into a number that is no open handle's.
pub const ERROR_INVALID_TARGET_HANDLE: u32 = 114;
/// A buffer passed to a `DosSet*Info` call is too short for its level.
pub const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
pub const ERROR_ATOMIC_LOCK_NOT_SUPPORTED: u32 = 174;
/// A seek (or a positioned read or write) on a pipe or device.
pub const ERROR_SEEK_ON_DEVICE: u32 = 132;
pub const ERROR_BUFFER_OVERFLOW: u32 = 111;
/// DosSetVerify with a flag other than 0 or 1 (bseerr.h).
pub const ERROR_INVALID_VERIFY_SWITCH: u32 = 118;
/// An EA name or list a program passed is not well formed (Open Watcom's
/// bseerr.h).
pub const ERROR_INVALID_EA_NAME: u32 = 254;

/// `DosFindFirst`'s attributes: the bits an entry may have, and how far
/// above them the same bits say what it must have. The others are reserved.
pub const FIND_MAY_HAVE: u32 = 0x37;
pub const MUST_HAVE_SHIFT: u32 = 8;
/// `DosFSCtl`: how the request finds its file system, and the largest sizes
/// of extended attributes, the one function there is (an `EASIZEBUF`).
pub const FSCTL_HANDLE: u32 = 1;
pub const FSCTL_PATHNAME: u32 = 2;
pub const FSCTL_FSDNAME: u32 = 3;
pub const FSCTL_MAX_EASIZE: u32 = 2;
pub const ERROR_INVALID_FSD_NAME: u32 = 252;
/// `DosSetPathInfo`'s one option.
pub const DSPI_WRTTHRU: u32 = 0x10;
pub const ERROR_EA_LIST_INCONSISTENT: u32 = 255;
/// `DosFindFirst` / `DosFindNext` at `FIL_QUERYEASFROMLIST`: the first
/// entry's EAs did not fit, so it came at level 2 (Open Watcom's bseerr.h).
pub const ERROR_EAS_DIDNT_FIT: u32 = 275;
pub const ERROR_INVALID_LEVEL: u32 = 124;
pub const ERROR_NO_MORE_FILES: u32 = 18;
pub const ERROR_LABEL_TOO_LONG: u32 = 154;
/// `DosQueryFSInfo` / `DosSetFSInfo` levels.
pub const FSIL_ALLOC: u32 = 1;
pub const FSIL_VOLSER: u32 = 2;
/// `FSQBUFFER2.iType` of a local drive (`DosQueryFSAttach`).
pub const FSAT_LOCALDRV: u16 = 3;
/// `FSQBUFFER2.iType` of a character device.
pub const FSAT_CHARDEV: u16 = 1;
/// `DosQueryFSAttach` levels: the drive or device named, the
/// `ulOrdinal`-th device, the `ulOrdinal`-th drive.
pub const FSAIL_QUERYNAME: u32 = 1;
pub const FSAIL_DEVNUMBER: u32 = 2;
pub const FSAIL_DRVNUMBER: u32 = 3;
/// An index past the end of a list (`DosQueryFSAttach`).
pub const ERROR_NO_MORE_ITEMS: u32 = 259;
pub const ERROR_MOD_NOT_FOUND: u32 = 126;
pub const ERROR_PROC_NOT_FOUND: u32 = 127;
/// "The ordinal is not valid": a program needs a call its module lacks.
pub const ERROR_BAD_PATHNAME: u32 = 161;
pub const ERROR_INVALID_SEGMENT_NUMBER: u32 = 180;
pub const ERROR_INVALID_ORDINAL: u32 = 182;
pub const ERROR_INVALID_MODULETYPE: u32 = 190;
pub const ERROR_INVALID_EXE_SIGNATURE: u32 = 191;
pub const ERROR_EXE_MARKED_INVALID: u32 = 192;
pub const ERROR_FILENAME_EXCED_RANGE: u32 = 206;
/// A module that is no executable of the kind asked for: a damaged one,
/// or a DLL of the other width (a WE DLL in a 32-bit process, an LX DLL in
/// a WE one, ADR-0198).
pub const ERROR_BAD_EXE_FORMAT: u32 = 193;
/// A DLL that takes FS for another thing than the process (Warpine's own
/// use of it, unverified: ADR-0248).
pub const ERROR_BAD_DYNALINK: u32 = 213;
pub const ERROR_ENVVAR_NOT_FOUND: u32 = 203;
pub const ERROR_INIT_ROUTINE_FAILED: u32 = 295;
/// `DosWriteQueue`: the queue holds as much as it may (bseerr.h).
pub const ERROR_QUE_NO_MEMORY: u32 = 334;
/// The queue errors of `<bseerr.h>`.
pub const ERROR_QUE_DUPLICATE: u32 = 332;
/// A queue another process owns: only its owner reads, peeks or purges it.
pub const ERROR_QUE_PROC_NOT_OWNED: u32 = 330;
pub const ERROR_QUE_ELEMENT_NOT_EXIST: u32 = 333;
pub const ERROR_QUE_INVALID_NAME: u32 = 335;
pub const ERROR_QUE_INVALID_HANDLE: u32 = 337;
/// `DosPeekQueue`: the element given was the last one.
pub const ERROR_QUE_PREV_AT_END: u32 = 340;
pub const ERROR_QUE_EMPTY: u32 = 342;
pub const ERROR_QUE_NAME_NOT_EXIST: u32 = 343;
/// `DosReadQueue`, `DosPeekQueue`: neither DCWW_WAIT nor DCWW_NOWAIT.
pub const ERROR_QUE_INVALID_WAIT: u32 = 433;
/// `DosCreateQueue`'s orders (`<bsedos.h>`): first in first out, last in
/// first out, by priority (0-15, highest first).
pub const QUE_FIFO: u32 = 0;
pub const QUE_LIFO: u32 = 1;
pub const QUE_PRIORITY: u32 = 2;
/// The bits that hold the order.
pub const QUE_ORDER: u32 = 3;
/// Convert the addresses 16-bit programs write; there are none.
pub const QUE_CONVERT_ADDRESS: u32 = 4;
/// The highest priority of an element.
pub const MAX_QUEUE_PRIORITY: u32 = 15;
/// The prefix a queue's name has.
pub const QUEUE_NAME_PREFIX: &str = "\\QUEUES\\";
pub const ERROR_INVALID_PARAMETER:    u32 = 87;
/// `DosSetDateTime`: a date or time field out of range (`<bseerr.h>`).
pub const ERROR_TS_DATETIME:          u32 = 327;
/// Size of the OS/2 `DATETIME` structure (`<bsedos.h>`).
pub const DATETIME_SIZE:              u32 = 12;
/// `DosQueryFileInfo` / `DosSetFileInfo` levels (`<bsedos.h>`).
pub const FIL_STANDARD:               u32 = 1;
pub const FIL_QUERYEASIZE:            u32 = 2;
pub const FIL_QUERYEASFROMLIST:       u32 = 3;
pub const FIL_QUERYFULLNAME:          u32 = 5;
/// The 64-bit levels (`FILESTATUS3L` / `4L`, `FILEFINDBUF3L` / `4L`).
pub const FIL_STANDARDL:              u32 = 11;
pub const FIL_QUERYEASIZEL:           u32 = 12;
pub const FIL_QUERYEASFROMLISTL:      u32 = 13;
/// Size of the OS/2 `FILESTATUS3L` structure (`<bsedos.h>`).
pub const FILESTATUS3L_SIZE:          u32 = 32;
/// The `EAOP2` structure (`<bsedos.h>`): its size and the offsets of
/// `fpFEA2List` and `oError`.
pub const EAOP2_SIZE:                 u32 = 12;
pub const EAOP2_FEA2LIST:             u32 = 4;
pub const EAOP2_ERROR:                u32 = 8;
/// `DosListIO` modes and commands, and its entries' sizes (`<bsedos.h>`).
pub const LISTIO_ORDERED:             u32 = 1;
pub const LISTIO_UNORDERED:           u32 = 2;
pub const LISTIO_READ:                u32 = 4;
pub const LISTIO_WRITE:               u32 = 8;
pub const LISTIO_SIZE:                u32 = 52;
pub const LISTIOL_SIZE:               u32 = 56;
/// The most entries one `DosListIO` call takes (Warpine's bound).
pub const MAX_LISTIO_ENTRIES:         u32 = 4096;
/// `DosEnumAttribute` reference types (`<bsedos.h>`).
pub const ENUMEA_REFTYPE_FHANDLE:     u32 = 0;
pub const ENUMEA_REFTYPE_PATH:        u32 = 1;
/// Size of the OS/2 `FILESTATUS3` structure (`<bsedos.h>`).
pub const FILESTATUS3_SIZE:           u32 = 24;
pub const ERROR_INVALID_CODE_PAGE:    u32 = 472;
/// `DosQueryCp`: the buffer holds no code page (Open Watcom `bseerr.h`).
pub const ERROR_CPLIST_TOO_SMALL:     u32 = 473;
/// An NLS table did not fit the caller's buffer (`<bseerr.h>`).
pub const ERROR_NLS_TABLE_TRUNCATED:  u32 = 399;
/// An NLS call's `COUNTRYCODE` names no country Warpine has formats of.
pub const ERROR_NLS_NO_CTRY_CODE:     u32 = 398;
/// An NLS call's `COUNTRYCODE` names no code page Warpine has.
pub const ERROR_CODE_PAGE_NOT_FOUND:  u32 = 476;

// ── VIO error codes ───────────────────────────────────────────────────────────
pub const ERROR_VIO_ROW: u32 = 358; // Row parameter out of range
pub const ERROR_VIO_COL: u32 = 359; // Column parameter out of range
pub const ERROR_VIO_INVALID_PARMS: u32 = 421; // <bseerr.h>
// The VIO and KBD errors of the calls in `vio_text.rs` (<bseerr.h>).
pub const ERROR_VIO_MODE: u32 = 355;
pub const ERROR_VIO_WIDTH: u32 = 356;
pub const ERROR_VIO_WAIT_FLAG: u32 = 366;
pub const ERROR_VIO_UNLOCK: u32 = 367;
pub const ERROR_VIO_SMG_ONLY: u32 = 402;
/// Replacing VIO calls is refused (ADR-0220).
pub const ERROR_VIO_REGISTER: u32 = 426;
pub const ERROR_VIO_DEREGISTER: u32 = 404;
pub const ERROR_VIO_NO_POPUP: u32 = 405;
pub const ERROR_VIO_EXISTING_POPUP: u32 = 406;
/// An open pop-up refuses the call; a detached process has no screen.
pub const ERROR_VIO_ILLEGAL_DURING_POPUP: u32 = 430;
pub const ERROR_VIO_DETACHED: u32 = 465;
pub const ERROR_VIO_LOCK: u32 = 434;
pub const ERROR_VIO_INVALID_HANDLE: u32 = 436;
/// `VioAssociate` / `VioDestroyPS`: the presentation space or device
/// context is associated already (Control Program Reference).
pub const ERROR_VIO_ASSOCIATED_DC: u32 = 499;
pub const ERROR_VIO_INVALID_LENGTH: u32 = 438;
pub const ERROR_VIO_FONT: u32 = 467; // <bseerr.h>: no font of the cell size
/// `VIOFONTINFO.type` (`bsesub.h`): the current font, the screen's own.
pub const VGFI_GETCURFONT: u16 = 0;
pub const VGFI_GETROMFONT: u16 = 1;
pub const ERROR_VIO_TRANSPARENT_POPUP: u32 = 483;
pub const ERROR_VIO_BAD_CP: u32 = 469;
// The full-screen protocol's errors (<bseerr.h>) and flags (<bsesub.h>).
pub const ERROR_VIO_FUNCTION_OWNED: u32 = 422;
pub const ERROR_VIO_RETURN: u32 = 423;
pub const ERROR_VIO_NO_MODE_THREAD: u32 = 427;
pub const ERROR_VIO_NO_SAVE_RESTORE_THD: u32 = 428;
pub const VSRWI_SAVEANDREDRAW: u32 = 0;
pub const VSRWI_REDRAW: u32 = 1;
pub const VSRWN_SAVE: u32 = 0;
pub const VSRWN_REDRAW: u32 = 1;
pub const UNDOI_GETOWNER: u32 = 0;
pub const UNDOI_RELEASEOWNER: u32 = 1;
pub const UNDOK_ERRORCODE: u32 = 0;
pub const UNDOK_TERMINATE: u32 = 1;
pub const VMWR_POPUP: u32 = 0;
pub const VMWN_POPUP: u32 = 0;
/// `VioModeUndo`'s reserved word is not 0 (<bseerr.h>).
pub const ERROR_VIO_BAD_RESERVE: u32 = 486;
/// The call needs a full-screen session (`VioGetPhysBuf`, <bseerr.h>).
pub const ERROR_VIO_EXTENDED_SG: u32 = 494;
pub const ERROR_KBD_PARAMETER: u32 = 373;
pub const ERROR_KBD_INVALID_IOWAIT: u32 = 375;
pub const ERROR_KBD_INVALID_LENGTH: u32 = 376;
pub const ERROR_KBD_INVALID_ECHO_MASK: u32 = 377;
pub const ERROR_KBD_INVALID_INPUT_MASK: u32 = 378;
/// Replacing KBD calls is refused (ADR-0220).
pub const ERROR_KBD_REGISTER: u32 = 410;
pub const ERROR_KBD_DEREGISTER: u32 = 411;
pub const ERROR_KBD_INVALID_HANDLE: u32 = 439;
pub const ERROR_KBD_NO_MORE_HANDLE: u32 = 440;
/// The keyboard is bound to another handle, or to one already
/// (`KbdGetFocus`).
pub const ERROR_KBD_FOCUS_REQUIRED: u32 = 445;
pub const ERROR_KBD_FOCUS_ALREADY_ACTIVE: u32 = 446;
/// A detached process has no keyboard.
pub const ERROR_KBD_DETACHED: u32 = 464;
pub const ERROR_KBD_INVALID_CODEPAGE: u32 = 448;
/// `VioSetAnsi` / `VioGetAnsi` states (`<bsesub.h>`).
pub const ANSI_ON: u16 = 1;
pub const ANSI_OFF: u16 = 0;

// ── KBDCALLS wait flags (`<bsesub.h>`) ───────────────────────────────────────
pub const IO_WAIT: u32 = 0;
pub const IO_NOWAIT: u32 = 1;
/// `<bseerr.h>`: returned by a keyboard read that ends the process at the
/// end of piped input (the guest normally never sees it).
pub const ERROR_KBD_NO_DEVICE: u32 = 374;
/// Exit code of a process whose waiting `KbdCharIn` / `KbdStringIn` found
/// the end of a piped (non-terminal) standard input: Warpine's own choice,
/// the same as the built-in CMD.EXE at end of input.
pub const EXIT_CODE_KBD_END_OF_INPUT: i32 = 0;

// ── DosQueryHType handle types (`<bsedos.h>`) ────────────────────────────────
pub const HANDTYPE_FILE: u32 = 0x0000;
pub const HANDTYPE_DEVICE: u32 = 0x0001;
pub const HANDTYPE_PIPE: u32 = 0x0002;
/// Device attribute word of the console reported by `DosQueryHType`:
/// bit 0 = standard input device, bit 1 = standard output device.
pub const CONSOLE_DEVICE_ATTR: u32 = 0x0003;
/// Device attribute word of the NUL device: bit 2 (`DEV_NUL` in the
/// physical device driver header's attribute word).
pub const NUL_DEVICE_ATTR: u32 = 0x0004;
/// The standard output handle.
pub const STDOUT_HANDLE: u32 = 1;
pub const STDERR_HANDLE: u32 = 2;
/// `DosDupHandle` new-handle value asking for a fresh handle.
pub const NEW_HANDLE_REQUEST: u32 = 0xFFFF_FFFF;

// ── Pipes, handle states and shared memory (`<bsedos.h>`, `<bsememf.h>`,
//    `<bseerr.h>`) ─────────────────────────────────────────────────────────────
pub const ERROR_BAD_ENVIRONMENT: u32 = 10;
pub const ERROR_BAD_FORMAT: u32 = 11;
pub const ERROR_INTERRUPT: u32 = 95;
pub const ERROR_BROKEN_PIPE: u32 = 109;
/// The other end closed without reading all that was sent to it.
pub const ERROR_DISCARDED: u32 = 157;
pub const ERROR_SEM_TIMEOUT: u32 = 121;
pub const ERROR_ALREADY_EXISTS: u32 = 183;
pub const ERROR_BAD_PIPE: u32 = 230;
pub const ERROR_PIPE_BUSY: u32 = 231;
pub const ERROR_NO_DATA: u32 = 232;
pub const ERROR_PIPE_NOT_CONNECTED: u32 = 233;
pub const ERROR_MORE_DATA: u32 = 234;
pub const ERROR_INVALID_PROCID: u32 = 303;
/// `DosWaitChild`: no child process to wait for (`<bseerr.h>`).
pub const ERROR_WAIT_NO_CHILDREN: u32 = 128;
/// `DosWaitChild` with `DCWW_NOWAIT`: a child is still running.
pub const ERROR_CHILD_NOT_COMPLETE: u32 = 129;
pub const ERROR_INVALID_ADDRESS: u32 = 487;
/// A device or file could not be opened.
pub const ERROR_OPEN_FAILED: u32 = 110;

/// `DosOpen` / `DosQueryFHState` access and flag bits.
pub const OPEN_ACCESS_READONLY: u32 = 0x0000;
pub const OPEN_ACCESS_WRITEONLY: u32 = 0x0001;
pub const OPEN_ACCESS_READWRITE: u32 = 0x0002;
/// The access-mode bits of an open mode (bits 0–2).
pub const OPEN_ACCESS_MASK: u32 = 0x0007;
pub const OPEN_SHARE_DENYNONE: u32 = 0x0040;
pub const OPEN_FLAGS_NOINHERIT: u32 = 0x0080;
pub const OPEN_FLAGS_NO_CACHE: u32 = 0x1000;
pub const OPEN_FLAGS_FAIL_ON_ERROR: u32 = 0x2000;
pub const OPEN_FLAGS_WRITE_THROUGH: u32 = 0x4000;
/// A whole drive opened, not a file.
pub const OPEN_FLAGS_DASD: u32 = 0x8000;
/// `DosProtectOpen`: only the `DosProtect*` calls, with the handle's lock
/// ID, reach the file.
pub const OPEN_FLAGS_PROTECTED_HANDLE: u32 = 0x4000_0000;
/// Reserved in `DosOpen`'s mode: bits 3, 11 and 16 on.
pub const OPEN_MODE_RESERVED: u32 = 0xFFFF_0808;
/// What `DosSetFHState` may set; any other bit fails it.
pub const FH_STATE_SETTABLE: u32 = OPEN_FLAGS_NOINHERIT | OPEN_FLAGS_FAIL_ON_ERROR | OPEN_FLAGS_WRITE_THROUGH | OPEN_FLAGS_NO_CACHE;
/// The bits of a handle's state a child process does not inherit with the
/// handle (Control Program Reference, `DosOpen` and `DosSetFHState`).
pub const FH_STATE_NOT_INHERITED: u32 = FH_STATE_SETTABLE | OPEN_FLAGS_DASD;
/// `DosCopy`: replace an existing target.
pub const DCPY_EXISTING: u32 = 0x01;
/// `DosCopy`: append to an existing target.
pub const DCPY_APPEND: u32 = 0x02;
/// `DosCopy`: what becomes of EAs a target drive cannot keep (every drive
/// that can be written keeps them).
pub const DCPY_FAILEAS: u32 = 0x04;
/// The longest path with its NUL (`CCHMAXPATH`, bsedos.h).
pub const MAX_PATH_BYTES: usize = 260;
/// Reserved in `DosOpen`'s file attributes: all but read-only, hidden,
/// system, directory and archive.
pub const OPEN_ATTRIBUTES_RESERVED: u32 = !0x37;
/// `DosOpen` action: the file (pipe) existed.
pub const FILE_EXISTED: u32 = 1;
/// `DosOpen` action: the file was created.
pub const FILE_CREATED: u32 = 2;

/// `DosExecPgm` execution flags.
pub const EXEC_SYNC: u32 = 0;
pub const EXEC_ASYNC: u32 = 1;
pub const EXEC_ASYNCRESULT: u32 = 2;
pub const EXEC_BACKGROUND: u32 = 4;

/// `DosWaitChild` actions (its options are `threads::DCWW_*`).
pub const DCWA_PROCESS: u32 = 0;
pub const DCWA_PROCESSTREE: u32 = 1;

/// Named-pipe states (`DosPeekNPipe`).
pub const NP_STATE_DISCONNECTED: u32 = 1;
pub const NP_STATE_LISTENING: u32 = 2;
pub const NP_STATE_CONNECTED: u32 = 3;
pub const NP_STATE_CLOSING: u32 = 4;
/// `DosCreateNPipe` open mode.
pub const NP_ACCESS_INBOUND: u32 = 0x0000;
pub const NP_ACCESS_OUTBOUND: u32 = 0x0001;
pub const NP_ACCESS_DUPLEX: u32 = 0x0002;
pub const NP_NOINHERIT: u32 = 0x0080;
pub const NP_NOWRITEBEHIND: u32 = 0x4000;
/// `DosCreateNPipe` pipe mode / `DosQueryNPHState` / `DosSetNPHState` state.
pub const NP_READMODE_MESSAGE: u32 = 0x0100;
pub const NP_TYPE_MESSAGE: u32 = 0x0400;
pub const NP_END_SERVER: u32 = 0x4000;
pub const NP_NOWAIT: u32 = 0x8000;
pub const NP_UNLIMITED_INSTANCES: u32 = 0x00FF;
pub const NP_ICOUNT: u32 = 0x00FF;
/// `DosWaitNPipe` timeouts: the pipe's default, forever.
pub const NP_DEFAULT_WAIT: u32 = 0;
pub const NP_INDEFINITE_WAIT: u32 = 0xFFFF_FFFF;
/// `PIPESEMSTATE.fStatus` (`DosQueryNPipeSemState`, `<bsedos.h>`): end of
/// the records, data to read, space to write, the pipe closed.
pub const NPSS_EOI: u8 = 0;
pub const NPSS_RDATA: u8 = 1;
pub const NPSS_WSPACE: u8 = 2;
pub const NPSS_CLOSE: u8 = 3;
/// `PIPESEMSTATE.fFlag`: a thread waits at the other end of the pipe.
pub const NPSS_WAIT: u8 = 0x01;
/// `sizeof(PIPESEMSTATE)`: two BYTEs and two USHORTs.
pub const PIPESEMSTATE_SIZE: u32 = 6;

/// Memory flags (`bsememf.h`): `DosAllocMem`, `DosSetMem`, `DosQueryMem`,
/// `DosAllocSharedMem` / `DosGiveSharedMem`.
pub const PAG_READ: u32 = 0x0001;
pub const PAG_WRITE: u32 = 0x0002;
pub const PAG_EXECUTE: u32 = 0x0004;
pub const PAG_GUARD: u32 = 0x0008;
pub const PAG_COMMIT: u32 = 0x0010;
pub const PAG_DECOMMIT: u32 = 0x0020;
pub const PAG_DEFAULT: u32 = 0x0400;
pub const PAG_SHARED: u32 = 0x2000;
pub const PAG_FREE: u32 = 0x4000;
pub const PAG_BASE: u32 = 0x0001_0000;
/// The access bits (`fPERM`).
pub const FPERM: u32 = PAG_EXECUTE | PAG_READ | PAG_WRITE;
pub const OBJ_TILE: u32 = 0x0040;
pub const OBJ_GETTABLE: u32 = 0x0100;
pub const OBJ_GIVEABLE: u32 = 0x0200;
pub const OBJ_ANY: u32 = 0x0400;
/// `DosAllocMem` in a WE program: the block from the reservation area and
/// nowhere else (`os2/warpine.h`, ADR-0213 addendum; Warpine's own bit).
pub const WRP_OBJ_AREA: u32 = 0x4000_0000;

// ── MOUCALLS error codes (<bseerr.h>) ────────────────────────────────────────
pub const ERROR_MOUSE_NO_DEVICE: u32 = 385;
pub const ERROR_MOUSE_INV_HANDLE: u32 = 386;
pub const ERROR_MOUSE_INV_PARMS: u32 = 387;
/// `MouOpen`: no pointer draw driver of the name given.
pub const ERROR_MOUSE_INV_MODULE_PT: u32 = 390;
pub const ERROR_MOUSE_INV_MASK: u32 = 392;
/// A detached process has no mouse (`<bseerr.h>` ERROR_MOU_DETACHED).
pub const ERROR_MOU_DETACHED: u32 = 466;
pub const ERROR_MOUSE_SMG_ONLY: u32 = 412;
pub const ERROR_MOUSE_INVALID_ASCIIZ: u32 = 413;
pub const ERROR_MOUSE_INVALID_MASK: u32 = 414;
pub const ERROR_MOUSE_REGISTER: u32 = 415;
pub const ERROR_MOUSE_DEREGISTER: u32 = 416;

// ── MOUCALLS flags (<bsesub.h>, INCL_MOU) ────────────────────────────────────
/// `MouReadEventQue` read types.
pub const MOU_NOWAIT: u16 = 0;
pub const MOU_WAIT: u16 = 1;
/// `MOUEVENTINFO::fs` state bits; the same bits form the event mask.
pub const MOUSE_MOTION: u16 = 0x0001;
pub const MOUSE_MOTION_WITH_BN1_DOWN: u16 = 0x0002;
pub const MOUSE_BN1_DOWN: u16 = 0x0004;
pub const MOUSE_MOTION_WITH_BN2_DOWN: u16 = 0x0008;
pub const MOUSE_BN2_DOWN: u16 = 0x0010;
pub const MOUSE_MOTION_WITH_BN3_DOWN: u16 = 0x0020;
pub const MOUSE_BN3_DOWN: u16 = 0x0040;
/// `MouGetDevStatus` / `MouSetDevStatus` flags.
pub const MOUSE_QUEUEBUSY: u16 = 0x0001;
pub const MOUSE_BLOCKREAD: u16 = 0x0002;
pub const MOUSE_FLUSH: u16 = 0x0004;
pub const MOUSE_UNSUPPORTED_MODE: u16 = 0x0008;
pub const MOUSE_DISABLED: u16 = 0x0100;
pub const MOUSE_MICKEYS: u16 = 0x0200;

// ── WC_* built-in window class atoms ─────────────────────────────────────────
// These are the numeric atom values passed as the pszClass pointer to
// WinCreateWindow when creating built-in PM controls (OS/2 pmwin.h).
// OS/2 built-in window-class atoms.  PM encodes them as MAKEINTATOM(n)
// = 0xFFFF0000 | n, following the same pattern as Win16 class atoms.
pub const WC_FRAME_ATOM:      u32 = 0xFFFF_0001;
pub const WC_COMBOBOX_ATOM:   u32 = 0xFFFF_0002;
pub const WC_BUTTON_ATOM:     u32 = 0xFFFF_0003;
pub const WC_MENU_ATOM:       u32 = 0xFFFF_0004;
pub const WC_STATIC_ATOM:     u32 = 0xFFFF_0005;
pub const WC_ENTRYFIELD_ATOM: u32 = 0xFFFF_0006;
pub const WC_LISTBOX_ATOM:    u32 = 0xFFFF_0007;
pub const WC_SCROLLBAR_ATOM:  u32 = 0xFFFF_0008;
pub const WC_TITLEBAR_ATOM:   u32 = 0xFFFF_0009;
pub const WC_MLE_ATOM:        u32 = 0xFFFF_000A;
pub const WC_SPINBUTTON_ATOM: u32 = 0xFFFF_0020;
pub const WC_CONTAINER_ATOM:  u32 = 0xFFFF_0025;
pub const WC_NOTEBOOK_ATOM:   u32 = 0xFFFF_0028;
pub const WC_SLIDER_ATOM:     u32 = 0xFFFF_0026;
pub const WC_VALUESET_ATOM:   u32 = 0xFFFF_0027;
pub const WC_CIRCULARSLIDER_ATOM: u32 = 0xFFFF_0041;

/// Height of the PM menu bar in pixels (OS/2-space units).
/// The menu bar's height: 20 pels times the session's text scale
/// (ADR-0159 step 3), so the system font fits.
pub fn menu_bar_height() -> i16 {
    crate::gui::font::text_scaled(20) as i16
}
/// Left inset of the first top-level menu item inside the menu bar (pixels).
pub const MENU_BAR_ITEM_INSET: i32 = 2;
/// Horizontal padding added to a top-level item's label width (pixels),
/// half on each side: room inside the selection's sunken frame, as in OS/2
/// Warp 3 (text about 7 pels in from the frame).
pub const MENU_BAR_ITEM_PAD: i32 = 14;
/// Pels of the menu's colour below a pull-down's or pop-up menu's last
/// row, above its bottom edge, as OS/2 Warp 3 leaves them, so a selected
/// last row keeps its lit frame edge clear of the border.
pub const MENU_BOTTOM_PAD: i32 = 2;
/// Width of a pull-down menu (pixels).
pub const MENU_DROPDOWN_W: i32 = 120;
/// Height of one pull-down menu row (pixels).
pub const MENU_DROPDOWN_ITEM_H: i32 = 16;

// Dialog and menu message constants
pub const WM_INITDLG:    u32 = 0x003B; // First message to a dialog box
pub const WM_INITMENU:   u32 = 0x0033; // Sent before a menu is displayed
pub const WM_MENUSELECT: u32 = 0x0034; // Menu item selected (non-activating)
pub const WM_MENUEND:    u32 = 0x0035; // Menu dismissed

// Dialog result IDs returned by WinDlgBox / WinProcessDlg
pub const DID_OK:     u32 = 1;         // OK button
pub const DID_CANCEL: u32 = 2;         // Cancel button
pub const DID_ERROR:  u32 = 0xFFFF;    // Error return
/// Largest DLGTEMPLATE read from a resource (`cbTemplate` is a USHORT).
pub const MAX_DLG_TEMPLATE: usize = 0x1_0000;

// ── MIS_* menu item style flags (afStyle in MENUITEM) ───────────────────────
// Values match OS/2 Warp 4 Toolkit <pmwin.h> exactly.
/// Keyboard menu mode of a menu (`pm_menubar.rs`): mp1 = fShowSubmenu,
/// mp2 = fResumeMenu.
pub const MM_STARTMENUMODE: u32 = 0x0185;
/// Leave menu mode: mp1 = fDismiss.
pub const MM_ENDMENUMODE:   u32 = 0x0186;
/// Menu item messages (`pm_menuitems.rs`).
pub const MM_INSERTITEM:          u32 = 0x0180;
pub const MM_DELETEITEM:          u32 = 0x0181;
pub const MM_QUERYITEM:           u32 = 0x0182;
pub const MM_QUERYITEMCOUNT:      u32 = 0x0184;
pub const MM_REMOVEITEM:          u32 = 0x0188;
pub const MM_QUERYITEMTEXT:       u32 = 0x018b;
pub const MM_QUERYITEMTEXTLENGTH: u32 = 0x018c;
pub const MM_SETITEMTEXT:         u32 = 0x018e;
pub const MM_ITEMPOSITIONFROMID:  u32 = 0x018f;
pub const MM_ITEMIDFROMPOSITION:  u32 = 0x0190;
pub const MM_QUERYITEMATTR:       u32 = 0x0191;
pub const MM_SETITEMATTR:         u32 = 0x0192;
pub const MM_ISITEMVALID:         u32 = 0x0193;
pub const MM_SETITEM:             u32 = 0x0183;
pub const MM_SELECTITEM:          u32 = 0x0189;
pub const MM_QUERYSELITEMID:      u32 = 0x018a;
pub const MM_SETITEMHANDLE:       u32 = 0x018d;
pub const MM_QUERYITEMRECT:       u32 = 0x0194;
pub const MM_QUERYDEFAULTITEMID:  u32 = 0x0431;
pub const MM_SETDEFAULTITEMID:    u32 = 0x0432;
/// A menu window's style: the menu bar, and a conditional cascade menu.
pub const MS_ACTIONBAR:          u32 = 0x0001;
pub const MS_CONDITIONALCASCADE: u32 = 0x0040;
pub const MIS_TEXT:            u16 = 0x0001;
pub const MIS_BITMAP:          u16 = 0x0002;
pub const MIS_SEPARATOR:       u16 = 0x0004;
pub const MIS_OWNERDRAW:       u16 = 0x0008;
pub const MIS_SUBMENU:         u16 = 0x0010;
pub const MIS_MULTMENU:        u16 = 0x0020;
pub const MIS_SYSCOMMAND:      u16 = 0x0040;
pub const MIS_HELP:            u16 = 0x0080;
pub const MIS_STATIC:          u16 = 0x0100;
pub const MIS_BUTTONSEPARATOR: u16 = 0x0200;
pub const MIS_BREAK:           u16 = 0x0400;
pub const MIS_BREAKSEPARATOR:  u16 = 0x0800;
pub const MIS_GROUP:           u16 = 0x1000;
pub const MIS_SINGLE:          u16 = 0x2000;
/// Binary resource end-of-level marker: bit 15 of afStyle.
/// Present in some hand-built templates; wrc uses count-based format instead.
pub const MIS_END:             u16 = 0x8000;

// ── MIA_* menu item attribute flags (afAttribute in MENUITEM) ────────────────
pub const MIA_NODISMISS: u16 = 0x0020;
pub const MIA_FRAMED:    u16 = 0x1000;
pub const MIA_CHECKED:   u16 = 0x2000;
pub const MIA_DISABLED:  u16 = 0x4000;
pub const MIA_HILITED:   u16 = 0x8000;

// WM_SYSCOMMAND (0x0021) — system command sent by frame chrome to the frame.
// mp1 = SC_* command code, mp2 = unused.
pub const WM_SYSCOMMAND: u32 = 0x0021;

// SC_* system command codes (sent in mp1 of WM_SYSCOMMAND).
pub const SC_SIZE:     u32 = 0x8000; // size the window with the keyboard
pub const SC_MOVE:     u32 = 0x8001; // move the window with the keyboard
pub const SC_CLOSE:    u32 = 0x8004; // close the window
pub const SC_MINIMIZE: u32 = 0x8002; // minimize the window
pub const SC_MAXIMIZE: u32 = 0x8003; // maximize the window
pub const SC_RESTORE:  u32 = 0x8008; // restore from min/max
pub const SC_HIDE:     u32 = 0x802A; // hide the frame window
pub const SC_APPMENU:  u32 = 0x8006; // menu mode on the menu bar (MM_STARTMENUMODE to FID_MENU)
pub const SC_SYSMENU:  u32 = 0x8007; // open the system menu (MM_STARTMENUMODE to FID_SYSMENU)
pub const SC_TASKMANAGER: u32 = 0x8011; // activate the window list (task list)
/// Identity of a frame's system menu (`<pmwin.h>`).
pub const FID_SYSMENU: u32 = 0x8002;

// WinTrackRect / WM_TRACKFRAME tracking flags (`TRACKINFO.fs`, `<pmwin.h>`):
// which edges of the rectangle move.
pub const TF_LEFT:   u32 = 0x0001;
pub const TF_TOP:    u32 = 0x0002;
pub const TF_RIGHT:  u32 = 0x0004;
pub const TF_BOTTOM: u32 = 0x0008;
pub const TF_MOVE:   u32 = 0x000F;
pub const TF_SETPOINTERPOS:  u32 = 0x0010;
pub const TF_GRID:           u32 = 0x0020;
pub const TF_STANDARD:       u32 = 0x0040;
pub const TF_ALLINBOUNDARY:  u32 = 0x0080;
pub const TF_VALIDATETRACKRECT: u32 = 0x0100;
pub const TF_PARTINBOUNDARY: u32 = 0x0200;

// WinPopupMenu options (`<pmwin.h>`).
pub const PU_POSITIONONITEM: u32 = 0x0001;
pub const PU_HCONSTRAIN:     u32 = 0x0002;
pub const PU_VCONSTRAIN:     u32 = 0x0004;
pub const PU_NONE:           u32 = 0x0000;
pub const PU_MOUSEBUTTON1DOWN: u32 = 0x0008;
pub const PU_MOUSEBUTTON2DOWN: u32 = 0x0010;
pub const PU_MOUSEBUTTON3DOWN: u32 = 0x0018;
pub const PU_SELECTITEM:     u32 = 0x0020;
pub const PU_KEYBOARD:       u32 = 0x0200;
/// `WinPopupMenu`: the mouse buttons that work the menu.
pub const PU_MOUSEBUTTON1:   u32 = 0x0040;
pub const PU_MOUSEBUTTON2:   u32 = 0x0080;
pub const PU_MOUSEBUTTON3:   u32 = 0x0100;

// WM_MINMAXFRAME — sent to a frame (passed on to its client) before it is
// minimized, maximized or restored. mp1 = PSWP; a TRUE reply skips the
// default action.
pub const WM_MINMAXFRAME: u32 = 0x0046;
/// Identity of a frame's minimize / maximize buttons (`<pmwin.h>`).
pub const FID_MINMAX: u32 = 0x8004;
/// The title bar frame control (`WC_TITLEBAR`, ADR-0142).
pub const FID_TITLEBAR: u32 = 0x8003;
/// The title bar's highlight (`WC_TITLEBAR`): set (mp1 = TRUE / FALSE), query.
pub const TBM_SETHILITE: u32 = 0x01E3;
pub const TBM_QUERYHILITE: u32 = 0x01E4;

// WM_ACTIVATE (0x000D) — sent to a frame when it gains or loses activation.
// mp1 = fActivate (TRUE = gaining focus, FALSE = losing); mp2 = other frame HWND.
pub const WM_ACTIVATE: u32 = 0x000D;

// WM_CONTROL — notification message from a child control to its owner.
// mp1 = MPFROM2SHORT(usID, usNotifyCode); mp2 = control-specific data.
pub const WM_CONTROL: u32 = 0x0030;

// Button notification codes (high word of WM_CONTROL mp1)
pub const BN_CLICKED: u32 = 1;

// Dialog units → pixels. OS/2 defines one horizontal dialog unit as 1/4 of the
// system font's average character width and one vertical unit as 1/8 of its
// height, so the factors follow the metrics of the PM system font (IBM Plex
// Sans) rather than a fixed cell size.
pub const DLG_UNITS_PER_CHAR_W: i32 = 4;
pub const DLG_UNITS_PER_CHAR_H: i32 = 8;

/// Convert a horizontal dialog-unit value (DLGTEMPLATE x / cx) to pixels.
pub fn dlg_units_to_px_x(du: i16) -> i32 {
    let avg_w = crate::gui::font::metrics(crate::gui::font::FontSpec::system()).avg_char_width;
    (du as i32 * avg_w + DLG_UNITS_PER_CHAR_W / 2).div_euclid(DLG_UNITS_PER_CHAR_W)
}

/// Convert a vertical dialog-unit value (DLGTEMPLATE y / cy) to pixels.
pub fn dlg_units_to_px_y(du: i16) -> i32 {
    let line_h = crate::gui::font::metrics(crate::gui::font::FontSpec::system()).line_height;
    (du as i32 * line_h + DLG_UNITS_PER_CHAR_H / 2).div_euclid(DLG_UNITS_PER_CHAR_H)
}

/// Default size of the virtual PM desktop (pixels).
pub const DESKTOP_DEFAULT_W: u32 = 1024;
pub const DESKTOP_DEFAULT_H: u32 = 768;
/// Default size given to a frame by `WinCreateStdWindow`.
pub const FRAME_DEFAULT_CX: i32 = 640;
pub const FRAME_DEFAULT_CY: i32 = 480;
/// Offset of the first default-positioned frame from the desktop's top-left
/// corner, and the step between successive frames in the cascade.
pub const FRAME_CASCADE_ORIGIN: i32 = 32;
pub const FRAME_CASCADE_STEP: i32 = 24;
/// Number of cascade slots before default positions wrap around.
pub const FRAME_CASCADE_SLOTS: i32 = 8;

/// Size of the virtual PM desktop: `WARPINE_DESKTOP_W` / `WARPINE_DESKTOP_H`
/// when set to a valid number (the host settings' `[desktop] size` sets
/// them, ADR-0225), otherwise 1024×768. The renderer's desktop
/// surface and the values the guest sees (`SV_CXSCREEN` / `SV_CYSCREEN`,
/// default window placement) all come from here so they cannot disagree.
pub fn desktop_size() -> (u32, u32) {
    let var = |name: &str, default: u32| {
        std::env::var(name).ok().and_then(|v| v.parse().ok()).filter(|&v| v > 0).unwrap_or(default)
    };
    (var(crate::settings::DESKTOP_W_ENV, DESKTOP_DEFAULT_W), var(crate::settings::DESKTOP_H_ENV, DESKTOP_DEFAULT_H))
}

/// Default bottom-left position (OS/2 desktop coordinates) of the `n`-th
/// frame created without an explicit position: a cascade stepping down and
/// right from the top-left corner of `area` (the session's work area,
/// `(x, y, cx, cy)`, bottom-left origin; ADR-0192), kept inside it.
pub fn default_frame_pos(n: usize, cx: i32, cy: i32, area: (i32, i32, i32, i32)) -> (i32, i32) {
    let off = FRAME_CASCADE_ORIGIN + (n as i32 % FRAME_CASCADE_SLOTS) * FRAME_CASCADE_STEP;
    let (ax, ay, aw, ah) = area;
    let x = ax + off.min(aw - cx).max(0);
    let y = ay + (ah - cy - off).max(0);
    (x, y)
}

// VDR chrome dimensions, shared by the compositor and WinQuerySysValue.
/// Height of the title bar chrome in desktop pixels.
/// The title bar's height: 20 pels times the session's text scale
/// (ADR-0159 step 3), so the bold system font fits.
pub fn chrome_title_height() -> i32 {
    i32::from(crate::gui::font::text_scaled(20))
}
/// The tallest a title or menu bar grows for its font (Warpine's bound,
/// round eight P1): a font of a larger `PP_FONTNAMESIZE` is drawn no
/// higher than it allows.
pub const MAX_BAR_HEIGHT: i32 = 96;

/// The height of a bar whose text is `text_px` high, `default` with the
/// system font: the same room around the text, at least `default`.
fn bar_height_for(text_px: u16, default: i32) -> i32 {
    let room = default - i32::from(crate::gui::font::FontSpec::system().px);
    (i32::from(text_px) + room).clamp(default, MAX_BAR_HEIGHT.max(default))
}

/// A title bar's height for its text's face of `text_px` (round eight P1:
/// a larger `PP_FONTNAMESIZE` grows the bar; the system font gives
/// [`chrome_title_height`]).
pub fn title_bar_height_for(text_px: u16) -> i32 { bar_height_for(text_px, chrome_title_height()) }

/// A menu bar's height for its items' face of `text_px` (round eight P1;
/// the system font gives [`menu_bar_height`]).
pub fn menu_bar_height_for(text_px: u16) -> i32 { bar_height_for(text_px, i32::from(menu_bar_height())) }

/// The highest text a bar holds: [`MAX_BAR_HEIGHT`] less the room a
/// title bar keeps around its text.
pub fn max_bar_text_px() -> u16 {
    let room = chrome_title_height() - i32::from(crate::gui::font::FontSpec::system().px);
    (MAX_BAR_HEIGHT - room).max(1) as u16
}

/// Width of each title-bar button (close / min / max / system menu).
pub const CHROME_BTN_W: i32 = 16;
/// Offset of the system-menu icon from the frame's left edge.
pub const SYSMENU_ICON_X: i32 = 3;
/// Gap between adjacent title-bar buttons.
pub const CHROME_BTN_GAP: i32 = 2;
/// Right margin before the close button.
pub const CHROME_BTN_MARGIN: i32 = 2;
/// Width of a frame that a title-bar drag keeps on the desktop past its
/// left edge.
pub const FRAME_MIN_VISIBLE_W: i32 = 32;
/// Width of the frame border in desktop pixels (each side).
pub const CHROME_BORDER_W: i32 = 2;
// ── OS/2 Warp 3's colour scheme: the default system colours (ADR-0149) ──
// Measured from a screenshot of OS/2 Warp 3 (Wikipedia's File:Os2-warp-3.png)
// and rounded where the capture is noisy; unverified.
/// The desktop: teal (measured #007E7E).
pub const WARP3_DESKTOP: u32 = 0x0000_8080;
/// The active title bar: dark purple (measured #3E007E), white text.
pub const WARP3_ACTIVE_TITLE: u32 = 0x0040_0080;
/// The inactive title bar: the face grey, its text mid grey.
pub const WARP3_INACTIVE_TITLE: u32 = 0x00CC_CCCC;
pub const WARP3_INACTIVE_TITLE_TEXT: u32 = 0x0080_8080;
/// Dialogs, buttons, menus and other faces (measured #CCCCCC).
pub const WARP3_FACE: u32 = 0x00CC_CCCC;
/// A face while it is pressed.
pub const WARP3_FACE_PRESSED: u32 = 0x00B4_B4B4;

/// Active (focused) title bar colour (Warp 3's purple).
pub const CHROME_TITLE_ACTIVE: u32   = WARP3_ACTIVE_TITLE;
/// Inactive title bar colour (Warp 3's grey).
pub const CHROME_TITLE_INACTIVE: u32 = WARP3_INACTIVE_TITLE;
/// Active title bar text colour.
pub const CHROME_TEXT_COLOR: u32     = 0x00FF_FFFF;
/// Inactive title bar text colour.
pub const CHROME_TEXT_INACTIVE: u32  = WARP3_INACTIVE_TITLE_TEXT;
/// Face colour of raised chrome elements (buttons, sizing border).
pub const CHROME_FACE_COLOR: u32     = 0x00CC_CCCC;
/// Lit (top/left) edge of a raised bevel.
pub const CHROME_LIGHT_COLOR: u32    = 0x00FF_FFFF;
/// Shaded (bottom/right) edge of a raised bevel.
pub const CHROME_SHADOW_COLOR: u32   = 0x0080_8080;
/// Size of a minimized frame (Warpine's own choice): an icon on the
/// desktop, its `MINIMIZED_ICON` × `MINIMIZED_ICON` picture at the top
/// and the frame's title on a line below it.
pub const MINIMIZED_CX: i32 = 96;
pub const MINIMIZED_ICON: i32 = 32;
/// Pels above the picture and between it and the title.
pub const MINIMIZED_PAD: i32 = 3;
/// Two lines of the system font: a long title wraps onto a second line.
pub const MINIMIZED_TEXT_H: i32 = 32;
pub const MINIMIZED_CY: i32 = MINIMIZED_PAD + MINIMIZED_ICON + MINIMIZED_PAD + MINIMIZED_TEXT_H + MINIMIZED_PAD;
/// Gap between minimized frames in the icon area along the bottom of the
/// desktop, and between them and the desktop's edges.
pub const ICON_AREA_GAP: i32 = 4;

/// Width of a frame's border: `CHROME_BORDER_W` with any border style, else 0.
pub fn frame_border_width(frame_flags: u32) -> i32 {
    if frame_flags & (FCF_BORDER | FCF_DLGBORDER | FCF_SIZEBORDER) != 0 { CHROME_BORDER_W } else { 0 }
}

/// Timer id of the system timer that blinks the cursor (`<pmwin.h>`):
/// Warpine posts `WM_TIMER(TID_CURSOR)` to the focused entry field or MLE.
pub const TID_CURSOR: u32 = 0xFFFF;
/// Timer id of the system scroll timer (`<pmwin.h>`): Warpine posts
/// `WM_TIMER(TID_SCROLL)` to an entry field, MLE or list box held with
/// button 1 while the pointer rests outside it, so it keeps scrolling.
pub const TID_SCROLL: u32 = 0xFFFE;
/// How long the caret of a text control stays on, then off (Warpine's own
/// choice): the initial `SV_CURSORRATE`.
pub const CARET_BLINK_MS: u64 = 500;
/// Initial `SV_FIRSTSCROLLRATE` and `SV_SCROLLRATE`: the delay before a held
/// control first repeats and the interval of its repeats (`TID_SCROLL`).
/// TODO(unverified): Warpine's own choice; the PM references give no
/// defaults, and Warpine uses the same timer for text controls scrolling
/// under a held pointer, spin buttons and sliders, not only scroll bars.
pub const DRAG_SCROLL_MS: u64 = 100;

// ── Scroll bars (WC_SCROLLBAR, <pmwin.h> INCL_WINSCROLLBARS) ──────────────
/// Scroll-bar notifications to the owner: mp1 = MPFROMSHORT(id),
/// mp2 = MPFROM2SHORT(slider position, SB_* command).
pub const WM_VSCROLL: u32 = 0x0031;
pub const WM_HSCROLL: u32 = 0x0032;
/// Scroll-bar styles: horizontal (0) or vertical.
pub const SBS_HORZ:      u32 = 0x0000;
pub const SBS_VERT:      u32 = 0x0001;
pub const SBS_THUMBSIZE: u32 = 0x0002;
pub const SBS_AUTOTRACK: u32 = 0x0004;
pub const SBS_AUTOSIZE:  u32 = 0x2000;
/// `WM_VSCROLL` / `WM_HSCROLL` commands (high word of mp2).
pub const SB_LINEUP:         u32 = 1;
pub const SB_LINEDOWN:       u32 = 2;
pub const SB_LINELEFT:       u32 = 1;
pub const SB_LINERIGHT:      u32 = 2;
pub const SB_PAGEUP:         u32 = 3;
pub const SB_PAGEDOWN:       u32 = 4;
pub const SB_PAGELEFT:       u32 = 3;
pub const SB_PAGERIGHT:      u32 = 4;
pub const SB_SLIDERTRACK:    u32 = 5;
pub const SB_SLIDERPOSITION: u32 = 6;
pub const SB_ENDSCROLL:      u32 = 7;
/// Scroll-bar control messages.
pub const SBM_SETSCROLLBAR: u32 = 0x01a0;
pub const SBM_SETPOS:       u32 = 0x01a1;
pub const SBM_QUERYPOS:     u32 = 0x01a2;
pub const SBM_QUERYRANGE:   u32 = 0x01a3;
pub const SBM_SETTHUMBSIZE: u32 = 0x01a6;
/// Frame scroll-bar identities (`FCF_VERTSCROLL` / `FCF_HORZSCROLL`).
pub const FID_VERTSCROLL: u32 = 0x8006;
pub const FID_HORZSCROLL: u32 = 0x8007;
/// `SBCDATA` (pCtlData of a WC_SCROLLBAR, packed to 2): byte offsets of
/// `cb`, `sHilite`, `posFirst`, `posLast`, `posThumb`, `cVisible`, `cTotal`.
pub const SBCDATA_POS_FIRST: u32 = 4;
pub const SBCDATA_POS_LAST:  u32 = 6;
pub const SBCDATA_POS_THUMB: u32 = 8;
pub const SBCDATA_C_VISIBLE: u32 = 10;
pub const SBCDATA_C_TOTAL:   u32 = 12;
/// Size of `SBCDATA` (with `cVisible` / `cTotal`; a smaller `cb` has no
/// thumb size).
pub const SBCDATA_SIZE: u32 = 14;

// ── PM text cursor (WinCreateCursor, <pmwin.h> INCL_WINCURSORS) ────────────
pub const CURSOR_SOLID:    u32 = 0x0000;
pub const CURSOR_HALFTONE: u32 = 0x0001;
pub const CURSOR_FRAME:    u32 = 0x0002;
pub const CURSOR_FLASH:    u32 = 0x0004;
pub const CURSOR_SETPOS:   u32 = 0x8000;
pub const CURSOR_BIDI_FIRST: u32 = 0x0100;
pub const CURSOR_BIDI_LAST:  u32 = 0x0200;
/// `CURSORINFO`: hwnd, x, y, cx, cy, fs, rclClip (4 LONGs).
pub const CURSORINFO_SIZE: u32 = 40;

// WinQuerySysValue indices (SV_*, <pmwin.h>)
pub const SV_SWAPBUTTON:   i32 = 0;
pub const SV_DBLCLKTIME:   i32 = 1;
pub const SV_CXDBLCLK:     i32 = 2;
pub const SV_CYDBLCLK:     i32 = 3;
pub const SV_ALARM:        i32 = 6;
/// `WinAlarm`'s alarms (Open Watcom's `pmwin.h`).
pub const WA_WARNING: u32 = 0;
pub const WA_NOTE:    u32 = 1;
pub const WA_ERROR:   u32 = 2;
pub const SV_CXSIZEBORDER: i32 = 4;
pub const SV_CURSORRATE:   i32 = 9;
pub const SV_FIRSTSCROLLRATE: i32 = 10;
pub const SV_SCROLLRATE:   i32 = 11;
pub const SV_CYSIZEBORDER: i32 = 5;
pub const SV_CXSCREEN:     i32 = 20;
pub const SV_CYSCREEN:     i32 = 21;
pub const SV_CXVSCROLL:    i32 = 22;
pub const SV_CYHSCROLL:    i32 = 23;
pub const SV_CXBORDER:     i32 = 26;
pub const SV_CYBORDER:     i32 = 27;
pub const SV_CXDLGFRAME:   i32 = 28;
pub const SV_CYDLGFRAME:   i32 = 29;
pub const SV_CYTITLEBAR:   i32 = 30;
pub const SV_CYMENU:       i32 = 35;
pub const SV_CXFULLSCREEN: i32 = 36;
pub const SV_CYFULLSCREEN: i32 = 37;
pub const SV_CXPOINTER:    i32 = 40;
pub const SV_CYPOINTER:    i32 = 41;
pub const SV_POINTERLEVEL: i32 = 44;
pub const SV_MOUSEPRESENT: i32 = 48;
pub const SV_CXICON:       i32 = 38;
pub const SV_CYICON:       i32 = 39;
pub const SV_CMOUSEBUTTONS: i32 = 43;
pub const SV_INSERTMODE:   i32 = 59;
pub const SV_MENUROLLDOWNDELAY: i32 = 64;
pub const SV_MENUROLLUPDELAY:   i32 = 65;
pub const SV_ANIMATION:    i32 = 93;
// `WinAlarm`'s sounds: frequency and duration.
pub const SV_WARNINGFREQ:  i32 = 13;
pub const SV_NOTEFREQ:     i32 = 14;
pub const SV_ERRORFREQ:    i32 = 15;
pub const SV_WARNINGDURATION: i32 = 16;
pub const SV_NOTEDURATION: i32 = 17;
pub const SV_ERRORDURATION: i32 = 18;
pub const SV_CYVSCROLLARROW: i32 = 24;
pub const SV_CXHSCROLLARROW: i32 = 25;
pub const SV_CYVSLIDER:    i32 = 31;
pub const SV_CXHSLIDER:    i32 = 32;
pub const SV_CXMINMAXBUTTON: i32 = 33;
pub const SV_CYMINMAXBUTTON: i32 = 34;
pub const SV_DEBUG:        i32 = 42;
pub const SV_CURSORLEVEL:  i32 = 45;
pub const SV_TRACKRECTLEVEL: i32 = 46;
pub const SV_CTIMERS:      i32 = 47;
pub const SV_CXBYTEALIGN:  i32 = 49;
pub const SV_CYBYTEALIGN:  i32 = 50;
pub const SV_EXTRAKEYBEEP: i32 = 57;
pub const SV_SETLIGHTS:    i32 = 58;
pub const SV_ALTMNEMONIC:  i32 = 66;
pub const SV_TASKLISTMOUSEACCESS: i32 = 67;
pub const SV_CXICONTEXTWIDTH: i32 = 68;
pub const SV_CICONTEXTLINES: i32 = 69;
/// How soon after one another, and how near, two buttons make a chord.
pub const SV_CHORDTIME:    i32 = 70;
pub const SV_CXCHORD:      i32 = 71;
pub const SV_CYCHORD:      i32 = 72;
/// How far the pointer moves with a button held before it is a motion.
pub const SV_CXMOTIONSTART: i32 = 73;
pub const SV_CYMOTIONSTART: i32 = 74;
// Which mouse message asks for what: low word the `WM_*` message, high
// word the `KC_*` keys held (the PM Reference's `WinQuerySysValue`).
pub const SV_BEGINDRAG:    i32 = 75;
pub const SV_ENDDRAG:      i32 = 76;
pub const SV_SINGLESELECT: i32 = 77;
pub const SV_OPEN:         i32 = 78;
pub const SV_CONTEXTMENU:  i32 = 79;
pub const SV_CONTEXTHELP:  i32 = 80;
pub const SV_TEXTEDIT:     i32 = 81;
pub const SV_BEGINSELECT:  i32 = 82;
pub const SV_ENDSELECT:    i32 = 83;
// Which key asks for it: low word the `VK_*` key, high word the `KC_*`.
pub const SV_BEGINDRAGKB:  i32 = 84;
pub const SV_ENDDRAGKB:    i32 = 85;
pub const SV_SELECTKB:     i32 = 86;
pub const SV_OPENKB:       i32 = 87;
pub const SV_CONTEXTMENUKB: i32 = 88;
pub const SV_CONTEXTHELPKB: i32 = 89;
pub const SV_TEXTEDITKB:   i32 = 90;
pub const SV_BEGINSELECTKB: i32 = 91;
pub const SV_ENDSELECTKB:  i32 = 92;
pub const SV_MONOICONS:    i32 = 95;
pub const SV_KBDALTERED:   i32 = 96;
pub const SV_PRINTSCREEN:  i32 = 97;
pub const SV_LOCKSTARTINPUT: i32 = 98;
/// One past the last system value index.
pub const SV_CSYSVALUES:   i32 = 108;

// WinQueryWindow relationship codes (QW_*, <pmwin.h>)
pub const QW_NEXT:   i32 = 0;
pub const QW_PREV:   i32 = 1;
pub const QW_TOP:    i32 = 2;
pub const QW_BOTTOM: i32 = 3;
pub const QW_OWNER:  i32 = 4;
pub const QW_PARENT: i32 = 5;
pub const QW_NEXTTOP:    i32 = 6;
pub const QW_PREVTOP:    i32 = 7;
/// The last relationship code; a larger (or negative) `lCode` is out of range.
pub const QW_FRAMEOWNER: i32 = 8;

// Common window style bits (flStyle in WinCreateWindow)
pub const WS_VISIBLE:  u32 = 0x8000_0000;
pub const WS_DISABLED: u32 = 0x4000_0000;
pub const WS_TABSTOP:  u32 = 0x0002_0000;
pub const WS_GROUP:    u32 = 0x0001_0000;
pub const WS_MINIMIZED: u32 = 0x0100_0000;
pub const WS_MAXIMIZED: u32 = 0x0080_0000;
/// Painting the window leaves its children alone (`WinInvalidateRect`).
pub const WS_CLIPCHILDREN: u32 = 0x2000_0000;

// WinQueryWindowULong index of the window style.
pub const QWL_STYLE: i32 = -2;
// WinQueryWindowPtr / WinSetWindowPtr index of the window procedure.
pub const QWP_PFNWP: i32 = -3;
// WinQueryWindowUShort / WinSetWindowUShort index of the window identity.
pub const QWS_ID: i32 = -1;
// WinQueryWindowULong index of the window's message queue handle.
pub const QWL_HMQ: i32 = -4;
// Lowest reserved window-word indices: WinQuery/SetWindowULong accept
// QWL_MIN..=-1 and WinQuery/SetWindowUShort QWS_MIN..=-1 below the
// application's own words (0 .. cbWindowData).
pub const QWL_MIN: i32 = -11;
pub const QWS_MIN: i32 = -1;

// Frame window words (WinQueryWindowUShort / WinSetWindowUShort): where a
// minimized or maximized frame is restored to, and where it was minimized.
/// `QWS_FLAGS`: a frame's or dialog's `FF_*` state (PM Reference,
/// `WinQueryWindowUShort`; values from the Toolkit's `<pmwin.h>`).
pub const QWS_FLAGS:     i32 = 0x0008;
pub const FF_FLASHWINDOW:   u16 = 0x0001;
pub const FF_ACTIVE:        u16 = 0x0002;
pub const FF_FLASHHILITE:   u16 = 0x0004;
pub const FF_OWNERHIDDEN:   u16 = 0x0008;
pub const FF_DLGDISMISSED:  u16 = 0x0010;
pub const FF_OWNERDISABLED: u16 = 0x0020;
pub const FF_SELECTED:      u16 = 0x0040;
pub const FF_DIALOGBOX:     u16 = 0x0100;
pub const QWS_XRESTORE:  i32 = 0x000c;
pub const QWS_YRESTORE:  i32 = 0x000e;
pub const QWS_CXRESTORE: i32 = 0x0010;
pub const QWS_CYRESTORE: i32 = 0x0012;
pub const QWS_XMINIMIZE: i32 = 0x0014;
pub const QWS_YMINIMIZE: i32 = 0x0016;
/// A frame's window to give the focus back to (PM Reference, `WinQueryWindowULong`).
pub const QWL_HWNDFOCUSSAVE: i32 = 0x0018;

// Button styles (low 16 bits of flStyle for WC_BUTTON windows)
pub const BS_PUSHBUTTON:     u32 = 0x0000;
pub const BS_CHECKBOX:       u32 = 0x0001;
pub const BS_AUTOCHECKBOX:   u32 = 0x0002;
pub const BS_RADIOBUTTON:    u32 = 0x0003;
pub const BS_AUTORADIOBUTTON: u32 = 0x0004;
pub const BS_3STATE:         u32 = 0x0005;
pub const BS_AUTO3STATE:     u32 = 0x0006;
pub const BS_USERBUTTON:     u32 = 0x0007;
/// A notebook button (`BKM_SETNOTEBOOKBUTTONS`, Warp 4): a push button.
pub const BS_NOTEBOOKBUTTON: u32 = 0x0008;
/// Mask of the button kind (`BS_PUSHBUTTON`, `BS_CHECKBOX`, ...) in a style.
pub const BS_PRIMARYSTYLES:  u32 = 0x000F;
pub const BS_HELP:           u32 = 0x0100; // click posts WM_HELP
pub const BS_SYSCOMMAND:     u32 = 0x0200; // click posts WM_SYSCOMMAND
pub const BS_DEFAULT:        u32 = 0x0400; // default push button (Enter in a dialog)
/// Push button pictures (PM Reference, "Button Control Styles"; values from
/// `<pmwin.h>`): text with the picture, a mini-icon (half an icon's size),
/// a bit map or an icon in place of the text. The picture is
/// `BTNCDATA.hImage`.
pub const BS_TEXT:           u32 = 0x0010;
pub const BS_MINIICON:       u32 = 0x0020;
pub const BS_BITMAP:         u32 = 0x0040;
/// Button style: a width or height of -1 at its creation is what its
/// contents take.
pub const BS_AUTOSIZE:       u32 = 0x4000;
pub const BS_ICON:           u32 = 0x0080;
/// A push button drawn without a border around it.
pub const BS_NOBORDER:       u32 = 0x1000;
/// `BTNCDATA` (`<pmwin.h>`, packed to 2): `cb`, `fsCheckState`,
/// `fsHiliteState` (USHORTs), then `hImage`.
pub const BTNCDATA_HIMAGE: u32 = 6;
pub const BTNCDATA_SIZE: u32 = 10;

// Dialog codes (`<pmwin.h>`): what `WM_QUERYDLGCODE` answers.
pub const WM_SETFOCUS:       u32 = 0x000F;
pub const WM_QUERYDLGCODE:   u32 = 0x003A;
/// A dialog, or `WinSubstituteStrings`, asks for the text of a marker.
pub const WM_SUBSTITUTESTRING: u32 = 0x003C;
pub const WM_MATCHMNEMONIC:  u32 = 0x003D;
pub const DLGC_ENTRYFIELD:   u32 = 0x0001;
pub const DLGC_BUTTON:       u32 = 0x0002;
pub const DLGC_RADIOBUTTON:  u32 = 0x0004;
pub const DLGC_STATIC:       u32 = 0x0008;
pub const DLGC_DEFAULT:      u32 = 0x0010;
pub const DLGC_PUSHBUTTON:   u32 = 0x0020;
pub const DLGC_CHECKBOX:     u32 = 0x0040;
pub const DLGC_SCROLLBAR:    u32 = 0x0080;
pub const DLGC_MENU:         u32 = 0x0100;
pub const DLGC_MLE:          u32 = 0x0400;
pub const BS_NOPOINTERFOCUS: u32 = 0x0800; // a click does not take the focus
pub const BS_NOCURSORSELECT: u32 = 0x2000; // arrow keys do not check this auto-radio button

// Button messages (BM_*, <pmwin.h>)
/// mp1 = usUp: TRUE the up-click action (the click), FALSE the down-click.
pub const BM_CLICK:           u32 = 0x0120;
pub const BM_QUERYCHECKINDEX: u32 = 0x0121;
/// Returns whether a push button is highlighted (FALSE for other styles).
pub const BM_QUERYHILITE:     u32 = 0x0122;
/// mp1 = usHilite; returns the old highlight state.
pub const BM_SETHILITE:       u32 = 0x0123;
pub const BM_QUERYCHECK:      u32 = 0x0124;
pub const BM_SETCHECK:        u32 = 0x0125;
/// mp1 = usDefault; TRUE for a push / user button, FALSE for other styles.
pub const BM_SETDEFAULT:      u32 = 0x0126;
/// A notebook button takes the size of its contents.
pub const BM_AUTOSIZE:        u32 = 0x0128;

// Static control messages (SM_*, <pmwin.h>)
/// mp1 = the icon or bit map to show; returns the one shown.
pub const SM_SETHANDLE:       u32 = 0x0100;
pub const SM_QUERYHANDLE:     u32 = 0x0101;

// Static control styles (low bits of flStyle for WC_STATIC windows)
pub const SS_TEXT:     u32 = 0x0001;
pub const SS_GROUPBOX: u32 = 0x0002;

// Frame styles (FS_*): the border a dialog template asks for.
pub const FS_DLGBORDER:  u32 = 0x0000_0080;
pub const FS_BORDER:     u32 = 0x0000_0100;
pub const FS_SIZEBORDER: u32 = 0x0000_0800;

// WM_COMMAND source codes: mp2 = MPFROM2SHORT(CMDSRC_*, fPointer).
pub const CMDSRC_OTHER:       u32 = 0;
pub const CMDSRC_PUSHBUTTON:  u32 = 1;
pub const CMDSRC_MENU:        u32 = 2;
pub const CMDSRC_FONTDLG:    u32 = 4;
pub const CMDSRC_FILEDLG:    u32 = 5;
pub const CMDSRC_ACCELERATOR: u32 = 3;

// WinPeekMsg flags (fl)
pub const PM_NOREMOVE: u32 = 0;
pub const PM_REMOVE:   u32 = 1;

// WinCompareStrings results (`<pmwin.h>`).
pub const WCS_ERROR: u32 = 0;
pub const WCS_EQ:    u32 = 1;
pub const WCS_LT:    u32 = 2;
pub const WCS_GT:    u32 = 3;

// WinGetClipPS flags (`<pmwin.h>`).
pub const PSF_LOCKWINDOWUPDATE: u32 = 0x0001;
pub const PSF_CLIPUPWARDS:      u32 = 0x0002;
pub const PSF_CLIPDOWNWARDS:    u32 = 0x0004;
pub const PSF_CLIPSIBLINGS:     u32 = 0x0008;
pub const PSF_CLIPCHILDREN:     u32 = 0x0010;
pub const PSF_PARENTCLIP:       u32 = 0x0020;

// Clipboard messages (`<pmwin.h>`).
pub const WM_RENDERFMT: u32 = 0x0060;
pub const WM_RENDERALLFMTS: u32 = 0x0061;
pub const WM_DESTROYCLIPBOARD: u32 = 0x0062;
pub const WM_DRAWCLIPBOARD:    u32 = 0x0067;

// WM_HELP: posted by BS_HELP buttons and AF_HELP accelerators.
pub const WM_HELP: u32 = 0x0022;
/// A control asks its owner which pointer to show over it: mp1 = control id,
/// mp2 = the pointer the control would show; the result is the pointer.
pub const WM_CONTROLPOINTER: u32 = 0x0038;

// Accelerator flags (ACCEL.fs, <pmwin.h>)
pub const AF_CHAR:       u16 = 0x0001;
pub const AF_VIRTUALKEY: u16 = 0x0002;
pub const AF_SCANCODE:   u16 = 0x0004;
pub const AF_SHIFT:      u16 = 0x0008;
pub const AF_CONTROL:    u16 = 0x0010;
pub const AF_ALT:        u16 = 0x0020;
pub const AF_LONEKEY:    u16 = 0x0040;
pub const AF_SYSCOMMAND: u16 = 0x0100;
pub const AF_HELP:       u16 = 0x0200;

// DosSetExtLIBPATH / DosQueryExtLIBPATH flags
pub const BEGIN_LIBPATH: u32 = 1;
pub const END_LIBPATH: u32 = 2;

// DosQuerySysInfo QSV_* index constants (1-based)
pub const QSV_MAX_PATH_LENGTH: u32 = 1;
pub const QSV_MAX_TEXT_SESSIONS: u32 = 2;
pub const QSV_MAX_PM_SESSIONS: u32 = 3;
pub const QSV_MAX_VDM_SESSIONS: u32 = 4;
pub const QSV_BOOT_DRIVE: u32 = 5;
pub const QSV_DYN_PRI_VARIATION: u32 = 6;
pub const QSV_MAX_WAIT: u32 = 7;
pub const QSV_MIN_SLICE: u32 = 8;
pub const QSV_MAX_SLICE: u32 = 9;
pub const QSV_PAGE_SIZE: u32 = 10;
/// The OS/2 version Warpine reports (OS/2 Warp 4.5: `QSV_VERSION_MAJOR`
/// 20, `QSV_VERSION_MINOR` 45; `WinQueryVersion`).
pub const OS2_VERSION_MAJOR: u32 = 20;
pub const OS2_VERSION_MINOR: u32 = 45;
pub const QSV_VERSION_MAJOR: u32 = 11;
pub const QSV_VERSION_MINOR: u32 = 12;
pub const QSV_VERSION_REVISION: u32 = 13;
/// Milliseconds since system start-up (wraps at 2^32, about 49.7 days).
pub const QSV_MS_COUNT: u32 = 14;
/// Low and high doublewords of the current time in seconds since 1970-01-01.
pub const QSV_TIME_LOW: u32 = 15;
pub const QSV_TIME_HIGH: u32 = 16;
pub const QSV_TOTPHYSMEM: u32 = 17;
pub const QSV_TOTRESMEM: u32 = 18;
pub const QSV_TOTAVAILMEM: u32 = 19;
pub const QSV_MAXPRMEM: u32 = 20;
pub const QSV_MAXSHMEM: u32 = 21;
pub const QSV_TIMER_INTERVAL: u32 = 22;
pub const QSV_MAX_COMP_LENGTH: u32 = 23;
/// The last `DosQuerySysInfo` index (`QSV_INT10ENABLED`, Open Watcom's
/// `bsedos.h`); the ones past 23 read as 0.
pub const QSV_MAX: u32 = 31;

// WinMessageBox style flags (flStyle) — low 4 bits select the button set
pub const MB_OK:               u32 = 0x0000;
pub const MB_OKCANCEL:         u32 = 0x0001;
pub const MB_RETRYCANCEL:      u32 = 0x0002;
pub const MB_ABORTRETRYIGNORE: u32 = 0x0003;
pub const MB_YESNO:            u32 = 0x0004;
pub const MB_YESNOCANCEL:      u32 = 0x0005;
pub const MB_CANCEL:           u32 = 0x0006;
pub const MB_ENTER:            u32 = 0x0007;
pub const MB_ENTERCANCEL:      u32 = 0x0008;

// Icon bits (bits 4–7 of flStyle)
pub const MB_DEFBUTTON1:       u32 = 0x0000;
pub const MB_DEFBUTTON2:       u32 = 0x0100;
pub const MB_DEFBUTTON3:       u32 = 0x0200;
pub const MB_NOICON:           u32 = 0x0000;
pub const MB_ICONHAND:         u32 = 0x0040; // error
pub const MB_ICONQUESTION:     u32 = 0x0010; // question
pub const MB_ICONEXCLAMATION:  u32 = 0x0020; // warning
pub const MB_ICONASTERISK:     u32 = 0x0030; // information
pub const MB_CUANOTIFICATION:  u32 = 0x0000;
pub const MB_CUAWARNING:       u32 = 0x0020;
pub const MB_CUACRITICAL:      u32 = 0x0040;
/// An application icon (WinMessageBox2); `WinMessageBox` shows none.
pub const MB_CUSTOMICON:       u32 = 0x0080;
// Aliases (<pmwin.h> defines them by name; values repeated here).
pub const MB_QUERY:            u32 = MB_ICONQUESTION;
pub const MB_WARNING:          u32 = MB_CUAWARNING;
pub const MB_INFORMATION:      u32 = MB_ICONASTERISK;
pub const MB_CRITICAL:         u32 = MB_CUACRITICAL;
pub const MB_ERROR:            u32 = MB_CRITICAL;
/// Adds a Help push button that sends `WM_HELP` to the message box.
pub const MB_HELP:             u32 = 0x2000;
/// Modality: the owner is disabled (the default), system modal (Warpine:
/// as application modal), or none (`WinMessageBox2`).
pub const MB_APPLMODAL:        u32 = 0x0000;
pub const MB_SYSTEMMODAL:      u32 = 0x1000;
pub const MB_NONMODAL:         u32 = 0x8000;
/// The box has a system menu and can be moved.
pub const MB_MOVEABLE:         u32 = 0x4000;
/// To a non-modal `WinMessageBox2`'s owner: created (mp1 = the box, mp2 =
/// its identity) and dismissed (mp1 = the box, mp2 = the button's id).
pub const WM_MSGBOXINIT:       u32 = 0x010E;
pub const WM_MSGBOXDISMISS:    u32 = 0x010F;
/// `MB2INFO` (pack 4): cb, hIcon, cButtons, flStyle, hwndNotify, then the
/// `MB2D` array; an `MB2D` is achText[MAX_MBDTEXT + 1], a pad byte,
/// idButton, flStyle.
pub const MB2INFO_HICON:       u32 = 4;
pub const MB2INFO_CBUTTONS:    u32 = 8;
pub const MB2INFO_FLSTYLE:     u32 = 12;
pub const MB2INFO_HWNDNOTIFY:  u32 = 16;
pub const MB2INFO_MB2D:        u32 = 20;
pub const MAX_MBDTEXT:         u32 = 70;
pub const MB2D_IDBUTTON:       u32 = 72;
pub const MB2D_FLSTYLE:        u32 = 76;
pub const MB2D_SIZE:           u32 = 80;

// System pointers (WinQuerySysPointer SPTR_*, <pmwin.h>); the icons are
// also the message-box icons.
pub const SPTR_ARROW:           u32 = 1;
pub const SPTR_TEXT:            u32 = 2;
pub const SPTR_WAIT:            u32 = 3;
pub const SPTR_SIZE:            u32 = 4;
pub const SPTR_MOVE:            u32 = 5;
pub const SPTR_SIZENWSE:        u32 = 6;
pub const SPTR_SIZENESW:        u32 = 7;
pub const SPTR_SIZEWE:          u32 = 8;
pub const SPTR_SIZENS:          u32 = 9;
pub const SPTR_APPICON:         u32 = 10;
pub const SPTR_ICONINFORMATION: u32 = 11;
pub const SPTR_ICONQUESTION:    u32 = 12;
pub const SPTR_ICONERROR:       u32 = 13;
pub const SPTR_ICONWARNING:     u32 = 14;
pub const SPTR_ILLEGAL:         u32 = 18;
pub const SPTR_FILE:            u32 = 19;
pub const SPTR_FOLDER:          u32 = 20;
pub const SPTR_MULTFILE:        u32 = 21;
pub const SPTR_PROGRAM:         u32 = 22;
pub const SPTR_PENFIRST:        u32 = 23;
pub const SPTR_CPTR:            u32 = 39;
/// System pointer handles are this plus the `SPTR_*` index; pointers made
/// by WinLoadPointer and copies from WinQuerySysPointer get handles from
/// `FIRST_CREATED_HPOINTER` up; past `u32::MAX` they wrap, skipping the
/// ones in use.
pub const SYS_HPOINTER_BASE:      u32 = 0x5000;
pub const FIRST_CREATED_HPOINTER: u32 = 0x5100;
/// Side of the pointers of the display (SV_CXPOINTER / SV_CYPOINTER) and
/// the largest pointer image WinLoadPointer accepts.
pub const POINTER_SIZE:    u32 = 32;
pub const MAX_POINTER_DIM: u32 = 256;

// WinMessageBox return values (MBID_*)
pub const MBID_OK:     u32 = 1;
pub const MBID_CANCEL: u32 = 2;
pub const MBID_ABORT:  u32 = 3;
pub const MBID_RETRY:  u32 = 4;
pub const MBID_IGNORE: u32 = 5;
pub const MBID_YES:    u32 = 6;
pub const MBID_NO:     u32 = 7;
pub const MBID_HELP:   u32 = 8;
pub const MBID_ENTER:  u32 = 9;
/// `MBID_ERROR` (-1) as the ULONG `WinMessageBox` returns.
pub const MBID_ERROR:  u32 = 0xFFFF_FFFF;

// ── OS/2 Structured Exception Handling (SEH) ─────────────────────────────────

/// TIB byte offset of `tib_pexchain` (exception handler chain head pointer).
pub const TIB_EXCHAIN_OFFSET: u32 = 0x00;
/// TIB byte offsets of `tib_pstack`, `tib_pstacklimit`, `tib_ptib2` and
/// `tib_ordinal` (`<bsedos.h>`).
pub const TIB_PSTACK_OFFSET: u32 = 0x04;
pub const TIB_PSTACKLIMIT_OFFSET: u32 = 0x08;
pub const TIB_PTIB2_OFFSET: u32 = 0x0C;
pub const TIB_ORDINAL_OFFSET: u32 = 0x14;
/// Warpine's own TIB extras past the 0x18-byte `TIB`: a self pointer and
/// the PIB address.
pub const TIB_SELF_OFFSET: u32 = 0x18;
pub const TIB_PIB_OFFSET: u32 = 0x30;
/// Where Warpine places a thread's `TIB2`, from the start of its TIB.
pub const TIB2_FROM_TIB: u32 = 0x40;
/// `TIB2` byte offsets of `tib2_ultid` and `tib2_ulpri`.
pub const TIB2_TID_OFFSET: u32 = 0x00;
pub const TIB2_PRI_OFFSET: u32 = 0x04;
/// Guest memory reserved for a created thread's TIB + TIB2.
pub const THREAD_TIB_SIZE: u32 = 4096;
/// Stack size of a created thread when `DosCreateThread` asks for 0 bytes.
pub const DEFAULT_THREAD_STACK: u32 = 65536;
/// OS/2 error codes of the thread calls (`<bseerr.h>`).
pub const ERROR_MAX_THRDS_REACHED: u32 = 164;
pub const ERROR_THREAD_NOT_TERMINATED: u32 = 294;
pub const ERROR_INVALID_THREADID: u32 = 309;
/// `DosResumeThread` on a thread that is not suspended (`<bseerr.h>`).
pub const ERROR_NOT_FROZEN: u32 = 90;
/// `DosCreateThread` flags (`<bsedos.h>`).
pub const CREATE_READY: u32 = 0;
pub const CREATE_SUSPENDED: u32 = 1;
pub const STACK_SPARSE: u32 = 0;
pub const STACK_COMMITTED: u32 = 2;

// ── Signal exceptions (`<bsedos.h>`, `<bsexcpt.h>`, `<bseerr.h>`) ────────────

/// `DosSetSignalExceptionFocus` flag.
pub const SIG_UNSETFOCUS: u32 = 0;
pub const SIG_SETFOCUS: u32 = 1;
/// Signal numbers: `ExceptionInfo[0]` of an `XCPT_SIGNAL` exception.
pub const XCPT_SIGNAL_INTR: u32 = 1;
pub const XCPT_SIGNAL_KILLPROC: u32 = 3;
pub const XCPT_SIGNAL_BREAK: u32 = 4;
/// Error codes of the signal-exception calls.
pub const ERROR_SIGNAL_REFUSED: u32 = 156;
pub const ERROR_NO_SIGNAL_SENT: u32 = 205;
pub const ERROR_INVALID_SIGNAL_NUMBER: u32 = 209;
pub const ERROR_NESTING_TOO_DEEP: u32 = 650;
/// `DosKillProcess` actions.
pub const DKP_PROCESSTREE: u32 = 0;
pub const DKP_PROCESS: u32 = 1;
/// Error codes of `DosKillProcess`.
pub const ERROR_ZOMBIE_PROCESS: u32 = 217;
pub const ERROR_NOT_DESCENDANT: u32 = 305;
/// Error codes of `DosSetPriority`.
pub const ERROR_INVALID_PDELTA: u32 = 304;
pub const ERROR_INVALID_PCLASS: u32 = 307;
pub const ERROR_INVALID_SCOPE: u32 = 308;
/// Error codes of the session calls (`sessions.rs`).
pub const ERROR_SMG_NO_TARGET_WINDOW: u32 = 224;
pub const ERROR_SMG_INVALID_SESSION_ID: u32 = 369;
pub const ERROR_SMG_INVALID_CALL: u32 = 418;
pub const ERROR_SMG_INVALID_START_MODE: u32 = 453;
pub const ERROR_SMG_INVALID_RELATED_OPT: u32 = 454;
pub const ERROR_SMG_INVALID_BOND_OPTION: u32 = 455;
pub const ERROR_SMG_INVALID_SELECT_OPT: u32 = 456;
pub const ERROR_SMG_START_IN_BACKGROUND: u32 = 457;
pub const ERROR_SMG_INVALID_STOP_OPTION: u32 = 458;
pub const ERROR_SMG_PROCESS_NOT_PARENT: u32 = 460;
pub const ERROR_SMG_INVALID_DATA_LENGTH: u32 = 461;
pub const ERROR_SMG_INVALID_TRACE_OPTION: u32 = 478;
pub const ERROR_SMG_INVALID_PROGRAM_TYPE: u32 = 491;
pub const ERROR_SMG_INVALID_PGM_CONTROL: u32 = 492;
pub const ERROR_SMG_INVALID_INHERIT_OPT: u32 = 493;
/// `DosSleep` woken early.
pub const ERROR_TS_WAKEUP: u32 = 322;
/// `DosBeep` with a frequency outside its range.
pub const ERROR_INVALID_FREQUENCY: u32 = 395;
/// `DosCreateThread` with no place for the thread's id.
pub const ERROR_PROTECTION_VIOLATION: u32 = 115;

// ── Semaphores (`<bsedos.h>` INCL_DOSSEMAPHORES, `<bseerr.h>`) ───────────────

/// The process id of a process started without a Warpine parent (the
/// first process of a session); children get theirs from their parent
/// (`FIRST_CHILD_PROCESS_ID`, `inherit.rs`).
pub const PROCESS_ID: u32 = 42;
/// Semaphore attribute flags.
pub const DC_SEM_SHARED: u32 = 0x0001;
pub const DCMW_WAIT_ANY: u32 = 0x0002;
pub const DCMW_WAIT_ALL: u32 = 0x0004;
/// `DosCreateEventSem` flags of `<bsedos.h>`: a post releases one waiter
/// (`DCE_POSTONE`), a released wait resets the semaphore (`DCE_AUTORESET`).
pub const DCE_POSTONE: u32 = 0x0800;
pub const DCE_AUTORESET: u32 = 0x1000;
/// Name prefix every named 32-bit semaphore carries.
pub const SEM32_PREFIX: &str = "\\SEM32\\";
/// `sizeof(SEMRECORD)`: `HSEM hsemCur` + `ULONG ulUser`.
pub const SEMRECORD_SIZE: u32 = 8;
/// Most semaphores a muxwait list holds (Control Program Reference).
pub const MAX_MUXWAIT_SEMS: usize = 64;
/// Highest post count of an event semaphore.
pub const MAX_EVENT_POSTS: u32 = 65535;
/// Highest usage (open) count of a semaphore.
pub const MAX_SEM_OPENS: u32 = 65535;
/// Most nested requests the owner of a mutex may hold; one more is `ERROR_TOO_MANY_SEM_REQUESTS`
/// (Control Program Reference, `DosRequestMutexSem`: 65535).
pub const MAX_SEM_REQUESTS: u32 = 65535;
/// Private semaphores a process may have (Control Program Guide: 64K).
pub const MAX_PRIVATE_SEMS: usize = 65536;
/// Error codes of the semaphore calls.
pub const ERROR_INVALID_DATA: u32 = 13;
pub const ERROR_TOO_MANY_SEMAPHORES: u32 = 100;
/// A mutex semaphore's owner ended without releasing it.
pub const ERROR_SEM_OWNER_DIED: u32 = 105;
/// The owner requested a mutex [`MAX_SEM_REQUESTS`] times already.
pub const ERROR_TOO_MANY_SEM_REQUESTS: u32 = 103;
pub const ERROR_TOO_MANY_MUXWAITERS: u32 = 152;
pub const ERROR_INVALID_NAME: u32 = 123;
pub const ERROR_SEM_NOT_FOUND: u32 = 187;
pub const ERROR_DUPLICATE_HANDLE: u32 = 284;
pub const ERROR_DUPLICATE_NAME: u32 = 285;
pub const ERROR_EMPTY_MUXWAIT: u32 = 286;
pub const ERROR_NOT_OWNER: u32 = 288;
pub const ERROR_PARAM_TOO_SMALL: u32 = 289;
pub const ERROR_TOO_MANY_HANDLES: u32 = 290;
pub const ERROR_TOO_MANY_OPENS: u32 = 291;
pub const ERROR_WRONG_TYPE: u32 = 292;
pub const ERROR_TOO_MANY_POSTS: u32 = 298;
/// Closing a semaphore another thread is blocked on.
pub const ERROR_SEM_BUSY: u32 = 301;
pub const ERROR_ALREADY_POSTED: u32 = 299;
pub const ERROR_ALREADY_RESET: u32 = 300;
pub const ERROR_TIMEOUT: u32 = 640;

// ── Exit lists (`<bsedos.h>`: DosExitList) ───────────────────────────────────

/// `DosExitList` actions (low byte of the order code).
pub const EXLST_ADD: u32 = 1;
pub const EXLST_REMOVE: u32 = 2;
pub const EXLST_EXIT: u32 = 3;
/// Termination codes an exit-list routine receives at `[ESP+4]`.
pub const TC_EXIT: u32 = 0;
pub const TC_HARDERROR: u32 = 1;
pub const TC_TRAP: u32 = 2;
pub const TC_KILLPROCESS: u32 = 3;
pub const TC_EXCEPTION: u32 = 4;

// ── Critical sections (`<bseerr.h>`: DosEnterCritSec / DosExitCritSec) ───────

pub const ERROR_CRITSEC_OVERFLOW: u32 = 484;
pub const ERROR_CRITSEC_UNDERFLOW: u32 = 485;

// ── Timers (`<bsedos.h>`: DosAsyncTimer / DosStartTimer / DosStopTimer) ──────

/// Error codes of the timer calls (`<bseerr.h>`).
pub const ERROR_TS_SEMHANDLE: u32 = 323;
pub const ERROR_TS_NOTIMER: u32 = 324;
pub const ERROR_TS_HANDLE: u32 = 326;
/// Warpine's system clock tick in milliseconds: timer intervals are rounded
/// up to it, and `DosQuerySysInfo(QSV_TIMER_INTERVAL)` reports it (in tenths
/// of a millisecond).
pub const DOS_TIMER_TICK_MS: u32 = 32;

// ── DosSearchPath / DosQueryModuleName (`<bsedos.h>`, `<bseerr.h>`) ──────────

/// PIB byte offset of `pib_pchenv` (the environment block).
pub const PIB_PCHENV_OFFSET: u32 = 0x10;
/// The module handle Warpine gives the executable (its initial stack and
/// resources use 0): `DosQueryModuleName(0)` names the executable.
pub const EXE_MODULE_HANDLE: u32 = 0;
/// `DosQueryAppType`: a WE program (ADR-0180 addendum), besides its type;
/// Warpine's own bit, above the `FAPPTYP_*` IBM documents (os2/warpine.h).
pub const WRP_FAPPTYP_WE: u32 = 0x0001_0000;

/// Warpine's program flags (ADR-0184 step 4): a resource of this type, id
/// [`WRP_FLAGS_ID`], holding [`WRP_FLAGS_MAGIC`] and a flag word, written by
/// `lx-link --utf8` and read by the loader before the program runs.
/// Warpine's own type number, far above the types OS/2 defines.
pub const WRP_RT_FLAGS: u16 = 0x7FF0;
/// The flags resource's id.
pub const WRP_FLAGS_ID: u16 = 1;
/// The flags resource's first four bytes.
pub const WRP_FLAGS_MAGIC: [u8; 4] = *b"WRPF";
/// The program opted in to codepage 1208 (UTF-8) as its process codepage.
pub const WRP_FLAG_UTF8: u32 = 0x0001;
/// `DosQueryAppType`'s flags (`<bsedos.h>`): the screen a program wants
/// (none said, a whole text screen, a window for its text, PM), and what
/// the file is.
pub const FAPPTYP_NOTSPEC: u32 = 0x0000;
pub const FAPPTYP_NOTWINDOWCOMPAT: u32 = 0x0001;
pub const FAPPTYP_WINDOWCOMPAT: u32 = 0x0002;
pub const FAPPTYP_BOUND: u32 = 0x0008;
pub const FAPPTYP_DLL: u32 = 0x0010;
pub const FAPPTYP_DOS: u32 = 0x0020;
pub const FAPPTYP_PHYSDRV: u32 = 0x0040;
pub const FAPPTYP_VIRTDRV: u32 = 0x0080;
pub const FAPPTYP_PROTDLL: u32 = 0x0100;
pub const FAPPTYP_32BIT: u32 = 0x4000;
pub const SEARCH_PATH: u32 = 0;
pub const SEARCH_CUR_DIRECTORY: u32 = 1;
pub const SEARCH_ENVIRONMENT: u32 = 2;
pub const SEARCH_IGNORENETERRS: u32 = 4;
pub const ERROR_BAD_LENGTH: u32 = 24;

// ── Memory suballocation (`<bsememf.h>`, `<bseerr.h>`) ───────────────────────

pub const DOSSUB_INIT: u32 = 1;
pub const DOSSUB_GROW: u32 = 2;
pub const DOSSUB_SPARSE_OBJ: u32 = 4;
pub const DOSSUB_SERIALIZE: u32 = 8;
pub const ERROR_CROSSES_OBJECT_BOUNDARY: u32 = 32798;
pub const ERROR_DOSSUB_SHRINK: u32 = 310;
pub const ERROR_DOSSUB_NOMEM: u32 = 311;
pub const ERROR_DOSSUB_OVERLAP: u32 = 312;
pub const ERROR_DOSSUB_BADSIZE: u32 = 313;
pub const ERROR_DOSSUB_BADFLAG: u32 = 314;
pub const ERROR_DOSSUB_CORRUPTED: u32 = 532;
/// Sentinel stored at the tail of the exception handler chain (no further handlers).
pub const XCPT_CHAIN_END: u32 = 0xFFFF_FFFF;

// Exception handler return values (from the handler function)
/// Handler fixed the exception — resume at the fault address.
pub const XCPT_CONTINUE_EXECUTION: u32 = 0xFFFF_FFFF;
/// Handler did not handle the exception — try the next one in the chain.
pub const XCPT_CONTINUE_SEARCH:    u32 = 0x0000_0000;

// Exception report flags (fHandlerFlags in EXCEPTIONREPORTRECORD)
pub const EH_NONCONTINUABLE: u32 = 0x0000_0001;
pub const EH_UNWINDING:      u32 = 0x0000_0002;
pub const EH_EXIT_UNWIND:    u32 = 0x0000_0004;
pub const EH_NESTED_CALL:    u32 = 0x0000_0010;

// XCPT_ACCESS_VIOLATION's ExceptionInfo[0]: how the address was accessed.
pub const XCPT_UNKNOWN_ACCESS: u32 = 0x0000_0000;
pub const XCPT_READ_ACCESS:    u32 = 0x0000_0001;
pub const XCPT_WRITE_ACCESS:   u32 = 0x0000_0002;
pub const XCPT_EXECUTE_ACCESS: u32 = 0x0000_0004;
/// The page-fault error code's write bit (Intel SDM vol. 3, 4.7).
/// A page fault's error code: the page was present (a protection
/// violation), not missing.
pub const PF_ERROR_PRESENT: u32 = 1 << 0;
pub const PF_ERROR_WRITE: u32 = 1 << 1;
/// The fault was an instruction fetch (with `EFER.NXE`, ADR-0131).
pub const PF_ERROR_FETCH: u32 = 1 << 4;
/// The page-fault exception's vector (#PF).
pub const PAGE_FAULT_VECTOR: u32 = 14;
/// `DosUnwindException`'s own report record, and the target that means
/// the whole chain (`phandler` NULL).
pub const XCPT_UNWIND: u32 = 0xC000_0026;
pub const XCPT_INVALID_UNWIND_TARGET: u32 = 0xC000_0028;
pub const UNWIND_ALL: u32 = 0;

// CONTEXTRECORD.ContextFlags bits
pub const CONTEXT_CONTROL:  u32 = 0x0001; // CS, EIP, EFLAGS, SS, ESP
pub const CONTEXT_INTEGER:  u32 = 0x0002; // EAX, EBX, ECX, EDX, ESI, EDI, EBP
pub const CONTEXT_SEGMENTS: u32 = 0x0004; // DS, ES, FS, GS
pub const CONTEXT_FULL: u32 = CONTEXT_CONTROL | CONTEXT_INTEGER | CONTEXT_SEGMENTS;

// CONTEXTRECORD guest layout — byte offsets from record base, as the
// Control Program Reference's <bsexcpt.h> declares it: the flags, the
// floating-point environment (ctx_env, 7 ULONGs) and register stack
// (ctx_stack, 8 packed 10-byte FPREGs), then the segment and integer
// registers. The floating-point area is zeroed (not emulated). Until
// 2026-11-21 Warpine had 0x88 bytes of floating-point area, which put
// every register 0x1C bytes past where programs read it (ADR-0101).
pub const CTX_FLAGS:  u32 = 0x00;
pub const CTX_FPU_ENV: u32 = 0x04;
pub const CTX_GS:     u32 = 0x70;
pub const CTX_FS:     u32 = 0x74;
pub const CTX_ES:     u32 = 0x78;
pub const CTX_DS:     u32 = 0x7C;
pub const CTX_EDI:    u32 = 0x80;
pub const CTX_ESI:    u32 = 0x84;
pub const CTX_EAX:    u32 = 0x88;
pub const CTX_EBX:    u32 = 0x8C;
pub const CTX_ECX:    u32 = 0x90;
pub const CTX_EDX:    u32 = 0x94;
pub const CTX_EBP:    u32 = 0x98;
pub const CTX_EIP:    u32 = 0x9C;
pub const CTX_CS:     u32 = 0xA0;
pub const CTX_EFLAGS: u32 = 0xA4;
pub const CTX_ESP:    u32 = 0xA8;
pub const CTX_SS:     u32 = 0xAC;
/// Total size of the CONTEXTRECORD guest structure (0xB0 bytes).
pub const CONTEXT_RECORD_SIZE: u32 = 0xB0;

// EXCEPTIONREPORTRECORD guest layout — byte offsets
pub const ERR_NUM:    u32 = 0x00; // ExceptionNum (XCPT_* code)
pub const ERR_FLAGS:  u32 = 0x04; // fHandlerFlags (EH_* bitmask)
pub const ERR_NESTED: u32 = 0x08; // NestedExceptionReportRecord ptr
pub const ERR_ADDR:   u32 = 0x0C; // ExceptionAddress
pub const ERR_CPARMS: u32 = 0x10; // cParameters
pub const ERR_PARAMS: u32 = 0x14; // ExceptionInfo[9] (9 × u32 = 36 bytes)
/// Total size of the EXCEPTIONREPORTRECORD (0x38 bytes).
pub const EXCEPTION_REPORT_SIZE: u32 = 0x38;
/// The end of the program's private memory kept for exceptions' records,
/// of a page each: eight exceptions inside one another once the program has
/// used up the rest.
pub const EXCEPTION_RECORD_RESERVE: u32 = 64 * 1024;

// EXCEPTIONREGISTRATIONRECORD guest layout — byte offsets
pub const XERREC_PREV:    u32 = 0x00; // prev_structure (next node toward chain end)
pub const XERREC_HANDLER: u32 = 0x04; // ExceptionHandler function pointer

// OS/2 exception codes (XCPT_*) — from IBM bseexpt.h / OS/2 Warp toolkit
pub const XCPT_GUARD_PAGE_VIOLATION:    u32 = 0x8000_0001;
pub const XCPT_UNABLE_TO_GROW_STACK:    u32 = 0x8001_0001;
pub const XCPT_ACCESS_VIOLATION:        u32 = 0xC000_0005;
pub const XCPT_IN_PAGE_ERROR:           u32 = 0xC000_0006;
pub const XCPT_ILLEGAL_INSTRUCTION:     u32 = 0xC000_001C;
pub const XCPT_INVALID_LOCK_SEQUENCE:   u32 = 0xC000_001D;
pub const XCPT_FLOAT_DENORMAL_OPERAND:  u32 = 0xC000_0094;
pub const XCPT_FLOAT_DIVIDE_BY_ZERO:    u32 = 0xC000_0095;
pub const XCPT_FLOAT_INEXACT_RESULT:    u32 = 0xC000_0096;
pub const XCPT_FLOAT_INVALID_OPERATION: u32 = 0xC000_0097;
pub const XCPT_FLOAT_OVERFLOW:          u32 = 0xC000_0098;
pub const XCPT_FLOAT_STACK_CHECK:       u32 = 0xC000_0099;
pub const XCPT_FLOAT_UNDERFLOW:         u32 = 0xC000_009A;
pub const XCPT_INTEGER_DIVIDE_BY_ZERO:  u32 = 0xC000_009B;
pub const XCPT_INTEGER_OVERFLOW:        u32 = 0xC000_009C;
pub const XCPT_PRIVILEGED_INSTRUCTION:  u32 = 0xC000_009D;
pub const XCPT_DATATYPE_MISALIGNMENT:   u32 = 0xC000_009E;
pub const XCPT_BREAKPOINT:              u32 = 0xC000_009F;
pub const XCPT_SINGLE_STEP:             u32 = 0xC000_00A0;
pub const XCPT_SIGNAL:                  u32 = 0xC001_0003;
/// Catch-all for unclassified hardware faults.
pub const XCPT_FATAL_EXCEPTION:         u32 = 0xC000_0000;

// ERRORID severities (<os2def.h>): the high word of a WinGetLastError value.
pub const SEVERITY_NOERROR:       u32 = 0x0000;
pub const SEVERITY_WARNING:       u32 = 0x0004;
pub const SEVERITY_ERROR:         u32 = 0x0008;
pub const SEVERITY_SEVERE:        u32 = 0x000C;
pub const SEVERITY_UNRECOVERABLE: u32 = 0x0010;

// PM error codes (<pmerr.h>): the low word of a WinGetLastError value.
pub const PMERR_INVALID_HWND:             u32 = 0x1001;
pub const PMERR_INVALID_HMQ:              u32 = 0x1002;
pub const PMERR_PARAMETER_OUT_OF_RANGE:   u32 = 0x1003;
/// A slider with as many detents, or as long a text, as it takes.
pub const PMERR_HEAP_MAX_SIZE_REACHED:    u32 = 0x1012;
pub const PMERR_RESOURCE_NOT_FOUND:       u32 = 0x100A;
pub const PMERR_INVALID_FLAG:             u32 = 0x1019;
pub const PMERR_INVALID_HACCEL:           u32 = 0x101A;
pub const PMERR_INVALID_HPTR:             u32 = 0x101B;
pub const PMERR_INVALID_HENUM:            u32 = 0x101C;
pub const PMERR_HEAP_OUT_OF_MEMORY:       u32 = 0x1011;
pub const PMERR_NO_MSG_QUEUE:             u32 = 0x1036;
pub const PMERR_CANNOT_SET_FOCUS:         u32 = 0x1037;
pub const PMERR_MSG_QUEUE_ALREADY_EXISTS: u32 = 0x1052;
pub const PMERR_INVALID_STRING_PARM:      u32 = 0x100B;
pub const PMERR_INVALID_ATOM_NAME:        u32 = 0x1015;
pub const PMERR_INVALID_INTEGER_ATOM:     u32 = 0x1016;
pub const PMERR_ATOM_NAME_NOT_FOUND:      u32 = 0x1017;
pub const PMERR_INV_HDC:                  u32 = 0x207C;
pub const PMERR_INV_HPS:                  u32 = 0x207F;
pub const PMERR_INV_DRAW_BORDER_OPTION:   u32 = 0x2068;

// ── Window lookups, input state and system colours (pm_query.rs,
// pm_keystate.rs, pm_syscolor.rs), <pmwin.h> ─────────────────────────────────
/// `WinEnumDlgItem` codes.
pub const EDI_FIRSTTABITEM:   u32 = 0;
pub const EDI_LASTTABITEM:    u32 = 1;
pub const EDI_NEXTTABITEM:    u32 = 2;
pub const EDI_PREVTABITEM:    u32 = 3;
pub const EDI_FIRSTGROUPITEM: u32 = 4;
pub const EDI_LASTGROUPITEM:  u32 = 5;
pub const EDI_NEXTGROUPITEM:  u32 = 6;
pub const EDI_PREVGROUPITEM:  u32 = 7;
/// Class styles reported by `WinQueryClassInfo` for the preregistered classes.
pub const CS_PUBLIC: u32 = 0x0000_0010;
pub const CS_FRAME:  u32 = 0x0000_0020;
/// Virtual keys of the pointing-device buttons and the shift keys.
pub const VK_BUTTON1:   u32 = 0x01;
pub const VK_BUTTON2:   u32 = 0x02;
pub const VK_BUTTON3:   u32 = 0x03;
pub const VK_SHIFT:     u32 = 0x09;
pub const VK_CTRL:      u32 = 0x0a;
pub const VK_ALT:       u32 = 0x0b;
pub const VK_ALTGRAF:   u32 = 0x0c;
pub const VK_PAUSE:     u32 = 0x0d;
pub const VK_CAPSLOCK:  u32 = 0x0e;
pub const VK_PRINTSCRN: u32 = 0x19;
/// `WinGetKeyState` / `WinGetPhysKeyState` result bits (the PM Reference:
/// 0x8000 "The key is down", 0x0001 toggled / pressed since the last call).
pub const KEY_STATE_DOWN:    u32 = 0x8000;
pub const KEY_STATE_TOGGLED: u32 = 0x0001;
/// Sent to the main windows when `WinSetSysColors` changes a system colour.
pub const WM_SYSCOLORCHANGE: u32 = 0x002b;
/// `WinSetSysColors` option (`<pmgpi.h>`; `LCOL_RESET` is above).
pub const LCOL_PURECOLOR: u32 = 0x0004;
/// System colour indices (`SYSCLR_*`): `SYSCLR_CSYSCOLORS` consecutive
/// negative values from `SYSCLR_SHADOWHILITEBGND` to `SYSCLR_HELPHILITE`.
pub const SYSCLR_SHADOWHILITEBGND:      i32 = -50;
pub const SYSCLR_SHADOWHILITEFGND:      i32 = -49;
pub const SYSCLR_SHADOWTEXT:            i32 = -48;
pub const SYSCLR_ENTRYFIELD:            i32 = -47;
pub const SYSCLR_MENUDISABLEDTEXT:      i32 = -46;
pub const SYSCLR_MENUHILITE:            i32 = -45;
pub const SYSCLR_MENUHILITEBGND:        i32 = -44;
pub const SYSCLR_PAGEBACKGROUND:        i32 = -43;
pub const SYSCLR_FIELDBACKGROUND:       i32 = -42;
pub const SYSCLR_BUTTONLIGHT:           i32 = -41;
pub const SYSCLR_BUTTONMIDDLE:          i32 = -40;
pub const SYSCLR_BUTTONDARK:            i32 = -39;
pub const SYSCLR_BUTTONDEFAULT:         i32 = -38;
pub const SYSCLR_TITLEBOTTOM:           i32 = -37;
pub const SYSCLR_SHADOW:                i32 = -36;
pub const SYSCLR_ICONTEXT:              i32 = -35;
pub const SYSCLR_DIALOGBACKGROUND:      i32 = -34;
pub const SYSCLR_HILITEFOREGROUND:      i32 = -33;
pub const SYSCLR_HILITEBACKGROUND:      i32 = -32;
pub const SYSCLR_INACTIVETITLETEXTBGND: i32 = -31;
pub const SYSCLR_ACTIVETITLETEXTBGND:   i32 = -30;
pub const SYSCLR_INACTIVETITLETEXT:     i32 = -29;
pub const SYSCLR_ACTIVETITLETEXT:       i32 = -28;
pub const SYSCLR_OUTPUTTEXT:            i32 = -27;
pub const SYSCLR_WINDOWSTATICTEXT:      i32 = -26;
pub const SYSCLR_SCROLLBAR:             i32 = -25;
pub const SYSCLR_BACKGROUND:            i32 = -24;
pub const SYSCLR_ACTIVETITLE:           i32 = -23;
pub const SYSCLR_INACTIVETITLE:         i32 = -22;
pub const SYSCLR_MENU:                  i32 = -21;
pub const SYSCLR_WINDOW:                i32 = -20;
pub const SYSCLR_WINDOWFRAME:           i32 = -19;
pub const SYSCLR_MENUTEXT:              i32 = -18;
pub const SYSCLR_WINDOWTEXT:            i32 = -17;
pub const SYSCLR_TITLETEXT:             i32 = -16;
pub const SYSCLR_ACTIVEBORDER:          i32 = -15;
pub const SYSCLR_INACTIVEBORDER:        i32 = -14;
pub const SYSCLR_APPWORKSPACE:          i32 = -13;
pub const SYSCLR_HELPBACKGROUND:        i32 = -12;
pub const SYSCLR_HELPTEXT:              i32 = -11;
pub const SYSCLR_HELPHILITE:            i32 = -10;
pub const SYSCLR_CSYSCOLORS:            u32 = 41;
pub const PMERR_INV_LENGTH_OR_COUNT:      u32 = 0x2092;

// WinScrollWindow options (<pmwin.h>).
pub const SW_SCROLLCHILDREN: u32 = 1;
pub const SW_INVALIDATERGN:  u32 = 2;

// Region complexity (<pmgpi.h>), returned by WinScrollWindow.
pub const RGN_ERROR:   u32 = 0;
pub const RGN_NULL:    u32 = 1;
pub const RGN_RECT:    u32 = 2;
pub const RGN_COMPLEX: u32 = 3;

// ── Regions, clipping, areas, paths and polygons (<pmgpi.h>, <pmerr.h>) ─────
// GpiCombineRegion lMode.
pub const CRGN_OR:   u32 = 1;
pub const CRGN_COPY: u32 = 2;
pub const CRGN_XOR:  u32 = 4;
pub const CRGN_AND:  u32 = 6;
pub const CRGN_DIFF: u32 = 7;
// GpiEqualRegion results.
pub const EQRGN_ERROR:    u32 = 0;
pub const EQRGN_NOTEQUAL: u32 = 1;
pub const EQRGN_EQUAL:    u32 = 2;
/// `GpiSetClipRegion` old-region result on error.
pub const HRGN_ERROR: u32 = 0xFFFF_FFFF;
// GpiPtInRegion results.
pub const PRGN_ERROR:   u32 = 0;
pub const PRGN_OUTSIDE: u32 = 1;
pub const PRGN_INSIDE:  u32 = 2;
/// `GpiPtVisible`'s and `GpiRectVisible`'s answers (`<pmgpi.h>`).
pub const PVIS_INVISIBLE: u32 = 1;
pub const PVIS_VISIBLE:   u32 = 2;
pub const RVIS_INVISIBLE: u32 = 1;
pub const RVIS_PARTIAL:   u32 = 2;
pub const RVIS_VISIBLE:   u32 = 3;
// GpiRectInRegion results.
pub const RRGN_ERROR:   u32 = 0;
pub const RRGN_OUTSIDE: u32 = 1;
pub const RRGN_PARTIAL: u32 = 2;
pub const RRGN_INSIDE:  u32 = 3;
// RGNRECT ulDirection.
pub const RECTDIR_LFRT_TOPBOT: u32 = 1;
pub const RECTDIR_RTLF_TOPBOT: u32 = 2;
pub const RECTDIR_LFRT_BOTTOP: u32 = 3;
pub const RECTDIR_RTLF_BOTTOP: u32 = 4;
// GpiBeginArea flOptions.
pub const BA_NOBOUNDARY: u32 = 0;
pub const BA_BOUNDARY:   u32 = 1;
pub const BA_ALTERNATE:  u32 = 0;
pub const BA_WINDING:    u32 = 2;
pub const BA_INCL:       u32 = 0;
pub const BA_EXCL:       u32 = 8;
// GpiFillPath / GpiPathToRegion lOptions.
pub const FPATH_ALTERNATE: u32 = 0;
pub const FPATH_WINDING:   u32 = 2;
pub const FPATH_INCL:      u32 = 0;
pub const FPATH_EXCL:      u32 = 8;
/// GpiModifyPath lMode.
pub const MPATH_STROKE: u32 = 6;
// GpiSetClipPath lOptions.
pub const SCP_ALTERNATE: u32 = 0;
pub const SCP_WINDING:   u32 = 2;
pub const SCP_AND:       u32 = 4;
pub const SCP_RESET:     u32 = 0;
pub const SCP_INCL:      u32 = 0;
pub const SCP_EXCL:      u32 = 8;
// GpiPolygons flOptions / flModel.
pub const POLYGON_NOBOUNDARY: u32 = 0;
pub const POLYGON_BOUNDARY:   u32 = 1;
pub const POLYGON_ALTERNATE:  u32 = 0;
pub const POLYGON_WINDING:    u32 = 2;
pub const POLYGON_INCL:       u32 = 0;
pub const POLYGON_EXCL:       u32 = 8;
pub const POLYGON_FILL:       u32 = 0;
pub const POLYGON_NOFILL:     u32 = 16;
/// Size of a `POLYGON` (ULONG ulPoints, PPOINTL aPointl).
pub const POLYGON_SIZE: u32 = 8;
/// Size of a `RGNRECT` (ircStart, crc, crcReturned, ulDirection).
pub const RGNRECT_SIZE: u32 = 16;
// Errors of these calls.
pub const PMERR_ALREADY_IN_AREA:       u32 = 0x2001;
pub const PMERR_ALREADY_IN_PATH:       u32 = 0x2003;
pub const PMERR_COORDINATE_OVERFLOW:   u32 = 0x2014;
pub const PMERR_HRGN_BUSY:             u32 = 0x2034;
pub const PMERR_INSUFFICIENT_MEMORY:   u32 = 0x203E;
pub const PMERR_ACCESS_DENIED:         u32 = 0x150D;
pub const PMERR_MEMORY_DEALLOCATION_ERR: u32 = 0x1113;
pub const PMERR_RESOURCE_DEPLETION:    u32 = 0x20F9;
/// A local identifier outside 1–254 (`GpiCreateLogFont`).
pub const PMERR_INV_SETID:             u32 = 0x20CA;
/// `PMERR_INV_HBITMAP` (`<pmerr.h>`): no such bitmap.
pub const PMERR_INV_HBITMAP:           u32 = 0x207B;
/// `PMERR_INV_PATTERN_SET_ATTR` (`<pmerr.h>`): a pattern set that is no
/// tagged bitmap's local identifier.
pub const PMERR_INV_PATTERN_SET_ATTR:  u32 = 0x20B2;
/// `PMERR_SETID_IN_USE` (`<pmerr.h>`): a local identifier a font or a
/// bitmap holds already.
pub const PMERR_SETID_IN_USE:          u32 = 0x2102;
pub const PMERR_INVALID_PARAMETERS:    u32 = 0x1208;
pub const PMERR_INVALID_SESSION_ID:    u32 = 0x120B;
pub const PMERR_INV_AREA_CONTROL:      u32 = 0x2041;
pub const PMERR_ALREADY_IN_SEG: u32 = 0x2004;
pub const PMERR_AREA_INCOMPLETE: u32 = 0x2005;
pub const PMERR_BITMAP_NOT_FOUND: u32 = 0x200A;
pub const PMERR_CALLED_SEG_IS_CHAINED: u32 = 0x200D;
pub const PMERR_CALLED_SEG_IS_CURRENT: u32 = 0x200E;
pub const PMERR_CALLED_SEG_NOT_FOUND: u32 = 0x200F;
pub const PMERR_DYNAMIC_SEG_ZERO_INV: u32 = 0x2029;
pub const PMERR_INV_ANGLE_PARM: u32 = 0x203F;
pub const PMERR_INV_ARC_CONTROL: u32 = 0x2040;
pub const PMERR_INV_ATTR_MODE: u32 = 0x2043;
pub const PMERR_INV_BITBLT_MIX: u32 = 0x2046;
pub const PMERR_INV_BOX_CONTROL: u32 = 0x2049;
pub const PMERR_INV_DRAWING_MODE: u32 = 0x2065;
pub const PMERR_INV_DRAW_CONTROL: u32 = 0x2063;
pub const PMERR_INV_DRAW_VALUE: u32 = 0x2064;
pub const PMERR_INV_FOR_THIS_DC_TYPE: u32 = 0x2074;
/// More of the *GPI Reference*'s errors (`<pmerr.h>`).
pub const PMERR_BITMAP_IN_USE: u32 = 0x2008;
pub const PMERR_BITMAP_IS_SELECTED: u32 = 0x2009;
pub const PMERR_DC_IS_ASSOCIATED: u32 = 0x2017;
pub const PMERR_INCORRECT_DC_TYPE: u32 = 0x203C;
pub const PMERR_INV_BITBLT_STYLE: u32 = 0x2047;
pub const PMERR_INV_BITMAP_DIMENSION: u32 = 0x2048;
pub const PMERR_INV_CODEPAGE: u32 = 0x2052;
pub const PMERR_INV_COLOR_DATA: u32 = 0x2054;
pub const PMERR_INV_COLOR_OPTIONS: u32 = 0x2057;
pub const PMERR_INV_COLOR_START_INDEX: u32 = 0x2058;
pub const PMERR_INV_QUERY_ELEMENT_NO: u32 = 0x20BC;
pub const PMERR_INV_SCAN_START: u32 = 0x20C4;
pub const PMERR_INV_USAGE_PARM: u32 = 0x20D1;
pub const PMERR_NOT_CREATED_BY_DEVOPENDC: u32 = 0x20DC;
pub const PMERR_NOT_IN_DRAW_MODE: u32 = 0x20DE;
pub const PMERR_PEL_IS_CLIPPED: u32 = 0x20EF;
pub const PMERR_PEL_NOT_AVAILABLE: u32 = 0x20F0;
pub const PMERR_PS_IS_ASSOCIATED: u32 = 0x20F5;
pub const PMERR_INV_IN_RETAIN_MODE: u32 = 0x208C;
pub const PMERR_INV_IN_SEG: u32 = 0x208D;
pub const PMERR_INV_INFO_TABLE: u32 = 0x208F;
pub const PMERR_INV_MICROPS_DRAW_CONTROL: u32 = 0x20A0;
pub const PMERR_INV_MICROPS_FUNCTION: u32 = 0x20A1;
pub const PMERR_INV_MODE_FOR_OPEN_DYN: u32 = 0x20A4;
pub const PMERR_INV_MODE_FOR_REOPEN_SEG: u32 = 0x20A5;
pub const PMERR_INV_MULTIPLIER: u32 = 0x20A7;
pub const PMERR_INV_ORDERING_PARM: u32 = 0x20AB;
pub const PMERR_INV_SEG_ATTR: u32 = 0x20C5;
pub const PMERR_INV_SEG_ATTR_VALUE: u32 = 0x20C6;
pub const PMERR_INV_SEG_NAME: u32 = 0x20C8;
pub const PMERR_INV_STOP_DRAW_VALUE: u32 = 0x20CF;
pub const PMERR_NOT_IN_SEG: u32 = 0x20E3;
pub const PMERR_NO_BITMAP_SELECTED: u32 = 0x20E4;
pub const PMERR_PATH_INCOMPLETE: u32 = 0x20EC;
pub const PMERR_PS_BUSY: u32 = 0x20F4;
pub const PMERR_SEG_AND_REFSEG_ARE_SAME: u32 = 0x20FA;
pub const PMERR_SEG_CALL_RECURSIVE: u32 = 0x20FB;
pub const PMERR_SEG_CALL_STACK_EMPTY: u32 = 0x20FC;
pub const PMERR_SEG_CALL_STACK_FULL: u32 = 0x20FD;
pub const PMERR_SEG_NOT_CHAINED: u32 = 0x20FF;
pub const PMERR_SEG_NOT_FOUND: u32 = 0x2100;
pub const PMERR_SEG_STORE_LIMIT_EXCEEDED: u32 = 0x2101;
pub const PMERR_STOP_DRAW_OCCURRED: u32 = 0x2105;
pub const PMERR_UNCHAINED_SEG_ZERO_INV: u32 = 0x2108;
pub const PMERR_INV_CLIP_PATH_OPTIONS: u32 = 0x2051;
pub const PMERR_INV_COORDINATE:        u32 = 0x205B;
pub const PMERR_INV_BOX_ROUNDING_PARM: u32 = 0x204A;
pub const PMERR_INV_FILL_PATH_OPTIONS: u32 = 0x2070;
pub const PMERR_INV_HRGN:              u32 = 0x2080;
pub const PMERR_INV_IN_AREA:           u32 = 0x2085;
pub const PMERR_INV_IN_PATH:           u32 = 0x208B;
pub const PMERR_INV_MODIFY_PATH_MODE:  u32 = 0x20A6;
pub const PMERR_INV_PATH_ID:           u32 = 0x20AE;
pub const PMERR_INV_RECT:              u32 = 0x20BD;
pub const PMERR_INV_REGION_CONTROL:    u32 = 0x20BE;
pub const PMERR_INV_REGION_MIX_MODE:   u32 = 0x20BF;
pub const PMERR_INV_RESERVED_FIELD:    u32 = 0x20C1;
pub const PMERR_INV_SHARPNESS_PARM:    u32 = 0x20CD;
pub const PMERR_NOT_IN_AREA:           u32 = 0x20DD;
pub const PMERR_NOT_IN_PATH:           u32 = 0x20E1;
pub const PMERR_PATH_UNKNOWN:          u32 = 0x20EE;
pub const PMERR_REGION_IS_CLIP_REGION: u32 = 0x20F8;

// WinDrawBorder flCmd (<pmwin.h>): a raster operation (DB_ROP) and flags.
pub const DB_PATCOPY:     u32 = 0x0000;
pub const DB_PATINVERT:   u32 = 0x0001;
pub const DB_DESTINVERT:  u32 = 0x0002;
pub const DB_AREAMIXMODE: u32 = 0x0003;
pub const DB_ROP:         u32 = 0x0007;
pub const DB_INTERIOR:    u32 = 0x0008;
pub const DB_AREAATTRS:   u32 = 0x0010;
pub const DB_STANDARD:    u32 = 0x0100;
pub const DB_DLGBORDER:   u32 = 0x0200;
/// The two flags no IBM header names (ADR-0218, unverified): a border that
/// makes the rectangle stand out, and one that sinks it.
pub const DB_RAISED:      u32 = 0x0400;
pub const DB_DEPRESSED:   u32 = 0x0800;

// WinDrawText flags (<pmwin.h>).
pub const DT_LEFT:            u32 = 0x0000_0000;
pub const DT_QUERYEXTENT:     u32 = 0x0000_0002;
pub const DT_UNDERSCORE:      u32 = 0x0000_0010;
pub const DT_STRIKEOUT:       u32 = 0x0000_0020;
pub const DT_TEXTATTRS:       u32 = 0x0000_0040;
pub const DT_EXTERNALLEADING: u32 = 0x0000_0080;
pub const DT_CENTER:          u32 = 0x0000_0100;
pub const DT_RIGHT:           u32 = 0x0000_0200;
pub const DT_TOP:             u32 = 0x0000_0000;
pub const DT_VCENTER:         u32 = 0x0000_0400;
pub const DT_BOTTOM:          u32 = 0x0000_0800;
pub const DT_HALFTONE:        u32 = 0x0000_1000;
pub const DT_MNEMONIC:        u32 = 0x0000_2000;
pub const DT_WORDBREAK:       u32 = 0x0000_4000;
pub const DT_ERASERECT:       u32 = 0x0000_8000;

// Profile (Prf*) errors (<pmerr.h>).
pub const PMERR_BUFFER_TOO_SMALL:         u32 = 0x110B;
/// `PRFPROFILE` (`PrfQueryProfile`, `PrfReset`): cchUserName, pszUserName,
/// cchSysName, pszSysName.
pub const PRFPROFILE_SIZE: u32 = 16;
/// Posted to every message queue when `PrfReset` changes the user profile.
pub const PL_ALTERED: u32 = 0x008E;
pub const PMERR_INVALID_INI_FILE_HANDLE:  u32 = 0x1115;
pub const PMERR_INVALID_PROGRAM_HANDLE:   u32 = 0x110F;
/// The program list's top group (`SGH_ROOT`, `pmwin.h`).
pub const SGH_ROOT: u32 = 0xFFFF_FFFF;
pub const PMERR_INI_FILE_IS_SYS_OR_USER:  u32 = 0x1124;
pub const PMERR_OPENING_INI_FILE:         u32 = 0x1301;
pub const PMERR_INI_FILE_CORRUPT:         u32 = 0x1302;
pub const PMERR_INVALID_PARM:             u32 = 0x1303;
pub const PMERR_NOT_IN_IDX:               u32 = 0x1304;
pub const PMERR_INI_WRITE_FAIL:           u32 = 0x1306;

// Profile handles (<pmwin.h>, INCL_WINSHELLDATA): HINI_PROFILE is both the
// user and the system profile (user first), the others one of them.
pub const HINI_PROFILE:       u32 = 0;
pub const HINI_USERPROFILE:   u32 = 0xFFFF_FFFF; // (HINI)-1
pub const HINI_SYSTEMPROFILE: u32 = 0xFFFF_FFFE; // (HINI)-2

// Help Manager (<pmhelp.h>): HM_* messages start at HM_MSG_BASE.
pub const HM_MSG_BASE:          u32 = 0x0220;
pub const HM_DISMISS_WINDOW:    u32 = HM_MSG_BASE + 0x0001;
pub const HM_DISPLAY_HELP:      u32 = HM_MSG_BASE + 0x0002;
pub const HM_EXT_HELP:          u32 = HM_MSG_BASE + 0x0003;
pub const HM_SET_ACTIVE_WINDOW: u32 = HM_MSG_BASE + 0x0004;
pub const HM_LOAD_HELP_TABLE:   u32 = HM_MSG_BASE + 0x0005;
pub const HM_CREATE_HELP_TABLE: u32 = HM_MSG_BASE + 0x0006;
pub const HM_SET_HELP_WINDOW_TITLE: u32 = HM_MSG_BASE + 0x0007;
pub const HM_SET_SHOW_PANEL_ID: u32 = HM_MSG_BASE + 0x0008;
pub const HM_REPLACE_HELP_FOR_HELP: u32 = HM_MSG_BASE + 0x0009;
/// Another name of it (`pmhelp.h`).
#[cfg(test)]
pub const HM_REPLACE_USING_HELP: u32 = HM_REPLACE_HELP_FOR_HELP;
pub const HM_HELP_INDEX:        u32 = HM_MSG_BASE + 0x000A;
pub const HM_HELP_CONTENTS:     u32 = HM_MSG_BASE + 0x000B;
pub const HM_KEYS_HELP:         u32 = HM_MSG_BASE + 0x000C;
pub const HM_SET_HELP_LIBRARY_NAME: u32 = HM_MSG_BASE + 0x000D;
pub const HM_QUERY:             u32 = HM_MSG_BASE + 0x001C;
pub const HM_SET_COVERPAGE_SIZE: u32 = HM_MSG_BASE + 0x001D;
// What the Help Manager sends the application's active window.
pub const HM_ERROR:                 u32 = HM_MSG_BASE + 0x000E;
pub const HM_HELPSUBITEM_NOT_FOUND: u32 = HM_MSG_BASE + 0x000F;
pub const HM_QUERY_KEYS_HELP:       u32 = HM_MSG_BASE + 0x0010;
pub const HM_EXT_HELP_UNDEFINED:    u32 = HM_MSG_BASE + 0x0012;
/// A help link's `reftype=inform` (mp1: its `res=` number).
pub const HM_INFORM:                u32 = HM_MSG_BASE + 0x0014;
pub const HM_TUTORIAL:              u32 = HM_MSG_BASE + 0x0011;
pub const HM_ACTIONBAR_COMMAND:     u32 = HM_MSG_BASE + 0x0013;
pub const HM_QUERY_DDF_DATA:        u32 = HM_MSG_BASE + 0x001A;
pub const HM_NOTIFY:                u32 = HM_MSG_BASE + 0x0022;
// The program's own text and the communication object (ADR-0254).
pub const HM_SET_OBJCOM_WINDOW: u32 = HM_MSG_BASE + 0x0018;
pub const HM_INVALIDATE_DDF_DATA: u32 = HM_MSG_BASE + 0x001B;
pub const HM_SET_USERDATA:      u32 = HM_MSG_BASE + 0x0023;
pub const HM_CONTROL:           u32 = HM_MSG_BASE + 0x0024;
// HM_DISPLAY_HELP's mp2: mp1 is a panel number, or a panel name.
pub const HM_RESOURCEID: u32 = 0;
pub const HM_PANELNAME:  u32 = 1;
// What a help instance answers when it cannot show a panel (<pmhelp.h>).
pub const HMERR_HELPTABLE_UNDEFINE:       u32 = 0x0000_1009;
pub const HMERR_HELP_INSTANCE_UNDEFINE:   u32 = 0x0000_100A;
pub const HMERR_HELPITEM_NOT_FOUND:       u32 = 0x0000_100B;
pub const HMERR_INVALID_HELPSUBITEM_SIZE: u32 = 0x0000_100C;
pub const HMERR_INDEX_NOT_FOUND:          u32 = 0x0000_2001;
pub const HMERR_CONTENT_NOT_FOUND:        u32 = 0x0000_2002;
pub const HMERR_OPEN_LIB_FILE:    u32 = 0x0000_2003;
pub const HMERR_INVALID_LIB_FILE: u32 = 0x0000_2006;
pub const HMERR_NO_MEMORY:        u32 = 0x0000_2007;
pub const HMERR_PANEL_NOT_FOUND:  u32 = 0x0000_2010;

// ── Process ids (`pib_ulpid` / `pib_ulppid`, `inherit.rs`) ──────────────────

/// PIB byte offset of `pib_ulpid`.
pub const PIB_PID_OFFSET: u32 = 0x00;
/// PIB byte offset of `pib_ulppid`.
pub const PIB_PPID_OFFSET: u32 = 0x04;
/// PIB byte offset of `pib_pchcmd` (the command line).
pub const PIB_PCHCMD_OFFSET: u32 = 0x0C;
/// The parent id of a process started without a Warpine parent.
pub const NO_PARENT_PROCESS_ID: u32 = 0;
/// The first id a session gives a child process; ids below it are never
/// handed out, so they cannot meet `PROCESS_ID`.
pub const FIRST_CHILD_PROCESS_ID: u32 = 100;
/// The largest process id: ids stay within the 16-bit `PID` of the 16-bit
/// API; after it, numbering starts again at `FIRST_CHILD_PROCESS_ID`.
pub const MAX_PROCESS_ID: u32 = 0xFFFF;

#[cfg(test)]
mod header_tests {
    //! Every constant named after an OS/2 toolkit `#define` must have the
    //! header's value: guest programs are compiled against those headers.
    //! Runs when the Open Watcom headers are installed
    //! (`./vendor/setup_watcom.sh`); they are not part of the repository.

    use std::collections::{HashMap, HashSet};
    use std::path::Path;

    /// Constants that share a toolkit name but mean something else here.
    const NOT_TOOLKIT: &[&str] = &[
    ];

    fn parse_int(token: &str) -> Option<i64> {
        let t = token.trim().replace('_', "");
        let (neg, t) = t.strip_prefix('-').map_or((false, t.as_str()), |r| (true, r));
        let t = t.trim_end_matches(['L', 'l', 'U', 'u']);
        let v = match t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
            Some(hex) => i64::from_str_radix(hex, 16).ok()?,
            None => t.parse().ok()?,
        };
        Some(if neg { -v } else { v })
    }

    /// The value of a `#define NAME value` line: a plain number, optionally
    /// in parentheses and with a cast such as `(HWND)1`.
    fn define_value(rest: &str) -> Option<i64> {
        let rest = rest.split("/*").next()?.split("//").next()?.trim();
        let mut t = rest.trim_start_matches('(').trim_end_matches(')').trim();
        if let Some(i) = t.find(')') {
            t = t[i + 1..].trim().trim_start_matches('(').trim_end_matches(')');
        }
        parse_int(t)
    }

    fn header_values(dir: &Path) -> HashMap<String, HashSet<i64>> {
        let mut out: HashMap<String, HashSet<i64>> = HashMap::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(d) = stack.pop() {
            for entry in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.extension().is_some_and(|e| e == "h") {
                    let text = String::from_utf8_lossy(&std::fs::read(&path).unwrap()).into_owned();
                    for line in text.lines() {
                        let Some(rest) = line.trim_start().strip_prefix("#define") else { continue };
                        let mut parts = rest.trim_start().splitn(2, char::is_whitespace);
                        let (Some(name), Some(value)) = (parts.next(), parts.next()) else { continue };
                        if let Some(v) = define_value(value) {
                            out.entry(name.to_string()).or_default().insert(v);
                        }
                    }
                }
            }
        }
        out
    }

    /// `(file:line, name, value, bits)` of every integer `const` in `src/`.
    fn source_constants(dir: &Path) -> Vec<(String, String, i64, u32)> {
        let mut out = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(d) = stack.pop() {
            for entry in std::fs::read_dir(&d).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                if path.extension().is_none_or(|e| e != "rs") { continue; }
                let text = std::fs::read_to_string(&path).unwrap();
                for (i, line) in text.lines().enumerate() {
                    let Some(pos) = line.find("const ") else { continue };
                    let decl = &line[pos + 6..];
                    let Some((name, rest)) = decl.split_once(':') else { continue };
                    let Some((ty, value)) = rest.split_once('=') else { continue };
                    let bits = match ty.trim() {
                        "u8" | "i8" => 8, "u16" | "i16" => 16, "u32" | "i32" => 32, _ => continue,
                    };
                    let value = value.split(';').next().unwrap_or("").trim();
                    let value = value.split(" as ").next().unwrap_or("");
                    if let Some(v) = parse_int(value) {
                        out.push((format!("{}:{}", path.display(), i + 1),
                                  name.trim().to_string(), v, bits));
                    }
                }
            }
        }
        out
    }

    #[test]
    fn constants_match_toolkit_headers() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let headers = root.join("vendor/watcom/h/os2");
        if !headers.is_dir() {
            eprintln!("skipped: Open Watcom headers not installed ({})", headers.display());
            return;
        }
        let defs = header_values(&headers);
        assert!(defs.contains_key("WM_COMMAND"), "header parsing found no PM messages");
        let mut wrong = Vec::new();
        let mut checked = 0;
        for (at, name, value, bits) in source_constants(&root.join("src")) {
            let Some(expected) = defs.get(&name) else { continue };
            if NOT_TOOLKIT.contains(&name.as_str()) { continue; }
            checked += 1;
            let mask = (1i64 << bits) - 1;
            if !expected.iter().any(|&e| e & mask == value & mask) {
                wrong.push(format!("{at}: {name} = {value:#x}, header {expected:x?}"));
            }
        }
        assert!(checked > 100, "only {checked} constants compared");
        // The WinGetLastError values must be compared, not skipped as unknown.
        for name in ["SEVERITY_NOERROR", "SEVERITY_WARNING", "SEVERITY_ERROR", "SEVERITY_SEVERE",
                     "SEVERITY_UNRECOVERABLE", "PMERR_INVALID_HWND", "PMERR_INVALID_HMQ",
                     "PMERR_NO_MSG_QUEUE", "PMERR_MSG_QUEUE_ALREADY_EXISTS",
                     "PMERR_PARAMETER_OUT_OF_RANGE", "PMERR_INVALID_FLAG", "PMERR_INVALID_HACCEL",
                     "QW_FRAMEOWNER", "QWL_MIN", "QWS_MIN", "HWND_THREADCAPTURE",
                     "SV_CURSORRATE", "TID_SCROLL", "SLM_SETSLIDERINFO", "SLN_SLIDERTRACK",
                     "SLS_PRIMARYSCALE2", "SDA_SLIDERARM", "VM_SETMETRICS", "VN_ENTER",
                     "VIA_DISABLED", "VS_RIGHTTOLEFT", "VDA_BACKGROUND"] {
            assert!(defs.contains_key(name), "{name} is not defined in the toolkit headers");
        }
        assert!(wrong.is_empty(), "constants differ from the toolkit headers:\n{}", wrong.join("\n"));
    }

    /// The `WC_*_ATOM` constants are named differently from the header's
    /// `WC_*` class names, so the test above does not see them.
    #[test]
    fn class_atoms_match_toolkit_headers() {
        use super::*;
        let headers = Path::new(env!("CARGO_MANIFEST_DIR")).join("vendor/watcom/h/os2");
        if !headers.is_dir() {
            eprintln!("skipped: Open Watcom headers not installed ({})", headers.display());
            return;
        }
        let defs = header_values(&headers);
        for (name, atom) in [
            ("WC_FRAME", WC_FRAME_ATOM), ("WC_COMBOBOX", WC_COMBOBOX_ATOM), ("WC_BUTTON", WC_BUTTON_ATOM),
            ("WC_MENU", WC_MENU_ATOM), ("WC_STATIC", WC_STATIC_ATOM), ("WC_ENTRYFIELD", WC_ENTRYFIELD_ATOM),
            ("WC_LISTBOX", WC_LISTBOX_ATOM), ("WC_SCROLLBAR", WC_SCROLLBAR_ATOM),
            ("WC_TITLEBAR", WC_TITLEBAR_ATOM), ("WC_MLE", WC_MLE_ATOM),
            ("WC_SPINBUTTON", WC_SPINBUTTON_ATOM), ("WC_CONTAINER", WC_CONTAINER_ATOM),
            ("WC_NOTEBOOK", WC_NOTEBOOK_ATOM), ("WC_SLIDER", WC_SLIDER_ATOM),
            ("WC_VALUESET", WC_VALUESET_ATOM), ("WC_CIRCULARSLIDER", WC_CIRCULARSLIDER_ATOM),
        ] {
            let expected = defs.get(name).unwrap_or_else(|| panic!("{name} not in the headers"));
            assert!(expected.contains(&(atom as i64)), "{name}: {atom:#x}, header {expected:x?}");
        }
    }
}

#[cfg(test)]
mod tests {
    /// Module names in any case, as OS/2's (bitwiseworks' LIBCN0.DLL
    /// imports `doscalls`).
    #[test]
    fn module_names_match_in_any_case() {
        assert_eq!(super::module_base("doscalls"), Some(0));
        assert_eq!(super::module_base("PmWin"), super::module_base("PMWIN"));
        assert_eq!(super::module_base("libcn0"), None);
    }
}
