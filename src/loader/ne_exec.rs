// SPDX-License-Identifier: GPL-3.0-or-later

use super::constants::*;
use super::MutexExt;
use crate::ne::NeFile;
use crate::ne::header::{NeHeader, NeSegmentEntry};
use std::io;
use std::sync::atomic::Ordering;
use super::vm_backend::{VcpuBackend, GuestSegment};
use log::{info, debug, error, warn};

/// The offset in the 16-bit thunk tile of a built-in module's 16-bit entry
/// point `ordinal` (`None`: not a module with 16-bit entry points here, or
/// an ordinal past the module's thunks — code review 2026-12-08: it reached
/// the next module's, another call).
pub(crate) fn thunk_offset_16(module: &str, ordinal: u16) -> Option<u16> {
    /// The thunks of a module with a full range.
    const MODULE_ORDINALS: u32 = 1024;
    // Module names in any case, as OS/2's (bitwiseworks' LIBCN0.DLL
    // imports its 16-bit calls from `doscalls`).
    let (base, ordinals) = match module.to_ascii_uppercase().as_str() {
        "DOSCALLS" => (0, QUECALLS_BASE),
        // In the DOSCALLS range, past its 16-bit ordinals (ne_que16.rs).
        "QUECALLS" => (QUECALLS_BASE, QUECALLS_16),
        "VIOCALLS" => (VIOCALLS_BASE, MODULE_ORDINALS),
        "KBDCALLS" => (KBDCALLS_BASE, MODULE_ORDINALS),
        "MOUCALLS" => (MOUCALLS_BASE, MODULE_ORDINALS),
        "SESMGR" => (SESMGR_BASE, MODULE_ORDINALS),
        "NLS" => (NLS_BASE, MODULE_ORDINALS),
        "MSG" => (MSG_BASE, MODULE_ORDINALS),
        "PMSHAPI" => (PMSHAPI16_BASE, PMSHAPI_16),
        "OS2SM" => (OS2SM16_BASE, OS2SM_16),
        _ => return None,
    };
    if ordinal == 0 || u32::from(ordinal) >= ordinals { return None; }
    u16::try_from(base + u32::from(ordinal)).ok()
}

/// The size of NE segment `seg_num` (1-based) in memory, 1 to 65536 bytes:
/// its minimum allocation, and for the automatic data segment also the
/// header's initial local heap and, when the stack is in it (SS is that
/// segment), the initial stack — the NE header's `heap` and `stack` sizes
/// are added to the automatic data segment (unverified: Warpine's reading
/// of the NE format). 0 for a segment number past the table.
pub(crate) fn ne_segment_size(h: &NeHeader, segments: &[NeSegmentEntry], seg_num: usize) -> u32 {
    let Some(seg) = seg_num.checked_sub(1).and_then(|i| segments.get(i)) else { return 0 };
    let mut size = seg.actual_min_alloc();
    if seg_num == usize::from(h.auto_data_segment) {
        size += u32::from(h.initial_heap_size);
        if usize::from(h.stack_ss()) == seg_num {
            size += u32::from(h.initial_stack_size);
        }
    }
    size.clamp(1, TILE_SIZE)
}

/// The most segments an NE program has: its tiles from `NE_SEGMENT_BASE`
/// must end below the 16-bit thunk tile (code review 2026-12-03: a 255-
/// segment file reached the thunks and `MAGIC_API_BASE`).
pub const MAX_NE_SEGMENTS: usize = ((NE_THUNK_BASE - NE_SEGMENT_BASE) / TILE_SIZE) as usize;

/// The most links one NE relocation chain follows: one per word of a
/// 64 KB segment (a longer chain loops).
const MAX_CHAIN_LINKS: usize = 0x8000;

/// The LDT tile selector of NE segment `seg_num` (1-based): each segment
/// has a tile of its own from `NE_SEGMENT_BASE` (ADR-0134).
fn ne_segment_selector(seg_num: u32) -> u16 {
    ldt_selector(NE_SEGMENT_BASE + seg_num.wrapping_sub(1) * TILE_SIZE)
}

/// A program's entry point (CS) and stack (SS) must each name one of its
/// `count` segments. Segment 0 is no segment (code review 2026-12-08: a
/// program with CS or SS 0 started on the flat 32-bit selectors, in low
/// memory); only a DLL may have no entry point, and DLLs are not loaded here.
fn check_ne_start(h: &NeHeader, count: usize) -> io::Result<()> {
    let in_range = |seg: u16| (1..=count).contains(&usize::from(seg));
    if !in_range(h.entry_cs()) || !in_range(h.stack_ss()) {
        return Err(io::Error::new(io::ErrorKind::InvalidData,
            format!("NE entry point segment {} or stack segment {} is not one of the {count} segments",
                    h.entry_cs(), h.stack_ss())));
    }
    Ok(())
}

impl super::Loader {
    // ── NE (16-bit) loader methods ──

    /// Load an NE (16-bit) executable into guest memory from its file: a
    /// host file, or one a drive serves (a package's, ADR-0165).
    pub(crate) fn load_ne(&mut self, ne_file: &NeFile, path: &super::lx_loader::ModuleFile) -> io::Result<()> {
        let mut file = path.open(&self.shared)?;
        let shift = ne_file.header.alignment_shift_count;
        let bad = |what: &str| io::Error::new(io::ErrorKind::InvalidData, what.to_string());
        let count = ne_file.segment_table.len();
        if count > MAX_NE_SEGMENTS {
            return Err(bad("too many NE segments"));
        }
        check_ne_start(&ne_file.header, count)?;

        for (i, seg) in ne_file.segment_table.iter().enumerate() {
            let guest_addr = NE_SEGMENT_BASE + (i as u32) * TILE_SIZE;
            let data = super::ne_dll16::ne_segment_bytes(&mut *file, seg, shift)?;
            let data_len = data.len();
            if !data.is_empty() {
                self.guest_write_bytes(guest_addr, &data).ok_or_else(|| bad("NE segment outside the program area"))?;
            }
            debug!("  NE Segment {}: {} bytes at 0x{:08X} ({})",
                i + 1, data_len, guest_addr, if seg.is_code() { "CODE" } else { "DATA" });
        }

        // The resources (each a segment of its own) for DosGetResource.
        {
            let mut res = self.shared.resource_mgr.lock_or_recover();
            for r in &ne_file.resources {
                let i = usize::from(r.segment) - 1;
                if let Some(seg) = ne_file.segment_table.get(i) {
                    res.add(super::managers::EXE_RESOURCE_MODULE, r.type_id, r.name_id,
                            NE_SEGMENT_BASE + i as u32 * TILE_SIZE, super::ne_dll16::ne_loaded_length(seg));
                }
            }
        }
        let bases: Vec<u32> = (0..ne_file.segment_table.len() as u32).map(|i| NE_SEGMENT_BASE + i * TILE_SIZE).collect();
        // The DLLs of the program's own it imports load here (ne_dll16.rs);
        // one missing ends the start, as on OS/2.
        self.apply_ne_fixups(ne_file, &bases, false).map_err(|(rc, name)| {
            io::Error::other(format!("cannot load the 16-bit DLL {name}: error {rc}"))
        })
    }

    /// Apply the NE relocations of a module whose segment `i` (from 0) is
    /// at `bases[i]`: imports from built-in modules go to their 16-bit
    /// thunks, imports from DLLs of the program's own load them
    /// (ne_dll16.rs; `ldt_ready`: their descriptors can be set at once).
    /// The error and the module name when an import cannot be resolved.
    pub(crate) fn apply_ne_fixups(&self, ne_file: &NeFile, bases: &[u32], ldt_ready: bool) -> Result<(), (u32, String)> {
        use crate::ne::header::*;
        use super::ne_dll16::Import16;

        let seg_base = |seg_num: u8| bases.get(usize::from(seg_num).wrapping_sub(1)).copied();
        let module_name = |index: u16| ne_file.imported_modules
            .get(usize::from(index).wrapping_sub(1)).map(String::as_str).unwrap_or("?");

        for (seg_idx, relocs) in ne_file.relocations_by_segment.iter().enumerate() {
            let Some(&seg_guest_base) = bases.get(seg_idx) else { continue };
            let seg_size = ne_segment_size(&ne_file.header, &ne_file.segment_table, seg_idx + 1);

            for reloc in relocs {
                // Resolve the target value
                let (target_offset, target_selector) = match &reloc.target {
                    // A movable segment's reference (segment byte 0xFF)
                    // names an entry-table ordinal in its offset field.
                    NeRelocationTarget::InternalRef { segment_num: ENTRY_MOVABLE, offset } => {
                        let Some((segment, offset)) = ne_file.entries.iter()
                            .find(|e| e.ordinal == *offset).map(|e| (e.segment_num, e.offset)) else {
                            warn!("NE fixup to movable entry {} not in the entry table", offset);
                            continue;
                        };
                        let Some(base) = seg_base(segment) else { continue };
                        (offset, ldt_selector(base))
                    }
                    NeRelocationTarget::InternalRef { segment_num, offset } => {
                        let Some(base) = seg_base(*segment_num) else {
                            warn!("NE fixup to segment {} past the table", segment_num);
                            continue;
                        };
                        (*offset, ldt_selector(base))
                    }
                    NeRelocationTarget::ImportOrdinal { module_index, ordinal } => {
                        // CALL FAR needs a code descriptor: the thunk tile's is.
                        self.ne_import_target(module_name(*module_index), Import16::Ordinal(*ordinal), ldt_ready)?
                    }
                    NeRelocationTarget::ImportName { module_index, name_offset } => {
                        let name = ne_file.get_imported_name(*name_offset).unwrap_or_default();
                        self.ne_import_target(module_name(*module_index), Import16::Name(&name), ldt_ready)?
                    }
                    NeRelocationTarget::OsFixup { fixup_type } => {
                        debug!("  NE OS fixup type {}", fixup_type);
                        // OS fixup type 1 = floating-point fixup (NOP on 386+)
                        continue;
                    }
                };

                let is_additive = reloc.flags & RELFLAG_ADDITIVE != 0;

                // Apply the fixup, following the chain for non-additive
                // fixups; a chain that loops is a broken file (code review
                // 2026-12-03: it hung the loader).
                let mut offset = reloc.source_offset;
                let mut links = 0;
                loop {
                    links += 1;
                    if links > MAX_CHAIN_LINKS {
                        return Err((super::ne_dll16::ERROR_BAD_EXE_FORMAT, "a relocation chain that loops".to_string()));
                    }
                    // The patched bytes lie inside the segment (code review
                    // 2026-12-04: a source at 0xFFFD wrote into the next tile).
                    let width = match reloc.source_type {
                        RELOC_FAR_POINTER => 4,
                        RELOC_LOBYTE => 1,
                        _ => 2,
                    };
                    if u32::from(offset) + width > seg_size {
                        return Err((super::ne_dll16::ERROR_BAD_EXE_FORMAT, "a relocation past its segment".to_string()));
                    }
                    let patch_addr = seg_guest_base + offset as u32;
                    // Read the next chain offset BEFORE writing (non-additive fixups store chain pointers)
                    let next_offset = if !is_additive {
                        self.guest_read::<u16>(patch_addr).unwrap_or(0xFFFF)
                    } else {
                        0xFFFF
                    };
                    // An additive fixup adds the target's offset to what is
                    // there (code review 2026-12-04: it was overwritten, so
                    // `&data + 4` lost its displacement); a selector is
                    // written either way.
                    let old_offset = if is_additive { self.guest_read::<u16>(patch_addr).unwrap_or(0) } else { 0 };
                    let offset_value = old_offset.wrapping_add(target_offset);

                    match reloc.source_type {
                        RELOC_FAR_POINTER => {
                            // Write offset:selector (4 bytes)
                            self.guest_write::<u16>(patch_addr, offset_value);
                            self.guest_write::<u16>(patch_addr.wrapping_add(2), target_selector);
                        }
                        RELOC_SELECTOR => {
                            // Write just the selector (2 bytes)
                            self.guest_write::<u16>(patch_addr, target_selector);
                        }
                        RELOC_OFFSET => {
                            // Write just the offset (2 bytes)
                            self.guest_write::<u16>(patch_addr, offset_value);
                        }
                        RELOC_LOBYTE => {
                            // Write low byte of offset
                            self.guest_write::<u8>(patch_addr, offset_value as u8);
                        }
                        _ => {
                            warn!("Unknown NE relocation source type: {}", reloc.source_type);
                        }
                    }

                    // Follow chain (non-additive: each location stores pointer to next)
                    if is_additive || next_offset == 0xFFFF {
                        break;
                    }
                    offset = next_offset;
                }
            }
        }
        Ok(())
    }

    /// Set up guest memory for an NE executable and return (entry_cs_sel,
    /// entry_ip, ss_sel, sp, cr3): `cr3` is the thread's paging block when
    /// it runs at ring 3 (ADR-0113), 0 when it runs unpaged at ring 0.
    fn setup_guest_ne(&self, ne_file: &NeFile) -> (u16, u16, u16, u16, u32) {
        // Reuse common setup: TIB, PIB, environment, BDA
        let (env_block, cmdline_offset) = self.startup_block();
        let cmdline_offset = cmdline_offset as u32;
        // The environment starts a tile: its selector (AX at entry,
        // DosGetEnv, the LINFOSEG) addresses it at offset 0, as OS/2 1.x
        // programs read it.
        let env_addr = self.shared.mem_mgr.lock_or_recover()
            .alloc_tile_aligned(env_block.len() as u32)
            .expect("setup_guest_ne: env alloc failed");
        let cmdline_addr = env_addr + cmdline_offset;
        self.guest_write_bytes(env_addr, &env_block).expect("setup_guest_ne: env write OOB");

        // TIB/PIB setup
        let tib2_addr = TIB_BASE + 0x40;
        self.guest_write::<u32>(TIB_BASE + 0x0C, tib2_addr).unwrap();
        self.guest_write::<u32>(TIB_BASE + 0x18, TIB_BASE).unwrap();
        self.guest_write::<u32>(TIB_BASE + 0x30, PIB_BASE).unwrap();
        self.guest_write::<u32>(tib2_addr, 1).unwrap();
        self.guest_write::<u32>(tib2_addr.wrapping_add(0x04), 0).unwrap();
        self.write_pib_process_ids();
        self.guest_write::<u32>(PIB_BASE + PIB_PCHCMD_OFFSET, cmdline_addr).unwrap();
        self.guest_write::<u32>(PIB_BASE + PIB_PCHENV_OFFSET, env_addr).unwrap();

        // BDA
        {
            let console = self.shared.console_mgr.lock_or_recover();
            let cols = console.cols;
            let rows = console.rows;
            drop(console);
            self.guest_write::<u8>(0x449, 0x03).unwrap();
            self.guest_write::<u16>(0x44A, cols).unwrap();
            self.guest_write::<u16>(0x44C, cols * rows * 2).unwrap();
            self.guest_write::<u16>(0x44E, 0).unwrap();
            self.guest_write::<u16>(0x450, 0).unwrap();
            self.guest_write::<u8>(0x462, 0).unwrap();
            self.guest_write::<u16>(0x463, 0x3D4).unwrap();
            self.guest_write::<u8>(0x484, (rows - 1) as u8).unwrap();
            self.guest_write::<u16>(0x485, 16).unwrap();
        }

        // Set up 32-bit API stubs (still needed for some internal dispatches)
        self.setup_stubs();

        // The thread runs paged at ring 3 (ADR-0113), so that its page
        // tables, TSS and Warpine's descriptor tables are supervisor-only.
        let Some(cr3) = self.alloc_paging_block(TIB_BASE) else {
            error!("no memory for the 16-bit program's page tables: it cannot start");
            std::process::exit(1);
        };

        // The GDT, the LDT's data tiles (ADR-0134) and the IDT stubs, as
        // for LX executables.
        self.setup_idt();

        // The 16-bit API thunk tile at NE_THUNK_BASE: INT 3s, behind a code
        // descriptor (CALL FAR needs one).
        for i in 0..TILE_SIZE {
            self.guest_write::<u8>(NE_THUNK_BASE + i, 0xCC).expect("setup_ne_thunks: write OOB");
        }
        self.set_ldt_tile(NE_THUNK_BASE, 0xFFFF, true);
        debug!("  NE thunk tile: selector=0x{:04X} base=0x{:08X}", NE_THUNK_SELECTOR, NE_THUNK_BASE);

        // Each NE segment's tile gets the segment's descriptor: code or
        // data, limited to its allocation so that accesses past it fault.
        for (i, seg) in ne_file.segment_table.iter().enumerate() {
            let guest_base = NE_SEGMENT_BASE + (i as u32) * TILE_SIZE;
            let limit = (ne_segment_size(&ne_file.header, &ne_file.segment_table, i + 1) - 1) as u16;
            self.set_ldt_tile(guest_base, limit, seg.is_code());
            // Its data segments are segments like DosAllocSeg's: the C
            // runtime grows its DGROUP with DosReallocSeg (within the tile).
            if !seg.is_code() {
                self.shared.seg16.lock_or_recover().insert(guest_base / TILE_SIZE, super::seg16::Seg16 {
                    reserved: 1, full: 0, last: u32::from(limit) + 1, flags: 0, huge: false, shared: false, uses: 1, loaded: true,
                });
            }
            debug!("  NE seg {} ({}) at 0x{:08X}, limit=0x{:04X}, selector=0x{:04X}",
                i + 1, if seg.is_code() { "CODE" } else { "DATA" }, guest_base, limit, ldt_selector(guest_base));
        }
        // The DLLs of the program's own loaded with it (ne_dll16.rs).
        self.set_loaded_ne_descriptors();

        // Return entry point and stack as selectors
        let entry_cs = ne_file.header.entry_cs();
        let entry_ip = ne_file.header.entry_ip();
        let stack_ss = ne_file.header.stack_ss();
        let stack_sp = ne_file.header.stack_sp();

        // Both name a segment: `load_ne` refused 0 (`check_ne_start`).
        let cs_sel = ne_segment_selector(u32::from(entry_cs));
        let ss_sel = ne_segment_selector(u32::from(stack_ss));

        // SP = 0: the stack's top is the end of its segment (with the
        // header's stack and heap added to the automatic data segment);
        // 65536 bytes wrap to SP 0.
        let actual_sp = if stack_sp == 0 && stack_ss > 0 {
            ne_segment_size(&ne_file.header, &ne_file.segment_table, usize::from(stack_ss)) as u16
        } else { stack_sp };

        info!("NE entry: CS:IP = 0x{:04X}:0x{:04X}, SS:SP = 0x{:04X}:0x{:04X}",
            cs_sel, entry_ip, ss_sel, actual_sp);

        // Selectors at ring 3 (RPL 3).
        let rpl = super::ring::user_selector;
        (rpl(cs_sel), entry_ip, rpl(ss_sel), actual_sp, cr3)
    }

    /// Run an NE (16-bit) CLI application.
    pub fn setup_and_run_ne_cli(self, ne_file: &NeFile) -> ! {
        self.shared.ne_program.store(true, Ordering::Relaxed);
        let (cs_sel, entry_ip, ss_sel, sp, cr3) = self.setup_guest_ne(ne_file);
        let ring = super::ring::USER_RING;

        let mut vcpu = self.vm.create_vcpu(0).unwrap();
        let mut regs = vcpu.get_regs().unwrap();
        regs.rip = entry_ip as u64;
        regs.rsp = sp as u64;
        // OS/2 1.x hands a program its environment: AX the environment
        // segment's selector, BX the command line's offset in it (Open
        // Watcom's 16-bit startup reads them so, cstrto16.asm).
        let (env_sel, cmd_offset) = self.environment16();
        regs.rax = u64::from(env_sel);
        regs.rbx = u64::from(cmd_offset);
        regs.rflags = 2;
        vcpu.set_regs(&regs).unwrap();

        // Set up 16-bit protected mode segments
        let mut sregs = vcpu.get_sregs().unwrap();
        // GDT — use the full tiled GDT written by setup_idt()
        sregs.gdt_base  = GDT_BASE as u64;
        sregs.gdt_limit = GDT_SIZE - 1;
        // IDT
        sregs.idt_base  = IDT_BASE as u64;
        sregs.idt_limit = 32 * 8 - 1;
        // CR0: protected mode enabled
        sregs.cr0 = 0x00000011; // PE + ET
        // Paging with the thread's block (its TSS in the ring-0 window,
        // Warpine's pages supervisor-only, the thunks read-only), as for
        // 32-bit threads (ADR-0113).
        sregs.cr3 = u64::from(cr3);
        sregs.cr4 |= super::paging::CR4_PAE;
        sregs.efer |= super::paging::EFER_NXE;
        sregs.cr0 |= super::paging::CR0_PG | super::paging::CR0_WP;
        sregs.tr = super::vcpu::task_register();
        sregs.ldt = super::vcpu::ldt_register();

        // CS: 16-bit code segment
        sregs.cs = GuestSegment {
            base: self.gdt_entry_base(cs_sel) as u64, limit: self.gdt_entry_limit(cs_sel),
            selector: cs_sel, type_: 11, present: 1, dpl: ring, db: 0, s: 1, l: 0, g: 0, avl: 0, unusable: 0,
        };

        // DS/ES: NE header's auto_data_segment identifies the automatic data segment.
        // Fall back to the stack segment if auto_data_segment is 0 or out of range.
        let auto_ds = ne_file.header.auto_data_segment;
        let ds_sel = if auto_ds > 0 && (auto_ds as usize) <= ne_file.segment_table.len() {
            ne_segment_selector(u32::from(auto_ds))
        } else {
            ss_sel
        };
        let ds_seg = GuestSegment {
            base: self.gdt_entry_base(ds_sel) as u64, limit: self.gdt_entry_limit(ds_sel),
            selector: ds_sel, type_: 3, present: 1, dpl: ring, db: 0, s: 1, l: 0, g: 0, avl: 0, unusable: 0,
        };
        sregs.ds = ds_seg.clone();
        sregs.es = ds_seg;

        // SS: stack segment
        sregs.ss = GuestSegment {
            base: self.gdt_entry_base(ss_sel) as u64, limit: self.gdt_entry_limit(ss_sel),
            selector: ss_sel, type_: 3, present: 1, dpl: ring, db: 0, s: 1, l: 0, g: 0, avl: 0, unusable: 0,
        };

        // FS/GS: use 32-bit flat data for now
        let flat_seg = GuestSegment {
            base: 0, limit: 0xFFFFFFFF,
            selector: super::ring::user_selector(0x10), type_: 3, present: 1, dpl: ring, db: 1, s: 1, l: 0, g: 1, avl: 0, unusable: 0,
        };
        sregs.fs = flat_seg.clone();
        sregs.gs = flat_seg;

        vcpu.set_sregs(&sregs).unwrap();
        vcpu.enable_software_breakpoints().unwrap();

        // The program's DLLs initialize first, in load order, then the
        // program starts with these registers (ne_dll16.rs).
        self.begin_dll_init16(&mut *vcpu);
        // Other Warpine processes may signal or flag this one (signals.rs,
        // DosFlagProcess); 32-bit programs start the same listener in
        // their setup (vcpu.rs).
        self.listen_for_signals();
        info!("Starting NE 16-bit execution at 0x{:04X}:0x{:04X}", cs_sel, entry_ip);
        self.run_vcpu(vcpu, super::threads::MAIN_VCPU_ID, TIB_BASE as u64);
        self.wait_for_process_end();

        self.shared.npipes.lock_or_recover().close_all();
        self.shared.pipe_sems.lock_or_recover().stop_all();
        self.shared.leave_thread_session();
        self.shared.console_mgr.lock_or_recover().disable_raw_mode();
        let code = self.shared.exit_code.load(Ordering::Relaxed);
        // The whole code for the parent (exit_report.rs).
        super::exit_report::report(code as u32);
        std::process::exit(code);
    }

    /// The 16-bit thunk tile in a 32-bit process (ADR-0134 addendum): INT 3s
    /// behind an LDT code descriptor, executable and read-only, so that a
    /// Far16 call into a 16-bit API (`far16_target`) reaches the 16-bit
    /// dispatcher. Not when `objects` (base, size) overlap it: then such a
    /// call faults, and the Far16 bypass in `vcpu.rs` skips it.
    pub(crate) fn setup_far16_tile(&self, objects: &[(u32, u32)]) -> bool {
        let (lo, hi) = (NE_THUNK_BASE, NE_THUNK_BASE + TILE_SIZE);
        if objects.iter().any(|&(b, s)| b < hi && lo < b.saturating_add(s)) {
            warn!("the program's objects cover the 16-bit thunk tile: Far16 calls are skipped");
            self.shared.far16_tile_declined.store(true, std::sync::atomic::Ordering::Relaxed);
            return false;
        }
        if self.guest_write_bytes(NE_THUNK_BASE, &vec![0xCC; TILE_SIZE as usize]).is_none() {
            return false;
        }
        self.set_ldt_tile(NE_THUNK_BASE, 0xFFFF, true);
        self.protect_objects(&[(NE_THUNK_BASE, TILE_SIZE, super::vmem::LX_OBJECT_EXEC)]);
        true
    }

    /// Handle a 16-bit NE API call. Ordinal includes module base offset.
    pub(crate) fn handle_ne_api_call(&self, vcpu: &mut dyn VcpuBackend, vcpu_id: u32, ordinal: u16) -> u32 {
        let regs = vcpu.get_regs().unwrap();
        let sregs = vcpu.get_sregs().unwrap();
        let ss_base = sregs.ss.base as u32;
        let sp = regs.rsp as u16;
        // Stack after CALL FAR: [ret_IP:16] [ret_CS:16] [args...]
        // Args start at SP+4 (Pascal: pushed left-to-right, last arg closest to return addr)
        // Guest-chosen bases: wrapping, and every read goes through the
        // bounded accessors.
        let arg_base = ss_base.wrapping_add(sp as u32).wrapping_add(4);

        // Read a 16-bit word from the argument area
        let read_arg16 = |off: u32| -> u16 {
            self.guest_read::<u16>(arg_base.wrapping_add(off)).unwrap_or(0)
        };
        // Read a far pointer (offset:segment) and convert to flat address
        let read_far_ptr = |off: u32| -> u32 {
            let ptr_off = read_arg16(off) as u32;
            let ptr_seg = read_arg16(off + 2);
            self.gdt_entry_base(ptr_seg).wrapping_add(ptr_off)
        };

        // Dispatch based on module base + ordinal
        // 16-bit DOSCALLS ordinals (0..4095)
        let args = super::ne_file16::NeArgs { loader: self, base: arg_base };
        let que = (ordinal as u32).wrapping_sub(QUECALLS_BASE);
        if que < QUECALLS_16 {
            // QUECALLS (ne_que16.rs).
            self.ne_queue_call(que, &args).unwrap_or(0)
        } else if (ordinal as u32) < KBDCALLS_BASE
            && let Some(rc) = self.ne_file_call(ordinal, &args) {
            rc
        } else if (ordinal as u32) < KBDCALLS_BASE
            && let Some(rc) = self.ne_cp_call(ordinal, &args) {
            rc
        } else if (ordinal as u32) < KBDCALLS_BASE
            && let Some(rc) = self.ne_proc_call(vcpu_id, ordinal, &args) {
            rc
        } else if (ordinal as u32) < KBDCALLS_BASE
            && let Some(rc) = self.ne_sem_call(vcpu_id, ordinal, &args) {
            rc
        } else if (ordinal as u32) < KBDCALLS_BASE
            && let Some(rc) = self.ne_mod_call(ordinal, &args) {
            rc
        } else if (ordinal as u32) < KBDCALLS_BASE
            && let Some(rc) = self.ne_signal_call(ordinal, &args) {
            rc
        } else if (ordinal as u32) < KBDCALLS_BASE
            && let Some(rc) = self.ne_fileinfo_call(ordinal, &args) {
            rc
        } else if (ordinal as u32) < KBDCALLS_BASE
            && let Some(rc) = self.ne_ea_call(ordinal, &args) {
            rc
        } else if (ordinal as u32) < KBDCALLS_BASE
            && let Some(rc) = self.ne_misc_call(ordinal, &args) {
            rc
        } else if (ordinal as u32) < KBDCALLS_BASE {
            match ordinal {
                // DosExit(fTerminate:16, usExitCode:16) — Pascal: last pushed first
                // Stack: [ret] [usExitCode:16] [fTerminate:16]
                5 => {
                    let exit_code = read_arg16(0);
                    let _terminate = read_arg16(2);
                    debug!("  16-bit DosExit(code={})", exit_code);
                    self.shared.exit_code.store(exit_code as i32, Ordering::Relaxed);
                    self.shared.exit_requested.store(true, Ordering::Relaxed);
                    0
                }
                // DosWrite(hf:16, pBuf:far, cbBuf:16, pcbWritten:far) — Pascal
                // Pushed: hf, pBuf(seg:off), cbBuf, pcbWritten(seg:off)
                // Stack (after ret): [pcbWritten_off:16] [pcbWritten_seg:16] [cbBuf:16] [pBuf_off:16] [pBuf_seg:16] [hf:16]
                138 => {
                    let pcb_written = read_far_ptr(0);
                    let cb_buf = read_arg16(4);
                    let p_buf = read_far_ptr(6);
                    let hf = read_arg16(10);
                    debug!("  16-bit DosWrite(hf={}, buf=0x{:08X}, cb={}, pcb=0x{:08X})",
                        hf, p_buf, cb_buf, pcb_written);
                    let Some(data) = self.guest_read_buffer(p_buf, cb_buf as usize) else {
                        return ERROR_INVALID_PARAMETER;
                    };
                    match self.write_handle(hf as u32, &data) {
                        Ok(actual) => {
                            if pcb_written != 0 {
                                self.guest_write::<u16>(pcb_written, actual as u16);
                            }
                            0
                        }
                        Err(rc) => rc,
                    }
                }
                // DosCreateThread(pfn:far, ptid:far, pbStack:far) — 145
                // (ne_thread16.rs): the caller's DS for the new thread.
                145 => {
                    let ds = vcpu.get_sregs().map_or(0, |s| s.ds.selector);
                    self.dos_create_thread16(vcpu_id, ds, (read_arg16(10), read_arg16(8)), read_far_ptr(4),
                                             (read_arg16(2), read_arg16(0)))
                }
                // DosGetInfoSeg(pGlobalSeg:far, pLocalSeg:far) — ordinal 8
                // Pascal: the last argument (pLocalSeg) is nearest the top.
                8 => {
                    let p_local = read_far_ptr(0);
                    let p_global = read_far_ptr(4);
                    self.dos_get_info_seg(vcpu_id, p_global, p_local)
                }
                // DosAllocSeg(Size, pSel:far, Flags) — ordinal 34 (Pascal:
                // Flags nearest the top).
                34 => self.dos_alloc_seg16(read_arg16(6), read_far_ptr(2), read_arg16(0)),
                // DosAllocShrSeg(Size, pszName:far, pSel:far) — 35.
                35 => self.dos_alloc_shr_seg16(read_arg16(8), read_far_ptr(4), read_far_ptr(0)),
                // DosGetShrSeg(pszName:far, pSel:far) — 36.
                36 => self.dos_get_shr_seg16(read_far_ptr(4), read_far_ptr(0)),
                // DosGiveSeg(Sel, Pid, pRecipientSel:far) — 37.
                37 => self.dos_give_seg16(read_arg16(6), read_arg16(4), read_far_ptr(0)),
                // DosGetSeg(Sel) — 121.
                121 => self.dos_get_seg16(read_arg16(0)),
                // DosReallocSeg(Size, Sel) — 38.
                38 => self.dos_realloc_seg16(read_arg16(2), read_arg16(0)),
                // DosFreeSeg(Sel) — 39.
                39 => self.dos_free_seg16(read_arg16(0)),
                // DosAllocHuge(NumSeg, Size, pSel:far, MaxNumSeg, Flags) — 40.
                40 => self.dos_alloc_huge16(read_arg16(10), read_arg16(8), read_far_ptr(4), read_arg16(2), read_arg16(0)),
                // DosReallocHuge(NumSeg, Size, Sel) — 42.
                42 => self.dos_realloc_huge16(read_arg16(4), read_arg16(2), read_arg16(0)),
                // DosLockSeg(Sel) / DosUnlockSeg(Sel) — 122 / 123.
                122 | 123 => self.dos_lock_seg16(read_arg16(0)),
                // DosSizeSeg(Sel, pSize:far) — 126.
                126 => self.dos_size_seg16(read_arg16(4), read_far_ptr(0)),
                // DosQHandType(hf, pType:far, pFlags:far) — 77: as
                // DosQueryHType, in USHORTs.
                77 => {
                    let (p_flags, p_type, hf) = (read_far_ptr(0), read_far_ptr(4), read_arg16(8));
                    match self.handle_type(u32::from(hf)) {
                        None => ERROR_INVALID_HANDLE,
                        Some((t, a)) => {
                            if p_type != 0 { self.guest_write::<u16>(p_type, t as u16); }
                            if p_flags != 0 { self.guest_write::<u16>(p_flags, a as u16); }
                            0
                        }
                    }
                }
                // DosGetCp(Length, pCpList:far, pDataLength:far) — 130: the
                // process's codepage, as DosQueryCp, in USHORTs.
                130 => {
                    let (p_len, p_list, length) = (read_far_ptr(0), read_far_ptr(4), read_arg16(8));
                    let cp = self.shared.active_codepage.load(std::sync::atomic::Ordering::Relaxed) as u16;
                    if p_list != 0 && length >= 2 { self.guest_write::<u16>(p_list, cp); }
                    if p_len != 0 { self.guest_write::<u16>(p_len, 2); }
                    0
                }
                // DosGetHugeShift(pShift:far) — ordinal 41: the selectors of
                // a huge block are (1 << shift) apart; Warpine's tiles are
                // consecutive GDT entries, 8 apart.
                41 => {
                    let p = read_far_ptr(0);
                    if p == 0 || self.guest_write::<u16>(p, HUGE_SHIFT_16).is_none() { ERROR_INVALID_PARAMETER } else { 0 }
                }
                // DosGetMachineMode(pMode:far) — ordinal 49: 1, OS/2 mode.
                49 => {
                    let p = read_far_ptr(0);
                    if p == 0 || self.guest_write::<u8>(p, MACHINE_MODE_OS2).is_none() { ERROR_INVALID_PARAMETER } else { 0 }
                }
                // DosGetVersion(pVersion:far) — ordinal 92: the minor
                // version in the low byte, the major in the high byte, as
                // DosQuerySysInfo reports them (20.45).
                92 => {
                    let p = read_far_ptr(0);
                    let v = ((OS2_VERSION_MAJOR << 8) | OS2_VERSION_MINOR) as u16;
                    if p == 0 || self.guest_write::<u16>(p, v).is_none() { ERROR_INVALID_PARAMETER } else { 0 }
                }
                // DosGetPID — ordinal 92
                // DosGetPID(pPidInfo:far) — ordinal 94: PIDINFO { pid, tid,
                // pidParent } (USHORTs).
                94 => {
                    let p = read_far_ptr(0);
                    let info = [self.shared.process_id() as u16, super::threads::tid_of_vcpu(vcpu_id) as u16,
                                self.shared.parent_process_id() as u16];
                    let bytes: Vec<u8> = info.iter().flat_map(|v| v.to_le_bytes()).collect();
                    if p == 0 || self.guest_write_bytes(p, &bytes).is_none() { ERROR_INVALID_PARAMETER } else { 0 }
                }
                // DosGetEnv — ordinal 91
                91 => {
                    // Returns environment selector and command line offset
                    // Pascal: DosGetEnv(pEnvSel:far, pCmdOffset:far)
                    let p_cmd_offset = read_far_ptr(0);
                    let p_env_sel = read_far_ptr(4);
                    debug!("  16-bit DosGetEnv(pEnvSel=0x{:08X}, pCmdOffset=0x{:08X})", p_env_sel, p_cmd_offset);
                    let (sel, offset) = self.environment16();
                    let written = p_env_sel != 0 && p_cmd_offset != 0
                        && self.guest_write::<u16>(p_env_sel, sel).is_some()
                        && self.guest_write::<u16>(p_cmd_offset, offset).is_some();
                    // ERROR_INVALID_ACCESS for an output it cannot write
                    // (EDM/2's DosGetEnv lists 0 and 12).
                    if written { 0 } else { ERROR_INVALID_ACCESS }
                }
                _ => {
                    warn!("  [VCPU {}] Unimplemented 16-bit DOSCALLS ordinal {}", vcpu_id, ordinal);
                    0
                }
            }
        } else if (ordinal as u32).wrapping_sub(PMSHAPI16_BASE) < PMSHAPI_16 {
            // PMSHAPI (ne_shell16.rs).
            self.ne_shell_call(vcpu_id, ordinal as u32 - PMSHAPI16_BASE, &args).unwrap_or(0)
        } else if (ordinal as u32).wrapping_sub(OS2SM16_BASE) < OS2SM_16 {
            // OS2SM, 1.x's switch list: its calls are PMSHAPI's.
            super::ne_shell16::os2sm_ordinal(ordinal as u32 - OS2SM16_BASE)
                .and_then(|o| self.ne_shell_call(vcpu_id, o, &args)).unwrap_or(0)
        } else if let Some(rc) = self.ne_sub_call(vcpu_id, u32::from(ordinal), &args) {
            // VIOCALLS / KBDCALLS / MOUCALLS (ne_sub16.rs).
            rc
        } else if (ordinal as u32) >= NLS_BASE && (ordinal as u32) < NLS_BASE + 1024 {
            let nls_ord = (ordinal as u32) - NLS_BASE;
            if let Some(rc) = self.ne_nls_call(nls_ord, &args) { return rc; }
            match nls_ord {
                // DosGetDBCSEv(Length, pCountry:far, pBuf:far) — NLS 4: the
                // 16-bit COUNTRYCODE is two USHORTs (country, codepage; 0:
                // the process's).
                4 => {
                    let p_buf = read_far_ptr(0);
                    let p_country = read_far_ptr(4);
                    let length = read_arg16(8);
                    let given = if p_country != 0 { self.guest_read::<u16>(p_country.wrapping_add(2)).unwrap_or(0) } else { 0 };
                    let cp = if given != 0 { u32::from(given) } else { self.shared.active_codepage.load(std::sync::atomic::Ordering::Relaxed) };
                    if p_buf == 0 { ERROR_INVALID_PARAMETER } else { self.dbcs_env_for(u32::from(length), cp, p_buf) }
                }
                _ => {
                    warn!("  [VCPU {}] Unimplemented 16-bit NLS ordinal {}", vcpu_id, nls_ord);
                    0
                }
            }
        } else {
            warn!("  [VCPU {}] Unimplemented 16-bit API: {}.{}", vcpu_id,
                super::api_trace::module_for_ordinal(u32::from(ordinal)), ordinal);
            0
        }
    }

    /// Return the number of argument bytes for Pascal callee cleanup of a 16-bit API.
    pub(crate) fn ne_api_arg_bytes(&self, ordinal: u16) -> u16 {
        let que_ord = (ordinal as u32).wrapping_sub(QUECALLS_BASE);
        if que_ord < QUECALLS_16 {
            // QUECALLS (ne_que16.rs).
            match que_ord {
                1 => 26,         // DosReadQueue: 2 + 4 + 4 + 4 + 2 + 2 + 4 + 4
                2 | 3 => 2,      // DosPurgeQueue / DosCloseQueue: HQUEUE
                4 => 6,          // DosQueryQueue: 2 + 4
                5 => 28,         // DosPeekQueue: 2 + 4 + 4 + 4 + 4 + 2 + 4 + 4
                6 => 12,         // DosWriteQueue: 2 + 2 + 2 + 4 + 2
                7 => 12,         // DosOpenQueue: 4 + 4 + 4
                8 => 10,         // DosCreateQueue: 4 + 2 + 4
                _ => 0,
            }
        } else if (ordinal as u32) < KBDCALLS_BASE {
            match ordinal {
                5 => 4,    // DosExit: 2 + 2
                8 => 8,    // DosGetInfoSeg: 4 + 4
                34 => 8,   // DosAllocSeg: Size + pSel:far + Flags
                35 => 10,  // DosAllocShrSeg: Size + pszName:far + pSel:far
                36 => 8,   // DosGetShrSeg: pszName:far + pSel:far
                37 => 8,   // DosGiveSeg: Sel + Pid + pRecipientSel:far
                121 => 2,  // DosGetSeg: Sel
                38 => 4,   // DosReallocSeg: Size + Sel
                39 => 2,   // DosFreeSeg: Sel
                40 => 12,  // DosAllocHuge: NumSeg + Size + pSel:far + MaxNumSeg + Flags
                42 => 6,   // DosReallocHuge: NumSeg + Size + Sel
                122 | 123 => 2, // DosLockSeg / DosUnlockSeg: Sel
                126 => 6,  // DosSizeSeg: Sel + pSize:far
                57 => 8,   // DosChDir: PSZ + ULONG (ne_file16.rs)
                58 => 12,  // DosChgFilePtr: HFILE + LONG + USHORT + PULONG
                59 => 2,   // DosClose: HFILE
                60 => 8,   // DosDelete: PSZ + ULONG
                63 => 2,   // DosFindClose: HDIR
                64 => 24,  // DosFindFirst: PSZ + PHDIR + USHORT + PFILEFINDBUF + USHORT + PUSHORT + ULONG
                65 => 12,  // DosFindNext: HDIR + PFILEFINDBUF + USHORT + PUSHORT
                66 => 8,   // DosMkDir: PSZ + ULONG
                67 => 12,  // DosMove: PSZ + PSZ + ULONG
                68 => 6,   // DosNewSize: HFILE + ULONG
                70 => 26,  // DosOpen: PSZ + PHFILE + PUSHORT + ULONG + 3 USHORT + ULONG
                71 => 10,  // DosQCurDir: USHORT + PBYTE + PUSHORT
                72 => 8,   // DosQCurDisk: PUSHORT + PULONG
                74 => 10,  // DosQFileInfo: HFILE + USHORT + PBYTE + USHORT
                75 => 12,  // DosQFileMode: PSZ + PUSHORT + ULONG
                80 => 8,   // DosRmDir: PSZ + ULONG
                81 => 2,   // DosSelectDisk: USHORT
                137 => 12, // DosRead: HFILE + PVOID + USHORT + PUSHORT
                77 => 10,  // DosQHandType: hf + pType:far + pFlags:far
                130 => 10, // DosGetCp: Length + pCpList:far + pDataLength:far
                41 => 4,   // DosGetHugeShift: pShift:far
                49 => 4,   // DosGetMachineMode: pMode:far
                91 => 8,   // DosGetEnv: pEnvSel:far + pCmdOffset:far
                92 => 4,   // DosGetVersion: pVersion:far
                94 => 4,   // DosGetPID: pPidInfo:far
                138 => 12, // DosWrite: 2 + 4 + 2 + 4
                // ne_proc16.rs
                2 => 14,         // DosCwait: 2 + 2 + 4 + 4 + 2
                3 | 6 => 0,      // DosEnterCritSec / DosExitCritSec
                9 => 8,          // DosGetPrty: 2 + 4 + 2
                10 => 4,         // DosKillProcess: 2 + 2
                11 => 8,         // DosSetPrty: 2 + 2 + 2 + 2
                26 | 27 => 2,    // DosResumeThread / DosSuspendThread: TID
                28 | 33 => 4,    // DosSetDateTime / DosGetDateTime: PDATETIME
                32 => 4,         // DosSleep: ULONG
                50 => 4,         // DosBeep: 2 + 2
                120 => 2,        // DosError: USHORT
                127 => 4,        // DosMemAvail: PULONG
                139 => 14,       // DosErrClass: 2 + 4 + 4 + 4
                144 => 24,       // DosExecPgm: 4 + 2 + 2 + 4 + 4 + 4 + 4
                156 => 6,        // DosGetPPID: 2 + 4
                166 => 8,        // DosQSysInfo: 2 + 4 + 2
                145 => 12,       // DosCreateThread: 4 + 4 + 4 (ne_thread16.rs)
                // sem16.rs
                143 | 141 | 23 => 4,      // DosSemSet / DosSemClear / DosCloseSem: HSEM
                142 | 574 | 20 | 140 => 8, // DosSemWait / DosPMSemWait / DosSemSetWait / DosSemRequest: HSEM + LONG
                22 | 575 => 12,          // DosMuxSemWait / DosPMMuxSemWait: 4 + 4 + LONG
                24 => 10,                // DosCreateSem: 2 + 4 + 4
                25 => 8,                 // DosOpenSem: 4 + 4
                161 => 8,                // DosFSRamSemRequest: 4 + LONG
                162 => 4,                // DosFSRamSemClear: 4
                29 | 30 => 12,           // DosTimerAsync / DosTimerStart: ULONG + HSEM + 4
                31 => 2,                 // DosTimerStop: HTIMER
                // ne_mod16.rs
                44 => 14,                // DosLoadModule: 4 + 2 + 4 + 4
                45 => 10,                // DosGetProcAddr: 2 + 4 + 4
                46 => 2,                 // DosFreeModule: HMODULE
                47 => 8,                 // DosGetModHandle: 4 + 4
                48 => 8,                 // DosGetModName: 2 + 2 + 4
                163 => 8,                // DosQAppType: 4 + 4
                155 | 207 => 10,         // DosGetResource / DosGetResource2: 2 + 2 + 2 + 4
                208 => 4,                // DosFreeResource: PBYTE
                // ne_signal16.rs
                14 => 16,                // DosSetSigHandler: 4 + 4 + 4 + 2 + 2
                13 => 2,                 // DosHoldSignal: USHORT
                134 => 4,                // DosSendSignal: 2 + 2
                15 => 8,                 // DosFlagProcess: 2 + 2 + 2 + 2
                7 => 6,                  // DosExitList: 2 + 4
                // ne_fileinfo16.rs
                61 | 73 => 6,            // DosDupHandle / DosQFHandState: HFILE + far pointer
                56 | 85 | 86 => 2,       // DosBufReset / DosSetMaxFH / DosSetVerify
                82 => 4,                 // DosSetFHandState: 2 + 2
                78 => 4,                 // DosQVerify: PUSHORT
                76 | 97 => 10,           // DosQFSInfo / DosSetFSInfo: 2 + 2 + 4 + 2
                98 => 16,                // DosQPathInfo: 4 + 2 + 4 + 2 + 4
                104 => 18,               // DosSetPathInfo: 4 + 2 + 4 + 2 + 2 + 4
                83 | 84 | 62 | 16 => 10, // DosSetFileInfo / DosSetFileMode / DosFileLocks / DosMakePipe
                201 => 14,               // DosCopy: 4 + 4 + 2 + 4
                191 | 151 => 16,         // DosEditName / DosSearchPath: 2 + 4 + 4 + 4 + 2
                152 => 8,                // DosScanEnv: 4 + 4
                // ne_ea16.rs
                95 => 30,                // DosOpen2: 4 + 4 + 4 + 4 + 2 + 2 + 2 + 4 + 4
                185 => 12,               // DosMkDir2: 4 + 4 + 4
                184 => 26,               // DosFindFirst2: 4 + 4 + 2 + 4 + 2 + 4 + 2 + 4
                204 => 30,               // DosEnumAttribute: 2 + 4 + 4 + 4 + 4 + 4 + 4 + 4
                // ne_misc16.rs
                149 | 150 => 20,         // DosReadAsync / DosWriteAsync: 2 + 4 + 4 + 4 + 2 + 4
                146 | 148 => 6,          // DosSubSet / DosSubFree: 2 + 2 + 2
                147 => 8,                // DosSubAlloc: 2 + 4 + 2
                186 => 12,               // DosFileIO: 2 + 4 + 2 + 4
                53 => 14,                // DosDevIOCtl: 4 + 4 + 2 + 2 + 2
                99 => 18,                // DosDevIOCtl2: 4 + 2 + 4 + 2 + 2 + 2 + 2
                52 => 8,                 // DosDevConfig: 4 + 2 + 2
                129 => 14,               // DosPhysicalDisk: 2 + 4 + 2 + 4 + 2
                182 | 181 => 20,         // DosQFSAttach / DosFSAttach
                183 => 34,               // DosFSCtl
                89 => 10,                // DosSetVec: 2 + 4 + 4
                160 => 2,                // DosR2StackRealloc: USHORT
                153 | 164 => 4,          // DosSetCp / DosSetProcCp: 2 + 2 (ne_que16.rs)
                _ => 0,    // Unknown
            }
        } else if (ordinal as u32).wrapping_sub(OS2SM16_BASE) < OS2SM_16 {
            // OS2SM: as PMSHAPI's call.
            super::ne_shell16::os2sm_ordinal(ordinal as u32 - OS2SM16_BASE)
                .map_or(0, |o| self.ne_api_arg_bytes((PMSHAPI16_BASE + o) as u16))
        } else if (ordinal as u32).wrapping_sub(PMSHAPI16_BASE) < PMSHAPI_16 {
            let shell_ord = ordinal as u32 - PMSHAPI16_BASE;
            // PMSHAPI (ne_shell16.rs).
            match shell_ord {
                2 | 32 => 14,            // WinQueryProfileInt / PrfQueryProfileInt
                3 => 22,                 // WinQueryProfileString: 4 + 4 + 4 + 4 + 4 + 2
                4 | 5 | 34 | 35 => 16,   // the write-string and size calls: 4 × 4
                6 | 36 | 37 => 20,       // WinQueryProfileData, PrfQueryProfileData / WriteProfileData
                7 => 18,                 // WinWriteProfileData: 4 + 4 + 4 + 4 + 2
                33 => 24,                // PrfQueryProfileString: 6 × 4
                38 | 42 | 43 | 46 | 49 | 56 => 8, // two 32-bit or far arguments
                39 | 48 | 68 | 69 => 4,  // one
                57 => 6,                 // WinQuerySwitchHandle: 4 + 2
                67 => 10,                // WinQuerySwitchList: 4 + 4 + 2
                _ => 0,
            }
        } else if let Some(sig) = super::ne_sub16::Sub::of(u32::from(ordinal))
            .and_then(|(sub, o)| super::ne_sub16::signature(sub, o)) {
            // VIOCALLS / KBDCALLS / MOUCALLS: their signatures (ne_sub16.rs).
            super::ne_sub16::arg_bytes(sig)
        } else if (ordinal as u32) >= NLS_BASE && (ordinal as u32) < NLS_BASE + 1024 {
            let nls_ord = ordinal as u32 - NLS_BASE;
            match nls_ord {
                4 => 10,  // DosGetDBCSEv: Length + pCountry:far + pBuf:far
                1 => 10,      // DosCaseMap: 2 + 4 + 4 (ne_que16.rs)
                2 | 3 => 14,  // DosGetCollate / DosGetCtryInfo: 2 + 4 + 4 + 4
                _ => 0,
            }
        } else {
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Loader, MutexExt};
    use super::ne_segment_size;
    use super::super::constants::*;

    /// Code review 2026-12-03: a relocation chain that loops is refused
    /// rather than followed for ever, and a reference to a movable
    /// segment (0xFF) is resolved through the entry table.
    #[test]
    fn ne_relocation_chains_end_and_movable_references_resolve() {
        use crate::ne::{NeFile, header::*};
        let loader = Loader::new_mock();
        let base = NE_SEGMENT_BASE;
        let reloc = |offset_field: u16, segment_num: u8, source: u16| NeRelocationEntry {
            source_type: RELOC_OFFSET, flags: 0, source_offset: source,
            target: NeRelocationTarget::InternalRef { segment_num, offset: offset_field },
        };
        // The word at 0x10 points back at 0x10.
        loader.guest_write::<u16>(base.wrapping_add(0x10), 0x0010).unwrap();
        let looping = NeFile::synthetic(NeHeader::default(), 1, vec![vec![reloc(0x10, 1, 0x10)]], vec![]);
        assert!(loader.apply_ne_fixups(&looping, &[base], true).is_err());
        // Movable entry ordinal 3 is segment 1, offset 0x1234.
        loader.guest_write::<u16>(base.wrapping_add(0x20), 0xFFFF).unwrap();
        let entries = vec![NeEntry { ordinal: 3, flags: 0, segment_num: 1, offset: 0x1234 }];
        let movable = NeFile::synthetic(NeHeader::default(), 1, vec![vec![reloc(3, ENTRY_MOVABLE, 0x20)]], entries);
        assert!(loader.apply_ne_fixups(&movable, &[base], true).is_ok());
        assert_eq!(loader.guest_read::<u16>(base.wrapping_add(0x20)), Some(0x1234));
        assert!(super::MAX_NE_SEGMENTS * TILE_SIZE as usize <= (NE_THUNK_BASE - NE_SEGMENT_BASE) as usize);
    }

    /// Code review 2026-12-04: an additive fixup adds the target's offset
    /// to the word there, and a patch that would reach past its segment is
    /// a broken file.
    #[test]
    fn ne_additive_fixups_add_and_patches_stay_in_their_segment() {
        use crate::ne::{NeFile, header::*};
        let loader = Loader::new_mock();
        let base = NE_SEGMENT_BASE;
        let reloc = |source_type: u8, flags: u8, source: u16| NeRelocationEntry {
            source_type, flags, source_offset: source,
            target: NeRelocationTarget::InternalRef { segment_num: 1, offset: 0x0100 },
        };
        loader.guest_write::<u16>(base.wrapping_add(0x10), 0x0004).unwrap();
        loader.guest_write::<u32>(base.wrapping_add(0x20), 0x0000_000A).unwrap();
        let additive = NeFile::synthetic(NeHeader::default(), 1, vec![vec![
            reloc(RELOC_OFFSET, RELFLAG_ADDITIVE, 0x10), reloc(RELOC_FAR_POINTER, RELFLAG_ADDITIVE, 0x20),
        ]], vec![]);
        assert!(loader.apply_ne_fixups(&additive, &[base], true).is_ok());
        assert_eq!(loader.guest_read::<u16>(base.wrapping_add(0x10)), Some(0x0104), "0x100 + 4");
        assert_eq!(loader.guest_read::<u16>(base.wrapping_add(0x20)), Some(0x010A), "0x100 + 10");
        assert_eq!(loader.guest_read::<u16>(base.wrapping_add(0x22)), Some(ldt_selector(base)));
        let past = NeFile::synthetic(NeHeader::default(), 1, vec![vec![reloc(RELOC_FAR_POINTER, 0, 0xFFFD)]], vec![]);
        assert!(loader.apply_ne_fixups(&past, &[base], true).is_err(), "4 bytes at 0xFFFD");
    }

    /// Code review 2026-12-08: a program whose entry point or stack names
    /// segment 0 (or one past its table) is refused, not started in low
    /// memory on the flat selectors.
    #[test]
    fn ne_programs_start_in_their_own_segments() {
        use crate::ne::header::NeHeader;
        let header = |cs: u32, ss: u32| NeHeader { initial_cs_ip: cs << 16 | 0x10, initial_ss_sp: ss << 16, ..NeHeader::default() };
        assert!(super::check_ne_start(&header(1, 2), 2).is_ok());
        assert!(super::check_ne_start(&header(0, 2), 2).is_err(), "CS 0");
        assert!(super::check_ne_start(&header(1, 0), 2).is_err(), "SS 0");
        assert!(super::check_ne_start(&header(3, 1), 2).is_err(), "CS past the table");
        assert!(super::check_ne_start(&header(1, 3), 2).is_err(), "SS past the table");
    }

    /// ne_api_arg_bytes must return the correct Pascal callee-cleanup byte counts
    /// for all ordinals exercised by ne_hello.exe.
    #[test]
    fn ne_api_arg_bytes_known_ordinals() {
        let loader = Loader::new_mock();
        assert_eq!(loader.ne_api_arg_bytes(5),   4,  "DosExit: fTerminate(2)+usExitCode(2)");
        assert_eq!(loader.ne_api_arg_bytes(138), 12, "DosWrite: hf(2)+pBuf(4)+cb(2)+pcb(4)");
        // Open Watcom's import library: 41 DosGetHugeShift, 49
        // DosGetMachineMode, 91 DosGetEnv, 92 DosGetVersion, 94 DosGetPID.
        assert_eq!(loader.ne_api_arg_bytes(41),  4,  "DosGetHugeShift");
        assert_eq!(loader.ne_api_arg_bytes(49),  4,  "DosGetMachineMode");
        assert_eq!(loader.ne_api_arg_bytes(91),  8,  "DosGetEnv");
        assert_eq!(loader.ne_api_arg_bytes(92),  4,  "DosGetVersion");
        assert_eq!(loader.ne_api_arg_bytes(94),  4,  "DosGetPID");
        // VioWrtTTY at VIOCALLS_BASE+19
        let vio_ord = (VIOCALLS_BASE + 19) as u16;
        assert_eq!(loader.ne_api_arg_bytes(vio_ord), 8,
            "VioWrtTTY: hvio(2)+cbStr(2)+pszStr_off(2)+pszStr_seg(2)");
    }

    /// thunk_offset_16 must map each known module to the correct thunk offset.
    #[test]
    fn thunk_offsets_of_imports() {
        // DOSCALLS base = 0: ordinal N maps to thunk offset N
        assert_eq!(super::thunk_offset_16("DOSCALLS", 5), Some(5));
        assert_eq!(super::thunk_offset_16("DOSCALLS", 138), Some(138));
        // VIOCALLS base: ordinal 19 maps to VIOCALLS_BASE + 19
        let expected = VIOCALLS_BASE as u16 + 19;
        assert_eq!(super::thunk_offset_16("VIOCALLS", 19), Some(expected));
        // Module names in any case (bitwiseworks' LIBCN0.DLL: `doscalls`).
        assert_eq!(super::thunk_offset_16("doscalls", 14), super::thunk_offset_16("DOSCALLS", 14));
        assert_eq!(super::thunk_offset_16("VioCalls", 19), Some(expected));
        // Code review 2026-12-08: an ordinal past a module's thunks is none
        // of its entry points, not the next module's.
        assert_eq!(super::thunk_offset_16("DOSCALLS", QUECALLS_BASE as u16 + 1), None);
        assert_eq!(super::thunk_offset_16("QUECALLS", QUECALLS_16 as u16), None);
        assert_eq!(super::thunk_offset_16("PMSHAPI", PMSHAPI_16 as u16 + 2), None);
        assert_eq!(super::thunk_offset_16("VIOCALLS", 1024 + 19), None);
        assert_eq!(super::thunk_offset_16("DOSCALLS", 0), None);
    }

    /// VioWrtTTY dispatch: a call to ordinal VIOCALLS_BASE+19 writes to the console
    /// screen buffer.
    #[test]
    fn ne_vio_wrt_tty_writes_to_screen() {
        use super::super::vm_backend::mock::MockVcpu;
        use super::super::vm_backend::{GuestSegment, GuestSregs, GuestRegs};

        let loader = Loader::new_mock();
        // Write test string into guest memory at flat 0x3000.
        let msg = b"Hi!";
        for (i, &b) in msg.iter().enumerate() {
            loader.guest_write::<u8>(0x3000 + i as u32, b).unwrap();
        }
        // Set up the full GDT so gdt_entry_base works.
        loader.setup_idt();

        // Build mock call frame at SS_base=0, SP=0x200.
        // Stack after CALL FAR: [ret_IP:2][ret_CS:2][hvio:2][cbStr:2][str_off:2][str_seg:2]
        let sp: u32 = 0x200;
        loader.guest_write::<u16>(sp, 0x0050u16).unwrap();      // ret IP
        loader.guest_write::<u16>(sp.wrapping_add(2), 0x00B0u16).unwrap();  // ret CS
        loader.guest_write::<u16>(sp.wrapping_add(4), 0u16).unwrap();       // hvio
        loader.guest_write::<u16>(sp.wrapping_add(6), 3u16).unwrap();       // cbStr = 3
        // String is at flat 0x3000; tile 0, selector 0x30, offset 0x3000
        loader.guest_write::<u16>(sp.wrapping_add(8), 0x3000u16).unwrap();  // pszStr offset
        loader.guest_write::<u16>(sp.wrapping_add(10), 0x0030u16).unwrap(); // pszStr segment (tile 0)

        let mut vcpu = MockVcpu::new();
        vcpu.regs = GuestRegs { rsp: 0x200, ..Default::default() };
        vcpu.sregs = GuestSregs {
            ss: GuestSegment {
                base: 0, limit: 0xFFFF, selector: 0x30,
                type_: 3, present: 1, dpl: 0, db: 0, s: 1, l: 0, g: 0, avl: 0, unusable: 0,
            },
            ..Default::default()
        };

        let vio_ord = (VIOCALLS_BASE + 19) as u16;
        loader.handle_ne_api_call(&mut vcpu, 0, vio_ord);

        // The VioManager screen buffer should contain 'H', 'i', '!'
        let console = loader.shared.console_mgr.lock_or_recover();
        assert_eq!(console.buffer[0].0, 'H', "buffer[0]='H'");
        assert_eq!(console.buffer[1].0, 'i', "buffer[1]='i'");
        assert_eq!(console.buffer[2].0, '!', "buffer[2]='!'");
    }

    /// The automatic data segment gets the header's heap and, with SS in
    /// it, the header's stack; other segments their minimum allocation;
    /// 65536 at most.
    #[test]
    fn the_automatic_data_segment_holds_heap_and_stack() {
        use crate::ne::header::{NeHeader, NeSegmentEntry};
        let seg = |min: u16| NeSegmentEntry { min_alloc_size: min, ..Default::default() };
        let segs = [seg(0x2000), seg(0x4E0)];
        let mut h = NeHeader { auto_data_segment: 2, initial_heap_size: 0x100, initial_stack_size: 0x1000,
                               initial_ss_sp: 2 << 16, ..Default::default() };
        assert_eq!(ne_segment_size(&h, &segs, 1), 0x2000, "code: its own size");
        assert_eq!(ne_segment_size(&h, &segs, 2), 0x4E0 + 0x100 + 0x1000);
        h.initial_ss_sp = 1 << 16;
        assert_eq!(ne_segment_size(&h, &segs, 2), 0x4E0 + 0x100, "the stack elsewhere");
        h.initial_heap_size = 0xFFFF;
        assert_eq!(ne_segment_size(&h, &segs, 2), 0x10000, "at most 64 KB");
        assert_eq!(ne_segment_size(&h, &segs, 3), 0, "no such segment");
        assert_eq!(loader_arg_bytes(&[77, 130]), [10, 10]);
        assert_eq!(Loader::new_mock().ne_api_arg_bytes((NLS_BASE + 4) as u16), 10, "DosGetDBCSEv");
    }

    fn loader_arg_bytes(ords: &[u16]) -> Vec<u16> {
        let l = Loader::new_mock();
        ords.iter().map(|&o| l.ne_api_arg_bytes(o)).collect()
    }


    /// A built-in module's 16-bit entry point is its offset in the thunk
    /// tile; MOUCALLS is one of them.
    #[test]
    fn sixteen_bit_entry_points_have_thunk_offsets() {
        assert_eq!(super::thunk_offset_16("DOSCALLS", 8), Some(8));
        assert_eq!(super::thunk_offset_16("VIOCALLS", 9), Some((VIOCALLS_BASE + 9) as u16));
        assert_eq!(super::thunk_offset_16("MOUCALLS", 7), Some((MOUCALLS_BASE + 7) as u16));
        assert_eq!(super::thunk_offset_16("PMWIN", 1), None, "no 16-bit entry points here");
    }

}
