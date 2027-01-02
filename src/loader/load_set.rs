// SPDX-License-Identifier: GPL-3.0-or-later
//! What one load brings in (ADR-0253): a module and every module it
//! imports that is not loaded yet, in three steps.
//!
//! 1. **Map:** each one's file is read, its objects get their memory, and
//!    what it exports is known. Each is mapped once, so modules that import
//!    each other end by themselves.
//! 2. **Link:** each one's imports are looked up, among those loaded and
//!    those mapped, its fixups applied, its pages protected.
//! 3. **Register:** all go into the table of modules at once, in the order
//!    their `_DLL_InitTerm` routines are to run: a module after those it
//!    imports, and in a circle the one reached first last.
//!
//! Until the third, they are the load's alone: no other thread finds one,
//! and a load that fails drops its [`LoadSet`], which gives all back.

use std::collections::HashMap;

use log::{debug, info, warn};

use super::constants::*;
use super::lx_fixup::{FixupError, FixupHost};
use super::lx_image::{check_resources, modules_to_load, object_extent, object_pages};
use super::lx_loader::{far16_target, far32_target, is_builtin_module, DllLoadError, ModuleFile, ModuleReader};
use super::missing::{self, Entry, Lack};
use super::module_table::LoadedDll;
use super::mutex_ext::MutexExt;
use super::vmem::{LX_OBJECT_BIG, LX_OBJECT_EXEC};
use super::Loader;
use crate::lx::{header::FixupTarget, LxFile};

/// The modules a module imports, by name: the handle of each, loaded or
/// of the same load.
pub(crate) type Imports = HashMap<String, u32>;

/// Who needs a module of a load.
#[derive(Clone, Copy)]
enum Importer {
    /// Nobody: the load is of it.
    Load,
    /// The program, which starts.
    Program,
    /// The module of that place in the load.
    Module(usize),
}

/// A module of a load, mapped and not registered yet.
struct Mapped {
    /// As it will be registered. Its uses so far: the load's, and those of
    /// the modules of the load that import it.
    dll: LoadedDll,
    lx: LxFile,
    /// The memory each of its objects takes.
    object_bytes: Vec<u32>,
    file: ModuleFile,
    os2_path: String,
    /// Where its thread-local variables start, from FS, once it is linked.
    tls_start: Option<i32>,
    imports: Imports,
    importer: Importer,
}

/// The modules of one load.
pub(crate) struct LoadSet<'a> {
    loader: &'a Loader,
    /// In the order reached.
    modules: Vec<Mapped>,
    /// Their places in the order of initialization.
    order: Vec<usize>,
    /// The loaded modules that those of the load import: a use counted for
    /// each, so that none goes meanwhile.
    held: Vec<u32>,
}

/// The imports of one module, as its fixups ask for them.
struct Links<'a> {
    loader: &'a Loader,
    modules: &'a [Mapped],
    imports: &'a Imports,
}

/// The address of `dll`'s export `entry`.
pub(super) fn export_of(dll: &LoadedDll, entry: &Entry) -> Option<u32> {
    match entry {
        Entry::Ordinal(n) => dll.exports_by_ordinal.get(n).copied(),
        Entry::Name(name) => dll.export_by_name(name),
    }
}

impl Links<'_> {
    /// The address import `entry` of `module` leads to, or why it leads
    /// nowhere. A module by its handle: what its name finds may be another
    /// by now.
    fn find(&self, module: &str, entry: &Entry) -> Result<u32, Lack> {
        let Some(&handle) = self.imports.get(module) else { return self.loader.find_import(module, entry) };
        if let Some(m) = self.modules.iter().find(|m| m.dll.handle == handle) { return export_of(&m.dll, entry).ok_or(Lack::Export); }
        self.loader.shared.dll_mgr.lock_or_recover().find_by_handle(handle).and_then(|d| export_of(d, entry)).ok_or(Lack::Export)
    }
}

/// A module whose imports are being mapped: those left to look at, and the
/// ones found.
struct Importing { importer: Importer, left: std::vec::IntoIter<String>, found: Vec<(String, u32)> }

impl FixupHost for Links<'_> {
    fn import(&self, lx: &LxFile, target: &FixupTarget) -> Result<Option<u32>, String> {
        let (module, entry) = (missing::module_of(lx, target), missing::entry_of(lx, target));
        // One that leads nowhere has a place too: `check_imports` has
        // refused a WE module for it, and told of a 32-bit one's.
        Ok(Some(self.find(&module, &entry).unwrap_or_else(|why| self.loader.missing_import(module, entry, why))))
    }
    fn far16(&self, lx: &LxFile, target: &FixupTarget, addr: u32) -> (u16, u16) { far16_target(lx, target, addr) }
    fn far32(&self, lx: &LxFile, target: &FixupTarget, addr: u32) -> (u32, u16) { far32_target(lx, target, addr) }
    fn write(&self, at: u32, bytes: &[u8]) -> bool { self.loader.guest_write_bytes(at, bytes).is_some() }
}

/// `error` of `module`, which `owner` needs, as `owner`'s load says it.
fn of_import(owner: &str, module: &str, error: DllLoadError) -> DllLoadError {
    warn!("'{owner}': dependency '{module}' failed: {error}");
    let message = format!("{owner}: its module {module}: {error}");
    DllLoadError { message, ..error }.of(module)
}

impl<'a> LoadSet<'a> {
    fn new(loader: &'a Loader) -> Self { LoadSet { loader, modules: Vec::new(), order: Vec::new(), held: Vec::new() } }

    /// Map the modules of `imported` that are neither built in nor loaded
    /// yet, and theirs, for `importer`, and count a use of each. A module
    /// found but refused (a damaged file, the other width, a resource past
    /// its object) fails the load, which names it; one not found is told
    /// of with what is imported from it (`check_imports`).
    ///
    /// However long a chain of files is, it takes no more of the stack.
    fn map_imports(&mut self, importer: Importer, imported: &[String]) -> Result<Vec<(String, u32)>, DllLoadError> {
        // Each once (lx_image.rs, fuzzed as loader_image).
        let open = |importer, imported: &[String]| Importing { importer, left: modules_to_load(imported, is_builtin_module).into_iter(), found: Vec::new() };
        let mut above = Vec::new();
        let mut now = open(importer, imported);
        loop {
            let Some(name) = now.left.next() else {
                if let Importer::Module(at) = now.importer { self.has_imports(at, &now.found); }
                match above.pop() { Some(importing) => now = importing, None => return Ok(now.found) }
                continue;
            };
            // This load's own first: a module loaded by its path, and what
            // it imports, mean one another, not an older one of that name.
            if let Some(m) = self.modules.iter_mut().find(|m| m.dll.name == name) {
                m.dll.ref_count += 1;
                now.found.push((name, m.dll.handle));
            } else if let Some(loaded) = self.hold(&name) {
                now.found.push((name, loaded));
            } else if let Some(file) = self.loader.find_dll_path(&name) {
                let at = self.map(&name, &file, now.importer)
                    .map_err(|e| self.told(now.importer, of_import(&self.name_of(now.importer), &name, e)))?;
                let m = &self.modules[at];
                now.found.push((name, m.dll.handle));
                let importing = open(Importer::Module(at), &m.lx.imported_modules);
                above.push(std::mem::replace(&mut now, importing));
            } else {
                debug!("'{}': dependency '{name}' not found on host", self.name_of(now.importer));
            }
        }
    }

    /// Every module that `at` imports is mapped, or in the middle of it.
    fn has_imports(&mut self, at: usize, found: &[(String, u32)]) {
        let m = &mut self.modules[at];
        m.dll.imports = found.iter().map(|&(_, h)| h).collect();
        m.imports = found.iter().cloned().collect();
        self.order.push(at);
    }

    fn name_of(&self, importer: Importer) -> String {
        match importer {
            Importer::Load | Importer::Program => "the program".into(),
            Importer::Module(at) => self.modules[at].dll.name.clone(),
        }
    }

    /// `error` of a module that `importer` needs, as those that led to it
    /// import one another.
    fn told(&self, mut importer: Importer, mut error: DllLoadError) -> DllLoadError {
        while let Importer::Module(at) = importer {
            importer = self.modules[at].importer;
            if matches!(importer, Importer::Load) { break; }
            error = of_import(&self.name_of(importer), &self.modules[at].dll.name, error);
        }
        error
    }

    /// Loaded module `name`, if there is one: one use more, the load's.
    fn hold(&mut self, name: &str) -> Option<u32> {
        let mut modules = self.loader.shared.dll_mgr.lock_or_recover();
        let handle = modules.find_by_name(name)?.handle;
        modules.increment_refcount(handle);
        self.held.push(handle);
        Some(handle)
    }

    /// Map module `name` (in capitals) from `file`: which of `modules` it is.
    fn map(&mut self, name: &str, file: &ModuleFile, importer: Importer) -> Result<usize, DllLoadError> {
        info!("DLL load: '{name}' from '{file}'");
        let (mut reader, lx) = self.loader.read_dll(name, file)?;
        let (object_bases, object_bytes) = self.loader.place_objects(name, &lx)?;
        let dll = LoadedDll {
            name: name.to_string(),
            handle: self.loader.shared.dll_mgr.lock_or_recover().alloc_handle(),
            object_sizes: lx.object_table.iter().map(object_extent).collect(),
            initterm_addr: address_in(&object_bases, lx.header.eip_object, lx.header.eip),
            ..exports(&lx, &object_bases)
        };
        debug!("DLL '{name}': {} exports, INITTERM entry {:x?}", dll.exports_by_ordinal.len(), dll.initterm_addr);
        // In the load from here on: what fails gives its memory back.
        let at = self.modules.len();
        let os2_path = self.loader.path_of_module(name, file);
        self.modules.push(Mapped { dll: LoadedDll { object_bases, ..dll }, lx, object_bytes, file: file.clone(), os2_path, tls_start: None, imports: Imports::new(), importer });
        let m = &self.modules[at];
        for (i, &base) in m.dll.object_bases.iter().enumerate() {
            for (at, page) in object_pages(&m.lx, i) {
                self.loader.load_page(&mut *reader, &m.lx, page, base.wrapping_add(at))
                    .map_err(|e| DllLoadError::new(ERROR_BAD_FORMAT, format!("{file}: {e}")))?;
            }
        }
        Ok(at)
    }

    /// Link every module of the load. An error is told as the modules that
    /// led to it import one another.
    fn link(&mut self) -> Result<(), DllLoadError> {
        for i in 0..self.order.len() {
            let at = self.order[i];
            self.link_module(at).map_err(|e| self.told(Importer::Module(at), e))?;
        }
        Ok(())
    }

    /// The place of a module's thread-local variables, which its fixups
    /// need; then they.
    fn link_module(&mut self, at: usize) -> Result<(), DllLoadError> {
        let (loader, m) = (self.loader, &self.modules[at]);
        let name = m.dll.name.clone();
        let links = Links { loader, modules: &self.modules, imports: &m.imports };
        loader.check_imports(&format!("{name}.DLL"), &m.lx, &|module, entry| links.find(module, entry))?;
        let tls_start = loader.reserve_thread_local(&m.lx).map_err(|()| DllLoadError::new(ERROR_NOT_ENOUGH_MEMORY,
            format!("no room left in each thread for the thread-local variables of DLL '{name}'")))?;
        self.modules[at].tls_start = tls_start;

        let m = &self.modules[at];
        let (lx, bases) = (&m.lx, &m.dll.object_bases);
        let links = Links { loader, modules: &self.modules, imports: &m.imports };
        super::lx_fixup::apply_fixups(lx, bases, tls_start, &links).map_err(|e| DllLoadError::new(match e {
            FixupError::NoObject(_) => ERROR_INVALID_SEGMENT_NUMBER,
            FixupError::Damaged(_) => ERROR_BAD_FORMAT,
        }, format!("DLL fixup error for '{name}': {e}")))?;
        // In every thread, before its initialization can run.
        if let Some(start) = tls_start && !loader.fill_thread_local(lx, start, bases) {
            return Err(DllLoadError::new(ERROR_BAD_FORMAT, format!("the thread-local variables of DLL '{name}' cannot be set up")));
        }
        // Objects without the write flag are read-only from now on (ADR-0114).
        let objects: Vec<(u32, u32, u32)> = lx.object_table.iter().enumerate().map(|(i, o)| (bases[i], m.object_bytes[i], o.flags)).collect();
        loader.protect_objects(&objects);
        loader.set_code_tiles(&objects);
        Ok(())
    }

    /// Register every module of the load, each with its resources,
    /// its OS/2 path (`DosQueryModuleName`) and its `_DLL_InitTerm` waiting.
    fn register(mut self) {
        // The uses of those that were loaded are the modules' now.
        self.held.clear();
        if self.modules.is_empty() { return; }
        let mut modules: Vec<Option<Mapped>> = std::mem::take(&mut self.modules).into_iter().map(Some).collect();
        let modules: Vec<Mapped> = self.order.iter().filter_map(|&at| modules[at].take()).collect();
        // First what is found by a module's handle: nobody has one yet.
        for m in &modules {
            let mut resources = self.loader.shared.resource_mgr.lock_or_recover();
            for r in &m.lx.resources {
                if let Some(at) = address_in(&m.dll.object_bases, r.object_num.into(), r.offset) {
                    resources.add(m.dll.handle, r.type_id, r.name_id, at, r.size);
                }
            }
            drop(resources);
            self.loader.load_translations(m.dll.handle, &m.file);
        }
        {
            let mut table = self.loader.shared.dll_mgr.lock_or_recover();
            for m in modules {
                let handle = m.dll.handle;
                table.set_module_path(handle, m.os2_path);
                if let Some(host) = m.file.host() { table.set_host_file(handle, std::path::PathBuf::from(host)); }
                if let Some(entry) = m.dll.initterm_addr { table.add_pending_init(handle, entry); }
                table.register(m.dll);
            }
        }
        // A debugger attached to a running program reads the new module
        // list at the next stop (ADR-0104).
        if let Some(gdb) = self.loader.shared.gdb_state.as_ref() { gdb.libraries_changed(); }
    }
}

/// A load that failed: its modules' memory goes, and one use less of each
/// module that was there. (One whose other uses ended during this load goes
/// without its termination call: no call can be made here.)
impl Drop for LoadSet<'_> {
    fn drop(&mut self) {
        for m in std::mem::take(&mut self.modules) {
            self.loader.release_thread_local(m.tls_start);
            self.loader.free_module_objects(m.dll.object_bases);
        }
        for handle in std::mem::take(&mut self.held) {
            let gone = self.loader.shared.dll_mgr.lock_or_recover().release(handle);
            self.loader.unload_now(gone);
        }
    }
}

/// The address of `offset` in object `object_num` (from 1) at `bases`.
fn address_in(bases: &[u32], object_num: u32, offset: u32) -> Option<u32> {
    bases.get((object_num as usize).wrapping_sub(1)).map(|base| base.wrapping_add(offset))
}

/// A module with what `lx`, its objects at `bases`, exports: from its entry
/// table and both tables of names.
fn exports(lx: &LxFile, bases: &[u32]) -> LoadedDll {
    let exports_by_ordinal: HashMap<u32, u32> = lx.exports.iter()
        .filter_map(|e| Some((e.ordinal, address_in(bases, e.object_num.into(), e.offset)?))).collect();
    let exports_by_name = lx.resident_names.iter().chain(&lx.nonresident_names)
        .filter_map(|(ordinal, name)| Some((name.clone(), *exports_by_ordinal.get(ordinal)?))).collect();
    LoadedDll {
        name: String::new(), handle: 0, object_bases: Vec::new(), object_sizes: Vec::new(), exports_by_ordinal, exports_by_name,
        ref_count: 1, initterm_addr: None, is_builtin: false, imports: Vec::new(),
    }
}

impl Loader {
    /// Load the modules a program imports, `imported`, before its fixups
    /// refer to them: they stay as long as it runs.
    pub(crate) fn load_program_imports(&self, imported: &[String]) -> Result<Imports, DllLoadError> {
        let mut load = LoadSet::new(self);
        let imports = load.map_imports(Importer::Program, imported)?;
        load.link()?;
        load.register();
        Ok(imports.into_iter().collect())
    }

    /// Link the program `lx`, `name`, its objects at `bases`, to what it
    /// imports.
    pub(crate) fn link_program(&self, name: &str, lx: &LxFile, bases: &[u32], tls_start: Option<i32>, imports: &Imports) -> Result<(), DllLoadError> {
        let links = Links { loader: self, modules: &[], imports };
        self.check_imports(name, lx, &|module, entry| links.find(module, entry))?;
        super::lx_fixup::apply_fixups(lx, bases, tls_start, &links).map_err(|e| DllLoadError::new(ERROR_BAD_FORMAT, e.to_string()))
    }

    /// Load DLL `name` from `file`, with the modules it imports, and give
    /// its handle with one use counted: of the one loaded already, if it
    /// is.
    pub(crate) fn load_dll(&self, name: &str, file: &ModuleFile) -> Result<u32, DllLoadError> {
        self.load_file(name, file, false)
    }

    /// `by_path`: this very file, whatever module of the name is loaded.
    pub(super) fn load_file(&self, name: &str, file: &ModuleFile, by_path: bool) -> Result<u32, DllLoadError> {
        let name = name.to_ascii_uppercase();
        {
            let os2_path = self.path_of_module(&name, file);
            let mut modules = self.shared.dll_mgr.lock_or_recover();
            let there = if by_path { modules.find_by_file(&os2_path, file.host()) } else { modules.find_by_name(&name) };
            if let Some(handle) = there.map(|d| d.handle) {
                modules.increment_refcount(handle);
                return Ok(handle);
            }
        }
        let mut load = LoadSet::new(self);
        let at = load.map(&name, file, Importer::Load)?;
        let (handle, imported) = (load.modules[at].dll.handle, load.modules[at].lx.imported_modules.clone());
        load.map_imports(Importer::Module(at), &imported)?;
        load.link()?;
        load.register();
        Ok(handle)
    }

    /// Open DLL `name`'s `file` and parse it: one of the process's width
    /// that this computer can run, a library that the linker was content
    /// with.
    fn read_dll(&self, name: &str, file: &ModuleFile) -> Result<(Box<dyn ModuleReader>, LxFile), DllLoadError> {
        let refused = |rc, message| Err(DllLoadError::new(rc, message));
        let mut reader = file.open(&self.shared)
            .map_err(|e| DllLoadError::new(super::vfs::Os2Error::of_host(&e).0, format!("Cannot open DLL '{file}': {e}")))?;
        // A 16-bit DLL is no longer loaded, by a program of any width
        // (ADR-0220).
        match super::program_file::new_header_signature(&mut *reader).as_ref() {
            Some(b"LX" | b"WE") => {}
            Some(b"NE") => return refused(ERROR_BAD_EXE_FORMAT, format!("DLL '{name}' is a 16-bit OS/2 1.x DLL, which Warpine no longer loads")),
            _ => return refused(ERROR_INVALID_EXE_SIGNATURE, format!("'{file}' is no OS/2 module")),
        }
        let lx = LxFile::parse_any(&mut reader)
            .map_err(|e| DllLoadError::new(ERROR_BAD_FORMAT, format!("Failed to parse DLL '{file}': {e}")))?;
        // A module of the process's width only (ADR-0198): a WE process
        // loads WE DLLs, a 32-bit one LX DLLs.
        if lx.we.is_some() != self.is_we() {
            let (dll, process) = if lx.we.is_some() { ("a WE DLL", "a 32-bit") } else { ("an LX DLL", "a WE") };
            return refused(ERROR_BAD_EXE_FORMAT, format!("DLL '{name}' is {dll}: {process} process cannot load it"));
        }
        // A WE DLL needing a CPU the host cannot give is refused as the
        // program is (code review 2026-12-14: it loaded, then trapped at
        // its first instruction of a later level).
        if let Some(we) = &lx.we && we.cpu_level > self.vm.we_cpu_level() {
            return refused(ERROR_BAD_EXE_FORMAT,
                format!("DLL '{name}' needs x86-64-v{}, this computer gives x86-64-v{}", we.cpu_level, self.vm.we_cpu_level()));
        }
        // Every resource inside its object (round eleven K3), before any
        // memory is taken for it.
        if let Err(e) = check_resources(&lx) { return refused(ERROR_BAD_FORMAT, format!("{file}: {e}")); }
        // A library, and one the linker was content with (ADR-0247).
        let flags = lx.header.module_flags;
        if flags & crate::lx::MODULE_LINK_ERRORS != 0 { return refused(ERROR_EXE_MARKED_INVALID, format!("'{file}' was linked with errors")); }
        if !matches!(flags & crate::lx::MODULE_TYPE, crate::lx::MODULE_LIBRARY | crate::lx::MODULE_PROTECTED_LIBRARY) {
            return refused(ERROR_INVALID_MODULETYPE, format!("'{file}' is no library"));
        }
        // One of the process's rule for FS (ADR-0248).
        if let Some(we) = &lx.we && let Some(why) = self.other_fs_rule(we.version) {
            return refused(ERROR_BAD_DYNALINK, format!("DLL '{name}' {why}"));
        }
        Ok((reader, lx))
    }

    /// Memory for each object of DLL `name`, zeroed: its zero-filled pages
    /// and the rest of partial pages must not show what an earlier module
    /// or allocation left there. Where each lies, and the bytes it takes:
    /// its virtual size or its pages, whichever is more (its pages are
    /// loaded whole), and at least one page.
    fn place_objects(&self, name: &str, lx: &LxFile) -> Result<(Vec<u32>, Vec<u32>), DllLoadError> {
        let (mut bases, mut bytes) = (Vec::new(), Vec::new());
        for o in &lx.object_table {
            let size = o.size.max(o.page_count.saturating_mul(PAGE_SIZE)).max(PAGE_SIZE);
            // An executable object takes whole tiles, as on OS/2, where
            // objects start on 64 KB boundaries: its tiles become code
            // (`set_code_tiles`), and no other block may share them.
            // A 16-bit object (no OBJBIGDEF) starts a tile, so that one
            // tiled selector reaches all of it (16:16 entries, ADR-0138).
            let on_tile = if o.flags & LX_OBJECT_EXEC != 0 { Some(size.checked_next_multiple_of(TILE_SIZE).unwrap_or(size)) }
                else { (o.flags & LX_OBJECT_BIG == 0 && size <= TILE_SIZE).then_some(size) };
            let base = match on_tile {
                Some(size) => {
                    let tile = self.shared.mem_mgr.lock_or_recover().alloc_tile_kept(size);
                    tile.filter(|&a| self.guest_write_bytes(a, &vec![0u8; size as usize]).is_some())
                }
                None => self.alloc_zeroed_kept(size),
            };
            let Some(base) = base else {
                self.free_module_objects(bases);
                return Err(DllLoadError::new(ERROR_NOT_ENOUGH_MEMORY, format!("Out of guest memory for DLL '{name}'")));
            };
            // Freed with the module only (ADR-0193 rule 3; marked as made),
            // but the program's to change.
            self.shared.mem_mgr.lock_or_recover().let_program_change(base);
            debug!("  DLL object: size=0x{size:X} → guest 0x{base:08X}");
            bases.push(base);
            bytes.push(size);
        }
        Ok((bases, bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAIRS: &str = "samples/dll_circle_test";

    /// A loader whose program lies in a folder with copies of the pair's
    /// DLLs, PAIRB.DLL changed by `change`; None without the sample.
    fn beside_a_pair(change: impl Fn(&mut Vec<u8>)) -> Option<(Loader, tempfile::TempDir)> {
        let dir = tempfile::TempDir::new().unwrap();
        for name in ["paira.dll", "pairb.dll"] {
            let mut bytes = std::fs::read(format!("{PAIRS}/{name}")).ok()?;
            if name == "pairb.dll" { change(&mut bytes); }
            std::fs::write(dir.path().join(name), bytes).unwrap();
        }
        let l = Loader::new_mock();
        *l.shared.exe_name.lock_or_recover() = dir.path().join("test.exe").to_string_lossy().into_owned();
        Some((l, dir))
    }

    fn load(l: &Loader, name: &str) -> Result<u32, DllLoadError> { l.load_module(name) }

    /// Where the next page would go: the same again when all was given back.
    fn next_page(l: &Loader) -> u32 {
        let mut memory = l.shared.mem_mgr.lock_or_recover();
        let at = memory.alloc(PAGE_SIZE).unwrap();
        memory.free(at);
        at
    }

    /// Each of a pair finds the other's exports, whichever is asked for;
    /// that one is to be initialized last, and both go with it.
    #[test]
    fn modules_that_import_each_other_are_linked() {
        let Some((l, _dir)) = beside_a_pair(|_| ()) else { return };
        let before = next_page(&l);
        for (asked, other) in [("PAIRA", "PAIRB"), ("PAIRB", "PAIRA")] {
            let handle = load(&l, asked).expect("loads");
            {
                let mut modules = l.shared.dll_mgr.lock_or_recover();
                let [a, b] = [asked, other].map(|n| modules.find_by_name(n).expect("loaded"));
                assert_eq!((a.handle, a.ref_count, &a.imports[..]), (handle, 2, &[b.handle][..]), "the load's use, and {other}'s");
                assert_eq!((b.ref_count, &b.imports[..]), (1, &[a.handle][..]));
                let order = [(b.handle, b.initterm_addr.unwrap()), (handle, a.initterm_addr.unwrap())];
                assert_eq!(modules.take_pending_init(), order);
            }
            assert_eq!(l.shared.missing_imports.lock_or_recover().count(), 0, "nothing of either is missing");
            let gone = l.shared.dll_mgr.lock_or_recover().release(handle);
            assert_eq!(gone.len(), 2);
            l.unload_now(gone);
            assert_eq!(next_page(&l), before, "the memory of both");
        }
    }

    /// A load that fails in the second of a pair leaves nothing of either:
    /// no module, no memory, and no use of what was loaded before.
    #[test]
    fn a_load_that_fails_halfway_leaves_nothing() {
        let field = |b: &[u8], at: usize| {
            let lx = u32::from_le_bytes(b[0x3C..0x40].try_into().unwrap()) as usize;
            (lx, lx + u32::from_le_bytes(b[lx + at..lx + at + 4].try_into().unwrap()) as usize)
        };
        // As it is mapped: its first page lies past its file's end. As it is
        // linked: a fixup to its second object (a 32-bit offset) names
        // object 200.
        let no_page = |b: &mut Vec<u8>| { let (_, map) = field(b, 0x48); b[map..map + 4].copy_from_slice(&0x0FFF_0000u32.to_le_bytes()); };
        let no_object = |b: &mut Vec<u8>| {
            let (_, records) = field(b, 0x6C);
            let at = b[records..].windows(5).position(|r| matches!(r, [0x07, 0x00, _, 0x00, 2])).expect("such a fixup");
            b[records + at + 4] = 200;
        };
        for (change, rc) in [(&no_page as &dyn Fn(&mut Vec<u8>), ERROR_BAD_FORMAT), (&no_object, ERROR_INVALID_SEGMENT_NUMBER)] {
            let Some((l, _dir)) = beside_a_pair(change) else { return };
            let before = next_page(&l);
            let error = load(&l, "PAIRA").expect_err("refused");
            assert_eq!((error.rc, error.module.as_deref()), (rc, Some("PAIRB")), "{error}");
            assert!(error.message.starts_with("PAIRA: its module PAIRB: "), "{error}");
            let modules = l.shared.dll_mgr.lock_or_recover();
            assert!(modules.find_by_name("PAIRA").is_none() && modules.find_by_name("PAIRB").is_none() && !modules.has_pending_init());
            drop(modules);
            assert_eq!(next_page(&l), before);
            // The other way round PAIRA is linked already, its code no
            // longer to be written, when PAIRB cannot be.
            assert_eq!(load(&l, "PAIRB").map_err(|e| e.rc), Err(rc));
            assert_eq!(next_page(&l), before);
            const BOTH: u32 = 16 * TILE_SIZE;
            let at = l.shared.mem_mgr.lock_or_recover().alloc(BOTH).unwrap();
            assert_eq!(at, before);
            assert!(l.guest_write_bytes(at, &vec![1; BOTH as usize]).is_some(), "memory as any other");
        }
    }

    /// A chain of files, each importing the next, however long, needs no
    /// more of the stack.
    #[test]
    fn a_long_chain_of_imports_loads() {
        const LONG: usize = 400;
        const SMALL_STACK: usize = 512 * 1024;
        let Some((l, dir)) = beside_a_pair(|_| ()) else { return };
        let file = std::fs::read(dir.path().join("paira.dll")).unwrap();
        let at = file.windows(6).position(|w| w == b"\x05PAIRB").expect("its import") + 1;
        for n in 0..LONG {
            let mut link = file.clone();
            link[at..at + 5].copy_from_slice(format!("L{:04}", n + 1).as_bytes());
            std::fs::write(dir.path().join(format!("L{n:04}.DLL")), link).unwrap();
        }
        std::thread::scope(|s| {
            let loads = std::thread::Builder::new().stack_size(SMALL_STACK).spawn_scoped(s, || load(&l, "L0000").map_err(|e| e.to_string()));
            loads.unwrap().join().unwrap().expect("loads");
        });
        let mut modules = l.shared.dll_mgr.lock_or_recover();
        assert_eq!(modules.take_pending_init().len(), LONG);
        assert!(modules.find_by_name(&format!("L{:04}", LONG - 1)).is_some());
    }

    /// A pair loaded by its path, while an older module of the one's name is
    /// there: the two mean one another (code review 2027-01-02: the second
    /// was given the older one).
    #[test]
    fn a_pair_loaded_by_its_path_is_linked_to_itself() {
        let Some((l, dir)) = beside_a_pair(|_| ()) else { return };
        let old = dir.path().join("OLD");
        std::fs::create_dir(&old).unwrap();
        let mut file = std::fs::read(dir.path().join("paira.dll")).unwrap();
        let at = file.windows(6).position(|w| w == b"\x05PAIRB").expect("its import") + 1;
        file[at..at + 5].copy_from_slice(b"NOPEB");
        std::fs::write(old.join("PAIRA.DLL"), file).unwrap();
        let mount = crate::loader::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).unwrap();
        l.shared.drive_mgr.lock_or_recover().mount(2, Box::new(mount));
        let older = load(&l, "C:\\OLD\\PAIRA.DLL").expect("loads");
        let newer = load(&l, "C:\\PAIRA.DLL").expect("loads");
        assert_ne!(older, newer);
        let modules = l.shared.dll_mgr.lock_or_recover();
        let b = modules.find_by_name("PAIRB").expect("loaded");
        assert_eq!(b.imports, [newer]);
        assert_eq!(modules.find_by_handle(newer).unwrap().imports, [b.handle]);
    }

    /// What was loaded before keeps its uses when a load that imports it
    /// fails.
    #[test]
    fn a_failed_load_gives_back_its_uses() {
        let Some((l, _dir)) = beside_a_pair(|_| ()) else { return };
        let handle = load(&l, "PAIRB").expect("loads");
        let uses = || l.shared.dll_mgr.lock_or_recover().find_by_handle(handle).map(|d| d.ref_count);
        assert_eq!(uses(), Some(2));
        let mut set = LoadSet::new(&l);
        let imports = set.map_imports(Importer::Program, &["DOSCALLS".into(), "pairb".into(), "PAIRB".into(), "NOWHERE".into()]).unwrap();
        assert_eq!((imports, uses()), (vec![("PAIRB".to_string(), handle)], Some(3)), "once, and nothing for what is not there");
        drop(set);
        assert_eq!(uses(), Some(2));
    }
}
