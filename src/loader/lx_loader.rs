// SPDX-License-Identifier: GPL-3.0-or-later

use super::MutexExt;
use super::constants::*;
use super::managers::LoadedDll;
use crate::lx::LxFile;
use crate::lx::header::FixupTarget;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, Read, Seek};
use std::path::Path;
use std::sync::Arc;
use log::{debug, info, warn};

/// The largest module Warpine reads into memory from a drive without a
/// host file (a package, ADR-0165).
pub(crate) const MAX_DRIVE_MODULE: usize = 64 * 1024 * 1024;

/// Why a DLL did not load: the OS/2 error `DosLoadModule` returns for it
/// (ADR-0247: one for each reason), what the log says, and the module it
/// was about when that is not the one asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DllLoadError {
    pub rc: u32,
    pub message: String,
    pub module: Option<String>,
}

impl DllLoadError {
    pub(crate) fn new(rc: u32, message: String) -> Self { DllLoadError { rc, message, module: None } }

    /// About module `name`, unless it already says of which.
    pub(crate) fn of(mut self, name: &str) -> Self {
        self.module.get_or_insert_with(|| name.to_string());
        self
    }
}

impl std::fmt::Display for DllLoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str(&self.message) }
}

/// A reader of a module's file.
pub(crate) trait ModuleReader: Read + Seek {}
impl<T: Read + Seek> ModuleReader for T {}

/// Where a module's file lies: a host file (a drive's directory, or beside
/// a program given by host path), or a file only a drive serves, by its
/// OS/2 path (a package mounted as a folder, ADR-0165 step 2b).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ModuleFile {
    Host(String),
    Drive(String),
    /// A file of a drive's host folder, by its OS/2 path, read whole
    /// through the drive's backend beneath its root (ADR-0009 addendum
    /// 2026-12-10: a link swapped in after the search cannot lead the
    /// read outside the drive); `host` names it for the debugger's library
    /// list only, never opened by Warpine.
    OnDrive { os2: String, host: String },
    /// A file inside a package's host file, by its path there (`/`
    /// between its parts): a program of a package named from outside it
    /// (ADR-0170 addendum).
    InPackage { package: String, path: String },
}

/// The file a load is of ([`super::Loader::find_module_file`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FoundModule {
    /// The module's name, in capitals.
    pub module: String,
    pub file: ModuleFile,
    /// Asked for by its path: that very file (ADR-0247).
    pub by_path: bool,
}

impl ModuleFile {
    /// The host path, for a host file.
    pub(crate) fn host(&self) -> Option<&str> {
        match self {
            ModuleFile::Host(p) | ModuleFile::OnDrive { host: p, .. } => Some(p),
            ModuleFile::Drive(_) | ModuleFile::InPackage { .. } => None,
        }
    }

    /// The file's name, without its folder.
    pub(crate) fn file_name(&self) -> &str {
        match self {
            ModuleFile::Host(p) | ModuleFile::Drive(p) | ModuleFile::OnDrive { os2: p, .. } | ModuleFile::InPackage { path: p, .. } =>
                p.rsplit(['/', '\\']).next().unwrap_or(p),
        }
    }

    /// Open the file: a host file directly, a drive's file read whole
    /// through its backend (at most [`MAX_DRIVE_MODULE`] bytes).
    /// An error of the drive's is an [`Os2Error`](super::vfs::Os2Error)
    /// inside the host's; so is the sharing violation of a file that a
    /// program keeps from being read.
    pub(crate) fn open(&self, shared: &super::SharedState) -> io::Result<Box<dyn ModuleReader>> {
        match self {
            ModuleFile::Host(p) => {
                let dm = shared.drive_mgr.lock_or_recover();
                if let Some(os2) = dm.host_to_os2_path(Path::new(p)) { dm.need_read(&os2).map_err(io::Error::other)?; }
                drop(dm);
                Ok(Box::new(File::open(p)?))
            }
            ModuleFile::Drive(p) | ModuleFile::OnDrive { os2: p, .. } => {
                shared.drive_mgr.lock_or_recover().need_read(p).map_err(io::Error::other)?;
                let data = crate::loader::vfs::read_whole_file_unlocked(&shared.drive_mgr, p, MAX_DRIVE_MODULE).map_err(io::Error::other)?;
                Ok(Box::new(io::Cursor::new(data)))
            }
            ModuleFile::InPackage { package, path } => {
                let data = super::vfs_package::read_from_package(std::path::Path::new(package), path, MAX_DRIVE_MODULE as u64)?;
                Ok(Box::new(io::Cursor::new(data)))
            }
        }
    }
}

impl std::fmt::Display for ModuleFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            // A drive's file by its host path, as before it was read
            // through the drive (messages and logs name it so).
            ModuleFile::Host(p) | ModuleFile::Drive(p) | ModuleFile::OnDrive { host: p, .. } => f.write_str(p),
            ModuleFile::InPackage { package, path } => write!(f, "{package}/{path}"),
        }
    }
}

impl From<&str> for ModuleFile {
    fn from(host: &str) -> ModuleFile { ModuleFile::Host(host.to_string()) }
}

/// Whether `module` (upper case) is built in: handled by the API thunks,
/// never loaded from a drive. The modules with an ordinal base are exactly
/// these, so `module_base` is the one list.
fn is_builtin_module(module: &str) -> bool {
    module_base(module).is_some()
}

/// The 16:16 address of a fixup's target (ADR-0134 addendum): a built-in
/// module's 16-bit entry point is its INT 3 in the 16-bit thunk tile (a
/// Far16 call reaches the 16-bit dispatcher); an address in an executable
/// object takes the GDT code tile over it (16-bit code a Far16 thunk jumps
/// to and returns through); anything else its LDT data tile. DOSCALLS'
/// absolute symbols (`DOS32TIB`, `DosLocalInfo`, `DosGlobalInfo`) are
/// selectors themselves: their value is the selector, at offset 0 (code
/// review 2026-12-09: they got the thunk tile's).
fn far16_target(lx_file: &crate::lx::LxFile, target: &FixupTarget, target_addr: u32) -> (u16, u16) {
    if let FixupTarget::ExternalOrdinal { module_ordinal, proc_ordinal } = target {
        let module = lx_file.imported_modules.get((*module_ordinal as usize).wrapping_sub(1)).map(|s| s.as_str()).unwrap_or("");
        if super::descriptors::is_absolute_import(module, *proc_ordinal) {
            return (0, target_addr as u16);
        }
        if let Some(off) = u16::try_from(*proc_ordinal).ok().and_then(|o| super::far16::thunk_offset_16(module, o)) {
            return (off, FAR16_THUNK_SELECTOR);
        }
    }
    if let FixupTarget::Internal { object_num, .. } = target
        && lx_file.object_table.get((*object_num as usize).wrapping_sub(1))
            .is_some_and(|o| o.flags & super::vmem::LX_OBJECT_EXEC != 0)
        && target_addr / TILE_SIZE < NUM_CODE_TILES {
        let code_tile = ((TILED_CODE_START_INDEX + target_addr / TILE_SIZE) * 8) as u16 | 3;
        return ((target_addr & 0xFFFF) as u16, code_tile);
    }
    ((target_addr & 0xFFFF) as u16, ldt_selector(target_addr))
}

/// A 16:32 pointer's offset and selector (fixup source type 6, ADR-0138):
/// an internal target in a 16-bit object gets its 16:16 selector (as
/// `far16_target`) and offset; one in a 32-bit object the flat code
/// selector (executable) or the flat data selector, at ring 3, with the
/// flat address; an import the flat code selector.
fn far32_target(lx_file: &crate::lx::LxFile, target: &FixupTarget, target_addr: u32) -> (u32, u16) {
    let flat_code = super::ring::user_selector(0x08);
    let flat_data = super::ring::user_selector(0x10);
    let FixupTarget::Internal { object_num, .. } = target else { return (target_addr, flat_code) };
    let Some(obj) = lx_file.object_table.get((*object_num as usize).wrapping_sub(1)) else { return (target_addr, flat_code) };
    if obj.flags & super::vmem::LX_OBJECT_BIG == 0 {
        let (offset, selector) = far16_target(lx_file, target, target_addr);
        return (u32::from(offset), selector);
    }
    (target_addr, if obj.flags & super::vmem::LX_OBJECT_EXEC != 0 { flat_code } else { flat_data })
}

// The pure parts of loading (pages, extents, checks): `lx_image.rs`,
// fuzzed as `loader_image`.
use super::lx_image::{object_extent, page_bytes, object_pages, check_program_entry, check_resources, module_request, ModuleRequest};
pub(crate) use super::lx_image::{check_exe_objects, is_plain_module_name};

impl super::Loader {
    /// Load page `pm` of `lx_file` from `file` to `target`: as stored (at
    /// most a page), expanded, or not at all (zeros, or no data: the
    /// object's memory starts zeroed).
    fn load_page<R: Read + Seek + ?Sized>(&self, file: &mut R, lx_file: &LxFile, pm: &crate::lx::header::ObjectPageMapEntry,
                                          target: u32) -> Result<(), String> {
        let Some(page) = page_bytes(file, lx_file, pm)? else { return Ok(()) };
        self.guest_write_bytes(target, &page).ok_or_else(|| format!("page 0x{target:08X} lies outside guest memory"))
    }
}

impl super::lx_fixup::FixupHost for super::Loader {
    fn import(&self, lx: &LxFile, target: &FixupTarget) -> Result<Option<u32>, String> {
        let (module, entry) = (super::missing::module_of(lx, target), super::missing::entry_of(lx, target));
        // One that leads nowhere has a place too: `check_imports` has
        // refused a WE module for it, and told of a 32-bit one's.
        Ok(Some(self.find_import(&module, &entry).unwrap_or_else(|why| self.missing_import(module, entry, why))))
    }
    fn far16(&self, lx: &LxFile, target: &FixupTarget, addr: u32) -> (u16, u16) { far16_target(lx, target, addr) }
    fn far32(&self, lx: &LxFile, target: &FixupTarget, addr: u32) -> (u32, u16) { far32_target(lx, target, addr) }
    fn write(&self, at: u32, bytes: &[u8]) -> bool { self.guest_write_bytes(at, bytes).is_some() }
}

impl super::Loader {
    /// The program's flags resource (`WRP_RT_FLAGS`, `lx-link --utf8`):
    /// `WRP_FLAG_UTF8` opts the process in to codepage 1208 and makes it
    /// the process codepage (ADR-0184 step 4). A resource without the magic,
    /// or too short, is not Warpine's and is ignored.
    pub(crate) fn apply_program_flags(&self) {
        use super::constants::{WRP_FLAGS_ID, WRP_FLAGS_MAGIC, WRP_FLAG_UTF8, WRP_RT_FLAGS};
        let found = self.shared.resource_mgr.lock_or_recover()
            .find(super::managers::EXE_RESOURCE_MODULE, WRP_RT_FLAGS, WRP_FLAGS_ID);
        let Some((at, size)) = found else { return };
        if size < 8 { return; }
        let Some(bytes) = self.guest_read_bytes(at, 8) else { return };
        if bytes[..4] != WRP_FLAGS_MAGIC { return; }
        let flags = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
        if flags & WRP_FLAG_UTF8 != 0 {
            log::info!("the program opted in to UTF-8 (codepage 1208)");
            self.opt_in_utf8();
        }
    }

    /// Opt this process in to codepage 1208 (UTF-8) and make it the
    /// process codepage (ADR-0184): a program linked with `--utf8`, a
    /// package whose manifest says `codepage = "utf-8"`.
    pub fn opt_in_utf8(&self) {
        super::codepage::opt_in_utf8();
        super::stubs::set_process_codepage(&self.shared, super::codepage::CP_UTF8);
    }

    pub fn is_pm_app(&self, lx_file: &LxFile) -> bool {
        // Module names in any case, as the loader takes them (code review
        // 2026-12-09: `pmwin` made no PM program).
        lx_file.imported_modules.iter().any(|m| m.eq_ignore_ascii_case("PMWIN") || m.eq_ignore_ascii_case("PMGPI"))
    }

    pub fn get_shared(&self) -> Arc<super::SharedState> {
        Arc::clone(&self.shared)
    }

    /// A program whose stack object reaches past the program area (the
    /// LIBCn package's `ld.exe` asks for 24 MB; ADR-0094 addendum): when
    /// the object is the stack and no more (not the entry object, not
    /// executable, no page of it in the file), it is placed in the
    /// allocator instead, tile-aligned and zeroed, and `lx_file` given its
    /// new base, so that the initial ESP, the stack's bounds and the
    /// fixups that name it follow. Returns that base, which `load_placed`
    /// lets past the program-area check; `None` when nothing moved.
    pub(crate) fn place_large_stack(&self, lx_file: &mut LxFile) -> Result<Option<u32>, String> {
        use crate::lx::header::{PAGE_INVALID, PAGE_ZEROED};
        let index = (lx_file.header.esp_object as usize).wrapping_sub(1);
        let Some(o) = lx_file.object_table.get(index) else { return Ok(None) };
        let bytes = o.size.max(o.page_count.saturating_mul(PAGE_SIZE));
        if u64::from(o.base_address) + u64::from(bytes) <= u64::from(EXE_AREA_END)
            || o.flags & (OBJ_RESOURCE | super::vmem::LX_OBJECT_EXEC) != 0
            || lx_file.header.eip_object == lx_file.header.esp_object {
            return Ok(None);
        }
        let first = (o.page_map_index as usize).saturating_sub(1);
        let stored = (0..o.page_count as usize).any(|p| lx_file.page_map.get(first + p)
            .is_some_and(|pm| pm.data_size > 0 && pm.flags != PAGE_ZEROED && pm.flags != PAGE_INVALID));
        if stored { return Ok(None); }
        let whole = bytes.checked_next_multiple_of(TILE_SIZE).ok_or("the stack object is too large")?;
        let addr = {
            let mut mm = self.shared.mem_mgr.lock_or_recover();
            let addr = mm.alloc_tile_aligned(whole).ok_or_else(|| format!("no memory for the {} MB stack object", whole >> 20))?;
            mm.keep_from_program(addr);
            mm.let_program_change(addr);
            addr
        };
        self.guest_slice_mut(addr, whole as usize).ok_or("the stack object lies outside guest memory")?.fill(0);
        info!("stack object {} ({} KB) placed at 0x{addr:08X}, past the program area's end", index + 1, bytes >> 10);
        lx_file.object_table[index].base_address = addr;
        Ok(Some(addr))
    }

    /// A program with every object where its linker put it (the tests').
    #[cfg(test)]
    pub(crate) fn load(&mut self, lx_file: &LxFile, path: &ModuleFile) -> io::Result<()> {
        self.load_placed(lx_file, path, None)
    }

    /// [`load`](Self::load) of a program whose stack object
    /// `place_large_stack` placed at `placed_stack`.
    pub(crate) fn load_placed(&mut self, lx_file: &LxFile, path: &ModuleFile, placed_stack: Option<u32>) -> io::Result<()> {
        // A program starts in its entry object, on its stack object: both
        // must be objects of the file (the parser lets 0 through, which a
        // DLL may have), or `setup_guest` could not index them.
        check_program_entry(lx_file).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        // Every resource inside its object (round eleven K3).
        check_resources(lx_file).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        // And the entry point and the stack's top inside them, with room
        // for the start-up frame below the top (code review 2026-12-10: a
        // stack top outside its object reached a write that panicked).
        // A WE program needing a CPU the host cannot give (the extension's
        // psABI level) is refused before it runs, not trapped at its first
        // instruction of a later level (ADR-0180 addendum).
        if let Some(we) = &lx_file.we && we.cpu_level > self.vm.we_cpu_level() {
            return Err(io::Error::new(io::ErrorKind::Unsupported,
                format!("the program needs x86-64-v{}, this computer gives x86-64-v{}", we.cpu_level, self.vm.we_cpu_level())));
        }

        // What FS is for, before any DLL (ADR-0248).
        let tls_start = self.begin_thread_locals(lx_file).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;

        // Every object inside the program area, none over another
        // (ADR-0094): Warpine's own structures and the allocator's memory
        // lie outside it, so a program can neither be loaded over them nor
        // have them inside its data.
        // Resource objects are reached only through the resource table, never
        // by fixups: they go wherever the allocator puts them (linkers give
        // them base address 0).
        // A stack object `place_large_stack` placed is in the allocator.
        let placed = |i: usize, o: &crate::lx::header::ObjectTableEntry|
            placed_stack.is_some_and(|b| i + 1 == lx_file.header.esp_object as usize && o.base_address == b);
        let extents: Vec<(u32, u32, u32)> = lx_file.object_table.iter().enumerate()
            .filter(|&(i, o)| o.flags & OBJ_RESOURCE == 0 && !placed(i, o)).map(|(_, o)| o)
            .map(|o| (o.base_address, o.size, o.page_count)).collect();
        check_exe_objects(&extents).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let mut file = path.open(&self.shared)?;
        // The program's objects at their base addresses, resource objects
        // where the allocator puts them.
        let mut object_bases: Vec<u32> = Vec::with_capacity(lx_file.object_table.len());
        for (i, o) in lx_file.object_table.iter().enumerate() {
            if o.flags & OBJ_RESOURCE == 0 {
                object_bases.push(o.base_address);
                continue;
            }
            let pages = u64::from(o.page_count) * u64::from(PAGE_SIZE);
            let size = u32::try_from(u64::from(o.size).max(pages)).ok().filter(|&n| n > 0 && n <= MAX_RESOURCE_OBJECT)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData,
                    format!("resource object {} is too large", i + 1)))?;
            // A module's objects are Warpine's to free (ADR-0193 rule 3),
            // marked as they are made.
            let addr = self.alloc_zeroed_kept(size).ok_or_else(|| io::Error::new(io::ErrorKind::OutOfMemory,
                format!("no memory for resource object {}", i + 1)))?;
            self.shared.mem_mgr.lock_or_recover().let_program_change(addr);
            object_bases.push(addr);
        }
        // The program's objects, for DosQueryModFromEIP.
        {
            let mut dlls = self.shared.dll_mgr.lock_or_recover();
            dlls.exe_objects = lx_file.object_table.iter().zip(&object_bases).map(|(o, &b)| (b, object_extent(o))).collect();
            let name = path.file_name();
            dlls.exe_name = name.split('.').next().unwrap_or(name).to_ascii_uppercase();
        }

        for (i, &base) in object_bases.iter().enumerate() {
            debug!("  Mapping Object {}...", i + 1);
            for (at, pm) in object_pages(lx_file, i) {
                self.load_page(&mut *file, lx_file, pm, base.wrapping_add(at)).map_err(|e| io::Error::new(
                    io::ErrorKind::InvalidData, format!("object {} page {}: {e}", i + 1, at / PAGE_SIZE)))?;
            }
        }

        // Populate resource manager with precomputed guest addresses
        if !lx_file.resources.is_empty() {
            let mut res_mgr = self.shared.resource_mgr.lock_or_recover();
            for res in &lx_file.resources {
                let obj_idx = (res.object_num as usize).wrapping_sub(1);
                if obj_idx < lx_file.object_table.len() {
                    let guest_addr = object_bases[obj_idx].wrapping_add(res.offset);
                    res_mgr.add(super::managers::EXE_RESOURCE_MODULE, res.type_id, res.name_id, guest_addr, res.size);
                    debug!("  Resource: type={} id={} addr=0x{:08X} size={}", res.type_id, res.name_id, guest_addr, res.size);
                }
            }
        }

        // `lx-link --utf8`: the program opted in to UTF-8 (ADR-0184 step 4),
        // before any of its code (or its DLLs' initialisation) runs.
        self.apply_program_flags();
        // In the program's code page, which that may have changed.
        self.load_translations(super::managers::EXE_RESOURCE_MODULE, path);

        // The DLLs the program imports, before its fixups refer to them.
        // They stay as long as it runs.
        self.load_dependencies("the program", &lx_file.imported_modules, &mut HashSet::new(), &mut Vec::new())
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.message))?;
        self.check_imports(&path.file_name().to_ascii_uppercase(), lx_file, &HashSet::new())
            .map_err(|e| io::Error::new(io::ErrorKind::Unsupported, e.message))?;
        self.apply_fixups(lx_file, &object_bases, tls_start).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
        if let Some(start) = tls_start && !self.fill_thread_local(lx_file, start, &object_bases) {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "the thread-local variables' first contents cannot be read"));
        }
        // Objects without the write flag are read-only from now on (ADR-0114).
        let objects: Vec<(u32, u32, u32)> = lx_file.object_table.iter().zip(&object_bases)
            .map(|(o, &b)| (b, o.size.max(o.page_count.saturating_mul(PAGE_SIZE)), o.flags)).collect();
        self.protect_objects(&objects);
        self.set_code_tiles(&objects);
        Ok(())
    }

    /// Load the modules of `imported` that are neither built in nor loaded
    /// yet (and theirs, recursively), for module `owner`; `loading` guards
    /// against cycles. A module found but refused (a damaged file, the
    /// other width, a resource past its object) fails the load, naming it
    /// (code review of round eleven: it was only logged, the importer
    /// starting with its imports from it left at 0); a module not found is
    /// told of with what is imported from it (`check_imports`). The handles of those loaded go into
    /// `imports`, a use counted for each (ADR-0219).
    fn load_dependencies(&self, owner: &str, imported: &[String], loading: &mut HashSet<String>,
                         imports: &mut Vec<u32>) -> Result<(), DllLoadError> {
        // Built-in emulated modules are handled by the thunk mechanism;
        // each other one once (lx_image.rs, fuzzed as loader_image).
        for dep_upper in super::lx_image::modules_to_load(imported, is_builtin_module) {
            // Already loaded: one use more (fixups will resolve via dll_mgr).
            {
                let mut dll_mgr = self.shared.dll_mgr.lock_or_recover();
                if let Some(h) = dll_mgr.find_by_name(&dep_upper).map(|d| d.handle) {
                    dll_mgr.increment_refcount(h);
                    imports.push(h);
                    continue;
                }
            }
            // Cycle guard.
            if loading.contains(&dep_upper) {
                debug!("DLL '{}': circular import '{}'", owner, dep_upper);
                continue;
            }
            match self.find_dll_path(&dep_upper) {
                Some(dep_path) => {
                    match self.load_dll_impl(&dep_upper, &dep_path, false, loading) {
                        Ok(h) => imports.push(h),
                        Err(e) => {
                            warn!("'{}': dependency '{}' failed: {}", owner, dep_upper, e);
                            let message = format!("{owner}: its module {dep_upper}: {}", e.message);
                            return Err(DllLoadError { message, ..e }.of(&dep_upper));
                        }
                    }
                }
                None => debug!("'{}': dependency '{}' not found on host", owner, dep_upper),
            }
        }
        Ok(())
    }

    /// One use less of each of `imports`, for a module that did not load:
    /// those loaded for it go, uninitialized. (One that was initialized
    /// before, and whose other uses ended during this load, goes without
    /// its termination call: no call can be made here.)
    fn drop_imports(&self, imports: Vec<u32>) {
        for h in imports {
            let gone = self.shared.dll_mgr.lock_or_recover().release(h);
            self.unload_now(gone);
        }
    }

    /// Apply LX fixup records using the given per-object base addresses
    /// (`lx_fixup.rs`, with this loader's imports, selectors and memory).
    ///
    /// `object_bases[i]` is the guest flat address of object `i+1` (1-based in LX);
    /// `tls_start` where its thread-local block starts, from FS.
    fn apply_fixups(&self, lx_file: &LxFile, object_bases: &[u32], tls_start: Option<i32>) -> Result<(), super::lx_fixup::FixupError> {
        super::lx_fixup::apply_fixups(lx_file, object_bases, tls_start, self)
    }

    /// Load a user DLL into guest memory by file path.
    ///
    /// If the DLL is already loaded its reference count is incremented and the
    /// existing handle is returned immediately (no re-parse).  Otherwise the LX
    /// file is parsed, all imported user-DLL dependencies are loaded recursively,
    /// pages are mapped, fixups applied, and the result registered in `dll_mgr`.
    ///
    /// Returns the HMODULE handle on success.
    pub(crate) fn load_dll(&self, dll_name: &str, dll_path: &ModuleFile) -> Result<u32, DllLoadError> {
        self.load_dll_impl(dll_name, dll_path, false, &mut HashSet::new())
    }

    /// Load the module `name`, as `DosLoadModule` takes it. A plain name of
    /// a loaded module is that one, wherever its file is, or was.
    pub(crate) fn load_module(&self, name: &str) -> Result<u32, DllLoadError> {
        if let Some(ModuleRequest::Plain { module, .. }) = module_request(name) {
            let mut modules = self.shared.dll_mgr.lock_or_recover();
            if let Some(there) = modules.find_by_name(&module).map(|d| d.handle) {
                modules.increment_refcount(there);
                return Ok(there);
            }
        }
        let found = self.find_module_file(name)?;
        self.load_dll_impl(&found.module, &found.file, found.by_path, &mut HashSet::new())
    }

    /// The OS/2 path of module `name`'s file (`DosQueryModuleName`).
    fn path_of_module(&self, name: &str, file: &ModuleFile) -> String {
        match file {
            ModuleFile::Host(host) => self.dll_os2_path(name, host),
            ModuleFile::Drive(path) | ModuleFile::OnDrive { os2: path, .. } => path.clone(),
            // Programs only are named through a package (ADR-0170 addendum).
            ModuleFile::InPackage { .. } => file.to_string(),
        }
    }

    /// Internal recursive implementation — `loading` is the set of module names
    /// currently on the call stack, used to break import cycles.
    /// Read DLL `dll_path`'s pages from its file into its objects at
    /// `object_bases`.
    fn load_dll_pages(&self, lx_file: &LxFile, object_bases: &[u32], file: &mut dyn ModuleReader,
                      dll_path: &ModuleFile) -> Result<(), String> {
        for (i, &base) in object_bases.iter().enumerate().take(lx_file.object_table.len()) {
            for (at, pm) in object_pages(lx_file, i) {
                self.load_page(&mut *file, lx_file, pm, base.wrapping_add(at)).map_err(|e| format!("{dll_path}: {e}"))?;
            }
        }
        Ok(())
    }

    /// `by_path`: this very file, whatever module of the name is loaded.
    fn load_dll_impl(
        &self,
        dll_name: &str,
        dll_path: &ModuleFile,
        by_path: bool,
        loading: &mut HashSet<String>,
    ) -> Result<u32, DllLoadError> {
        let dll_name_upper = dll_name.to_ascii_uppercase();
        let os2_path = self.path_of_module(&dll_name_upper, dll_path);

        // Fast path: already loaded — bump refcount and return existing handle.
        {
            let mut dll_mgr = self.shared.dll_mgr.lock_or_recover();
            let there = if by_path { dll_mgr.find_by_file(&os2_path, dll_path.host()) } else { dll_mgr.find_by_name(&dll_name_upper) };
            let maybe_handle = there.map(|d| d.handle);
            if let Some(h) = maybe_handle {
                dll_mgr.increment_refcount(h);
                return Ok(h);
            }
        }

        info!("DLL load: '{}' from '{}'", dll_name_upper, dll_path);

        // 1. Parse the DLL LX file
        let mut file = dll_path.open(&self.shared)
            .map_err(|e| DllLoadError::new(super::vfs::Os2Error::of_host(&e).0, format!("Cannot open DLL '{dll_path}': {e}")))?;
        // A 16-bit DLL is no longer loaded, by a program of any width
        // (ADR-0220).
        match super::program_file::new_header_signature(&mut *file).as_ref() {
            Some(b"LX" | b"WE") => {}
            Some(b"NE") => return Err(DllLoadError::new(ERROR_BAD_EXE_FORMAT,
                format!("DLL '{dll_name_upper}' is a 16-bit OS/2 1.x DLL, which Warpine no longer loads"))),
            _ => return Err(DllLoadError::new(ERROR_INVALID_EXE_SIGNATURE, format!("'{dll_path}' is no OS/2 module"))),
        }
        // An LX or a WE DLL: held to the process's width below.
        let lx_file = LxFile::parse_any(&mut file)
            .map_err(|e| DllLoadError::new(ERROR_BAD_FORMAT, format!("Failed to parse DLL '{dll_path}': {e}")))?;

        // A module of the process's width only (ADR-0198): a WE process
        // loads WE DLLs, a 32-bit or 16-bit one LX DLLs.
        if lx_file.we.is_some() != self.is_we() {
            let (dll, process) = if lx_file.we.is_some() { ("a WE DLL", "a 32-bit") } else { ("an LX DLL", "a WE") };
            return Err(DllLoadError::new(ERROR_BAD_EXE_FORMAT,
                format!("DLL '{dll_name_upper}' is {dll}: {process} process cannot load it")));
        }
        // A WE DLL needing a CPU the host cannot give is refused as the
        // program is (code review 2026-12-14: it loaded, then trapped at
        // its first instruction of a later level).
        if let Some(we) = &lx_file.we && we.cpu_level > self.vm.we_cpu_level() {
            return Err(DllLoadError::new(ERROR_BAD_EXE_FORMAT,
                format!("DLL '{dll_name_upper}' needs x86-64-v{}, this computer gives x86-64-v{}", we.cpu_level, self.vm.we_cpu_level())));
        }

        // Every resource inside its object (round eleven K3), before any
        // memory is taken for it.
        if let Err(e) = check_resources(&lx_file) {
            return Err(DllLoadError::new(ERROR_BAD_FORMAT, format!("{dll_path}: {e}")));
        }

        // A library, and one the linker was content with (ADR-0247).
        let flags = lx_file.header.module_flags;
        if flags & crate::lx::MODULE_LINK_ERRORS != 0 {
            return Err(DllLoadError::new(ERROR_EXE_MARKED_INVALID, format!("'{dll_path}' was linked with errors")));
        }
        if !matches!(flags & crate::lx::MODULE_TYPE, crate::lx::MODULE_LIBRARY | crate::lx::MODULE_PROTECTED_LIBRARY) {
            return Err(DllLoadError::new(ERROR_INVALID_MODULETYPE, format!("'{dll_path}' is no library")));
        }
        // One of the process's rule for FS (ADR-0248).
        if let Some(we) = &lx_file.we && let Some(why) = self.other_fs_rule(we.version) {
            return Err(DllLoadError::new(ERROR_BAD_DYNALINK, format!("DLL '{dll_name_upper}' {why}")));
        }

        // 2. Allocate guest memory for each object, zeroed: its zero-filled
        //    pages and the rest of partial pages must not show what an
        //    earlier module or allocation left there.
        //    Each takes its virtual size or its pages, whichever is more
        //    (its pages are loaded whole), and at least one page.
        let mut object_bases: Vec<u32> = Vec::new();
        let mut object_bytes: Vec<u32> = Vec::new();
        for obj in &lx_file.object_table {
            let pages = obj.page_count.saturating_mul(PAGE_SIZE);
            let size = obj.size.max(pages).max(PAGE_SIZE);
            // An executable object takes whole tiles, as on OS/2, where
            // objects start on 64 KB boundaries: its tiles become code
            // (`set_code_tiles`), and no other block may share them.
            let exec = obj.flags & super::vmem::LX_OBJECT_EXEC != 0;
            // A 16-bit object (no OBJBIGDEF) starts a tile, so that one
            // tiled selector reaches all of it (16:16 entries, ADR-0138).
            let addr = if exec {
                let whole = size.checked_next_multiple_of(TILE_SIZE).unwrap_or(size);
                let tile = self.shared.mem_mgr.lock_or_recover().alloc_tile_kept(whole);
                tile.filter(|&a| self.guest_write_bytes(a, &vec![0u8; whole as usize]).is_some())
            } else if obj.flags & super::vmem::LX_OBJECT_BIG == 0 && size <= TILE_SIZE {
                let tile = self.shared.mem_mgr.lock_or_recover().alloc_tile_kept(size);
                tile.filter(|&a| self.guest_write_bytes(a, &vec![0u8; size as usize]).is_some())
            } else {
                self.alloc_zeroed_kept(size)
            };
            let Some(addr) = addr else {
                self.free_module_objects(object_bases);
                return Err(DllLoadError::new(ERROR_NOT_ENOUGH_MEMORY, format!("Out of guest memory for DLL '{dll_name_upper}'")));
            };
            // Freed with the module only (ADR-0193 rule 3; marked as made),
            // but the program's to change.
            self.shared.mem_mgr.lock_or_recover().let_program_change(addr);
            object_bytes.push(size);
            object_bases.push(addr);
            debug!("  DLL object: size=0x{:X} → guest 0x{:08X}", size, addr);
        }

        // 3. Load pages into guest memory; on an error the objects go back
        //    (code review 2026-12-04: each failed attempt lost them).
        if let Err(e) = self.load_dll_pages(&lx_file, &object_bases, &mut file, dll_path) {
            self.free_module_objects(object_bases);
            return Err(DllLoadError::new(ERROR_BAD_FORMAT, e));
        }

        // 3.5. Recursively load imported user-DLL dependencies before applying
        //      fixups, so that `find_import` finds them in `dll_mgr`.
        loading.insert(dll_name_upper.clone());
        //      A load that fails from here on gives them back.
        let mut imports = Vec::new();
        if let Err(e) = self.load_dependencies(&dll_name_upper, &lx_file.imported_modules, loading, &mut imports) {
            loading.remove(&dll_name_upper);
            self.free_module_objects(object_bases);
            self.drop_imports(imports);
            return Err(e);
        }

        // 4. Its thread-local variables' place, which its fixups need; then
        //    they, using the allocated (rebased) object addresses.
        //    Dependencies are now in `dll_mgr`, so `find_import` can find them.
        let mut tls_start = None;
        let linked = self.check_imports(&format!("{dll_name_upper}.DLL"), &lx_file, loading).and_then(|()| {
            tls_start = self.reserve_thread_local(&lx_file).map_err(|()| DllLoadError::new(ERROR_NOT_ENOUGH_MEMORY,
                format!("no room left in each thread for the thread-local variables of DLL '{dll_name_upper}'")))?;
            self.apply_fixups(&lx_file, &object_bases, tls_start).map_err(|e| DllLoadError::new(match e {
                super::lx_fixup::FixupError::NoObject(_) => ERROR_INVALID_SEGMENT_NUMBER,
                super::lx_fixup::FixupError::Damaged(_) => ERROR_BAD_FORMAT,
            }, format!("DLL fixup error for '{dll_name_upper}': {e}")))?;
            // In every thread, before its initialization can run.
            match tls_start {
                Some(start) if !self.fill_thread_local(&lx_file, start, &object_bases) => Err(DllLoadError::new(ERROR_BAD_FORMAT,
                    format!("the thread-local variables of DLL '{dll_name_upper}' cannot be set up"))),
                _ => Ok(()),
            }
        });
        if let Err(e) = linked {
            loading.remove(&dll_name_upper);
            self.release_thread_local(tls_start);
            self.free_module_objects(object_bases);
            self.drop_imports(imports);
            return Err(e);
        }
        // Objects without the write flag are read-only from now on (ADR-0114).
        let objects: Vec<(u32, u32, u32)> = lx_file.object_table.iter().enumerate()
            .map(|(i, o)| (object_bases[i], object_bytes[i], o.flags)).collect();
        self.protect_objects(&objects);
        self.set_code_tiles(&objects);

        // 5. Build export map from entry table + resident and non-resident
        // names tables
        let mut exports_by_ordinal: HashMap<u32, u32> = HashMap::new();
        for exp in &lx_file.exports {
            let obj_idx = (exp.object_num as usize).wrapping_sub(1);
            if obj_idx < object_bases.len() {
                let guest_addr = object_bases[obj_idx].wrapping_add(exp.offset);
                exports_by_ordinal.insert(exp.ordinal, guest_addr);
            }
        }

        let mut exports_by_name: HashMap<String, u32> = HashMap::new();
        for (ordinal, name) in lx_file.resident_names.iter().chain(&lx_file.nonresident_names) {
            if let Some(&addr) = exports_by_ordinal.get(ordinal) {
                exports_by_name.insert(name.clone(), addr);
            }
        }

        info!("DLL '{}': {} exports, {} named exports",
              dll_name_upper, exports_by_ordinal.len(), exports_by_name.len());

        // 6. Compute INITTERM entry address (if present).
        let initterm_addr = if lx_file.header.eip_object != 0 {
            let obj_idx = (lx_file.header.eip_object as usize).wrapping_sub(1);
            if obj_idx < object_bases.len() {
                let addr = object_bases[obj_idx].wrapping_add(lx_file.header.eip);
                debug!("DLL '{}': has INITTERM entry at 0x{:08X}", dll_name_upper, addr);
                Some(addr)
            } else {
                None
            }
        } else {
            None
        };

        // Kept for step 8: `object_bases` moves into the DLL record.
        let object_bases_for_res = object_bases.clone();

        // 7. Register in dll_mgr, with its OS/2 path (DosQueryModuleName).
        let handle = {
            let mut dll_mgr = self.shared.dll_mgr.lock_or_recover();
            let handle = dll_mgr.alloc_handle();
            dll_mgr.register(LoadedDll {
                name: dll_name_upper.clone(),
                handle,
                object_bases,
                object_sizes: lx_file.object_table.iter().map(object_extent).collect(),
                exports_by_ordinal,
                exports_by_name,
                ref_count: 1,
                initterm_addr,
                is_builtin: false,
                imports,
            });
            dll_mgr.set_module_path(handle, os2_path);
            if let Some(host) = dll_path.host() { dll_mgr.set_host_file(handle, std::path::PathBuf::from(host)); }
            // Its _DLL_InitTerm runs after those of the modules it imports
            // (loaded above): at process start, or in DosLoadModule.
            if let Some(entry) = initterm_addr { dll_mgr.add_pending_init(handle, entry); }
            handle
        };

        // 8. Its resources, found by module handle (GpiLoadBitmap,
        //    WinLoadString, DosGetResource … with this hmod).
        {
            let mut res_mgr = self.shared.resource_mgr.lock_or_recover();
            for res in &lx_file.resources {
                let obj_idx = (res.object_num as usize).wrapping_sub(1);
                if let Some(&base) = object_bases_for_res.get(obj_idx) {
                    res_mgr.add(handle, res.type_id, res.name_id, base.wrapping_add(res.offset), res.size);
                }
            }
        }
        self.load_translations(handle, dll_path);

        // A debugger attached to a running program reads the new module
        // list at the next stop (ADR-0104).
        if let Some(gdb) = self.shared.gdb_state.as_ref() { gdb.libraries_changed(); }

        loading.remove(&dll_name_upper);
        Ok(handle)
    }

    /// The module name and host file of `name` as `DosLoadModule` takes
    /// it: a plain module name is searched for ([`Self::find_dll_path`]);
    /// an OS/2 path (`C:\DIR\X.DLL`) is resolved through the drives,
    /// inside their directories only, and names the module by its file's
    /// base name. The errors tell why there is none (ADR-0247).
    pub(crate) fn find_module_file(&self, name: &str) -> Result<FoundModule, DllLoadError> {
        let refused = |rc: u32| DllLoadError::new(rc, format!("no module {name:?}"));
        let module = match module_request(name) {
            None if name.len() > super::lx_image::MAX_MODULE_PATH => return Err(refused(ERROR_FILENAME_EXCED_RANGE)),
            None => return Err(refused(ERROR_INVALID_NAME)),
            // Named as a static import names it, without `.DLL` (code
            // review of round eleven: `DosLoadModule("mydll.dll")` loaded a
            // second copy of an imported MYDLL).
            Some(ModuleRequest::Plain { module, .. }) => {
                let file = self.find_dll_path(name).ok_or_else(|| refused(ERROR_FILE_NOT_FOUND))?;
                return Ok(FoundModule { module, file, by_path: false });
            }
            Some(ModuleRequest::Path { module }) => module,
        };
        let dm = self.shared.drive_mgr.lock_or_recover();
        let answer = |e: super::vfs::Os2Error| refused(if e == super::vfs::Os2Error::INVALID_DRIVE { ERROR_PATH_NOT_FOUND } else { e.0 });
        if dm.query_path_info(name, 1).map_err(answer)?.attributes.contains(super::vfs::FileAttribute::DIRECTORY) {
            return Err(refused(ERROR_ACCESS_DENIED));
        }
        let os2 = dm.qualified_name(name).map_err(answer)?;
        let file = match dm.resolve_to_host_path(name) {
            Some(host) => ModuleFile::OnDrive { os2, host: host.to_string_lossy().into_owned() },
            // A file only the drive serves (a package's).
            None => ModuleFile::Drive(os2),
        };
        Ok(FoundModule { module, file, by_path: true })
    }

    /// Search for a DLL by module name (ADR-0092), in this order:
    /// 0. for a package's program, the package's DLLs (ADR-0165, item 3);
    /// 1. BEGINLIBPATH (`DosSetExtLIBPATH`);
    /// 2. the running program's own directory on the host (Warpine's: OS/2
    ///    finds it only through a LIBPATH entry);
    /// 3. CONFIG.SYS's `LIBPATH=` (else `C:\OS2\DLL`), `.` being the
    ///    current directory;
    /// 4. ENDLIBPATH.
    ///
    /// Only a plain module name is searched: one with a path separator, a
    /// drive, `..` or a control character is not (it would reach outside
    /// these directories on the host). The directories are OS/2 paths,
    /// resolved through the drives, so none leads outside them.
    pub(crate) fn find_dll_path(&self, dll_name: &str) -> Option<ModuleFile> {
        let Some(ModuleRequest::Plain { module, file }) = module_request(dll_name) else {
            log::warn!("module name {dll_name:?} is not a plain name; not searched");
            return None;
        };
        let stem = module.as_str();
        let cp = self.shared.active_codepage.load(std::sync::atomic::Ordering::Relaxed);

        // A package's program: the package first, by file name anywhere in
        // it (ADR-0165, item 3).
        if let Some(p) = self.shared.package_dlls.lock_or_recover().get(stem) {
            return Some(ModuleFile::Drive(p.clone()));
        }

        let begin = self.shared.begin_libpath.lock_or_recover().clone();
        if let Some(p) = self.find_in_os2_dirs(begin.split(';'), &file) { return Some(p); }

        // The program's own directory, on the host (a package's program has
        // no host directory: it found its own DLLs above).
        let packaged = self.shared.exe_drive_path.lock_or_recover().is_some();
        if let Some(exe_dir) = exe_dir(&self.shared.exe_name.lock_or_recover()).filter(|_| !packaged) {
            for fname in [file.to_ascii_lowercase(), file.clone()] {
                let p = format!("{exe_dir}/{fname}");
                if Path::new(&p).is_file() { return Some(ModuleFile::Host(p)); }
            }
        }

        let libpath: Vec<String> = self.shared.config_sys().libpath_dirs().iter()
            .map(|d| super::codepage::cp_decode(d, cp)).collect();
        if let Some(p) = self.find_in_os2_dirs(libpath.iter().map(String::as_str), &file) { return Some(p); }

        let end = self.shared.end_libpath.lock_or_recover().clone();
        self.find_in_os2_dirs(end.split(';'), &file)
    }

    /// `file` in the first of the OS/2 directories `dirs` that holds it
    /// (names matched as the drives match them): its host file, or its
    /// OS/2 path when only the drive serves it (a package's folder);
    /// blank and over-long entries are skipped.
    fn find_in_os2_dirs<'a>(&self, dirs: impl IntoIterator<Item = &'a str>, file: &str) -> Option<ModuleFile> {
        let dm = self.shared.drive_mgr.lock_or_recover();
        dirs.into_iter().map(str::trim)
            .filter(|d| !d.is_empty() && d.len() <= super::config_sys::MAX_LIBPATH_DIR)
            .take(super::config_sys::MAX_LIBPATH_ENTRIES)
            .find_map(|d| {
                let sep = if d.ends_with(['\\', '/', ':']) { "" } else { "\\" };
                let path = format!("{d}{sep}{file}");
                match dm.resolve_to_host_path(&path) {
                    Some(host) => host.is_file().then(|| Some(ModuleFile::OnDrive {
                        os2: dm.qualified_name(&path).ok()?, host: host.to_string_lossy().into_owned(),
                    })).flatten(),
                    None if dm.is_file_path(&path) => dm.qualified_name(&path).ok().map(ModuleFile::Drive),
                    None => None,
                }
            })
    }
}

pub(crate) use super::lx_image::OBJ_RESOURCE;
/// The largest resource object Warpine allocates.
const MAX_RESOURCE_OBJECT: u32 = 64 * 1024 * 1024;

/// The host directory of the executable `exe` (as given on the command
/// line): its parent, or the current directory for a bare file name such as
/// `hello.exe` run from its own directory; `None` when there is no executable.
fn exe_dir(exe: &str) -> Option<String> {
    if exe.is_empty() { return None; }
    let parent = Path::new(exe).parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
    Some(if parent.is_empty() { ".".to_string() } else { parent })
}

#[cfg(test)]
mod tests {
    use super::super::Loader;
    use super::super::MutexExt;
    use super::super::constants::*;
    use crate::lx::LxFile;

    /// The flags resource of `lx-link --utf8` (ADR-0184 step 4): a resource
    /// of its type without Warpine's magic is a program's own and changes
    /// nothing; with it, the UTF-8 flag makes 1208 the process codepage.
    #[test]
    fn the_flags_resource_opts_the_program_in_to_utf8() {
        use super::super::constants::{WRP_FLAGS_ID, WRP_RT_FLAGS};
        use super::super::managers::EXE_RESOURCE_MODULE;
        use std::sync::atomic::Ordering;
        let loader = Loader::new_mock();
        loader.shared.active_codepage.store(437, Ordering::Relaxed);
        let at = 0x0020_0000u32;
        loader.guest_write_bytes(at, b"MINE\x01\0\0\0").unwrap();
        loader.shared.resource_mgr.lock_or_recover().add(EXE_RESOURCE_MODULE, WRP_RT_FLAGS, WRP_FLAGS_ID, at, 8);
        loader.apply_program_flags();
        assert_eq!(loader.shared.active_codepage.load(Ordering::Relaxed), 437, "not Warpine's resource");
        loader.guest_write_bytes(at, b"WRPF\0\0\0\0").unwrap();
        loader.apply_program_flags();
        assert_eq!(loader.shared.active_codepage.load(Ordering::Relaxed), 437, "no flag set");
        loader.guest_write_bytes(at, b"WRPF\x01\0\0\0").unwrap();
        loader.apply_program_flags();
        assert_eq!(loader.shared.active_codepage.load(Ordering::Relaxed), super::super::codepage::CP_UTF8);
        assert_eq!(loader.shared.console_mgr.lock_or_recover().codepage, 1208, "the screen follows");
    }

    /// Code review 2026-12-04: a DLL whose pages cannot be read gives its
    /// objects back (each failed DosLoadModule lost them). Uses the
    /// dll_noinit sample's DLL with its first page cut off the file.
    #[test]
    fn a_dll_that_fails_to_load_frees_its_objects() {
        let src = "samples/dll_noinit/noinit.dll";
        let Ok(mut bytes) = std::fs::read(src) else { return };
        let lx = u32::from_le_bytes(bytes[0x3C..0x40].try_into().unwrap()) as usize;
        let map = lx + u32::from_le_bytes(bytes[lx + 0x48..lx + 0x4C].try_into().unwrap()) as usize;
        // The first page's data starts past the end of the file.
        bytes[map..map + 4].copy_from_slice(&0x0FFF_0000u32.to_le_bytes());
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("BROKEN.DLL");
        std::fs::write(&path, &bytes).unwrap();
        let l = Loader::new_mock();
        let probe = || {
            let mut m = l.shared.mem_mgr.lock_or_recover();
            let a = m.alloc(0x1000).unwrap();
            m.free(a);
            a
        };
        let before = probe();
        assert!(l.load_dll("BROKEN", &path.to_str().unwrap().into()).is_err());
        assert_eq!(probe(), before, "the objects were given back");
    }

    /// Code review 2026-12-03: zero-filled and invalid pages stay zero,
    /// packed (EXEPACK) pages are expanded (ADR-0176) and broken ones
    /// refused, not loaded as garbage; and fixup widths bound the check
    /// that keeps a source in its object.
    #[test]
    fn page_flags_and_fixup_widths() {
        use super::super::lx_image::{PageSource, page_source, unpack_page};
        use crate::lx::header::{PAGE_COMPRESSED, PAGE_INVALID, PAGE_ITERATED, PAGE_LEGAL, PAGE_ZEROED};
        assert_eq!(page_source(PAGE_LEGAL), Ok(PageSource::Stored));
        assert_eq!(page_source(PAGE_ZEROED), Ok(PageSource::Zero));
        assert_eq!(page_source(PAGE_INVALID), Ok(PageSource::Zero));
        assert_eq!(page_source(PAGE_ITERATED), Ok(PageSource::Packed(PAGE_ITERATED)));
        assert_eq!(page_source(PAGE_COMPRESSED), Ok(PageSource::Packed(PAGE_COMPRESSED)));
        assert!(page_source(9).is_err());
        assert_eq!(unpack_page(PAGE_ITERATED, &[2, 0, 1, 0, 0x41]).unwrap()[..3], [0x41, 0x41, 0]);
        assert!(unpack_page(PAGE_COMPRESSED, &[0, 0xFF, 1].repeat(17)).is_err(), "past the page");
        assert_eq!((super::super::lx_fixup::fixup_source_width(0x07), super::super::lx_fixup::fixup_source_width(0x06), super::super::lx_fixup::fixup_source_width(0x05)), (4, 6, 2));
    }

    /// A 16:16 fixup's selector by what it reaches (ADR-0134 addendum): a
    /// built-in 16-bit entry point → the thunk tile; an executable object →
    /// its GDT code tile; data → its LDT tile.
    #[test]
    fn far16_targets_pick_their_selector() {
        use super::super::constants::*;
        use crate::lx::header::FixupTarget;
        let path = "samples/hello/hello.exe";
        if !std::path::Path::new(path).exists() { return; }
        let mut lx = crate::lx::LxFile::open(path).expect("hello.exe parses");
        lx.imported_modules = vec!["DOSCALLS".into(), "MYDLL".into()];
        lx.object_table[0].flags |= super::super::vmem::LX_OBJECT_EXEC;
        lx.object_table[1].flags &= !super::super::vmem::LX_OBJECT_EXEC;
        let api = FixupTarget::ExternalOrdinal { module_ordinal: 1, proc_ordinal: 8 };
        assert_eq!(super::far16_target(&lx, &api, 0x0100_0008), (8, FAR16_THUNK_SELECTOR));
        let user = FixupTarget::ExternalOrdinal { module_ordinal: 2, proc_ordinal: 8 };
        assert_eq!(super::far16_target(&lx, &user, 0x0203_0010), (0x10, ldt_selector(0x0203_0010)), "a user DLL: data");
        let code = FixupTarget::Internal { object_num: 1, target_offset: 0x34 };
        assert_eq!(super::far16_target(&lx, &code, 0x0001_0034), (0x34, ((TILED_CODE_START_INDEX + 1) * 8) as u16 | 3));
        let data = FixupTarget::Internal { object_num: 2, target_offset: 0x10 };
        assert_eq!(super::far16_target(&lx, &data, 0x0002_0010), (0x10, ldt_selector(0x0002_0010)));
        // DOSCALLS' absolute symbols are selectors: their value, offset 0.
        for ord in [DOSCALLS_DOS32TIB, DOSCALLS_DOSLOCALINFO, DOSCALLS_DOSGLOBALINFO] {
            let abs = FixupTarget::ExternalOrdinal { module_ordinal: 1, proc_ordinal: ord };
            assert_eq!(super::far16_target(&lx, &abs, 0x0000_1237), (0, 0x1237), "DOSCALLS.{ord}");
        }
        lx.imported_modules[0] = "doscalls".into();
        let abs = FixupTarget::ExternalOrdinal { module_ordinal: 1, proc_ordinal: DOSCALLS_DOS32TIB };
        assert_eq!(super::far16_target(&lx, &abs, u32::from(TIB_SEL)), (0, TIB_SEL), "in any case");
    }

    /// A program importing PMWIN or PMGPI in any case is a PM program.
    #[test]
    fn pm_programs_are_told_by_their_imports_in_any_case() {
        let path = "samples/hello/hello.exe";
        if !std::path::Path::new(path).exists() { return; }
        let mut lx = crate::lx::LxFile::open(path).expect("hello.exe parses");
        let loader = super::super::Loader::new_mock();
        assert!(!loader.is_pm_app(&lx));
        for m in ["PMWIN", "pmwin", "PmGpi"] {
            lx.imported_modules = vec!["DOSCALLS".into(), m.into()];
            assert!(loader.is_pm_app(&lx), "{m}");
        }
    }

    /// A module of two one-page objects at `bases` with one 32-bit fixup
    /// at offset 0x10 of the first, to `target`; entry ordinal 5 is
    /// object 2, offset 0x40.
    fn module_with_fixup(target: crate::lx::header::FixupTarget) -> crate::lx::LxFile {
        use crate::lx::header::{LxFixupRecord, ObjectTableEntry};
        let object = |page| ObjectTableEntry { size: 0x100, page_map_index: page, page_count: 1, ..Default::default() };
        crate::lx::LxFile {
            header: Default::default(), object_table: vec![object(1), object(2)], page_map: vec![],
            fixup_page_table: vec![],
            fixup_records_by_page: vec![vec![LxFixupRecord {
                source_type: 0x07, target_flags: 0, source_offsets: vec![0x10], target, additive: None,
            }], vec![]],
            resources: vec![], imported_modules: vec!["DOSCALLS".into(), "SOM".into()], import_procedure_names: vec![],
            exports: vec![crate::lx::LxExport { ordinal: 5, object_num: 2, offset: 0x40 }],
            nonresident_names: vec![], resident_names: vec![], we: None,
        }
    }

    /// WE's 64-bit offset (ADR-0179) writes the target's address in 8
    /// bytes, in a WE module only; in an LX module the source type is not
    /// one and the word is left as the linker wrote it.
    #[test]
    fn a_64_bit_fixup_is_a_we_files() {
        use crate::lx::header::FixupTarget;
        use crate::lx::we::{SOURCE_OFFSET64, WeExtension};
        let l = Loader::new_mock();
        let bases = [0x0001_0000u32, 0x0002_0000];
        let mut module = module_with_fixup(FixupTarget::Internal { object_num: 2, target_offset: 0x40 });
        module.fixup_records_by_page[0][0].source_type = SOURCE_OFFSET64;
        l.guest_write::<u64>(bases[0] + 0x10, u64::MAX).unwrap();
        l.apply_fixups(&module, &bases, None).unwrap();
        assert_eq!(l.guest_read::<u64>(bases[0] + 0x10).unwrap(), u64::MAX, "not an LX source type");
        module.we = Some(WeExtension { stack_reserve: 0x10000, stack_commit: 0x1000, ..Default::default() });
        l.apply_fixups(&module, &bases, None).unwrap();
        assert_eq!(l.guest_read::<u64>(bases[0] + 0x10).unwrap(), u64::from(bases[1] + 0x40), "all 8 bytes");
        // A source whose 8 bytes pass its object's end is refused.
        module.fixup_records_by_page[0][0].source_offsets = vec![0xFFC];
        assert!(l.apply_fixups(&module, &bases, None).is_err());
    }

    /// Code review 2026-12-08: a fixup to an internal entry (target type
    /// 3) goes to the object and offset its ordinal gives; one to an entry
    /// the module lacks or to an object it lacks fails the load instead of
    /// being skipped; one to an ordinal outside a built-in module's thunks
    /// is a missing call (ADR-0245), and reaches no other API.
    #[test]
    fn fixups_to_entries_and_imports_are_checked() {
        use super::super::constants::{MAGIC_API_BASE, EXIT_TRAP_ADDR, MISSING_BASE};
        use super::super::lx_fixup::FixupError;
        use crate::lx::header::FixupTarget;
        let l = Loader::new_mock();
        let bases = [0x0001_0000u32, 0x0002_0000];
        let word = || l.guest_read::<u32>(bases[0] + 0x10).unwrap();
        l.apply_fixups(&module_with_fixup(FixupTarget::InternalEntry { entry_ordinal: 5 }), &bases, None).unwrap();
        assert_eq!(word(), bases[1] + 0x40);
        l.apply_fixups(&module_with_fixup(FixupTarget::ExternalOrdinal { module_ordinal: 1, proc_ordinal: 234 }), &bases, None).unwrap();
        assert_eq!(word(), MAGIC_API_BASE as u32 + 234);
        l.apply_fixups(&module_with_fixup(FixupTarget::ExternalOrdinal { module_ordinal: 2, proc_ordinal: 3000 }), &bases, None)
            .expect("SOM has 4096 ordinals");
        for bad in [FixupTarget::InternalEntry { entry_ordinal: 6 },
                    FixupTarget::Internal { object_num: 3, target_offset: 0 }] {
            let err = l.apply_fixups(&module_with_fixup(bad.clone()), &bases, None).expect_err(&format!("{bad:?} refused"));
            assert_eq!(matches!(err, FixupError::NoObject(3)), matches!(bad, FixupTarget::Internal { .. }), "{err}");
        }
        // SOM.3000 took the first place: no call has that ordinal.
        for (at, proc_ordinal) in (1..).zip([0, EXIT_TRAP_ADDR - MAGIC_API_BASE as u32, 2048 + 909]) {
            let module = module_with_fixup(FixupTarget::ExternalOrdinal { module_ordinal: 1, proc_ordinal });
            l.apply_fixups(&module, &bases, None).unwrap();
            assert_eq!(word(), MAGIC_API_BASE as u32 + MISSING_BASE + at, "DOSCALLS.{proc_ordinal}");
            assert!(l.missing_call(MISSING_BASE + at).is_some());
        }
    }

    /// Code review 2026-12-08: an address in an object's last page past
    /// its virtual size, or in pages past it, is still the object's.
    #[test]
    fn objects_take_their_whole_pages() {
        use crate::lx::header::ObjectTableEntry;
        let o = |size, page_count| super::object_extent(&ObjectTableEntry { size, page_count, ..Default::default() });
        assert_eq!(o(0x10, 0), 0x1000);
        assert_eq!(o(0x1001, 1), 0x2000);
        assert_eq!(o(0x100, 3), 0x3000);
        assert_eq!(o(u32::MAX, 0), u32::MAX, "no overflow");
    }

    /// A program whose entry or stack object is not one of its objects is
    /// refused, not run into a panic.
    #[test]
    fn a_program_needs_entry_and_stack_objects() {
        let path = "samples/hello/hello.exe";
        if !std::path::Path::new(path).exists() { return; }
        let lx = crate::lx::LxFile::open(path).expect("hello.exe parses");
        for (eip, esp) in [(0, lx.header.esp_object), (lx.header.eip_object, 0), (99, 1)] {
            let mut bad = crate::lx::LxFile::open(path).unwrap();
            bad.header.eip_object = eip;
            bad.header.esp_object = esp;
            let mut loader = Loader::new_mock();
            let err = loader.load(&bad, &path.into()).expect_err("refused");
            assert_eq!(err.kind(), std::io::ErrorKind::InvalidData, "{err}");
        }
        assert!(Loader::new_mock().load(&lx, &path.into()).is_ok());
        // An entry point or a stack top outside its object (code review
        // 2026-12-10: the stack top reached a write that panicked).
        let extent = super::object_extent(&lx.object_table[lx.header.esp_object as usize - 1]);
        for (eip, esp) in [(0xFFFF_FFF0, lx.header.esp), (lx.header.eip, extent + 4), (lx.header.eip, 8)] {
            let mut bad = crate::lx::LxFile::open(path).unwrap();
            bad.header.eip = eip;
            bad.header.esp = esp;
            let err = Loader::new_mock().load(&bad, &path.into()).expect_err("refused");
            assert_eq!(err.kind(), std::io::ErrorKind::InvalidData, "{err}");
        }
    }

    /// A stack object past the program area (ld.exe's 24 MB; ADR-0094
    /// addendum) is placed in the allocator when it is only zeros, and the
    /// program loads; one with pages in the file, or declared there by the
    /// program itself, is refused.
    #[test]
    fn a_large_stack_object_is_placed_in_the_allocator() {
        use crate::lx::header::ObjectTableEntry;
        use super::super::constants::{DYNAMIC_ALLOC_BASE, TILE_SIZE};
        let path = "samples/hello/hello.exe";
        if !std::path::Path::new(path).exists() { return; }
        let with_stack = |page_count: u32| {
            let mut lx = crate::lx::LxFile::open(path).unwrap();
            lx.object_table.push(ObjectTableEntry { size: 0x0180_0000, base_address: 0x0010_0000, flags: 0x2003,
                                                    page_map_index: 1, page_count, reserved: 0 });
            lx.header.esp_object = lx.object_table.len() as u32;
            lx.header.esp = 0x0180_0000;
            lx
        };
        let mut lx = with_stack(0);
        let mut loader = Loader::new_mock();
        let placed = loader.place_large_stack(&mut lx).unwrap().expect("placed");
        assert!(placed >= DYNAMIC_ALLOC_BASE && placed.is_multiple_of(TILE_SIZE));
        assert_eq!(lx.object_table.last().unwrap().base_address, placed);
        assert!(loader.load_placed(&lx, &path.into(), Some(placed)).is_ok());

        let mut stored = with_stack(1);
        assert_eq!(Loader::new_mock().place_large_stack(&mut stored).unwrap(), None, "a page in the file");
        assert!(Loader::new_mock().load(&stored, &path.into()).is_err());
        let mut declared = with_stack(0);
        declared.object_table.last_mut().unwrap().base_address = DYNAMIC_ALLOC_BASE;
        assert!(Loader::new_mock().load_placed(&declared, &path.into(), None).is_err(), "not placed by Warpine");
    }

    /// A DLL loaded by `load_dll` (ADR-0134 addendum): its executable
    /// objects start on a tile and take whole tiles, which are code
    /// tiles; its data objects' tiles stay data; freed, they are data again.
    #[test]
    fn a_loaded_dlls_code_objects_get_whole_code_tiles() {
        use super::super::constants::{ldt_selector, TILE_SIZE};
        let path = "samples/dll_noinit/noinit.dll";
        if !std::path::Path::new(path).exists() { return; }
        let loader = Loader::new_mock();
        *loader.shared.exe_name.lock_or_recover() = "samples/dll_noinit/test.exe".to_string();
        let handle = loader.load_dll("NOINIT", &path.into()).expect("load_dll failed");
        let is_code = |addr: u32| loader.descriptor(ldt_selector(addr)) >> 40 & 0x18 == 0x18;
        let (bases, sizes) = {
            let dlls = loader.shared.dll_mgr.lock_or_recover();
            let d = dlls.find_by_handle(handle).expect("registered");
            (d.object_bases.clone(), d.object_sizes.clone())
        };
        let lx = crate::lx::LxFile::parse(std::fs::File::open(path).unwrap()).unwrap();
        let flags: Vec<u32> = lx.object_table.iter().map(|o| o.flags).collect();
        assert!(flags.iter().any(|f| f & super::super::vmem::LX_OBJECT_EXEC != 0), "a code object");
        // (noinit.dll has its code alone; a data object, where there is one, keeps a data tile.)
        for ((&base, &size), &f) in bases.iter().zip(&sizes).zip(&flags) {
            if f & super::super::vmem::LX_OBJECT_EXEC != 0 {
                assert_eq!(base % TILE_SIZE, 0, "a code object starts on a tile");
                for tile in (base..base + size.max(1)).step_by(TILE_SIZE as usize) {
                    assert!(is_code(tile), "code tile at {tile:#x}");
                }
            } else {
                assert!(!is_code(base), "a data object's tile at {base:#x}");
            }
        }
        let code: Vec<u32> = bases.iter().zip(&flags).filter(|(_, f)| *f & super::super::vmem::LX_OBJECT_EXEC != 0).map(|(b, _)| *b).collect();
        loader.free_module_objects(code.iter().copied());
        assert!(code.iter().all(|&b| !is_code(b)), "data tiles again once freed");
    }

    /// Load noinit.dll (samples/dll_noinit) with the mock loader; its 3 exports are registered by ordinal and by name.
    #[test]
    fn test_load_dll_exports_by_name_and_ordinal() {
        let path = "samples/dll_noinit/noinit.dll";
        if !std::path::Path::new(path).exists() { return; }

        let loader = Loader::new_mock();
        // Give exe_name so find_dll_path has a directory to search
        *loader.shared.exe_name.lock_or_recover() = "samples/dll_noinit/test.exe".to_string();

        let handle = loader.load_dll("NOINIT", &path.into()).expect("load_dll failed");
        assert!(handle > 0, "handle must be nonzero");

        let dll_mgr = loader.shared.dll_mgr.lock_or_recover();
        let dll = dll_mgr.find_by_handle(handle).expect("DLL not registered");
        assert_eq!(dll.name, "NOINIT");
        assert_eq!(dll.exports_by_ordinal.len(), 3, "expected 3 exported ordinals");
        // Names from both tables: NoInitAdd / NoInitTwice non-resident,
        // NoInitAnswer resident.
        for name in ["NoInitAdd", "NoInitTwice", "NoInitAnswer"] {
            assert!(dll.exports_by_name.contains_key(name), "{name} export missing");
            assert_eq!(dll.export_by_name(&name.to_ascii_uppercase()), dll.export_by_name(name), "{name} in another case");
        }

        // All export addresses must be within the mock guest memory range
        for (&ord, &addr) in &dll.exports_by_ordinal {
            assert!(addr > 0, "ordinal {} has zero guest address", ord);
        }
    }

    /// find_dll_path locates noinit.dll next to the exe.
    #[test]
    fn test_find_dll_path() {
        let path = "samples/dll_noinit/noinit.dll";
        if !std::path::Path::new(path).exists() { return; }

        let loader = Loader::new_mock();
        *loader.shared.exe_name.lock_or_recover() = "samples/dll_noinit/test.exe".to_string();

        let found = loader.find_dll_path("NOINIT");
        assert!(found.is_some(), "find_dll_path should find noinit.dll");

        let found_missing = loader.find_dll_path("NONEXISTENT_DLL_ABCD");
        assert!(found_missing.is_none(), "nonexistent DLL should return None");
    }

    /// The executable's directory: its parent, or "." for a bare file name
    /// (a program started from its own directory finds the DLLs beside it).
    #[test]
    fn exe_dir_of_a_bare_name_is_the_current_directory() {
        use super::exe_dir;
        assert_eq!(exe_dir("samples/hello/hello.exe").as_deref(), Some("samples/hello"));
        assert_eq!(exe_dir("/opt/os2/app.exe").as_deref(), Some("/opt/os2"));
        assert_eq!(exe_dir("hello.exe").as_deref(), Some("."));
        assert_eq!(exe_dir(""), None);
    }

    /// Only plain module names are searched on the host: no path, drive,
    /// `..` or control characters (DosLoadModule, somFindClsInFile).
    #[test]
    fn dll_search_takes_only_plain_module_names() {
        use super::is_plain_module_name as plain;
        for ok in ["GREETER", "student.dll", "A-B_C", "x.y"] { assert!(plain(ok), "{ok}"); }
        for bad in ["", ".", "..", "../x", "a/b", "C:\\OS2\\X.DLL", "a\\b", "c:x", "a\nb", &"x".repeat(256)] {
            assert!(!plain(bad), "{bad:?}");
        }
        let l = crate::loader::Loader::new_mock();
        assert_eq!(l.find_dll_path("../../../../../../etc/passwd"), None);
    }

    /// DosLoadModule's names: an OS/2 path is resolved through the drives,
    /// inside them only, and names the module by its file.
    /// The DLL search (ADR-0092): BEGINLIBPATH, the program's directory,
    /// CONFIG.SYS's LIBPATH (`.` the current directory), ENDLIBPATH; no
    /// entry leads outside the drives.
    #[test]
    fn dlls_are_searched_along_the_libpaths() {
        use crate::loader::vfs_hostdir::HostDirBackend;
        let outside = tempfile::TempDir::new().unwrap();
        std::fs::write(outside.path().join("EVIL.DLL"), b"x").unwrap();
        let c = tempfile::TempDir::new().unwrap();
        let exe = tempfile::TempDir::new().unwrap();
        for dir in ["begin", "liba", "libb", "end", "os2/dll"] {
            std::fs::create_dir_all(c.path().join(dir)).unwrap();
        }
        let put = |path: &str| std::fs::write(c.path().join(path), b"x").unwrap();
        put("begin/BOTH.DLL"); put("libb/BOTH.DLL");
        put("libb/Lib.dll"); put("end/END.DLL"); put("libb/END.DLL");
        put("end/ONLYEND.DLL"); put("DOT.DLL"); put("os2/dll/SYS.DLL");
        std::fs::write(exe.path().join("own.dll"), b"x").unwrap();
        put("libb/OWN.DLL");
        let escape = format!("C:\\..\\{}", outside.path().file_name().unwrap().to_string_lossy());
        std::fs::write(c.path().join("CONFIG.SYS"),
            format!("LIBPATH=C:\\NOWHERE\\;{escape};C:\\LIBA;c:\\libb\\;.\r\n")).unwrap();

        let l = crate::loader::Loader::new_mock();
        l.shared.drive_mgr.lock_or_recover().mount(2, Box::new(HostDirBackend::new(c.path().to_path_buf()).unwrap()));
        *l.shared.exe_name.lock_or_recover() = exe.path().join("app.exe").to_string_lossy().into_owned();
        let found = |name: &str| l.find_dll_path(name).map(|p| p.to_string())
            .map(|p| p.strip_prefix(&*c.path().to_string_lossy()).map(str::to_string).unwrap_or(p));

        assert_eq!(found("LIB").as_deref(), Some("/libb/Lib.dll"), "LIBPATH, names matched as on drive C");
        assert_eq!(found("dot.dll").as_deref(), Some("/DOT.DLL"), "`.`: the current directory");
        assert_eq!(found("SYS"), None, "LIBPATH replaces the default C:\\OS2\\DLL");
        assert_eq!(found("EVIL"), None, "an entry leading out of drive C");
        assert!(found("OWN").unwrap().ends_with("own.dll"), "the program's directory before LIBPATH");
        assert_eq!(found("ONLYEND"), None);
        assert_eq!(found("END").as_deref(), Some("/libb/END.DLL"));

        *l.shared.begin_libpath.lock_or_recover() = "C:\\BEGIN".into();
        *l.shared.end_libpath.lock_or_recover() = " ; C:\\END".into();
        assert_eq!(found("BOTH").as_deref(), Some("/begin/BOTH.DLL"), "BEGINLIBPATH first");
        assert_eq!(found("ONLYEND").as_deref(), Some("/end/ONLYEND.DLL"), "ENDLIBPATH last");
        assert_eq!(found("END").as_deref(), Some("/libb/END.DLL"), "LIBPATH before ENDLIBPATH");
        *l.shared.begin_libpath.lock_or_recover() = escape.clone();
        assert_eq!(found("EVIL"), None, "BEGINLIBPATH leading out of drive C");
    }

    /// Without a LIBPATH statement, C:\OS2\DLL is searched.
    #[test]
    fn libpath_defaults_to_the_system_dll_directory() {
        use crate::loader::vfs_hostdir::HostDirBackend;
        let c = tempfile::TempDir::new().unwrap();
        std::fs::create_dir_all(c.path().join("OS2/DLL")).unwrap();
        std::fs::write(c.path().join("OS2/DLL/SYS.DLL"), b"x").unwrap();
        let l = crate::loader::Loader::new_mock();
        l.shared.drive_mgr.lock_or_recover().mount(2, Box::new(HostDirBackend::new(c.path().to_path_buf()).unwrap()));
        assert!(l.find_dll_path("SYS").is_some_and(|p| p.to_string().ends_with("OS2/DLL/SYS.DLL")));
    }

    /// A package's program (ADR-0165, step 2b): its DLLs are found in the
    /// package first, anywhere in it, before LIBPATH's, and load from the
    /// package through the drive; `DosQueryModuleName` names them there,
    /// and the program by its path in the package.
    #[test]
    fn a_package_programs_dlls_load_from_the_package() {
        use crate::loader::vfs_hostdir::HostDirBackend;
        use super::ModuleFile;
        let Ok(dll) = std::fs::read("samples/dll_noinit/noinit.dll") else { return };
        let manifest = crate::wap::manifest::template("org.example.noinit", "NoInit", "APP.EXE");
        let files: Vec<(String, Vec<u8>)> = [("WAP.TOML", manifest.as_bytes()), ("APP.EXE", b"MZ"), ("LIB/X/NoInit.dll", &dll[..])]
            .iter().map(|(n, d)| (n.to_string(), d.to_vec())).collect();
        let c = tempfile::TempDir::new().unwrap();
        // A NOINIT.DLL on LIBPATH too: the package's comes first.
        std::fs::create_dir_all(c.path().join("OS2/DLL")).unwrap();
        std::fs::write(c.path().join("OS2/DLL/NOINIT.DLL"), b"not this one").unwrap();
        let l = Loader::new_mock();
        let package = {
            let mut dm = l.shared.drive_mgr.lock_or_recover();
            dm.mount(2, Box::new(HostDirBackend::new(c.path().to_path_buf()).unwrap()));
            crate::loader::vfs_package::mount_package(&mut dm, crate::wap::zip::write(&files).unwrap(), None).unwrap()
        };
        let packaged_dll = "C:\\WARPINE\\PACKAGES\\org.example.noinit\\LIB\\X\\NoInit.dll";
        let on_libpath = c.path().join("OS2/DLL/NOINIT.DLL").to_string_lossy().into_owned();
        // A drive's file: read through its backend, its host path for the
        // debugger only (ADR-0009 addendum 2026-12-10).
        let found = l.find_dll_path("NOINIT");
        assert!(matches!(&found, Some(ModuleFile::OnDrive { os2, host }) if os2.eq_ignore_ascii_case("C:\\OS2\\DLL\\NOINIT.DLL") && *host == on_libpath),
                "not a package's program: LIBPATH, {found:?}");
        *l.shared.exe_name.lock_or_recover() = "/somewhere/app.wap".to_string();
        *l.shared.exe_drive_path.lock_or_recover() = Some(package.program.clone());
        *l.shared.package_dlls.lock_or_recover() = package.dlls;
        let found = l.find_dll_path("noinit.dll").expect("found in the package");
        assert_eq!(found, ModuleFile::Drive(packaged_dll.to_string()));
        let module = |by_path| Ok(super::FoundModule { module: "NOINIT".into(), file: found.clone(), by_path });
        assert_eq!(l.find_module_file(packaged_dll), module(true), "by its OS/2 path too");
        // A plain name with `.DLL`, any case, names the module as a static
        // import does (code review of round eleven).
        assert_eq!(l.find_module_file("noinit.dll"), module(false), "a plain name");

        let handle = l.load_dll("NOINIT", &found).expect("loads from the package");
        let dlls = l.shared.dll_mgr.lock_or_recover();
        assert_eq!(dlls.find_by_handle(handle).map(|d| d.exports_by_ordinal.len()), Some(3));
        assert_eq!(dlls.module_path(handle), Some(packaged_dll));
        assert!(dlls.loaded_files().is_empty(), "no host file to give a debugger");
        drop(dlls);
        assert_eq!(l.os2_exe_path(), "C:\\WARPINE\\PACKAGES\\org.example.noinit\\APP.EXE");
        assert!(l.load_dll("GONE", &ModuleFile::Drive("C:\\WARPINE\\PACKAGES\\org.example.noinit\\GONE.DLL".into())).is_err());

        // Programs in the package start as its programs (DosExecPgm,
        // WinStartApp): the package's file with the program's path in it.
        use crate::loader::program_file::ProgramFile;
        let wap = c.path().join("app.wap");
        std::fs::write(&wap, b"PK").unwrap();
        *l.shared.exe_name.lock_or_recover() = wap.to_string_lossy().into_owned();
        *l.shared.package_folder.lock_or_recover() = Some(package.folder.clone());
        let packaged = |program: &str, os2: &str| Some(ProgramFile::Packaged {
            package: wap.canonicalize().unwrap(), program: program.into(), os2: os2.into() });
        // As the caller spells it: the child takes the package's spelling.
        assert_eq!(l.resolve_program("c:\\warpine\\packages\\ORG.EXAMPLE.NOINIT\\app.exe"),
                   packaged("app.exe", "C:\\warpine\\packages\\ORG.EXAMPLE.NOINIT\\app.exe"));
        assert_eq!(l.resolve_program(&package.program), packaged("APP.EXE", &package.program), "its own name too");
        l.shared.drive_mgr.lock_or_recover().set_current_dir("C:\\WARPINE\\PACKAGES\\org.example.noinit\\LIB").unwrap();
        assert_eq!(l.resolve_program("X\\NoInit.dll"), packaged("LIB/X/NoInit.dll", packaged_dll), "relative to the current directory");
        assert_eq!(l.resolve_program("C:\\WARPINE\\PACKAGES\\org.example.noinit\\NONE.EXE"), None);
        assert_eq!(l.resolve_program("C:\\WARPINE\\PACKAGES\\org.example.noinit"), None, "the folder itself");
        let on_libpath = c.path().join("OS2/DLL/NOINIT.DLL").canonicalize().unwrap();
        assert_eq!(l.resolve_program("C:\\OS2\\DLL\\NOINIT.DLL").map(|p| match p {
            ProgramFile::Host(h) => h.canonicalize().unwrap(), other => panic!("{other:?}") }), Some(on_libpath), "outside it: a host file");
    }

    /// Hostile modules (packages make downloaded ones ordinary, ADR-0165):
    /// damaged copies of a real DLL and a real program, their loader and
    /// fixup tables mostly, go through parsing, object allocation, page
    /// loading, fixups and registration in a mock loader without a panic.
    /// A deterministic stand-in for a libFuzzer target, which would need
    /// Warpine as a library (doc/TODOs.md, Fuzzing).
    #[test]
    fn damaged_modules_load_or_fail_without_a_panic() {
        /// Mutants per module.
        const MUTANTS: u64 = 3000;
        /// Mutants per mock loader: the DLLs that load stay loaded.
        const PER_LOADER: u64 = 100;
        /// Values worth putting where counts, offsets and indexes are.
        const EDGES: [u32; 8] = [0, 1, 0x7F, 0xFFFF, 0x1_0000, 0x7FFF_FFFF, 0xFFFF_FFFE, 0xFFFF_FFFF];
        let mut state = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = move || { state ^= state << 13; state ^= state >> 7; state ^= state << 17; state };
        let dir = tempfile::TempDir::new().unwrap();
        for (source, dll) in [("samples/dll_noinit/noinit.dll", true), ("samples/hello/hello.exe", false)] {
            let Ok(original) = std::fs::read(source) else { continue };
            let lx = u32::from_le_bytes(original[0x3C..0x40].try_into().unwrap()) as usize;
            let pages = u32::from_le_bytes(original[lx + 0x80..lx + 0x84].try_into().unwrap()) as usize;
            let tables = lx..pages.clamp(lx + 0xC4, original.len());
            let file = dir.path().join(if dll { "m.dll" } else { "m.exe" });
            let mut loader = Loader::new_mock();
            for n in 0..MUTANTS {
                if n % PER_LOADER == 0 { loader = Loader::new_mock(); }
                let mut bytes = original.clone();
                for _ in 0..1 + next() % 8 {
                    let at = if next() % 4 == 0 { next() as usize % bytes.len() }
                             else { tables.start + next() as usize % tables.len() };
                    if next() % 2 == 0 {
                        bytes[at] = next() as u8;
                    } else if at + 4 <= bytes.len() {
                        bytes[at..at + 4].copy_from_slice(&EDGES[next() as usize % EDGES.len()].to_le_bytes());
                    }
                }
                std::fs::write(&file, &bytes).unwrap();
                let module = super::ModuleFile::Host(file.to_string_lossy().into_owned());
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    if dll {
                        let _ = loader.load_dll(&format!("M{n}"), &module);
                    } else if let Ok(lx) = crate::lx::LxFile::parse(std::io::Cursor::new(&bytes)) {
                        let _ = loader.load(&lx, &module);
                    }
                }));
                if outcome.is_err() {
                    let kept = std::env::temp_dir().join(format!("warpine-mutant-{n}-{}", file.file_name().unwrap().to_string_lossy()));
                    let _ = std::fs::write(&kept, &bytes);
                    panic!("{source}: mutant {n} panicked the loader (kept as {})", kept.display());
                }
            }
        }
    }

    /// An EXE's objects must lie in the program area and not overlap
    /// (ADR-0094); an object reaching Warpine's system area, the API
    /// thunks or past guest memory is refused, without overflow.
    #[test]
    fn exe_objects_must_fit_the_program_area() {
        use super::check_exe_objects;
        use crate::loader::constants::{EXE_AREA_END, EXE_AREA_START, SYSTEM_AREA_BASE, TIB_BASE};
        // Open Watcom's layout: code at 64 KB, data after it.
        assert_eq!(check_exe_objects(&[(0x1_0000, 0x2CCB, 3), (0x2_0000, 0x2000, 2)]), Ok(()));
        // A data object of more than 1 MB, as npipe_cut_test once had: fine
        // now that nothing of Warpine's lies below 16 MB.
        assert_eq!(check_exe_objects(&[(0x1_0000, 0x3000, 3), (0x2_0000, 0x10_1000, 1)]), Ok(()));
        assert_eq!(check_exe_objects(&[(EXE_AREA_END - 0x1000, 0x1000, 1)]), Ok(()), "up to the end");
        for (objects, what) in [
            (vec![(0, 0x1000, 1)], "page 0"),
            (vec![(EXE_AREA_START - 0x1000, 0x1000, 1)], "below 64 KB"),
            (vec![(EXE_AREA_END - 0x1000, 0x1001, 1)], "into the API thunks"),
            (vec![(SYSTEM_AREA_BASE, 0x1000, 1)], "the system area"),
            (vec![(TIB_BASE, 0x10, 1)], "the TIB"),
            (vec![(0x1_0000, 0x10, 0x1_0000)], "pages beyond the size"),
            (vec![(u32::MAX - 0xFFF, 0x1000, 1)], "at the top of 4 GB"),
            (vec![(0x1_0000, u32::MAX, 1)], "a huge size"),
        ] {
            assert!(check_exe_objects(&objects).is_err(), "{what}");
        }
        assert_eq!(check_exe_objects(&[(0x1_0000, 0x2000, 2), (0x1_1000, 0x1000, 1)]),
                   Err("object 2 overlaps object 1".into()));
        assert_eq!(check_exe_objects(&[]), Ok(()));
    }

    #[test]
    fn module_files_by_os2_path() {
        use crate::loader::vfs_hostdir::HostDirBackend;
        let outside = tempfile::TempDir::new().unwrap();
        std::fs::write(outside.path().join("evil.dll"), b"x").unwrap();
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::create_dir(tmp.path().join("libs")).unwrap();
        std::fs::write(tmp.path().join("libs/Greeter.DLL"), b"x").unwrap();
        let l = crate::loader::Loader::new_mock();
        l.shared.drive_mgr.lock_or_recover().mount(2, Box::new(HostDirBackend::new(tmp.path().to_path_buf()).unwrap()));
        let found = l.find_module_file("C:\\LIBS\\GREETER.DLL").expect("found through drive C");
        assert_eq!((found.module.as_str(), found.by_path), ("GREETER", true));
        assert!(found.file.host().is_some_and(|p| p.ends_with("libs/Greeter.DLL")), "{found:?}");
        let why = |name: &str| l.find_module_file(name).expect_err(name).rc;
        assert_eq!(why("C:\\LIBS\\NONE.DLL"), ERROR_FILE_NOT_FOUND);
        assert_eq!(why("NONE"), ERROR_FILE_NOT_FOUND);
        assert_eq!(why("C:\\NONE\\GREETER.DLL"), ERROR_PATH_NOT_FOUND);
        assert_eq!(why("Q:\\X.DLL"), ERROR_PATH_NOT_FOUND, "no such drive");
        assert_eq!(why("C:\\LIBS"), ERROR_ACCESS_DENIED, "a directory");
        assert_eq!(why(""), ERROR_INVALID_NAME);
        assert_eq!(why(&format!("C:\\{}.DLL", "A".repeat(300))), ERROR_FILENAME_EXCED_RANGE);
        let up = format!("C:\\..\\{}\\evil.dll", outside.path().file_name().unwrap().to_string_lossy());
        assert!(l.find_module_file(&up).is_err(), "outside the drive");
    }

    /// Every module with an ordinal base is built in, so no import of one
    /// is looked for on a drive (PMWP, REXX and REXXAPI once were, and
    /// warned "not found on host").
    #[test]
    fn test_builtin_modules_are_complete() {
        use super::is_builtin_module;
        for m in ["DOSCALLS", "QUECALLS", "PMWIN", "PMGPI", "KBDCALLS", "VIOCALLS", "SESMGR", "NLS", "MSG",
                  "MDM", "UCONV", "SO32DLL", "TCP32DLL", "MOUCALLS", "PMSHAPI", "HELPMGR", "PMSPL", "PMCTLS",
                  "WARPINE", "PMDRAG", "SOM", "REXX", "REXXAPI", "PMWP", "TCPIP64", "TCPIP32", "OS2IM", "VULKAN", "OPENGL", "EGL", "GLESV2", "LIBUNI"] {
            assert!(is_builtin_module(m), "{m} is not built in");
        }
        for m in ["WPSCLS", "SOMIR", "MYDLL"] {
            assert!(!is_builtin_module(m), "{m} is a DLL on a drive");
        }
    }

    /// Second load_dll call returns the same handle with incremented refcount.
    #[test]
    fn test_load_dll_refcount_on_second_load() {
        let path = "samples/dll_noinit/noinit.dll";
        if !std::path::Path::new(path).exists() { return; }

        let loader = Loader::new_mock();
        *loader.shared.exe_name.lock_or_recover() = "samples/dll_noinit/test.exe".to_string();

        let h1 = loader.load_dll("NOINIT", &path.into()).expect("first load");
        let h2 = loader.load_dll("NOINIT", &path.into()).expect("second load");
        assert_eq!(h1, h2, "same handle on second load");

        let dll_mgr = loader.shared.dll_mgr.lock_or_recover();
        let dll = dll_mgr.find_by_handle(h1).expect("dll must still be registered");
        assert_eq!(dll.ref_count, 2, "refcount should be 2 after two loads");
    }

    /// DosFreeModule decrements refcount; DLL stays loaded until refcount = 0.
    #[test]
    fn test_dos_free_module_refcount() {
        let path = "samples/dll_noinit/noinit.dll";
        if !std::path::Path::new(path).exists() { return; }

        let loader = Loader::new_mock();
        *loader.shared.exe_name.lock_or_recover() = "samples/dll_noinit/test.exe".to_string();

        let load = || loader.begin_load(1, || loader.load_dll("NOINIT", &path.into())).map(|b| b.hmod).map_err(|e| e.error).expect("load");
        let (h, h2) = (load(), load()); // refcount = 2
        assert_eq!(h, h2);

        // First free: refcount drops to 1, DLL still loaded
        loader.dos_free_module(h);
        {
            let dll_mgr = loader.shared.dll_mgr.lock_or_recover();
            assert!(dll_mgr.find_by_handle(h).is_some(), "DLL should still be loaded after first free");
            assert_eq!(dll_mgr.find_by_handle(h).unwrap().ref_count, 1);
        }

        // Second free: refcount drops to 0, DLL unloaded
        loader.dos_free_module(h);
        {
            let dll_mgr = loader.shared.dll_mgr.lock_or_recover();
            assert!(dll_mgr.find_by_handle(h).is_none(), "DLL should be unloaded after second free");
        }
    }

    /// A library without objects: the LX layout, or WE's with its extension
    /// (no stack, as `lx-link --we --dll` writes it).
    fn dll_at(sig: &[u8; 2], cpu_level: u8) -> Vec<u8> {
        dll_with(sig, crate::lx::we::WeExtension { cpu_level, ..Default::default() })
    }

    /// [`dll_at`] with a whole extension of WE's.
    fn dll_with(sig: &[u8; 2], ext: crate::lx::we::WeExtension) -> Vec<u8> {
        use crate::lx::we::WE_EXTENSION_FIELD;
        let mut data = vec![0u8; 1024];
        data[0] = b'M'; data[1] = b'Z';
        data[0x3C] = 0x80;
        data[0x80..0x82].copy_from_slice(sig);
        data[0x80 + 0x10..0x80 + 0x14].copy_from_slice(&crate::lx::MODULE_LIBRARY.to_le_bytes());
        data[0x80 + 0x40..0x80 + 0x44].copy_from_slice(&0xC4u32.to_le_bytes());
        if sig == b"WE" {
            let field = 0x80 + WE_EXTENSION_FIELD as usize;
            data[field..field + 4].copy_from_slice(&0x200u32.to_le_bytes());
            data[0x80 + 0x200..0x80 + 0x228].copy_from_slice(&ext.to_bytes());
        }
        data
    }

    /// A process has one use for FS (ADR-0248): a WE DLL of the version the
    /// program is not of is refused, either way round, and nothing of it
    /// stays.
    #[test]
    fn a_dll_that_takes_fs_for_another_thing_is_refused() {
        use crate::lx::we::{WE_VERSION, WE_VERSION_TIB_AT_FS, WeExtension};
        let dir = tempfile::TempDir::new().unwrap();
        for (program, dll) in [(WE_VERSION, WE_VERSION_TIB_AT_FS), (WE_VERSION_TIB_AT_FS, WE_VERSION)] {
            let l = Loader::new_mock();
            l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
            let mut lx = module_with_fixup(crate::lx::header::FixupTarget::Internal { object_num: 2, target_offset: 0 });
            lx.we = Some(WeExtension { version: program, ..Default::default() });
            l.begin_thread_locals(&lx).expect("no block");
            for version in [dll, program] {
                let path = dir.path().join("FS.DLL");
                std::fs::write(&path, dll_with(b"WE", WeExtension { version, ..Default::default() })).unwrap();
                let loaded = l.begin_load(1, || l.load_dll("FS", &path.to_str().expect("text").into())).map(|b| b.hmod).map_err(|e| e.error.rc);
                if version == program { assert!(loaded.is_ok(), "{loaded:?}"); } else { assert_eq!(loaded, Err(ERROR_BAD_DYNALINK)); }
            }
        }
    }

    /// Asked for by its path, a DLL is that file, whatever module of the
    /// name is loaded; by its name, the loaded one, whose file may be gone
    /// (Control Program Programming Reference, `DosLoadModule`).
    #[test]
    fn a_path_names_a_file_and_a_name_a_loaded_module() {
        use crate::loader::vfs_hostdir::HostDirBackend;
        let tmp = tempfile::TempDir::new().unwrap();
        for d in ["ONE", "TWO"] {
            std::fs::create_dir(tmp.path().join(d)).unwrap();
            std::fs::write(tmp.path().join(d).join("SAME.DLL"), dll_at(b"LX", 1)).unwrap();
        }
        let l = Loader::new_mock();
        l.shared.drive_mgr.lock_or_recover().mount(2, Box::new(HostDirBackend::new(tmp.path().to_path_buf()).unwrap()));
        let load = |name: &str| l.load_module(name).map_err(|e| e.rc);
        assert_eq!(load("SAME"), Err(ERROR_FILE_NOT_FOUND), "in no folder of the LIBPATH");
        let one = load("C:\\ONE\\SAME.DLL").expect("loads");
        assert_eq!(load("c:\\one\\same.dll"), Ok(one), "the same file");
        let two = load("C:\\TWO\\SAME.DLL").expect("loads");
        assert_ne!(one, two, "another file of the name");
        assert_eq!(l.shared.dll_mgr.lock_or_recover().module_path(two), Some("C:\\TWO\\SAME.DLL"));
        std::fs::remove_file(tmp.path().join("ONE/SAME.DLL")).unwrap();
        assert_eq!(load("SAME"), Ok(one), "the loaded one, its file gone");
    }

    /// Objects that find no memory, and a fixup to an object the module
    /// does not have: errors of their own, and nothing stays loaded.
    #[test]
    fn a_dll_that_cannot_be_placed_says_why() {
        let Ok(good) = std::fs::read("samples/dll_noinit/noinit.dll") else { return };
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("BAD.DLL");
        let l = Loader::new_mock();
        let load = |bytes: &[u8]| {
            std::fs::write(&path, bytes).unwrap();
            l.load_dll("BAD", &path.to_str().unwrap().into()).map_err(|e| e.rc)
        };
        let lx = u32::from_le_bytes(good[0x3C..0x40].try_into().unwrap()) as usize;
        let field = |at: usize| u32::from_le_bytes(good[lx + at..lx + at + 4].try_into().unwrap()) as usize;
        let mut large = good.clone();
        let objects = lx + field(0x40);
        large[objects..objects + 4].copy_from_slice(&0x7000_0000u32.to_le_bytes());
        assert_eq!(load(&large), Err(ERROR_NOT_ENOUGH_MEMORY));
        // The first record of the fixups that names an object, by its flags'
        // low bits (0), the object's number after the source's offset.
        let records = lx + field(0x6C);
        let record = LxFile::parse(&mut std::io::Cursor::new(&good)).unwrap().fixup_records_by_page[0].first().cloned();
        if let Some(crate::lx::header::LxFixupRecord { target: crate::lx::header::FixupTarget::Internal { .. }, .. }) = record {
            let mut lost = good.clone();
            lost[records + 4] = 9;
            assert_eq!(load(&lost), Err(ERROR_INVALID_SEGMENT_NUMBER));
        }
        assert!(l.shared.dll_mgr.lock_or_recover().find_by_name("BAD").is_none());
        assert!(load(&good).is_ok());
    }

    /// A DLL of the process's width only (ADR-0198): a WE DLL loads into a
    /// WE process and is refused by a 32-bit one, an LX DLL the other way
    /// round, each with ERROR_BAD_EXE_FORMAT (DosLoadModule's code).
    #[test]
    fn a_dll_of_the_other_width_is_refused() {
        use super::ModuleFile;
        let dll = |sig: &[u8; 2]| dll_at(sig, 1);
        let dir = tempfile::TempDir::new().unwrap();
        let we_path = dir.path().join("WEDLL.DLL");
        let lx_path = dir.path().join("LXDLL.DLL");
        std::fs::write(&we_path, dll(b"WE")).unwrap();
        std::fs::write(&lx_path, dll(b"LX")).unwrap();
        let (we_file, lx_file): (ModuleFile, ModuleFile) = (we_path.to_str().unwrap().into(), lx_path.to_str().unwrap().into());

        let lx_process = Loader::new_mock();
        let e = lx_process.load_dll("WEDLL", &we_file).expect_err("a WE DLL in a 32-bit process");
        assert_eq!(e.rc, ERROR_BAD_EXE_FORMAT, "{e}");
        assert!(lx_process.load_dll("LXDLL", &lx_file).is_ok(), "an LX DLL in a 32-bit process");

        let we_process = Loader::new_mock();
        we_process.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
        let e = we_process.load_dll("LXDLL", &lx_file).expect_err("an LX DLL in a WE process");
        assert_eq!(e.rc, ERROR_BAD_EXE_FORMAT, "{e}");
        let h = we_process.load_dll("WEDLL", &we_file).expect("a WE DLL in a WE process");
        assert!(we_process.shared.dll_mgr.lock_or_recover().find_by_handle(h).is_some());
        // One needing a later CPU level than the host's (the mock's is 1).
        let v2_path = dir.path().join("WEV2.DLL");
        std::fs::write(&v2_path, dll_at(b"WE", 2)).unwrap();
        let v2: ModuleFile = v2_path.to_str().unwrap().into();
        let e = we_process.load_dll("WEV2", &v2).expect_err("a WE DLL of x86-64-v2 on a v1 host");
        assert_eq!(e.rc, ERROR_BAD_EXE_FORMAT, "{e}");
        // A 16-bit DLL, in either process (ADR-0220).
        let ne_path = dir.path().join("NEDLL.DLL");
        std::fs::write(&ne_path, dll(b"NE")).unwrap();
        let ne: ModuleFile = ne_path.to_str().unwrap().into();
        for process in [&lx_process, &we_process] {
            let e = process.load_dll("NEDLL", &ne).expect_err("a 16-bit DLL");
            assert_eq!(e.rc, ERROR_BAD_EXE_FORMAT, "{e}");
            assert!(e.to_string().contains("16-bit"), "{e}");
        }
        let gone: ModuleFile = dir.path().join("GONE.DLL").to_str().unwrap().into();
        assert_eq!(we_process.load_dll("GONE", &gone).expect_err("no file").rc, ERROR_FILE_NOT_FOUND);
    }

    /// noinit.dll has eip_object == 0 so initterm_addr must be None.
    #[test]
    fn test_load_dll_initterm_none_without_an_entry_point() {
        let path = "samples/dll_noinit/noinit.dll";
        if !std::path::Path::new(path).exists() { return; }

        let loader = Loader::new_mock();
        *loader.shared.exe_name.lock_or_recover() = "samples/dll_noinit/test.exe".to_string();

        let handle = loader.load_dll("NOINIT", &path.into()).expect("load_dll failed");
        let dll_mgr = loader.shared.dll_mgr.lock_or_recover();
        let dll = dll_mgr.find_by_handle(handle).unwrap();
        assert_eq!(dll.initterm_addr, None,
            "noinit.dll has no INITTERM entry — initterm_addr should be None");
    }

    /// DosLoadModule for a DLL without INITTERM must return ApiResult::Normal(NO_ERROR)
    /// and immediately write the handle to *phmod.
    #[test]
    fn test_dos_load_module_no_initterm_returns_normal() {
        use super::super::ApiResult;
        use super::super::constants::NO_ERROR;

        let path = "samples/dll_noinit/noinit.dll";
        if !std::path::Path::new(path).exists() { return; }

        let loader = Loader::new_mock();
        *loader.shared.exe_name.lock_or_recover() = "samples/dll_noinit/test.exe".to_string();

        let phmod = loader.shared.mem_mgr.lock_or_recover().alloc(4).unwrap();
        let mod_name_buf = loader.shared.mem_mgr.lock_or_recover().alloc(32).unwrap();
        loader.guest_write_bytes(mod_name_buf, b"NOINIT\0").unwrap();

        let result = loader.dos_load_module(0, 0, mod_name_buf, phmod);
        assert!(matches!(result, ApiResult::Normal(c) if c == NO_ERROR),
            "no-INITTERM DLL must return Normal(NO_ERROR), got {:?}", result);

        let written_handle = loader.guest_read::<u32>(phmod).unwrap();
        assert!(written_handle > 0, "phmod must be written immediately for no-INITTERM DLL");
    }
}
