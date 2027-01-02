// SPDX-License-Identifier: GPL-3.0-or-later
//! The loader's tables of modules (round eleven K3): the loaded DLLs with
//! their handles, reference counts, objects and exports, the order their
//! `_DLL_InitTerm` routines run in, and the resources of the program and
//! its DLLs. Pure bookkeeping, no guest memory and no `SharedState`, so
//! the fuzz target `loader_runtime` drives it through load, free and
//! load-again sequences the input chooses (ADR-0112 addendum 2026-12-19).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// The next handle from `*next` that `in_use` does not claim, counting up
/// and wrapping back to `first` past `u32::MAX`; `*next` moves past it.
/// The caller bounds how many are in use, so a free one exists.
pub(crate) fn next_free_handle(next: &mut u32, first: u32, in_use: impl Fn(u32) -> bool) -> u32 {
    loop {
        let h = (*next).max(first);
        *next = h.checked_add(1).unwrap_or(first);
        if !in_use(h) { return h; }
    }
}

/// Module handle that stands for the executable in resource calls
/// (`NULLHANDLE` in `GpiLoadBitmap`, `WinLoadString`, `DosGetResource` …).
pub const EXE_RESOURCE_MODULE: u32 = 0;

/// The resources of a file (`.res`), by type and name.
pub type ResourceFile = HashMap<(u16, u16), Vec<u8>>;

/// The translated resources of a module in one code page.
#[derive(Default)]
pub struct Built {
    /// The memory they are in; 0 when there are none.
    pub block: u32,
    /// Type and name → address and size.
    pub resources: HashMap<(u16, u16), (u32, u32)>,
}

/// The resources of the executable and of the loaded DLLs.
pub struct ResourceManager {
    // (module handle, type_id, name_id) → (guest_addr, size); the
    // executable is `EXE_RESOURCE_MODULE`, a DLL its module handle.
    resources: HashMap<(u32, u16, u16), (u32, u32)>,
    /// Module handle → its translations as read, best first
    /// (`translations.rs`, ADR-0236).
    pub(super) translations: HashMap<u32, Arc<Vec<ResourceFile>>>,
    /// Those made of them, by module and code page.
    built: HashMap<(u32, u32), Built>,
    /// The code page of the ones in use, by module.
    in_use: HashMap<u32, u32>,
}

impl Default for ResourceManager {
    fn default() -> Self { Self::new() }
}

impl ResourceManager {
    pub fn new() -> Self {
        ResourceManager { resources: HashMap::new(), translations: HashMap::new(), built: HashMap::new(), in_use: HashMap::new() }
    }

    pub fn add(&mut self, hmod: u32, type_id: u16, name_id: u16, guest_addr: u32, size: u32) {
        self.resources.insert((hmod, type_id, name_id), (guest_addr, size));
    }

    /// The resource `type_id` / `name_id` of module `hmod`
    /// (`EXE_RESOURCE_MODULE` for the executable), in the user's language
    /// when it has a translation.
    pub fn find(&self, hmod: u32, type_id: u16, name_id: u16) -> Option<(u32, u32)> {
        let translated = self.in_use.get(&hmod).and_then(|&cp| self.built.get(&(hmod, cp))?.resources.get(&(type_id, name_id)));
        if let Some(&at) = translated { return Some(at); }
        self.resources.get(&(hmod, type_id, name_id)).copied()
    }

    /// Whether a resource of any module begins at `address`.
    pub fn begins_at(&self, address: u32) -> bool {
        self.resources.values().chain(self.built.values().flat_map(|b| b.resources.values())).any(|&(at, _)| at == address)
    }

    /// The resources of `hmod` as its file has them.
    pub(super) fn own_resources(&self, hmod: u32) -> Vec<((u16, u16), (u32, u32))> {
        self.resources.iter().filter(|((m, _, _), _)| *m == hmod).map(|(&(_, t, n), &at)| ((t, n), at)).collect()
    }

    /// Use the translations of `hmod` made for code page `cp`, if they are.
    pub(super) fn use_built(&mut self, hmod: u32, cp: u32) -> bool {
        let made = self.built.contains_key(&(hmod, cp));
        if made { self.in_use.insert(hmod, cp); }
        made
    }

    /// Keep and use `built`, the translations of `hmod` for `cp`; false
    /// when there are some, or the module is gone.
    pub(super) fn add_built(&mut self, hmod: u32, cp: u32, built: Built) -> bool {
        if !self.translations.contains_key(&hmod) || self.use_built(hmod, cp) { return false; }
        self.built.insert((hmod, cp), built);
        self.use_built(hmod, cp)
    }

    /// Forget the resources of an unloaded module; the memory of its
    /// translations, to be freed with its objects.
    pub fn remove_module(&mut self, hmod: u32) -> Vec<u32> {
        self.resources.retain(|&(m, _, _), _| m != hmod);
        self.translations.remove(&hmod);
        self.in_use.remove(&hmod);
        self.built.extract_if(|&(m, _), _| m == hmod).map(|(_, b)| b.block).filter(|&b| b != 0).collect()
    }
}

/// The key [`DllManager::module_key_at`] gives the program itself (DLL
/// handles start at 0x1000).
pub const EXE_MODULE_KEY: u32 = 0;

/// A DLL module that has been loaded into guest memory.
pub struct LoadedDll {
    /// Module name in UPPERCASE (e.g., "JPOS2DLL")
    pub name: String,
    /// HMODULE handle (opaque u32)
    pub handle: u32,
    /// Guest flat address of each LX object (index = object_num - 1)
    pub object_bases: Vec<u32>,
    /// The size of each object (DosQueryModFromEIP); empty for built-in
    /// modules.
    pub object_sizes: Vec<u32>,
    /// ordinal → guest flat address
    pub exports_by_ordinal: HashMap<u32, u32>,
    /// name, as the module wrote it → guest flat address
    /// ([`LoadedDll::export_by_name`] finds one)
    pub exports_by_name: HashMap<String, u32>,
    /// Its uses: one for each load by the program, one for each loaded
    /// module that imports it. It is unloaded when none is left but those
    /// of modules that nothing else uses either (ADR-0253).
    pub ref_count: u32,
    /// Guest flat address of the DLL's `_DLL_InitTerm` entry point, if present
    /// (LX header eip_object != 0).  `None` for DLLs without an init routine.
    pub initterm_addr: Option<u32>,
    /// True for warpine builtin modules (UCONV, MDM, VIOCALLS, etc.) that have
    /// no real DLL file — DosQueryProcAddr resolves ordinals to thunk stubs.
    pub is_builtin: bool,
    /// The loaded modules it imports, each counting one use for it until
    /// it goes (ADR-0219); none for built-in and 16-bit modules.
    pub imports: Vec<u32>,
}

impl LoadedDll {
    /// The address of the export named `name`: the name as written (OS/2's
    /// export names keep their case, and two may differ only in it), else
    /// the one export whose name matches in any case, as Warpine took them
    /// before (unverified: a program asking in another case still finds
    /// it; code review 2026-12-09).
    pub fn export_by_name(&self, name: &str) -> Option<u32> {
        if let Some(&addr) = self.exports_by_name.get(name) { return Some(addr); }
        let mut any_case = self.exports_by_name.iter().filter(|(n, _)| n.eq_ignore_ascii_case(name));
        match (any_case.next(), any_case.next()) {
            (Some((_, &addr)), None) => Some(addr),
            _ => None,
        }
    }
}

/// A module that left the table with its last use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unloaded {
    pub handle: u32,
    /// Its objects, still allocated (none when they are to stay).
    pub object_bases: Vec<u32>,
    /// Its `_DLL_InitTerm`, to be called with 1 before they are freed:
    /// only of a module whose initialization succeeded.
    pub terminate: Option<u32>,
}

/// A load whose `_DLL_InitTerm` calls are being made.
struct InitClaim {
    /// The thread that makes them.
    tid: u32,
    /// The module loaded ([`EXE_MODULE_KEY`]: the program's start).
    root: u32,
    /// The modules to initialize, in order.
    modules: Vec<u32>,
}

/// The first module handle `DllManager` gives out.
const FIRST_MODULE_HANDLE: u32 = 0x1000;

/// Tracks all user DLLs loaded into guest memory.
pub struct DllManager {
    /// In the order of their initialization.
    dlls: Vec<LoadedDll>,
    next_handle: u32,
    /// How often the program loaded each module (`DosLoadModule`,
    /// `WinLoadLibrary`, SOM) and has not freed it: those uses alone are
    /// the program's to give back (ADR-0247).
    loads: HashMap<u32, u32>,
    /// OS/2 path of each loaded (non-built-in) module, by handle.
    paths: HashMap<u32, String>,
    /// The host file each loaded (non-built-in) module came from, by
    /// handle: the GDB stub finds its debug companion beside it (ADR-0104).
    host_files: HashMap<u32, std::path::PathBuf>,
    /// Modules loaded whose `_DLL_InitTerm(hmod, 0)` has not run yet, in
    /// load order (a module after the ones it imports): (handle, entry).
    pending_init: Vec<(u32, u32)>,
    /// The loads whose initializations run now.
    claims: Vec<InitClaim>,
    /// Loaded modules whose initialization failed or was not reached.
    failed: HashSet<u32>,
    /// Modules of a load an exception left: whoever drops their last use,
    /// their objects stay allocated, as the unwinder may run in them.
    kept: HashSet<u32>,
    /// The threads whose load waits for other threads' initializations:
    /// the module each loads.
    waiting: HashMap<u32, u32>,
    /// Pages of modules whose `_DLL_InitTerm(hmod, 1)` runs before they
    /// are freed, by the handle of the first of them (ADR-0219).
    pub pending_free: HashMap<u32, Vec<u32>>,
    /// The program's objects (base, size) and module name
    /// (DosQueryModFromEIP).
    pub exe_objects: Vec<(u32, u32)>,
    /// The unwind tables each module's C++ runtime registered
    /// (`WrpRegisterUnwindTables`, ADR-0107): module key → table start.
    unwind_tables: HashMap<u32, u32>,
    pub exe_name: String,
}

impl Default for DllManager {
    fn default() -> Self { Self::new() }
}

impl DllManager {
    pub fn new() -> Self {
        DllManager { dlls: Vec::new(), next_handle: FIRST_MODULE_HANDLE, loads: HashMap::new(), paths: HashMap::new(), host_files: HashMap::new(), pending_init: Vec::new(), claims: Vec::new(), failed: HashSet::new(), kept: HashSet::new(), waiting: HashMap::new(), pending_free: HashMap::new(),
                     exe_objects: Vec::new(), exe_name: String::new(), unwind_tables: HashMap::new() }
    }

    /// The loaded module whose object holds `address`: its handle, the
    /// object (from 0), the offset in it and the module's name.
    pub fn find_object(&self, address: u32) -> Option<(u32, u32, u32, String)> {
        self.dlls.iter().find_map(|d| {
            d.object_bases.iter().zip(&d.object_sizes).enumerate()
                .find(|&(_, (&base, &size))| address >= base && address - base < size)
                .map(|(i, (&base, _))| (d.handle, i as u32, address - base, d.name.clone()))
        })
    }

    /// The key of the module whose object holds `address`: a DLL's handle,
    /// or [`EXE_MODULE_KEY`] for the program.
    pub fn module_key_at(&self, address: u32) -> Option<u32> {
        if let Some((handle, ..)) = self.find_object(address) { return Some(handle); }
        self.exe_objects.iter().any(|&(base, size)| address >= base && address - base < size)
            .then_some(EXE_MODULE_KEY)
    }

    /// Record the unwind tables at `begin` for the module holding them
    /// (ADR-0107); `false` when no module holds `begin`.
    pub fn register_unwind_tables(&mut self, begin: u32) -> bool {
        match self.module_key_at(begin) {
            Some(key) => { self.unwind_tables.insert(key, begin); true }
            None => false,
        }
    }

    /// Forget the unwind tables at `begin`; `false` when none were there.
    pub fn deregister_unwind_tables(&mut self, begin: u32) -> bool {
        let before = self.unwind_tables.len();
        self.unwind_tables.retain(|_, &mut b| b != begin);
        self.unwind_tables.len() != before
    }

    /// The unwind tables of the module whose code holds `pc`.
    pub fn unwind_tables_for(&self, pc: u32) -> Option<u32> {
        self.module_key_at(pc).and_then(|key| self.unwind_tables.get(&key).copied())
    }

    /// Module `handle` was loaded: its `_DLL_InitTerm` at `entry` is to run.
    pub fn add_pending_init(&mut self, handle: u32, entry: u32) {
        self.pending_init.push((handle, entry));
    }

    /// Whether a module's `_DLL_InitTerm` is still to run.
    pub fn has_pending_init(&self) -> bool {
        !self.pending_init.is_empty()
    }

    /// The modules whose `_DLL_InitTerm` is to run now, in order.
    pub fn take_pending_init(&mut self) -> Vec<(u32, u32)> {
        std::mem::take(&mut self.pending_init)
    }

    /// The modules whose `_DLL_InitTerm` is to run now, in order, for the
    /// load of `root` by thread `tid`: until [`Self::finish_inits`] other
    /// threads wait for them.
    pub fn begin_inits(&mut self, tid: u32, root: u32) -> Vec<(u32, u32)> {
        let inits = self.take_pending_init();
        self.claim_inits(tid, root, inits.iter().map(|&(h, _)| h).collect());
        inits
    }

    /// Thread `tid` initializes `modules` for the load of `root` (one
    /// already claimed stays as it is).
    pub fn claim_inits(&mut self, tid: u32, root: u32, modules: Vec<u32>) {
        if modules.is_empty() || self.claims.iter().any(|c| c.root == root) { return; }
        self.claims.push(InitClaim { tid, root, modules });
    }

    /// Whether thread `tid`, loading `root`, must wait: another thread is
    /// initializing it or a module it imports ([`EXE_MODULE_KEY`]: any
    /// module). Not for a thread that waits, directly or through others,
    /// for one `tid` itself is initializing: each would wait for ever.
    pub fn must_wait(&self, tid: u32, root: u32) -> bool {
        self.initializing(tid, root).into_iter().any(|t| !self.waits_for(t, tid))
    }

    /// Whether thread `t` waits, directly or through others, for `tid`.
    fn waits_for(&self, t: u32, tid: u32) -> bool {
        let mut next = vec![t];
        let mut seen = HashSet::new();
        while let Some(t) = next.pop() {
            if t == tid { return true; }
            if seen.insert(t) && let Some(&r) = self.waiting.get(&t) { next.extend(self.initializing(t, r)); }
        }
        false
    }

    /// The threads but `tid` that initialize `root` or its imports.
    fn initializing(&self, tid: u32, root: u32) -> Vec<u32> {
        if self.claims.is_empty() { return Vec::new(); }
        let needed = self.with_imports(root);
        self.claims.iter()
            .filter(|c| c.tid != tid && (root == EXE_MODULE_KEY || c.modules.iter().any(|m| needed.contains(m))))
            .map(|c| c.tid).collect()
    }

    /// Thread `tid` waits to load `root`, or no longer.
    pub fn set_waiting(&mut self, tid: u32, root: Option<u32>) {
        match root {
            Some(r) => { self.waiting.insert(tid, r); }
            None => { self.waiting.remove(&tid); }
        }
    }

    /// Thread `tid` ended: what it was still initializing has failed.
    pub fn thread_ended(&mut self, tid: u32) {
        self.waiting.remove(&tid);
        while let Some(root) = self.claims.iter().find(|c| c.tid == tid).map(|c| c.root) {
            self.finish_inits(root, usize::MAX, 0);
        }
    }

    /// The `inits` initializations of a load of `root` are over, the first
    /// `ready` of them successful: the rest are marked failed. A load that
    /// had none to make ends no other load's of the same module. Whether
    /// `root` is loaded and nothing of it failed; for [`EXE_MODULE_KEY`],
    /// whether these succeeded.
    pub fn finish_inits(&mut self, root: u32, inits: usize, ready: usize) -> bool {
        if inits > 0 && let Some(i) = self.claims.iter().position(|c| c.root == root) {
            for h in self.claims.remove(i).modules.into_iter().skip(ready) {
                if self.find_by_handle(h).is_some() { self.failed.insert(h); }
            }
        }
        if root == EXE_MODULE_KEY { return ready >= inits; }
        self.find_by_handle(root).is_some() && !self.uses_failed(root)
    }

    /// An exception left a load of `root` with `ready` of its `inits`
    /// initializations done: `None` when they were all; else it failed,
    /// the modules that go now, and no object of it is freed, now or by
    /// another load that still holds it.
    pub fn leave_load(&mut self, root: u32, inits: usize, ready: usize) -> Option<Vec<Unloaded>> {
        if self.finish_inits(root, inits, ready) { return None; }
        let all = self.with_imports(root);
        self.kept.extend(all.into_iter().filter(|&h| self.dlls.iter().any(|d| d.handle == h)));
        Some(self.release_load(root))
    }

    /// Whether module `handle` or one it imports, directly or not, failed
    /// to initialize.
    pub fn uses_failed(&self, handle: u32) -> bool {
        if self.failed.is_empty() { return false; }
        self.with_imports(handle).iter().any(|h| self.failed.contains(h))
    }

    /// `handle` and the modules it imports, directly or not.
    fn with_imports(&self, handle: u32) -> HashSet<u32> { self.all_imports(vec![handle]) }

    /// The modules of `next` and those they import, directly or not.
    fn all_imports(&self, mut next: Vec<u32>) -> HashSet<u32> {
        let mut seen = HashSet::new();
        while let Some(h) = next.pop() {
            if seen.insert(h) && let Some(d) = self.find_by_handle(h) { next.extend(&d.imports); }
        }
        seen
    }

    /// Allocate a new HMODULE handle value.
    /// Counted up, wrapping past the last and skipping handles in use
    /// (ADR-0193 rule 2: an unchecked count ended the process at its end).
    pub fn alloc_handle(&mut self) -> u32 {
        let dlls = &self.dlls;
        next_free_handle(&mut self.next_handle, FIRST_MODULE_HANDLE, |h| dlls.iter().any(|d| d.handle == h))
    }

    /// Register a loaded DLL and return its handle.
    pub fn register(&mut self, dll: LoadedDll) -> u32 {
        let h = dll.handle;
        self.dlls.push(dll);
        h
    }

    /// Find a loaded DLL by module name (case-insensitive). One that
    /// failed to initialize, still held by a load that waited for it, is
    /// not found: a new load reads it anew.
    pub fn find_by_name(&self, name: &str) -> Option<&LoadedDll> {
        let upper = name.to_ascii_uppercase();
        self.dlls.iter().find(|d| d.name == upper && !self.uses_failed(d.handle))
    }

    /// Record the OS/2 path (`DosQueryModuleName`) of loaded module `handle`.
    pub fn set_module_path(&mut self, handle: u32, path: String) {
        self.paths.insert(handle, path);
    }

    /// Record the host file loaded module `handle` came from.
    pub fn set_host_file(&mut self, handle: u32, file: std::path::PathBuf) {
        self.host_files.insert(handle, file);
    }

    /// The loaded modules that came from a host file, in load order: the
    /// file and the address of each of its objects (the GDB stub's library
    /// list, ADR-0104).
    pub fn loaded_files(&self) -> Vec<(std::path::PathBuf, Vec<u32>)> {
        self.dlls.iter()
            .filter(|d| !d.is_builtin)
            .filter_map(|d| self.host_files.get(&d.handle).map(|f| (f.clone(), d.object_bases.clone())))
            .collect()
    }

    /// The OS/2 path recorded for module `handle`.
    pub fn module_path(&self, handle: u32) -> Option<&str> {
        self.paths.get(&handle).map(String::as_str)
    }

    /// The loaded DLL that is the file at OS/2 path `os2` or host path
    /// `host`: what a load by path finds (ADR-0247).
    pub fn find_by_file(&self, os2: &str, host: Option<&str>) -> Option<&LoadedDll> {
        self.dlls.iter().find(|d| !d.is_builtin && !self.uses_failed(d.handle)
            && (self.paths.get(&d.handle).is_some_and(|p| p.eq_ignore_ascii_case(os2))
                || host.is_some_and(|host| self.host_files.get(&d.handle).is_some_and(|f| f == std::path::Path::new(host)))))
    }

    /// The program loaded module `handle` once more.
    pub fn count_load(&mut self, handle: u32) {
        let loads = self.loads.entry(handle).or_insert(0);
        *loads = loads.saturating_add(1);
    }

    /// A load of the program's that is over or failed: its use of `handle`
    /// is given back ([`Self::release`]).
    pub fn release_load(&mut self, handle: u32) -> Vec<Unloaded> {
        if let Some(loads) = self.loads.get_mut(&handle) {
            *loads -= 1;
            if *loads == 0 { self.loads.remove(&handle); }
        }
        // A load of a built-in module is no use of its table entry
        // ([`Self::count_load`]): the one it has is its own.
        if self.find_by_handle(handle).is_some_and(|d| d.is_builtin) { return Vec::new(); }
        self.release(handle)
    }

    /// `DosFreeModule`: a load of the program's given back; None when it
    /// has none of module `handle`. A built-in module stays, as OS/2's own do.
    pub fn free_load(&mut self, handle: u32) -> Option<Vec<Unloaded>> {
        self.loads.contains_key(&handle).then(|| self.release_load(handle))
    }

    /// Find a loaded DLL by HMODULE handle.
    pub fn find_by_handle(&self, handle: u32) -> Option<&LoadedDll> {
        self.dlls.iter().find(|d| d.handle == handle)
    }

    /// Increment the reference count of the DLL identified by `handle`.
    /// Returns `true` if the handle was found, `false` otherwise.
    pub fn increment_refcount(&mut self, handle: u32) -> bool {
        if let Some(dll) = self.dlls.iter_mut().find(|d| d.handle == handle) {
            // Saturating: a count past u32 is never freed rather than an
            // overflow (ADR-0191's overflow checks end the process).
            dll.ref_count = dll.ref_count.saturating_add(1);
            true
        } else {
            false
        }
    }

    /// One use of module `handle` less (none for an unknown one). The
    /// modules that go with it leave the table, the last one loaded first,
    /// so that one that imports another goes before it (ADR-0253). The
    /// caller frees their objects, after calling [`Unloaded::terminate`].
    pub fn release(&mut self, handle: u32) -> Vec<Unloaded> {
        let Some(dll) = self.dlls.iter_mut().find(|d| d.handle == handle) else { return Vec::new() };
        dll.ref_count = dll.ref_count.saturating_sub(1);
        // Uses left, and no circle that could be all of them.
        if dll.ref_count > 0 && (dll.imports.is_empty() || self.loads.contains_key(&handle)) { return Vec::new(); }
        let mut gone = Vec::new();
        let mut imported: HashMap<u32, u32> = HashMap::new();
        for h in self.unused_from(handle) {
            let Some(at) = self.dlls.iter().position(|d| d.handle == h) else { continue };
            let dll = self.dlls.remove(at);
            for &i in &dll.imports { *imported.entry(i).or_default() += 1; }
            self.paths.remove(&h);
            self.loads.remove(&h);
            self.host_files.remove(&h);
            self.unwind_tables.remove(&h);
            // An initialisation still waiting for it would run code in
            // the objects about to be freed (round eleven K3, found by the
            // fuzz target's invariants).
            let waiting = self.pending_init.iter().any(|&(p, _)| p == h);
            self.pending_init.retain(|&(p, _)| p != h);
            let running = self.claims.iter().any(|c| c.modules.contains(&h));
            let failed = self.failed.remove(&h);
            let terminate = dll.initterm_addr.filter(|_| !waiting && !running && !failed);
            let object_bases = if self.kept.remove(&h) { Vec::new() } else { dll.object_bases };
            gone.push(Unloaded { handle: h, object_bases, terminate });
        }
        for d in &mut self.dlls { d.ref_count = d.ref_count.saturating_sub(imported.get(&d.handle).copied().unwrap_or(0)); }
        gone
    }

    /// Of `handle` and the modules it imports, directly or not, those that
    /// nothing outside them reaches any more, the last one loaded first. A
    /// use that none of them is, is the program's, a load's that is not
    /// over, or another module's, which stays: what it imports stays too.
    fn unused_from(&self, handle: u32) -> Vec<u32> {
        let all = self.with_imports(handle);
        let theirs = || self.dlls.iter().filter(|d| all.contains(&d.handle));
        let mut of_theirs: HashMap<u32, u32> = HashMap::new();
        for &i in theirs().flat_map(|d| &d.imports) { *of_theirs.entry(i).or_default() += 1; }
        let used = theirs().filter(|d| d.ref_count > of_theirs.get(&d.handle).copied().unwrap_or(0));
        let stay = self.all_imports(used.map(|d| d.handle).collect());
        self.dlls.iter().rev().map(|d| d.handle).filter(|h| all.contains(h) && !stay.contains(h)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dll_inits_wait_in_load_order_until_taken() {
        let mut m = DllManager::new();
        assert!(!m.has_pending_init());
        m.add_pending_init(0x1001, 0x5000);
        m.add_pending_init(0x1002, 0x6000);
        assert!(m.has_pending_init());
        assert_eq!(m.take_pending_init(), vec![(0x1001, 0x5000), (0x1002, 0x6000)]);
        assert!(!m.has_pending_init());
    }

    fn user_dll(name: &str, handle: u32, bases: Vec<u32>, builtin: bool) -> LoadedDll {
        LoadedDll { name: name.into(), handle, object_bases: bases, object_sizes: Vec::new(),
                    exports_by_ordinal: HashMap::new(), exports_by_name: HashMap::new(),
                    ref_count: 1, initterm_addr: None, is_builtin: builtin, imports: Vec::new() }
    }

    /// A built-in module's loads are given back, but it stays, with its
    /// handle, as OS/2's own modules do.
    #[test]
    fn a_built_in_module_stays_when_its_loads_are_over() {
        let mut m = DllManager::new();
        m.register(user_dll("UCONV", 0x1002, vec![], true));
        m.count_load(0x1002);
        assert!(m.free_load(0x1002).is_some_and(|gone| gone.is_empty()));
        assert_eq!(m.find_by_name("UCONV").map(|d| (d.handle, d.ref_count)), Some((0x1002, 1)));
        assert!(m.free_load(0x1002).is_none(), "no load is left");
    }

    #[test]
    fn loaded_files_list_user_modules_with_their_objects_until_freed() {
        let mut m = DllManager::new();
        m.register(user_dll("A", 0x1001, vec![0x0200_0000, 0x0201_0000], false));
        m.register(user_dll("UCONV", 0x1002, vec![], true));
        m.register(user_dll("B", 0x1003, vec![0x0203_0000], false));
        m.set_host_file(0x1001, "/x/a.dll".into());
        m.set_host_file(0x1003, "/x/b.dll".into());
        assert_eq!(m.loaded_files(), vec![("/x/a.dll".into(), vec![0x0200_0000, 0x0201_0000]),
                                          ("/x/b.dll".into(), vec![0x0203_0000])]);
        assert_eq!(m.release(0x1001).len(), 1);
        assert_eq!(m.loaded_files(), vec![(std::path::PathBuf::from("/x/b.dll"), vec![0x0203_0000])]);
    }

    #[test]
    fn test_resource_manager_find() {
        let mut mgr = ResourceManager::new();
        let exe = EXE_RESOURCE_MODULE;
        mgr.add(exe, 6, 1, 0x10000, 256);
        mgr.add(exe, 4, 100, 0x20000, 512);

        assert_eq!(mgr.find(exe, 6, 1), Some((0x10000, 256)));
        assert_eq!(mgr.find(exe, 4, 100), Some((0x20000, 512)));
        assert_eq!(mgr.find(exe, 6, 2), None);
        assert_eq!(mgr.find(exe, 99, 1), None);
    }

    /// Each module has its own resources: the same type and id in a DLL
    /// and in the executable are different resources, and unloading a DLL
    /// forgets only its own.
    #[test]
    fn test_resource_manager_keys_resources_by_module() {
        let mut mgr = ResourceManager::new();
        let (exe, dll) = (EXE_RESOURCE_MODULE, 7);
        mgr.add(exe, 2, 1, 0x10000, 10);
        mgr.add(dll, 2, 1, 0x30000, 20);
        mgr.add(dll, 5, 3, 0x31000, 30);
        assert_eq!(mgr.find(exe, 2, 1), Some((0x10000, 10)));
        assert_eq!(mgr.find(dll, 2, 1), Some((0x30000, 20)));
        assert_eq!(mgr.find(exe, 5, 3), None, "the DLL's resource is not the executable's");
        assert_eq!(mgr.find(8, 2, 1), None, "unknown module");
        mgr.remove_module(dll);
        assert_eq!(mgr.find(dll, 2, 1), None);
        assert_eq!(mgr.find(dll, 5, 3), None);
        assert_eq!(mgr.find(exe, 2, 1), Some((0x10000, 10)), "the executable's stay");
    }

    fn make_dll(handle: u32, name: &str, bases: Vec<u32>) -> LoadedDll {
        LoadedDll {
            name: name.to_string(),
            handle,
            object_bases: bases,
            object_sizes: Vec::new(),
            exports_by_ordinal: HashMap::new(),
            exports_by_name: HashMap::new(),
            ref_count: 1,
            initterm_addr: None,
            is_builtin: false,
            imports: Vec::new(),
        }
    }

    #[test]
    fn test_dll_manager_refcount_increment() {
        let mut mgr = DllManager::new();
        let h = mgr.alloc_handle();
        mgr.register(make_dll(h, "TESTDLL", vec![0x1000]));
        assert!(mgr.increment_refcount(h));
        assert_eq!(mgr.find_by_handle(h).map(|d| d.ref_count), Some(2));
        assert!(!mgr.increment_refcount(0xDEAD)); // unknown handle
    }

    #[test]
    fn test_dll_manager_refcount_decrement_stays() {
        let mut mgr = DllManager::new();
        let h = mgr.alloc_handle();
        mgr.register(make_dll(h, "TESTDLL", vec![0x1000]));
        mgr.increment_refcount(h); // ref_count = 2
        let result = mgr.release(h); // ref_count = 1 → still loaded
        assert!(result.is_empty(), "should not unload at refcount 1");
        assert!(mgr.find_by_handle(h).is_some());
    }

    #[test]
    fn test_dll_manager_refcount_decrement_unloads_no_initterm() {
        let mut mgr = DllManager::new();
        let h = mgr.alloc_handle();
        mgr.register(make_dll(h, "TESTDLL", vec![0x2000, 0x3000]));
        let freed = mgr.release(h); // ref_count 1 → 0
        assert_eq!(freed, [Unloaded { handle: h, object_bases: vec![0x2000, 0x3000], terminate: None }]);
        assert!(mgr.find_by_handle(h).is_none(), "DLL should be removed");
    }

    #[test]
    fn test_dll_manager_refcount_decrement_unloads_with_initterm() {
        let mut mgr = DllManager::new();
        let h = mgr.alloc_handle();
        let mut dll = make_dll(h, "TESTDLL", vec![0x4000]);
        dll.initterm_addr = Some(0x4100);
        mgr.register(dll);
        let freed = mgr.release(h);
        assert_eq!(freed, [Unloaded { handle: h, object_bases: vec![0x4000], terminate: Some(0x4100) }]);
        assert!(mgr.find_by_handle(h).is_none());
    }

    /// A module freed before its `_DLL_InitTerm` ran leaves no call to
    /// it waiting; the others keep their order.
    #[test]
    fn a_freed_module_leaves_no_pending_init() {
        let mut mgr = DllManager::new();
        let (a, b) = (mgr.alloc_handle(), mgr.alloc_handle());
        mgr.register(make_dll(a, "A", vec![0x2000]));
        mgr.register(make_dll(b, "B", vec![0x3000]));
        mgr.add_pending_init(a, 0x2010);
        mgr.add_pending_init(b, 0x3010);
        assert_eq!(mgr.release(a).len(), 1);
        assert_eq!(mgr.take_pending_init(), vec![(b, 0x3010)]);
    }

    #[test]
    fn test_dll_manager_decrement_unknown_handle() {
        let mut mgr = DllManager::new();
        assert!(mgr.release(0xBEEF).is_empty());
    }

    /// Modules that import each other's imports go once each, an importer
    /// before what it imports, and only an initialized one is terminated.
    #[test]
    fn a_module_goes_with_its_importers() {
        let mut m = DllManager::new();
        let mut add = |name: &str, init: u32, imports: &[u32]| {
            let handle = m.alloc_handle();
            let mut d = make_dll(handle, name, vec![init & !0xFFF]);
            (d.initterm_addr, d.imports) = (Some(init), imports.to_vec());
            m.register(d);
            m.add_pending_init(handle, init);
            handle
        };
        // TOP imports LEFT and BASE, LEFT imports BASE.
        let base = add("BASE", 0x1010, &[]);
        let left = add("LEFT", 0x2010, &[base]);
        let top = add("TOP", 0x3010, &[base, left]);
        m.increment_refcount(base);
        assert_eq!(m.begin_inits(1, top).len(), 3);
        // Loaded: BASE ready, LEFT failed, TOP not reached.
        assert!(!m.finish_inits(top, 2, 1));
        assert!(m.uses_failed(left) && m.uses_failed(top) && !m.uses_failed(base));
        let gone: Vec<_> = m.release(top).into_iter().map(|u| (u.handle, u.terminate)).collect();
        assert_eq!(gone, [(top, None), (left, None), (base, Some(0x1010))]);
        assert!(!m.uses_failed(EXE_MODULE_KEY), "the marks go with the modules");
        assert!(!m.finish_inits(top, 9, 9), "a module that is gone is not ready");
    }

    /// ADR-0253: modules that import each other go together, when nothing
    /// outside reaches one of them, the last one loaded first; what they
    /// import goes with them, unless something else uses it.
    #[test]
    fn a_circle_goes_when_nothing_outside_reaches_it() {
        let mut m = DllManager::new();
        let mut handles = Vec::new();
        // BASE; PAIRB and PAIRA import each other, PAIRB also BASE; USER
        // imports PAIRB; OWN itself.
        for (name, uses, imports) in [("BASE", 1, vec![]), ("PAIRB", 2, vec![2, 0]), ("PAIRA", 2, vec![1]), ("USER", 1, vec![1]), ("OWN", 2, vec![4])] {
            let handle = m.alloc_handle();
            let mut d = make_dll(handle, name, vec![]);
            (d.initterm_addr, d.ref_count) = (Some(handle), uses);
            d.imports = imports.into_iter().map(|i: u32| FIRST_MODULE_HANDLE + i).collect();
            m.register(d);
            handles.push(handle);
        }
        let [base, pair_b, pair_a, user, own] = handles[..] else { panic!() };
        let gone = |u: Vec<Unloaded>| -> Vec<u32> { u.into_iter().map(|u| { assert_eq!(u.terminate, Some(u.handle)); u.handle }).collect() };
        // PAIRA was asked for (its other use is PAIRB's).
        assert!(gone(m.release(pair_a)).is_empty(), "USER reaches both");
        assert_eq!(m.find_by_handle(pair_a).map(|d| d.ref_count), Some(1));
        m.increment_refcount(pair_a);
        assert_eq!(gone(m.release(user)), [user], "the program has PAIRA");
        assert_eq!(m.find_by_handle(pair_b).map(|d| d.ref_count), Some(1), "USER's use is given back");
        m.increment_refcount(base);
        assert_eq!(gone(m.release(pair_a)), [pair_a, pair_b], "BASE has another use");
        assert_eq!(m.find_by_handle(base).map(|d| d.ref_count), Some(1));
        assert_eq!(gone(m.release(own)), [own], "its use of itself keeps it not");
        assert_eq!(gone(m.release(base)), [base]);
        assert!(m.dlls.is_empty());
    }

    /// A load waits for the modules another thread initializes, imports of
    /// imports too, but never in a circle and never for its own thread's.
    #[test]
    fn a_load_waits_for_other_threads_but_not_in_a_circle() {
        let mut m = DllManager::new();
        let mut add = |name: &str, imports: &[u32]| {
            let handle = m.alloc_handle();
            let mut d = make_dll(handle, name, vec![]);
            d.imports = imports.to_vec();
            m.register(d);
            handle
        };
        let (a, b, c) = (add("A", &[]), add("B", &[]), add("C", &[]));
        let mid = add("MID", &[a]);
        let far = add("FAR", &[mid]);
        m.claim_inits(1, a, vec![a]);
        assert!(m.must_wait(2, a) && m.must_wait(2, mid) && m.must_wait(2, far) && m.must_wait(2, EXE_MODULE_KEY));
        assert!(!m.must_wait(2, b) && !m.must_wait(1, a) && !m.must_wait(1, far));
        // Thread 1, in A's routine, waits for B of thread 2; thread 2, in
        // B's, for C of thread 3: thread 3 may not wait for A.
        m.claim_inits(2, b, vec![b]);
        m.claim_inits(3, c, vec![c]);
        assert!(m.must_wait(1, b));
        m.set_waiting(1, Some(b));
        assert!(m.must_wait(2, c));
        m.set_waiting(2, Some(c));
        assert!(!m.must_wait(3, far), "1 waits for 2 waits for 3");
        assert!(m.must_wait(4, far), "a thread outside the circle waits");
        // Thread 2 ends: B failed, found no more, and 1 goes on to see it.
        m.thread_ended(2);
        assert!(!m.must_wait(1, b) && m.uses_failed(b));
        assert!(m.find_by_name("B").is_none() && m.find_by_handle(b).is_some());
        m.set_waiting(1, None);
        m.thread_ended(1);
        assert!(!m.must_wait(2, far), "nothing is initialized any more");
    }

    /// One thread in a circle does not keep a load from waiting for
    /// another that is in none; and the program's start asks only for its
    /// own initializations.
    #[test]
    fn a_circle_does_not_end_the_other_waits() {
        let mut m = DllManager::new();
        let mut add = |name: &str, imports: &[u32]| {
            let handle = m.alloc_handle();
            let mut d = make_dll(handle, name, vec![]);
            d.imports = imports.to_vec();
            m.register(d);
            handle
        };
        let (a, c) = (add("A", &[]), add("C", &[]));
        let top = add("TOP", &[a, c]);
        m.claim_inits(1, a, vec![a]);
        m.claim_inits(3, c, vec![c]);
        m.claim_inits(2, top, vec![top]);
        m.set_waiting(1, Some(top));
        assert!(m.must_wait(2, top), "for C");
        assert!(m.finish_inits(c, 1, 1));
        assert!(!m.must_wait(2, top), "only the circle is left");
        assert!(!m.finish_inits(a, 1, 0) && m.uses_failed(top));
        assert!(m.finish_inits(EXE_MODULE_KEY, 2, 2) && !m.finish_inits(EXE_MODULE_KEY, 2, 1));
    }
}
