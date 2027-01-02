// SPDX-License-Identifier: GPL-3.0-or-later

use super::constants::*;
use log::debug;

/// A present 32-bit TSS, busy (Intel SDM vol. 3, 3.5): TR is loaded with
/// it directly, never with `LTR`.
const GDT_ACCESS_BUSY_TSS: u8 = 0x8B;
/// 32-bit interrupt gates, present: DPL 0, and DPL 3 for the breakpoint.
const IDT_GATE_DPL0: u16 = 0x8E00;
const IDT_GATE_DPL3: u16 = 0xEE00;
/// The breakpoint exception (`INT3`), which API thunks raise.
const BREAKPOINT_VECTOR: u32 = 3;

/// The PMWIN and PMGPI calls Warpine dispatches, `(name, ordinal)` sorted by
/// name; build.rs reads them from the sub-dispatchers' arms.
mod pm_names {
    include!(concat!(env!("OUT_DIR"), "/pm_dispatch_names.rs"));
}

/// The VIO, KBD and MOU calls, `(module, name, ordinal)`: build.rs, from
/// the def.
mod text_names {
    include!(concat!(env!("OUT_DIR"), "/text_names.rs"));
}

/// Those only the system makes, which answer with their error (ADR-0220).
const REFUSED_TEXT_CALLS: &[(&str, &str, u32)] = &[
    ("VIOCALLS", "VioDeRegister", 6), ("VIOCALLS", "VioRegister", 45), ("VIOCALLS", "VioGlobalReg", 70),
    ("KBDCALLS", "KbdRegister", 8), ("KBDCALLS", "KbdDeRegister", 20),
];

/// The calls of the text modules, `(module, name, ordinal)`.
pub(crate) fn text_calls() -> impl Iterator<Item = &'static (&'static str, &'static str, u32)> {
    text_names::TEXT_NAMES.iter().chain(REFUSED_TEXT_CALLS)
}

/// Whether thunk `ordinal` is a call of the modules that are not in the
/// registry (VIO, KBD, MOU, PMWIN, PMGPI).
pub(crate) fn is_sub_dispatched(ordinal: u32) -> bool {
    let module = super::api_trace::module_for_ordinal(ordinal);
    let Some(own) = module_base(module).and_then(|base| ordinal.checked_sub(base)) else { return false };
    pm_dispatched(module).is_some_and(|t| t.iter().any(|&(_, o)| o == own)) || text_calls().any(|&(m, _, o)| m == module && o == own)
}

/// The ordinal of what an import names in Warpine's own `module` (in
/// capitals); a name in any case but the registry's, which has its rules.
pub(crate) fn builtin_ordinal(module: &str, entry: &super::missing::Entry) -> Option<u32> {
    let name = match entry {
        super::missing::Entry::Ordinal(n) => return Some(*n),
        super::missing::Entry::Name(name) => name,
    };
    match module {
        "VIOCALLS" | "KBDCALLS" | "MOUCALLS" => text_calls().find(|(m, n, _)| *m == module && n.eq_ignore_ascii_case(name)).map(|&(.., o)| o),
        "PMWIN" | "PMGPI" => pm_ordinal_by_name(module, name),
        _ => super::api_registry::find_by_module_and_name(module, name).or_else(|| super::api_registry::retired_by_name(module, name)),
    }
}

/// The dispatched calls of a sub-dispatched PM module, or None for any other.
pub(super) fn pm_dispatched(module: &str) -> Option<&'static [(&'static str, u32)]> {
    match module {
        "PMWIN" => Some(pm_names::PMWIN_NAMES),
        "PMGPI" => Some(pm_names::PMGPI_NAMES),
        _ => None,
    }
}

/// The ordinal of a PMWIN or PMGPI call Warpine dispatches, found by name
/// (case-insensitively, as names of programs' own DLLs are).
pub(crate) fn pm_ordinal_by_name(module: &str, name: &str) -> Option<u32> {
    pm_dispatched(module)?.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|&(_, o)| o)
}

/// Ordinals of the built-in modules: each has 1024 thunks from its base
/// (SOM `SOM_ORDINALS`, PMMERGE `PMMERGE_ORDINALS`), ordinal 0 unused; DOSCALLS' last thunk is the exit
/// trap (`EXIT_TRAP_ADDR`), no ordinal. An import at or past the limit
/// names no API of its module.
pub(crate) fn builtin_ordinal_limit(module: &str) -> u32 {
    const MODULE_ORDINALS: u32 = 1024;
    const DOSCALLS_LAST: u32 = (EXIT_TRAP_ADDR as u64 - MAGIC_API_BASE) as u32;
    const _: () = assert!(DOSCALLS_LAST == MODULE_ORDINALS - 1);
    match module {
        "SOM" => SOM_ORDINALS,
        "PMMERGE" => PMMERGE_ORDINALS,
        "DOSCALLS" => DOSCALLS_LAST,
        _ => MODULE_ORDINALS,
    }
}

/// Whether `module.ordinal` is one of DOSCALLS' absolute symbols, whose
/// value is a selector, not an address: `DOS32TIB` (the TIB's) and
/// `DosLocalInfo` / `DosGlobalInfo` (the information segments').
pub(crate) fn is_absolute_import(module: &str, ordinal: u32) -> bool {
    module.eq_ignore_ascii_case("DOSCALLS")
        && matches!(ordinal, DOSCALLS_DOS32TIB | DOSCALLS_DOSLOCALINFO | DOSCALLS_DOSGLOBALINFO)
}

impl super::Loader {
    /// The descriptor `selector` names: in the LDT (its TI bit set,
    /// ADR-0134) or the GDT; 0 (a null descriptor) past either table.
    pub(crate) fn descriptor(&self, selector: u16) -> u64 {
        let index = u32::from(selector >> 3);
        let (table, count) = if selector & SELECTOR_TI != 0 { (LDT_BASE, NUM_TILES) } else { (GDT_BASE, GDT_ENTRY_COUNT) };
        if index >= count { return 0; }
        self.system_read::<u64>(table + index * 8).unwrap_or(0)
    }

    /// Write LDT tile `addr >> 16`'s descriptor (ADR-0134): `code` makes it
    /// execute/read, else read/write data; DPL 3, byte-granular `limit`.
    pub(crate) fn set_ldt_tile(&self, addr: u32, limit: u16, code: bool) {
        let access = super::ring::access_byte(super::ring::USER_RING, code);
        let index = addr / TILE_SIZE;
        assert!(index < NUM_TILES, "set_ldt_tile: {addr:#x} is past guest memory");
        self.system_write::<u64>(LDT_BASE + index * 8, Self::make_gdt_entry(index * TILE_SIZE, u32::from(limit), access, 0x00))
            .expect("set_ldt_tile: the LDT is in guest memory");
    }

    /// The base address of the descriptor `selector` names (GDT or LDT).
    pub(crate) fn gdt_entry_base(&self, selector: u16) -> u32 {
        let entry = self.descriptor(selector);
        let base_lo = ((entry >> 16) & 0xFFFF) as u32;
        let base_mid = ((entry >> 32) & 0xFF) as u32;
        let base_hi = ((entry >> 56) & 0xFF) as u32;
        base_lo | (base_mid << 16) | (base_hi << 24)
    }

    /// The limit of the descriptor `selector` names (GDT or LDT).
    #[cfg(test)]
    pub(crate) fn gdt_entry_limit(&self, selector: u16) -> u32 {
        let entry = self.descriptor(selector);
        let limit_lo = (entry & 0xFFFF) as u32;
        let limit_hi = ((entry >> 48) & 0x0F) as u32;
        limit_lo | (limit_hi << 16)
    }

    /// The value of Warpine's own `module.ordinal`: its thunk, whether or
    /// not the call is there (`missing.rs` asks that), or what the ordinal
    /// stands for where it is no call. 0 for an ordinal outside the
    /// module's range (code review 2026-12-08: it reached the next module's
    /// thunks, another API, or DOSCALLS.1023 the exit trap), and for a
    /// module that is not Warpine's.
    pub(crate) fn resolve_import(&self, module: &str, ordinal: u32) -> u64 {
        // Module names in any case, as OS/2's (LIBCN0.DLL imports `doscalls`).
        let module = module.to_ascii_uppercase();
        let module = module.as_str();
        // DOSCALLS' absolute symbol DOS32TIB: its value, the TIB's
        // selector, not a thunk.
        if module == "DOSCALLS" && ordinal == DOSCALLS_DOS32TIB {
            return u64::from(TIB_SEL);
        }
        // DosLocalInfo and DosGlobalInfo: the information segments'
        // selectors, the segments built for the import.
        if module == "DOSCALLS" && (ordinal == DOSCALLS_DOSLOCALINFO || ordinal == DOSCALLS_DOSGLOBALINFO) {
            let (global, local) = self.info_seg_selectors();
            return u64::from(if ordinal == DOSCALLS_DOSGLOBALINFO { global } else { local });
        }
        // SOM.DLL exports data too: their addresses, not thunks (som.rs).
        if module == "SOM" && let Some(at) = self.som_data_address(ordinal) {
            return at as u64;
        }
        match module_base(module) {
            Some(base) if ordinal != 0 && ordinal < builtin_ordinal_limit(module) => MAGIC_API_BASE + u64::from(base) + u64::from(ordinal),
            _ => 0,
        }
    }

    pub(crate) fn setup_stubs(&self) {
        for i in 0..STUB_AREA_SIZE {
            self.system_write::<u8>(MAGIC_API_BASE as u32 + i, 0xCC).expect("setup_stubs: write OOB");
        }
    }

    /// Build a GDT descriptor entry.
    pub(crate) fn make_gdt_entry(base: u32, limit: u32, access: u8, flags: u8) -> u64 {
        let mut entry: u64 = 0;
        entry |= (limit & 0xFFFF) as u64;
        entry |= ((base & 0xFFFF) as u64) << 16;
        entry |= (((base >> 16) & 0xFF) as u64) << 32;
        entry |= (access as u64) << 40;
        entry |= ((((limit >> 16) & 0x0F) as u64) | ((flags as u64) & 0xF0)) << 48;
        entry |= (((base >> 24) & 0xFF) as u64) << 56;
        entry
    }

    /// Set up GDT (with 16-bit tiled segments) and IDT for CPU exception handling.
    ///
    /// GDT layout:
    ///   [0] null, [1] 32-bit code (0x08), [2] 32-bit data (0x10), [3] FS data (0x18),
    ///   [4] 16-bit data alias (0x20, base=0, limit=0xFFFF) — SS for 16-bit stack,
    ///   [5] 16-bit code alias (0x28, base=0, limit=0xFFFF) — CS target for Far16 thunks,
    ///   [6..2053] 16-bit code tiles,
    ///   [2054..2056] ring-0 code, ring-0 data and the TSS (ADR-0113),
    ///   [2057] the LDT (ADR-0134), whose entry i is the 16-bit data tile at i * 64 KB.
    ///
    /// The tiled 16-bit descriptors allow OS/2 16:16 (selector:offset) addressing to work
    /// correctly for LSS, JMP FAR, CALL FAR, and other segmented instructions.
    pub(crate) fn setup_idt(&self) {
        use super::ring::access_byte;
        const NUM_VECTORS: u32 = 32;
        // The descriptors programs use are DPL 3 (ADR-0113), and the gates
        // enter ring 0 through ring 0's own code descriptor.
        let user_dpl = super::ring::USER_RING;
        let (user_code, user_data) = (access_byte(user_dpl, true), access_byte(user_dpl, false));
        let gate_cs = KERNEL_CODE_SEL;

        // ── GDT entries ──

        // Entry 0: null descriptor
        self.system_write::<u64>(GDT_BASE, 0).unwrap();
        // Entry 1 (selector 0x08): 32-bit code — base=0, limit=4GB, exec/read
        self.system_write::<u64>(GDT_BASE + 8, Self::make_gdt_entry(0, 0xFFFFF, user_code, 0xCF)).unwrap();
        // Entry 2 (selector 0x10): 32-bit data — base=0, limit=4GB, read/write
        self.system_write::<u64>(GDT_BASE + 16, Self::make_gdt_entry(0, 0xFFFFF, user_data, 0xCF)).unwrap();
        // Entry 3 (selector 0x18): FS data — the FS window, which each
        // thread's tables map to its own TIB (ADR-0110): reloading FS keeps
        // the thread's TIB, as OS/2's per-thread TIB selector does.
        self.system_write::<u64>(GDT_BASE + 24, Self::make_gdt_entry(FS_WINDOW, PAGE_SIZE - 1, user_data, 0x40)).unwrap();
        // Entry 4 (selector 0x20): 16-bit data alias — base=0, limit=0xFFFF, byte granular.
        // Used as SS by 16-bit thunk code when it loads a 16-bit stack segment.
        self.system_write::<u64>(GDT_BASE + 32, Self::make_gdt_entry(0, 0xFFFF, user_data, 0x00)).unwrap();
        // Entry 5 (selector 0x28): 16-bit code alias — base=0, limit=0xFFFF, byte granular,
        // exec+read. Required by Far16 thunk stubs that execute `JMP FAR 0x0028:xxxx` to switch
        // from 32-bit to 16-bit execution mode (e.g., calls into JPOS2DLL Far16 exports).
        self.system_write::<u64>(GDT_BASE + 40, Self::make_gdt_entry(0, 0xFFFF, user_code, 0x00)).unwrap();

        // The LDT (ADR-0134): tile i, [i*64KB .. (i+1)*64KB), is entry i,
        // selector (i << 3) | 7 — OS/2's tiling. 16-bit read/write data,
        // DPL 3, accessed bit set (the processor never writes the table);
        // the 16-bit thunk tile gets a code descriptor later
        // (`set_ldt_tile`). The code tiles of the 32-bit modules loaded
        // before this runs (`set_code_tiles`) stay: the table starts
        // zeroed, so a present entry is one the loader wrote.
        const PRESENT: u64 = 1 << 47;
        for i in 0..NUM_TILES {
            let at = LDT_BASE + i * 8;
            if self.system_read::<u64>(at).unwrap_or(0) & PRESENT != 0 { continue; }
            let entry = Self::make_gdt_entry(i * TILE_SIZE, 0xFFFF, user_data, 0x00);
            self.system_write::<u64>(at, entry).expect("setup_idt: LDT descriptor OOB");
        }
        const LDT_DESCRIPTOR_ACCESS: u8 = 0x82; // present, DPL 0, system, type 2 (LDT)
        self.system_write::<u64>(GDT_BASE + u32::from(LDT_SEL),
            Self::make_gdt_entry(LDT_BASE, LDT_SIZE - 1, LDT_DESCRIPTOR_ACCESS, 0x00)).expect("setup_idt: LDT's descriptor OOB");
        // Tiled 16-bit execute/read code descriptors: GDT[6..2054].
        // Same base/limit as data tiles, but with code (exec+read) access.
        // Used by 16:16 far JMP/CALL fixups targeting executable LX objects.
        for i in 0..NUM_CODE_TILES {
            let base = i * TILE_SIZE;
            let entry = Self::make_gdt_entry(base, 0xFFFF, user_code, 0x00); // 16-bit code, exec+read
            let entry_addr = GDT_BASE + (TILED_CODE_START_INDEX + i) * 8;
            self.system_write::<u64>(entry_addr, entry).expect("setup_idt: code tile descriptor OOB");
        }
        // Ring-0 code and data, and the TSS (ADR-0113): the descriptors an
        // exception from ring 3 enters through. Each thread's tables map
        // the TSS's base, the ring-0 window, to the thread's own page.
        let ring0 = [
            (KERNEL_CODE_SEL, Self::make_gdt_entry(0, 0xFFFFF, 0x9B, 0xCF)),
            (KERNEL_DATA_SEL, Self::make_gdt_entry(0, 0xFFFFF, 0x93, 0xCF)),
            (TSS_SEL, Self::make_gdt_entry(RING0_WINDOW, TSS_SIZE - 1, GDT_ACCESS_BUSY_TSS, 0x00)),
        ];
        for (sel, entry) in ring0 {
            self.system_write::<u64>(GDT_BASE + u32::from(sel), entry).expect("setup_idt: ring-0 descriptor OOB");
        }
        debug!("GDT: 6 fixed + {} tiled code + 3 ring-0 descriptors + the LDT; LDT: {} tiles", NUM_CODE_TILES, NUM_TILES);

        // ── IDT with exception handler stubs ──
        for i in 0..NUM_VECTORS {
            let handler_addr = IDT_HANDLER_BASE + i * 16;  // 16 bytes per handler
            // For exceptions with error codes (#DF=8, #TS=10, #NP=11, #SS=12, #GP=13, #PF=14, #AC=17):
            //   CPU pushes: [error_code] [EIP] [CS] [EFLAGS]
            // For exceptions without error codes:
            //   CPU pushes: [EIP] [CS] [EFLAGS]
            let has_error_code = matches!(i, 8 | 10 | 11 | 12 | 13 | 14 | 17);
            let mut off = 0u32;
            if !has_error_code {
                // PUSH 0 as fake error code to unify stack layout
                self.system_write::<u8>(handler_addr + off, 0x6A).unwrap(); // PUSH imm8
                self.system_write::<u8>(handler_addr + off + 1, 0x00).unwrap();
                off += 2;
            }
            // PUSH imm8 <vector number>
            self.system_write::<u8>(handler_addr + off, 0x6A).unwrap();
            self.system_write::<u8>(handler_addr + off + 1, i as u8).unwrap();
            off += 2;
            // INT 3
            self.system_write::<u8>(handler_addr + off, 0xCC).unwrap();

            // IDT entry: 32-bit interrupt gate
            let idt_entry_addr = IDT_BASE + i * 8;
            let offset_lo = (handler_addr & 0xFFFF) as u16;
            let offset_hi = ((handler_addr >> 16) & 0xFFFF) as u16;
            self.system_write::<u16>(idt_entry_addr, offset_lo).unwrap();
            self.system_write::<u16>(idt_entry_addr + 2, gate_cs).unwrap(); // code selector
            // `INT3` checks its gate's DPL like `INT n` (Intel SDM vol. 3,
            // 6.12.1.1): the breakpoint gate is DPL 3, so that API thunks
            // keep working from ring 3; a guest's other `INT n` faults.
            let attrs = if i == BREAKPOINT_VECTOR { IDT_GATE_DPL3 } else { IDT_GATE_DPL0 };
            self.system_write::<u16>(idt_entry_addr + 4, attrs).unwrap();
            self.system_write::<u16>(idt_entry_addr + 6, offset_hi).unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::mutex_ext::MutexExt;
    use super::super::missing::{Entry, Lack};

    /// Code review 2026-12-08: an import past a built-in module's
    /// ordinals resolves to nothing, not to the next module's thunks or
    /// the exit trap; DosQueryProcAddr finds no such ordinal either.
    #[test]
    fn imports_stay_in_their_module() {
        let l = crate::loader::Loader::new_mock();
        assert_eq!(l.resolve_import("DOSCALLS", 234), MAGIC_API_BASE + 234);
        assert_eq!(l.resolve_import("DOSCALLS", 1023), 0, "the exit trap");
        assert_eq!(l.resolve_import("DOSCALLS", 1024 + 1), 0, "QUECALLS' range");
        assert_eq!(l.resolve_import("PMWIN", 1024 + 356), 0, "PMGPI's range");
        assert_eq!(l.resolve_import("PMWIN", 0), 0);
        assert_eq!(l.resolve_import("LIBUNI", 1024), 0, "PMMERGE's thunks");
        assert_eq!(l.resolve_import("PMMERGE", PMMERGE_ORDINALS), 0, "the missing imports' thunks");
        assert_eq!(l.resolve_import("TCPIP32", 1023), MAGIC_API_BASE + (TCPIP32_BASE + 1023) as u64, "TCPIP32 has all 1024 now");
        assert_eq!(l.resolve_import("TCPIP64", 1023), MAGIC_API_BASE + (TCPIP64_BASE + 1023) as u64, "TCPIP64 has all 1024 now");
        assert_eq!(l.resolve_import("PMWP", 1023), MAGIC_API_BASE + (PMWP_BASE + 1023) as u64, "PMWP has all 1024 now");
        assert_eq!(l.resolve_import("SOM", 4000), MAGIC_API_BASE + (SOM_BASE + 4000) as u64);
        assert_eq!(l.resolve_import("SOM", SOM_ORDINALS), 0);
        assert_eq!(builtin_ordinal_limit("VIOCALLS"), 1024);
    }

    /// An import by name from a loaded DLL gets that DLL's export (in any
    /// case of the module's name); an unknown name, or a DLL not loaded,
    /// nothing.
    #[test]
    fn imports_by_name_reach_loaded_dlls() {
        use std::collections::HashMap;
        let l = crate::loader::Loader::new_mock();
        {
            let mut dm = l.shared.dll_mgr.lock_or_recover();
            let handle = dm.alloc_handle();
            dm.register(super::super::managers::LoadedDll { imports: Vec::new(),
                name: "LIBCN0".into(), handle, object_bases: vec![], object_sizes: vec![], exports_by_ordinal: HashMap::new(),
                exports_by_name: HashMap::from([("___read".to_string(), 0x0203_0040), ("Twin".to_string(), 0x0203_0050),
                                                ("TWIN".to_string(), 0x0203_0060)]), ref_count: 1, initterm_addr: None,
                is_builtin: false });
        }
        let find = |module: &str, name: &str| l.find_import(module, &Entry::Name(name.into()));
        assert_eq!(find("LIBCN0", "___read"), Ok(0x0203_0040));
        assert_eq!(find("LIBCN0", "___READ"), Ok(0x0203_0040), "another case: the one match");
        assert_eq!(find("LIBCN0", "___write"), Err(Lack::Export));
        // Names differing only in case keep their own addresses (code review 2026-12-09).
        assert_eq!((find("LIBCN0", "Twin"), find("LIBCN0", "TWIN")), (Ok(0x0203_0050), Ok(0x0203_0060)));
        assert_eq!(find("LIBCN0", "twin"), Err(Lack::Export), "ambiguous in another case");
        assert_eq!(find("LIBCX0", "___read"), Err(Lack::Module));
        assert_eq!(find("DOSCALLS", "DosSleep"), Ok(MAGIC_API_BASE as u32 + 229), "built-in modules as before");
        assert_eq!(find("DOSCALLS", "DosNoSuchCall"), Err(Lack::Call));
    }

    /// DOS32TIB (DOSCALLS 419) is an absolute symbol: an import gets the
    /// TIB's selector, the one in FS, not a thunk (bitwiseworks LIBCn
    /// loads it into FS); in any case of the module's name.
    #[test]
    fn dos32tib_imports_the_tib_selector() {
        let l = crate::loader::Loader::new_mock();
        assert_eq!(l.resolve_import("DOSCALLS", DOSCALLS_DOS32TIB), u64::from(TIB_SEL));
        assert_eq!(l.resolve_import("doscalls", 419), 0x1B);
        assert_eq!(l.resolve_import("doscalls", 418), MAGIC_API_BASE + 418, "its neighbours stay calls");
    }

    /// DosGlobalInfo (217) and DosLocalInfo (216) are absolute symbols:
    /// the information segments' selectors, the segments built for the
    /// import (the global one has the time, the local one the process).
    #[test]
    fn info_seg_imports_are_their_selectors() {
        use super::super::infoseg::{tile_selector, GINFOSEG_ADDR, LINFOSEG_ADDR};
        let l = crate::loader::Loader::new_mock();
        let global = l.resolve_import("DOSCALLS", DOSCALLS_DOSGLOBALINFO) as u16;
        let local = l.resolve_import("doscalls", DOSCALLS_DOSLOCALINFO) as u16;
        assert_eq!((global, local), (tile_selector(GINFOSEG_ADDR), tile_selector(LINFOSEG_ADDR)));
        assert_ne!(l.guest_read::<u32>(GINFOSEG_ADDR).unwrap(), 0, "the time is in");
        assert_eq!(l.guest_read::<u16>(LINFOSEG_ADDR).unwrap(), l.shared.process_id() as u16, "the process is in");
    }

    #[test]
    fn pm_calls_are_found_by_name_in_any_case() {
        assert_eq!(pm_ordinal_by_name("PMWIN", "WinCreateWindow"), Some(909));
        assert_eq!(pm_ordinal_by_name("PMWIN", "WINCREATEWINDOW"), Some(909));
        assert_eq!(pm_ordinal_by_name("PMGPI", "GpiBox"), Some(356));
        assert_eq!(pm_ordinal_by_name("PMWIN", "GpiBox"), None, "each module has its own table");
        assert_eq!(pm_ordinal_by_name("PMWIN", "WinNoSuchCall"), None);
        assert_eq!(pm_ordinal_by_name("DOSCALLS", "DosOpen"), None, "registry modules are not in these tables");
    }

    #[test]
    fn only_dispatched_ordinals_are_known() {
        let there = |module: &str, ordinal: u32| is_sub_dispatched(module_base(module).unwrap() + ordinal);
        assert!(there("PMWIN", 909) && there("PMGPI", 356) && there("VIOCALLS", 19) && there("KBDCALLS", 13) && there("MOUCALLS", 30));
        assert!(!there("PMWIN", 0) && !there("PMGPI", 366) && !there("VIOCALLS", 4) && !there("KBDCALLS", 6) && !there("MOUCALLS", 5));
        assert!(!there("DOSCALLS", 234), "in the registry");
    }

    /// The text modules' calls are the arms of their dispatchers.
    #[test]
    fn text_calls_are_those_dispatched() {
        for (module, src) in [("VIOCALLS", include_str!("viocalls.rs")), ("KBDCALLS", include_str!("kbdcalls.rs")), ("MOUCALLS", include_str!("moucalls.rs"))] {
            let src = src.split("#[cfg(test)]").next().unwrap();
            let arms: std::collections::BTreeSet<u32> = src.lines().map(str::trim).filter_map(|l| l.split_once("=>"))
                .flat_map(|(ords, _)| ords.split('|').map(|o| o.trim().parse().ok()).collect::<Option<Vec<u32>>>().unwrap_or_default()).collect();
            let named: std::collections::BTreeSet<u32> = text_calls().filter(|(m, ..)| *m == module).map(|&(.., o)| o).collect();
            assert!(named.iter().all(|o| arms.contains(o)), "{module}: {named:?} are not all dispatched");
            assert!(named.len() >= 18, "{module}");
        }
    }

    #[test]
    fn each_dispatched_pm_call_has_one_name_and_one_ordinal() {
        for module in ["PMWIN", "PMGPI"] {
            let table = pm_dispatched(module).expect("a PM table");
            let names: std::collections::HashSet<_> = table.iter().map(|(n, _)| n.to_ascii_uppercase()).collect();
            let ords: std::collections::HashSet<_> = table.iter().map(|&(_, o)| o).collect();
            assert_eq!(names.len(), table.len(), "{module}: a name dispatched at two ordinals");
            assert_eq!(ords.len(), table.len(), "{module}: an ordinal under two names");
        }
    }
}
