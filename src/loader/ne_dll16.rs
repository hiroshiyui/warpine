// SPDX-License-Identifier: GPL-3.0-or-later
//
//! 16-bit DLLs of a program's own (OS/2 1.x NE DLLs, ADR-0136): loaded
//! for a 16-bit program's imports and by its `DosLoadModule`, from the
//! directories 32-bit DLLs are searched in (`find_dll_path`).
//!
//! Each segment gets a 64 KB tile of its own from the allocator and its
//! LDT tile descriptor (ADR-0134): code or data, limited to the segment.
//! Relocations are applied as for the program (`ne_exec.rs`); an import
//! from another DLL of the program's own loads that one first, an import
//! from a built-in module goes to its 16-bit thunk. The module is in the
//! DLL manager (handle, name, path, reference count) and its entry table
//! and names in [`Ne16Modules`] (`DosGetProcAddr`).
//!
//! A DLL's initialization routine (the NE header's CS:IP) runs on the
//! thread that loaded it: at program start before the program's entry
//! point, in load order (a DLL after the ones it imports); after
//! `DosLoadModule`, before the call returns to the program. It is called
//! far, returning to `DLL_INIT_RETURN` in the thunk tile, where the
//! thread's registers come back.
//!
//! Warpine's own (unverified, ADR-0136): the initialization registers —
//! DI the module handle, DS the automatic data segment, CX the local heap
//! size, ES = DS, and AX / BX the environment selector and command-line
//! offset as at program start (Open Watcom's 16-bit DLL startup,
//! `cstrto16.asm`, reads AX and BX as a program's startup does); an
//! initialization returning AX = 0 is logged, not refused; each process
//! has its own copy of every DLL, so a DLL's data is never shared
//! between processes (also `SINGLEDATA` ones); freeing a DLL does not free
//! the DLLs it imported.

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::vm_backend::VcpuBackend;
use crate::ne::NeFile;
use super::lx_loader::ModuleFile;
use std::cell::RefCell;
use std::collections::HashMap;

/// The spot of the thunk tile an initialization routine returns to
/// (beside `SIGNAL_RETURN` and `EXIT_LIST_RETURN`).
pub(crate) const DLL_INIT_RETURN: u16 = 4093;
/// `ERROR_INVALID_ORDINAL`: an import of an entry the DLL lacks.
const ERROR_INVALID_ORDINAL: u32 = 182;
const ERROR_PROC_NOT_FOUND: u32 = 127;
/// `ERROR_INVALID_SEGMENT_NUMBER`: a 32-bit entry imported by 16-bit code.
const ERROR_INVALID_SEGMENT_NUMBER: u32 = 180;
/// An NE entry's segment number for a constant (no segment).
const ENTRY_CONSTANT_SEGMENT: u8 = 0xFE;

/// A loaded 16-bit DLL: its entry points and its segments.
#[derive(Debug, Clone, Default)]
pub(crate) struct NeModule16 {
    /// Ordinal → far address (selector, offset).
    pub entries: HashMap<u16, (u16, u16)>,
    /// UPPERCASE exported name → ordinal (resident and non-resident names).
    pub names: HashMap<String, u16>,
    /// Each segment's tile, limit and kind (code or data).
    pub segments: Vec<(u32, u16, bool)>,
}

impl NeModule16 {
    /// The far address (as a 16:16 pointer) of the entry `name` or
    /// `ordinal` names.
    pub fn entry(&self, ordinal: Option<u16>, name: Option<&str>) -> Option<u32> {
        let ord = match (ordinal, name) {
            (Some(o), _) => o,
            (None, Some(n)) => *self.names.get(&n.to_ascii_uppercase())?,
            (None, None) => return None,
        };
        self.entries.get(&ord).map(|&(sel, off)| (u32::from(sel) << 16) | u32::from(off))
    }
}

/// The process's 16-bit DLLs, by module handle.
#[derive(Debug, Default)]
pub(crate) struct Ne16Modules {
    pub by_handle: HashMap<u32, NeModule16>,
}

/// A DLL initialization still to run.
#[derive(Debug, Clone, Copy)]
struct Init16 {
    entry: (u16, u16),
    ds: u16,
    heap: u16,
    hmod: u16,
    /// A 32-bit DLL's `_DLL_InitTerm` at this flat address (ADR-0138).
    flat: Option<u32>,
}

/// The initializations of one load, running.
struct Running16 {
    /// The first one's module, which they are claimed under.
    first: u16,
    left: Vec<Init16>,
    saved: super::ne_signal16::Saved,
}

thread_local! {
    /// Initializations of DLLs this thread loaded, still to start.
    static PENDING: RefCell<Vec<Init16>> = const { RefCell::new(Vec::new()) };
    /// Initializations running on this thread: the ones left and the
    /// registers to come back to.
    static RUNNING: RefCell<Vec<Running16>> = const { RefCell::new(Vec::new()) };
}

/// How a 16-bit import names its entry (`ne_fixup.rs`).
pub(crate) use super::ne_fixup::Import16;

impl super::Loader {
    /// The far address (offset, selector) a 16-bit import refers to:
    /// a built-in module's 16-bit thunk, or an entry of a DLL of the
    /// program's own (loaded first). `ldt_ready`: the LDT is set up, so a
    /// newly loaded DLL's descriptors are set at once.
    pub(crate) fn ne_import_target(&self, module: &str, import: Import16, ldt_ready: bool) -> Result<(u16, u16), (u32, String)> {
        let upper = module.to_ascii_uppercase();
        let ordinal = match &import {
            Import16::Ordinal(o) => Some(*o),
            Import16::Name(n) => super::ne_names16::ordinal16(&upper, n),
        };
        if let Some(off) = ordinal.and_then(|o| super::ne_exec::thunk_offset_16(&upper, o)) {
            return Ok((off, NE_THUNK_SELECTOR));
        }
        if super::ne_exec::thunk_offset_16(&upper, 1).is_some() || module_base(&upper).is_some() {
            // A built-in module's entry with no 16-bit thunk: a call to it
            // ends at the tile's last spot (an unknown call).
            log::warn!("16-bit import {upper}.{} has no 16-bit entry point", match import {
                Import16::Ordinal(o) => format!("#{o}"), Import16::Name(n) => n.to_string() });
            return Ok((STUB_AREA_SIZE as u16 - 1, NE_THUNK_SELECTOR));
        }
        let hmod = self.load_ne_dll16(&upper, ldt_ready)?;
        let far = match import {
            Import16::Ordinal(o) => self.entry16(hmod, Some(o), None),
            Import16::Name(n) => self.entry16(hmod, None, Some(n)),
        }.map_err(|rc| (rc, upper))?;
        Ok((far as u16, (far >> 16) as u16))
    }

    /// The far address (a 16:16 pointer) of loaded DLL `hmod`'s entry
    /// `ordinal` or `name`: an NE DLL's entry, or the 16:16 address of a
    /// 32-bit DLL's entry in one of its 16-bit objects (ADR-0138); an entry
    /// in a 32-bit object is `ERROR_INVALID_SEGMENT_NUMBER` (16-bit code
    /// cannot call it).
    pub(crate) fn entry16(&self, hmod: u32, ordinal: Option<u16>, name: Option<&str>) -> Result<u32, u32> {
        let not_found = if ordinal.is_some() { ERROR_INVALID_ORDINAL } else { ERROR_PROC_NOT_FOUND };
        if let Some(m) = self.shared.ne_modules.lock_or_recover().by_handle.get(&hmod) {
            return m.entry(ordinal, name).ok_or(not_found);
        }
        let dlls = self.shared.dll_mgr.lock_or_recover();
        let dll = dlls.find_by_handle(hmod).filter(|d| !d.is_builtin && !d.object_flags.is_empty()).ok_or(ERROR_INVALID_HANDLE)?;
        let addr = match (ordinal, name) {
            (Some(o), _) => dll.exports_by_ordinal.get(&u32::from(o)).copied(),
            (None, Some(n)) => dll.export_by_name(n),
            (None, None) => None,
        }.ok_or(not_found)?;
        let object = dll.object_bases.iter().zip(&dll.object_sizes).position(|(&b, &s)| addr >= b && addr - b < s);
        let flags = object.and_then(|i| dll.object_flags.get(i)).copied().ok_or(not_found)?;
        if flags & super::vmem::LX_OBJECT_BIG != 0 { return Err(ERROR_INVALID_SEGMENT_NUMBER); }
        let selector = if flags & super::vmem::LX_OBJECT_EXEC != 0 { code_tile_selector(addr) } else { ldt_selector(addr) };
        Ok((u32::from(selector) << 16) | (addr & 0xFFFF))
    }

    /// [`Self::load_ne_dll16`] for a running program's call: one load at a
    /// time, and, once loaded, a wait while another thread initializes a
    /// module (any: what a 16-bit module imports is not recorded;
    /// ADR-0219). [`Self::begin_dll_init16`] follows as the call returns.
    pub(crate) fn load_module16(&self, name: &str) -> Result<u32, (u32, String)> {
        let vcpu = super::interrupt::current_vcpu().unwrap_or(0);
        let loaded = {
            let _one = self.shared.module_loads.lock_or_recover();
            let loaded = self.load_ne_dll16(name, true);
            self.claim_inits16(vcpu);
            loaded
        };
        // Not made again for a signal: the load is done.
        self.wait_for_inits(vcpu, super::module_table::EXE_MODULE_KEY, || self.killed_or_ending());
        loaded
    }

    /// Thread `vcpu` initializes the DLLs it just loaded: other threads'
    /// loads wait for them until the last one is done.
    pub(crate) fn claim_inits16(&self, vcpu: u32) {
        let modules: Vec<u32> = PENDING.with(|p| p.borrow().iter().map(|i| u32::from(i.hmod)).collect());
        if let Some(&first) = modules.first() {
            self.shared.dll_mgr.lock_or_recover().claim_inits(vcpu, first, modules);
        }
    }

    /// The initializations claimed under `first` are over.
    fn end_inits16(&self, first: u16) {
        self.shared.dll_mgr.lock_or_recover().finish_inits(u32::from(first), usize::MAX, usize::MAX);
        self.shared.module_ready.notify_all();
    }

    /// Load the DLL `name` (a plain module name) of a 16-bit program's
    /// own — a 16-bit NE DLL, or a 32-bit LX DLL with 16-bit entry points
    /// (ADR-0138) —, or count one more use of it when it is loaded: its
    /// module handle, or the error and the name that failed.
    pub(crate) fn load_ne_dll16(&self, name: &str, ldt_ready: bool) -> Result<u32, (u32, String)> {
        // A plain name only, shaped as a 32-bit load shapes it (round
        // eleven K3: `.DLL` alone names no module).
        let Some(super::lx_image::ModuleRequest::Plain { module: stem, .. }) = super::lx_image::module_request(name) else {
            return Err((ERROR_FILE_NOT_FOUND, name.to_ascii_uppercase()));
        };
        {
            let mut dlls = self.shared.dll_mgr.lock_or_recover();
            if let Some(d) = dlls.find_by_name(&stem) {
                let h = d.handle;
                let lx = !d.is_builtin && !d.object_flags.is_empty();
                if !lx && !self.shared.ne_modules.lock_or_recover().by_handle.contains_key(&h) {
                    return Err((ERROR_BAD_EXE_FORMAT, stem));
                }
                dlls.increment_refcount(h);
                return Ok(h);
            }
        }
        let path = self.find_dll_path(&stem).ok_or((ERROR_FILE_NOT_FOUND, stem.clone()))?;
        let mut file = path.open(&self.shared).map_err(|_| (ERROR_FILE_NOT_FOUND, stem.clone()))?;
        let ne = match NeFile::parse(&mut file) {
            Ok(ne) if ne.header.is_dll() => ne,
            Ok(_) => return Err((ERROR_BAD_EXE_FORMAT, stem)),
            Err(_) => return self.load_lx_dll16(&stem, &path),
        };
        log::info!("16-bit DLL load: '{stem}' from '{path}'");

        // A tile for each segment, its bytes from the file.
        let mut module = NeModule16::default();
        for (i, seg) in ne.segment_table.iter().enumerate() {
            // A module's segment is Warpine's to free (ADR-0193 rule 3), the
            // program's to change (a DLL's local heap, DosSubSet).
            let made = {
                let mut mm = self.shared.mem_mgr.lock_or_recover();
                let b = mm.alloc_tile_kept(TILE_SIZE);
                if let Some(b) = b { mm.let_program_change(b); }
                b
            };
            let Some(base) = made else {
                self.drop_segments16(&module.segments);
                return Err((ERROR_NOT_ENOUGH_MEMORY, stem));
            };
            let limit = (super::ne_exec::ne_segment_size(&ne.header, &ne.segment_table, i + 1) - 1) as u16;
            module.segments.push((base, limit, seg.is_code()));
            if self.read_ne_segment(&mut file, &ne, i, base).is_err() {
                self.drop_segments16(&module.segments);
                return Err((ERROR_BAD_EXE_FORMAT, stem));
            }
        }
        let selector = |seg: u16| module.segments.get(usize::from(seg).wrapping_sub(1)).map(|s| ldt_selector(s.0));
        for e in &ne.entries {
            if e.segment_num == ENTRY_CONSTANT_SEGMENT { continue; }
            if let Some(sel) = selector(u16::from(e.segment_num)) {
                module.entries.insert(e.ordinal, (sel, e.offset));
            }
        }
        // The names' ordinal 0 is the module's own name.
        for (n, ord) in ne.resident_names.iter().chain(&ne.non_resident_names) {
            if *ord != 0 { module.names.insert(n.to_ascii_uppercase(), *ord); }
        }
        let init = {
            let (cs, ip) = (ne.header.entry_cs(), ne.header.entry_ip());
            let ds = ne.header.auto_data_segment;
            // The header's words, not truncated to bytes (code review
            // 2026-12-03: entry_cs 0x101 ran segment 1).
            selector(cs).filter(|_| cs != 0).map(|cs_sel| Init16 {
                entry: (cs_sel, ip),
                ds: if ds == 0 { 0 } else { selector(ds).unwrap_or(0) },
                heap: ne.header.initial_heap_size,
                hmod: 0,
                flat: None,
            })
        };

        // Registered before its relocations, so that a DLL importing this
        // one back finds it.
        let bases: Vec<u32> = module.segments.iter().map(|s| s.0).collect();
        let os2_path = match &path {
            ModuleFile::Host(host) => self.dll_os2_path(&stem, host),
            ModuleFile::Drive(p) | ModuleFile::OnDrive { os2: p, .. } => p.clone(),
            // Programs only are named through a package (ADR-0170 addendum).
            ModuleFile::InPackage { .. } => path.to_string(),
        };
        let handle = {
            let mut dlls = self.shared.dll_mgr.lock_or_recover();
            let handle = dlls.alloc_handle();
            dlls.register(super::managers::LoadedDll { object_flags: Vec::new(),
                name: stem.clone(), handle, object_bases: bases.clone(),
                object_sizes: module.segments.iter().map(|s| u32::from(s.1) + 1).collect(),
                exports_by_ordinal: HashMap::new(), exports_by_name: HashMap::new(),
                ref_count: 1, initterm_addr: None, is_builtin: false, imports: Vec::new(),
            });
            dlls.set_module_path(handle, os2_path);
            if let Some(host) = path.host() { dlls.set_host_file(handle, std::path::PathBuf::from(host)); }
            handle
        };
        {
            let mut res = self.shared.resource_mgr.lock_or_recover();
            for r in &ne.resources {
                if let Some(&base) = bases.get(usize::from(r.segment).wrapping_sub(1)) {
                    let len = ne_loaded_length(&ne.segment_table[usize::from(r.segment) - 1]);
                    res.add(handle, r.type_id, r.name_id, base, len);
                }
            }
        }
        let segments = module.segments.clone();
        self.shared.ne_modules.lock_or_recover().by_handle.insert(handle, module);

        if let Err(e) = self.apply_ne_fixups(&ne, &bases, ldt_ready) {
            self.free_ne_dll16(handle);
            return Err(e);
        }
        if ldt_ready { self.set_ne_descriptors(&segments); }
        if let Some(mut init) = init {
            init.hmod = handle as u16;
            PENDING.with(|p| p.borrow_mut().push(init));
        }
        Ok(handle)
    }

    /// Load 32-bit DLL `stem` at `path` into a 16-bit process (ADR-0138):
    /// as a 32-bit program loads it; its `_DLL_InitTerm` (and those of the
    /// DLLs it loaded) run as 16-bit DLLs' initializations do.
    fn load_lx_dll16(&self, stem: &str, path: &ModuleFile) -> Result<u32, (u32, String)> {
        if path.open(&self.shared).and_then(crate::lx::LxFile::parse).is_err() {
            return Err((ERROR_BAD_EXE_FORMAT, stem.to_string()));
        }
        log::info!("32-bit DLL load into a 16-bit process: '{stem}' from '{path}'");
        let handle = self.load_dll(stem, path).map_err(|e| {
            log::warn!("{e}");
            (ERROR_BAD_EXE_FORMAT, stem.to_string())
        })?;
        let inits = self.shared.dll_mgr.lock_or_recover().take_pending_init();
        PENDING.with(|p| p.borrow_mut().extend(inits.into_iter().map(|(hmod, entry)| Init16 {
            entry: (0, 0), ds: 0, heap: 0, hmod: hmod as u16, flat: Some(entry),
        })));
        Ok(handle)
    }

    /// Read NE segment `i` of `ne` (in `file`) into the tile at `base`,
    /// zeroing the rest of the tile (it may hold an earlier user's bytes).
    pub(crate) fn read_ne_segment(&self, file: &mut dyn super::lx_loader::ModuleReader, ne: &NeFile, i: usize, base: u32) -> std::io::Result<()> {
        let mut buf = ne_segment_bytes(file, &ne.segment_table[i], ne.header.alignment_shift_count)?;
        buf.resize(TILE_SIZE as usize, 0);
        self.guest_write_bytes(base, &buf).ok_or_else(|| std::io::Error::other("segment target out of guest memory"))
    }

    /// Set the LDT tile descriptors of 16-bit segments, and record the
    /// data segments as segments (DosReallocSeg grows a DLL's DGROUP too).
    pub(crate) fn set_ne_descriptors(&self, segments: &[(u32, u16, bool)]) {
        let mut seg16 = self.shared.seg16.lock_or_recover();
        for &(base, limit, code) in segments {
            self.set_ldt_tile(base, limit, code);
            if !code {
                seg16.insert(base / TILE_SIZE, super::seg16::Seg16 {
                    reserved: 1, full: 0, last: u32::from(limit) + 1, flags: 0, huge: false, shared: false, uses: 1, loaded: true,
                });
            }
        }
        drop(seg16);
        // Code may run where memory is no-execute by default (a 32-bit
        // process, ADR-0131); it is read-only then too.
        let code: Vec<(u32, u32, u32)> = segments.iter().filter(|s| s.2)
            .map(|&(base, ..)| (base, TILE_SIZE, super::vmem::LX_OBJECT_EXEC)).collect();
        self.protect_objects(&code);
    }

    /// Set the descriptors of every 16-bit DLL loaded before the LDT was
    /// set up (the program's imports).
    pub(crate) fn set_loaded_ne_descriptors(&self) {
        let all: Vec<_> = self.shared.ne_modules.lock_or_recover().by_handle.values()
            .flat_map(|m| m.segments.clone()).collect();
        self.set_ne_descriptors(&all);
    }

    /// Give back segments' tiles; their descriptors become plain data
    /// tiles again.
    fn drop_segments16(&self, segments: &[(u32, u16, bool)]) {
        let mut seg16 = self.shared.seg16.lock_or_recover();
        for &(base, ..) in segments {
            seg16.remove(ldt_selector(base));
        }
        drop(seg16);
        if self.shared.ne_program.load(std::sync::atomic::Ordering::Relaxed) {
            for &(base, ..) in segments { self.set_ldt_tile(base, 0xFFFF, false); }
        }
        self.free_module_objects(segments.iter().map(|s| s.0));
    }

    /// Unload 16-bit DLL `handle` at once (a load that failed).
    fn free_ne_dll16(&self, handle: u32) {
        {
            let mut dlls = self.shared.dll_mgr.lock_or_recover();
            while dlls.find_by_handle(handle).is_some() { dlls.release(handle); }
        }
        self.shared.resource_mgr.lock_or_recover().remove_module(handle);
        // Taken out first: in an `if let` the guard would be held through
        // the body, the segments freed under ne_modules.
        let gone = self.shared.ne_modules.lock_or_recover().by_handle.remove(&handle);
        if let Some(m) = gone {
            self.drop_segments16(&m.segments);
        }
    }

    /// `DosFreeModule` of 16-bit DLL `handle`: one use less; at none it is
    /// unloaded. `None` when `handle` is no 16-bit DLL.
    pub(crate) fn free_module16(&self, handle: u32) -> Option<u32> {
        if !self.shared.ne_modules.lock_or_recover().by_handle.contains_key(&handle) {
            // A 32-bit DLL: its termination is not called (ADR-0138).
            let lx = self.shared.dll_mgr.lock_or_recover().find_by_handle(handle)
                .is_some_and(|d| !d.is_builtin && !d.object_flags.is_empty());
            if !lx { return None; }
            let gone = self.shared.dll_mgr.lock_or_recover().release(handle);
            self.unload_now(gone);
            return Some(NO_ERROR);
        }
        let freed = !self.shared.dll_mgr.lock_or_recover().release(handle).is_empty();
        if freed {
            self.shared.resource_mgr.lock_or_recover().remove_module(handle);
            if let Some(m) = self.shared.ne_modules.lock_or_recover().by_handle.remove(&handle) {
                self.drop_segments16(&m.segments);
            }
        }
        Some(NO_ERROR)
    }

    /// Start the initialization of the DLLs this thread just loaded, its
    /// registers kept for when the last one returns; false when there is
    /// none.
    pub(crate) fn begin_dll_init16(&self, vcpu: &mut dyn VcpuBackend) -> bool {
        let pending = PENDING.with(|p| std::mem::take(&mut *p.borrow_mut()));
        let Some(first) = pending.first().map(|i| i.hmod) else { return false };
        let Some(saved) = self.capture16(vcpu) else {
            self.end_inits16(first);
            return false;
        };
        RUNNING.with(|r| r.borrow_mut().push(Running16 { first, left: pending, saved }));
        self.next_dll_init16(vcpu, false);
        true
    }

    /// The next DLL initialization, or the thread's registers back when
    /// none is left. `returned`: one just returned (AX its result).
    pub(crate) fn next_dll_init16(&self, vcpu: &mut dyn VcpuBackend, returned: bool) {
        if returned && vcpu.get_regs().is_ok_and(|r| r.rax as u16 == 0) {
            log::warn!("a 16-bit DLL's initialization returned 0 (failure); it stays loaded");
        }
        loop {
            let next = RUNNING.with(|r| {
                let mut r = r.borrow_mut();
                let left = &mut r.last_mut()?.left;
                if left.is_empty() { None } else { Some(left.remove(0)) }
            });
            let Some(init) = next else {
                if let Some(done) = RUNNING.with(|r| r.borrow_mut().pop()) {
                    self.end_inits16(done.first);
                    self.restore16(vcpu, &done.saved);
                }
                return;
            };
            if self.call_dll_init16(vcpu, init) { return; }
            log::warn!("16-bit DLL {:#x}: its initialization could not be called", init.hmod);
        }
    }

    /// Call one initialization routine (registers as ADR-0136 sets them).
    fn call_dll_init16(&self, vcpu: &mut dyn VcpuBackend, init: Init16) -> bool {
        if let Some(entry) = init.flat { return self.call_dll_init32(vcpu, init.hmod, entry); }
        // From a 32-bit thread (a registered subsystem's DLL, ADR-0137):
        // on its 16-bit stack.
        if !self.enter_stack16(vcpu) { return false; }
        let (env_sel, cmd_offset) = self.environment16();
        let (Ok(mut regs), Ok(mut sregs)) = (vcpu.get_regs(), vcpu.get_sregs()) else { return false };
        regs.rax = u64::from(env_sel);
        regs.rbx = u64::from(cmd_offset);
        regs.rcx = u64::from(init.heap);
        regs.rdi = u64::from(init.hmod);
        regs.rsi = 0;
        if init.ds != 0 {
            let Some(ds) = self.gdt_segment(init.ds) else { return false };
            sregs.ds = ds.clone();
            sregs.es = ds;
        }
        if vcpu.set_regs(&regs).is_err() || vcpu.set_sregs(&sregs).is_err() { return false; }
        self.call16(vcpu, init.entry, &[DLL_INIT_RETURN, NE_THUNK_SELECTOR])
    }

    /// Call a 32-bit DLL's `_DLL_InitTerm(hmod, 0)` (`_System`) at `entry`
    /// from a 16-bit thread: flat code and data selectors, the thread's
    /// 16-bit stack used flat below SS:SP, returning (near) to the flat
    /// address of `DLL_INIT_RETURN`, where `restore16` brings the 16-bit
    /// registers back (ADR-0138).
    fn call_dll_init32(&self, vcpu: &mut dyn VcpuBackend, hmod: u16, entry: u32) -> bool {
        let (Ok(mut regs), Ok(mut sregs)) = (vcpu.get_regs(), vcpu.get_sregs()) else { return false };
        let (Some(code), Some(data)) = (self.gdt_segment(super::ring::user_selector(0x08)), self.gdt_segment(super::ring::user_selector(0x10))) else { return false };
        let top = (sregs.ss.base as u32).wrapping_add(regs.rsp as u16 as u32) & !3;
        let esp = top.wrapping_sub(12);
        let frame = [NE_THUNK_BASE + u32::from(DLL_INIT_RETURN), u32::from(hmod), 0];
        let bytes: Vec<u8> = frame.iter().flat_map(|w| w.to_le_bytes()).collect();
        if self.guest_write_bytes(esp, &bytes).is_none() { return false; }
        regs.rsp = u64::from(esp);
        regs.rip = u64::from(entry);
        sregs.cs = code;
        sregs.ds = data.clone();
        sregs.es = data.clone();
        sregs.ss = data;
        vcpu.set_regs(&regs).is_ok() && vcpu.set_sregs(&sregs).is_ok()
    }
}

/// The GDT code tile over `addr` (16-bit code of a 32-bit DLL, as LX
/// 16:16 fixups reach it), or its LDT tile past the code tiles.
fn code_tile_selector(addr: u32) -> u16 {
    let tile = addr / TILE_SIZE;
    if tile < NUM_CODE_TILES { ((TILED_CODE_START_INDEX + tile) * 8) as u16 | 3 } else { ldt_selector(addr) }
}

/// NE segments' bytes as loaded (`ne_fixup.rs`, fuzzed as `loader_image`).
pub(crate) use super::ne_fixup::{ne_loaded_length, ne_segment_bytes};

#[cfg(test)]
mod tests {

    /// An iterated segment (SEG_ITERATED) expands to its allocation size,
    /// a stored one is read as it is, and broken records are refused.
    #[test]
    fn iterated_segments_expand() {
        use crate::ne::header::{NeSegmentEntry, SEG_DATA, SEG_ITERATED};
        let mut file = vec![0u8; 16];
        file.extend_from_slice(&[3, 0, 2, 0, 0xAB, 0xCD, 1, 0, 1, 0, 0xEF]);
        let seg = |flags, len, alloc| NeSegmentEntry { data_offset: 1, data_length: len, flags, min_alloc_size: alloc };
        let mut cur = std::io::Cursor::new(file.clone());
        let bytes = super::ne_segment_bytes(&mut cur, &seg(SEG_DATA | SEG_ITERATED, 11, 0x20), 4).unwrap();
        assert_eq!(bytes.len(), 0x20);
        assert_eq!(&bytes[..8], &[0xAB, 0xCD, 0xAB, 0xCD, 0xAB, 0xCD, 0xEF, 0]);
        let stored = super::ne_segment_bytes(&mut cur, &seg(SEG_DATA, 11, 0x20), 4).unwrap();
        assert_eq!(stored, file[16..]);
        // A resource there is as long as what was loaded.
        assert_eq!(super::ne_loaded_length(&seg(SEG_DATA | SEG_ITERATED, 11, 0x20)), 0x20);
        assert_eq!(super::ne_loaded_length(&seg(SEG_DATA, 11, 0x20)), 11);
        assert!(super::ne_segment_bytes(&mut cur, &seg(SEG_DATA | SEG_ITERATED, 11, 4), 4).is_err(), "past its allocation");
    }
    use super::*;

    #[test]
    fn entries_by_ordinal_and_by_name() {
        let mut m = NeModule16::default();
        m.entries.insert(2, (0x0107, 0x0010));
        m.names.insert("DLLADD".into(), 2);
        assert_eq!(m.entry(Some(2), None), Some(0x0107_0010));
        assert_eq!(m.entry(None, Some("DllAdd")), Some(0x0107_0010), "names match in any case");
        assert_eq!(m.entry(Some(3), None), None);
        assert_eq!(m.entry(None, Some("NOSUCH")), None);
    }

    #[test]
    fn code_tiles_of_32_bit_dlls() {
        assert_eq!(code_tile_selector(0x0201_0010), ((TILED_CODE_START_INDEX + 0x201) * 8) as u16 | 3, "GDT code tile");
        assert_eq!(code_tile_selector(NUM_CODE_TILES * TILE_SIZE), ldt_selector(NUM_CODE_TILES * TILE_SIZE), "past the code tiles");
    }

    #[test]
    fn the_init_return_spot_is_free() {
        let l = super::super::Loader::new_mock();
        assert_eq!(l.ne_api_arg_bytes(DLL_INIT_RETURN), 0, "no API at the return spot");
        assert_ne!(DLL_INIT_RETURN, super::super::ne_signal16::SIGNAL_RETURN);
        assert_ne!(DLL_INIT_RETURN, super::super::ne_signal16::EXIT_LIST_RETURN);
    }

    #[test]
    fn built_in_imports_go_to_their_thunks() {
        let l = super::super::Loader::new_mock();
        assert_eq!(l.ne_import_target("DOSCALLS", Import16::Ordinal(94), false), Ok((94, NE_THUNK_SELECTOR)));
        assert_eq!(l.ne_import_target("doscalls", Import16::Name("DOSGETPID"), false), Ok((94, NE_THUNK_SELECTOR)));
        assert!(matches!(l.ne_import_target("NOSUCH16", Import16::Ordinal(1), false), Err((ERROR_FILE_NOT_FOUND, n)) if n == "NOSUCH16"));
    }
}
