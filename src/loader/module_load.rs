// SPDX-License-Identifier: GPL-3.0-or-later
//! Loading and freeing a program's DLLs as a whole (ADR-0219): the
//! `_DLL_InitTerm` calls a load makes, what a failed load gives back, and
//! the `_DLL_InitTerm(hmod, 1)` calls of the modules a free unloads. The
//! tables are `module_table.rs`'s; the files are read by `lx_loader.rs`.
//!
//! A module counts one use for each load by the program and one for each
//! loaded module that imports it, so a module goes with the last of both.
//! `DosLoadModule`, `WinLoadLibrary` and `SOMLoadModule` load through here.
//!
//! Any thread may load. The files are read by one load at a time
//! (`SharedState::module_loads`, never held while the program runs). Then a
//! load waits, on `module_ready`, while another thread initializes the
//! module or one it imports; not where the threads would wait for each
//! other (`DllManager::must_wait`), and not for its own thread's, whose
//! `_DLL_InitTerm` made the load: those get the module as it is.

use super::constants::{ERROR_INIT_ROUTINE_FAILED, ERROR_INTERRUPT, NO_ERROR};
use super::lx_loader::{DllLoadError, ModuleFile};
use super::guest_ptr::GuestPtr;
use super::module_table::Unloaded;
use super::mutex_ext::MutexExt;
use super::pm_hook::{CallChain, CallStep, ChainEnd, ChainThen};
use super::{ApiResult, Loader};
use crate::lx::{LxFile, header::ObjectTableEntry};

/// `_DLL_InitTerm`'s second argument at a module's load and at its free.
const INIT_FLAG: u32 = 0;
const TERM_FLAG: u32 = 1;

/// How often a load that waits looks whether its thread is to stop.
const WAIT_SLICE: std::time::Duration = std::time::Duration::from_millis(100);

/// A module loaded for the program, whose `_DLL_InitTerm`s
/// ([`Loader::init_chain`]) the caller is to make next.
#[derive(Debug)]
pub(crate) struct Begun {
    pub hmod: u32,
    pub inits: Vec<(u32, u32)>,
}

/// A load refused before its first call. The caller tells the program and
/// ends with [`Loader::end_refused`].
#[derive(Debug)]
pub(crate) struct Refused {
    pub error: DllLoadError,
    /// What goes with it, to be terminated and freed.
    pub gone: Vec<Unloaded>,
}

impl From<DllLoadError> for Refused {
    fn from(error: DllLoadError) -> Self { Refused { error, gone: Vec::new() } }
}

/// The stack a DLL gets that is all its process runs: a DLL's file asks for
/// none. It is committed as it is used.
const LIBRARY_STACK: u32 = 1 << 20;

impl Loader {
    /// Load the DLL `lx_file`, read from `file`, as all this process runs
    /// (an input method engine, ADR-0215 addendum 2026-12-24): its modules
    /// and itself as for a program that imports it. `lx_file` then stands
    /// for the program: it starts in what the DLL exports as `export`, on a
    /// stack made here, after the `_DLL_InitTerm`s.
    pub(crate) fn load_library_program(&self, lx_file: &mut LxFile, file: &ModuleFile, export: &str) -> Result<(), String> {
        let shown = file.to_string();
        let name = shown.rsplit(['/', '\\']).next().unwrap_or(&shown);
        let name = name.split('.').next().unwrap_or(name).to_ascii_uppercase();
        self.begin_library_thread_locals(lx_file);
        let handle = self.load_dll(&name, file).map_err(|e| e.message)?;
        let entry = {
            let mut modules = self.shared.dll_mgr.lock_or_recover();
            modules.exe_name = name.clone();
            modules.find_by_handle(handle).and_then(|d| d.exports_by_name.get(export).copied())
        }.ok_or_else(|| format!("the DLL exports no {export}"))?;
        let stack = {
            let mut memory = self.shared.mem_mgr.lock_or_recover();
            let stack = memory.alloc_tile_aligned(LIBRARY_STACK).ok_or("no memory for the stack")?;
            memory.keep_from_program(stack);
            memory.let_program_change(stack);
            stack
        };
        self.guest_slice_mut(stack, LIBRARY_STACK as usize).ok_or("the stack lies outside guest memory")?.fill(0);
        // Two objects: where it starts, and its stack.
        lx_file.object_table = vec![
            ObjectTableEntry { base_address: entry, ..Default::default() },
            ObjectTableEntry { base_address: stack, size: LIBRARY_STACK, ..Default::default() },
        ];
        if let Some(ext) = &mut lx_file.we { (ext.stack_reserve, ext.stack_commit) = (0, 0); }
        (lx_file.header.eip_object, lx_file.header.eip) = (1, 0);
        (lx_file.header.esp_object, lx_file.header.esp, lx_file.header.stack_size) = (2, LIBRARY_STACK, LIBRARY_STACK);
        Ok(())
    }

    /// Load a module for thread `vcpu` with `load`, which gives its handle
    /// with one use counted, and wait until what it imports is ready. A
    /// module, or an import, whose initialization failed on another thread
    /// fails this load too.
    pub(crate) fn begin_load(&self, vcpu: u32, load: impl FnOnce() -> Result<u32, DllLoadError>) -> Result<Begun, Refused> {
        let begun = {
            let _one = self.shared.module_loads.lock_or_recover();
            let hmod = load()?;
            let mut modules = self.shared.dll_mgr.lock_or_recover();
            modules.count_load(hmod);
            Begun { hmod, inits: modules.begin_inits(vcpu, hmod) }
        };
        let hmod = begun.hmod;
        let refused = |rc, message: &str, gone| Err(Refused { error: DllLoadError::new(rc, message.into()), gone });
        if !self.wait_for_inits(vcpu, hmod, || self.stop_or_restart()) {
            // The call is made again, or the thread ends: no place for a
            // call into the program.
            let gone = self.abandon_load(&begun);
            self.unload_now(gone);
            return refused(ERROR_INTERRUPT, "the thread is to stop", Vec::new());
        }
        if self.shared.dll_mgr.lock_or_recover().uses_failed(hmod) {
            let gone = self.abandon_load(&begun);
            return refused(ERROR_INIT_ROUTINE_FAILED, "its _DLL_InitTerm, or an imported module's, failed on another thread", gone);
        }
        Ok(begun)
    }

    /// Give back a load none of whose calls was made: the modules that go.
    pub(crate) fn abandon_load(&self, begun: &Begun) -> Vec<Unloaded> {
        self.finish_inits(begun.hmod, begun.inits.len() as u32, 0);
        self.shared.dll_mgr.lock_or_recover().release_load(begun.hmod)
    }

    /// The end of a refused load's API, which returns `rc`: after the
    /// terminations of what goes with it (a module another thread's load
    /// had initialized before one failed).
    pub(crate) fn end_refused(&self, tid: u32, gone: Vec<Unloaded>, rc: u32) -> ApiResult {
        match self.unload(tid, gone, rc) {
            Some(chain) => self.start_chain(chain),
            None => ApiResult::Normal(rc),
        }
    }

    /// Wait while another thread initializes `root` or a module it imports
    /// (`EXE_MODULE_KEY`: any module); false when `stop` ended the wait.
    pub(crate) fn wait_for_inits(&self, vcpu: u32, root: u32, stop: impl Fn() -> bool) -> bool {
        loop {
            {
                let mut modules = self.shared.dll_mgr.lock_or_recover();
                if !modules.must_wait(vcpu, root) {
                    modules.set_waiting(vcpu, None);
                    return true;
                }
                modules.set_waiting(vcpu, Some(root));
                drop(self.shared.module_ready.wait_timeout(modules, WAIT_SLICE));
            }
            // Asked without the table's lock: it takes the threads'.
            if stop() {
                self.shared.dll_mgr.lock_or_recover().set_waiting(vcpu, None);
                return false;
            }
        }
    }

    /// Thread `vcpu` ended: a load it was initializing is over. (Its
    /// calls' frames were let go before, `module_load_left`.)
    pub(crate) fn end_thread_loads(&self, vcpu: u32) {
        self.shared.dll_mgr.lock_or_recover().thread_ended(vcpu);
        self.shared.module_ready.notify_all();
    }

    /// The chain that calls the `_DLL_InitTerm(hmod, 0)` of the modules
    /// `inits` (a module after those it imports; the first that returns
    /// FALSE ends it), then `more`, then goes on as `then` says.
    pub(crate) fn init_chain(&self, vcpu: u32, inits: &[(u32, u32)], more: Vec<CallStep>, then: ChainThen) -> ApiResult {
        let steps = inits.iter().map(|&(hmod, entry)| CallStep::hook(entry, vec![hmod, INIT_FLAG], false)).chain(more).collect();
        let mut chain = CallChain::new(vcpu, steps, false, then);
        chain.inits = inits.len() as u32;
        self.start_chain(chain)
    }

    /// The `inits` `_DLL_InitTerm` calls of a load of `hmod` are over,
    /// `ready` of them TRUE: whether the load succeeded.
    pub(crate) fn finish_inits(&self, hmod: u32, inits: u32, ready: u32) -> bool {
        let done = self.shared.dll_mgr.lock_or_recover().finish_inits(hmod, inits as usize, ready as usize);
        self.shared.module_ready.notify_all();
        if !done { log::warn!("the _DLL_InitTerm of module {hmod:#x}, or of a module it imports, failed"); }
        done
    }

    /// The end of `DosLoadModule`'s chain: the handle to `*phmod`; or, a
    /// `_DLL_InitTerm` having failed, 0, and what was loaded is given back.
    pub(crate) fn load_module_done(&self, hmod: u32, phmod: GuestPtr, chain: &CallChain) -> ChainEnd {
        if self.finish_inits(hmod, chain.inits, chain.inits_ready()) {
            self.give_module_handle(phmod, hmod);
            return ChainEnd::Return(NO_ERROR);
        }
        self.give_module_handle(phmod, 0);
        self.give_back_end(chain.tid, hmod, ERROR_INIT_ROUTINE_FAILED)
    }

    /// The end of `WinLoadLibrary`'s: the handle, or 0.
    pub(crate) fn load_library_done(&self, hmod: u32, chain: &CallChain) -> ChainEnd {
        if self.finish_inits(hmod, chain.inits, chain.inits_ready()) { return ChainEnd::Return(hmod); }
        self.give_back_end(chain.tid, hmod, 0)
    }

    /// One use of `hmod` less at a chain's end, which then returns `rc`:
    /// after the terminations of what that unloads.
    pub(crate) fn give_back_end(&self, tid: u32, hmod: u32, rc: u32) -> ChainEnd {
        let gone = self.shared.dll_mgr.lock_or_recover().release_load(hmod);
        match self.unload(tid, gone, rc) {
            Some(chain) => ChainEnd::Next(Box::new(chain)),
            None => ChainEnd::Return(rc),
        }
    }

    /// Unload `gone`: the chain of their `_DLL_InitTerm(hmod, 1)` calls,
    /// an importing module before those it imports, whose end frees the
    /// objects of all and returns `rc`; `None` when there is none to call
    /// and they are freed.
    fn unload(&self, tid: u32, mut gone: Vec<Unloaded>, rc: u32) -> Option<CallChain> {
        let steps: Vec<CallStep> = gone.iter()
            .filter_map(|m| m.terminate.map(|entry| CallStep::hook(entry, vec![m.handle, TERM_FLAG], false))).collect();
        if steps.is_empty() {
            self.unload_now(gone);
            return None;
        }
        self.forget_modules(&mut gone);
        let hmod = gone[0].handle;
        let bases = gone.into_iter().flat_map(|m| m.object_bases).collect();
        self.shared.dll_mgr.lock_or_recover().pending_free.insert(hmod, bases);
        Some(CallChain::new(tid, steps, false, ChainThen::FreeModule { hmod, rc }))
    }

    /// Unload `gone` without calling into the program: modules never
    /// initialized, or a place that can make no call (a load that fails
    /// before its first call).
    pub(crate) fn unload_now(&self, mut gone: Vec<Unloaded>) {
        self.forget_modules(&mut gone);
        self.free_module_objects(gone.into_iter().flat_map(|m| m.object_bases));
    }

    /// The resources of `gone`, which lie in the pages about to be freed,
    /// and the debugger's list. The memory of their translations joins
    /// their objects.
    fn forget_modules(&self, gone: &mut [Unloaded]) {
        if gone.is_empty() { return; }
        {
            let mut resources = self.shared.resource_mgr.lock_or_recover();
            for m in gone.iter_mut() { m.object_bases.extend(resources.remove_module(m.handle)); }
        }
        if let Some(gdb) = self.shared.gdb_state.as_ref() { gdb.libraries_changed(); }
    }

    /// The terminations of the modules freed with `hmod` returned: their
    /// objects go.
    pub(crate) fn free_module_done(&self, hmod: u32) {
        let bases = self.shared.dll_mgr.lock_or_recover().pending_free.remove(&hmod).unwrap_or_default();
        self.free_module_objects(bases);
    }

    /// A load of `hmod` whose `chain` an exception left: as one that
    /// failed, unless its `_DLL_InitTerm`s were done. The unwinder may be
    /// running in the DLL's own code, so the objects stay until the process
    /// ends (ADR-0207 addendum 2026-12-18), but no later load finds the
    /// modules.
    pub(crate) fn module_load_left(&self, hmod: u32, chain: &CallChain) {
        let gone = self.shared.dll_mgr.lock_or_recover().leave_load(hmod, chain.inits as usize, chain.inits_ready() as usize);
        self.shared.module_ready.notify_all();
        let Some(mut gone) = gone else { return };
        log::warn!("an exception left the _DLL_InitTerm of module {hmod:#x} or a module it imports");
        self.forget_modules(&mut gone);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::constants::{ERROR_INVALID_ACCESS, ERROR_INVALID_HANDLE};
    use crate::loader::module_table::LoadedDll;

    const PHMOD: u32 = 0x3000;

    /// A loaded module of one object, its `_DLL_InitTerm` at the object's
    /// start (when `init`), importing `imports`, waiting for its init.
    fn module(l: &Loader, name: &str, init: bool, imports: &[u32]) -> (u32, u32) {
        let base = l.shared.mem_mgr.lock_or_recover().alloc(0x1000).unwrap();
        let mut m = l.shared.dll_mgr.lock_or_recover();
        let handle = m.alloc_handle();
        m.register(LoadedDll { name: name.into(), handle, object_bases: vec![base], object_sizes: vec![0x1000],
                               exports_by_ordinal: Default::default(), exports_by_name: Default::default(), ref_count: 1,
                               initterm_addr: init.then_some(base), is_builtin: false, imports: imports.to_vec() });
        if init { m.add_pending_init(handle, base); }
        (handle, base)
    }

    /// The calls of a chain: (procedure, hmod, flag).
    fn calls(c: &CallChain) -> Vec<(u32, u32, u32)> {
        c.steps.iter().map(|s| match s {
            CallStep::Guest { proc_addr, args, .. } => (*proc_addr, args[0], args[1]),
            other => panic!("{other:?}"),
        }).collect()
    }

    /// The chain of `DosLoadModule` for `hmod`, whose calls return `results`.
    fn loaded(l: &Loader, hmod: u32, results: &[u32]) -> CallChain {
        let inits = {
            let mut m = l.shared.dll_mgr.lock_or_recover();
            m.count_load(hmod);
            m.begin_inits(1, hmod)
        };
        let ApiResult::CallChain(mut c) = l.init_chain(1, &inits, vec![], ChainThen::LoadModule { hmod, phmod: GuestPtr::narrow(PHMOD) })
            else { panic!() };
        for &r in results {
            c.steps.pop_front().expect("a call for each result");
            c.returned(r, false);
        }
        assert!(c.steps.is_empty() || results.is_empty(), "no call after a failed one");
        *c
    }

    fn is_loaded(l: &Loader, name: &str) -> bool { l.shared.dll_mgr.lock_or_recover().find_by_name(name).is_some() }

    /// A `_DLL_InitTerm` that fails: the ones after it are not called, the
    /// ones before it are told to terminate, and nothing stays loaded (the
    /// module used to stay, and its next load succeeded uninitialized).
    #[test]
    fn a_failed_initialization_gives_back_what_the_load_loaded() {
        let l = Loader::new_mock();
        let (dep, dep_at) = module(&l, "DEP", true, &[]);
        let (bad, _) = module(&l, "BAD", true, &[dep]);
        let (top, _) = module(&l, "TOP", true, &[bad]);
        l.guest_write::<u32>(PHMOD, 0x5555).unwrap();
        let chain = loaded(&l, top, &[1, 0]);
        let ChainEnd::Next(next) = l.finish_chain(&chain) else { panic!("DEP's termination") };
        assert_eq!(l.guest_read::<u32>(PHMOD), Some(0), "no handle");
        assert_eq!(calls(&next), [(dep_at, dep, 1)], "only the initialized one terminates");
        assert!(!["DEP", "BAD", "TOP"].iter().any(|n| is_loaded(&l, n)));
        assert_eq!(l.finish_chain(&next), ChainEnd::Return(ERROR_INIT_ROUTINE_FAILED));
        assert!(l.shared.mem_mgr.lock_or_recover().block_size(dep_at).is_none(), "its objects freed");

        // An import another module uses stays, and is not terminated.
        let (dep, _) = module(&l, "DEP", true, &[]);
        assert_eq!(l.finish_chain(&loaded(&l, dep, &[1])), ChainEnd::Return(NO_ERROR));
        assert_eq!(l.guest_read::<u32>(PHMOD), Some(dep));
        l.shared.dll_mgr.lock_or_recover().increment_refcount(dep);
        let (bad, _) = module(&l, "BAD", true, &[dep]);
        assert_eq!(l.finish_chain(&loaded(&l, bad, &[0])), ChainEnd::Return(ERROR_INIT_ROUTINE_FAILED));
        assert!(is_loaded(&l, "DEP") && !is_loaded(&l, "BAD"));
    }

    /// A module goes with its last use, imports included: freed by the
    /// program while another module imports it, it stays; the importer's
    /// free terminates the importer first, then it.
    #[test]
    fn a_free_unloads_the_imports_nothing_else_uses() {
        let l = Loader::new_mock();
        let (dep, dep_at) = module(&l, "DEP", true, &[]);
        assert_eq!(l.finish_chain(&loaded(&l, dep, &[1])), ChainEnd::Return(NO_ERROR));
        l.shared.dll_mgr.lock_or_recover().increment_refcount(dep);
        let (top, top_at) = module(&l, "TOP", true, &[dep]);
        assert_eq!(l.finish_chain(&loaded(&l, top, &[1])), ChainEnd::Return(NO_ERROR));
        assert!(matches!(l.dos_free_module(dep), ApiResult::Normal(NO_ERROR)));
        assert!(matches!(l.dos_free_module(dep), ApiResult::Normal(ERROR_INVALID_ACCESS)), "TOP's use is not the program's");
        assert!(is_loaded(&l, "DEP"), "TOP uses it");
        let ApiResult::CallChain(c) = l.dos_free_module(top) else { panic!("terminations") };
        assert_eq!(calls(&c), [(top_at, top, 1), (dep_at, dep, 1)]);
        assert!(matches!(l.dos_free_module(top), ApiResult::Normal(ERROR_INVALID_HANDLE)));
        assert_eq!(l.finish_chain(&c), ChainEnd::Return(NO_ERROR));
        let mm = l.shared.mem_mgr.lock_or_recover();
        assert!(mm.block_size(top_at).is_none() && mm.block_size(dep_at).is_none());
    }

    /// Left by an exception, a load is a failed one whose objects stay.
    #[test]
    fn a_load_that_was_left_is_no_longer_found() {
        let l = Loader::new_mock();
        let (h, at) = module(&l, "THROWS", true, &[]);
        // Another thread waits for it: dropping the last use does not free
        // the objects either.
        l.shared.dll_mgr.lock_or_recover().increment_refcount(h);
        l.module_load_left(h, &loaded(&l, h, &[]));
        assert!(l.shared.dll_mgr.lock_or_recover().uses_failed(h));
        let gone = l.shared.dll_mgr.lock_or_recover().release_load(h);
        assert!(matches!(l.end_refused(2, gone, 5), ApiResult::Normal(5)));
        assert!(!is_loaded(&l, "THROWS"));
        assert!(l.shared.mem_mgr.lock_or_recover().block_size(at).is_some(), "the unwinder may run there");
        // Its initializations done (SOMLoadModule's entry function threw).
        let (h, _) = module(&l, "LATER", true, &[]);
        l.module_load_left(h, &loaded(&l, h, &[1]));
        assert!(is_loaded(&l, "LATER"));
    }

    /// A second thread's load of a module being initialized waits, and
    /// gets it ready; when the initialization fails, it fails too, and
    /// nothing is left.
    #[test]
    fn another_threads_load_waits_for_the_initialization() {
        for result in [1, 0] {
            let l = Loader::new_mock();
            let (dep, _) = module(&l, "DEP", true, &[]);
            let begun = l.begin_load(1, || Ok(dep)).expect("loaded");
            assert_eq!(begun.inits.len(), 1);
            let finished = std::sync::atomic::AtomicBool::new(false);
            std::thread::scope(|s| {
                let other = s.spawn(|| {
                    // USER imports DEP and has no routine of its own.
                    let r = l.begin_load(2, || {
                        l.shared.dll_mgr.lock_or_recover().increment_refcount(dep);
                        Ok(module(&l, "USER", false, &[dep]).0)
                    });
                    assert!(finished.load(std::sync::atomic::Ordering::SeqCst), "it waited");
                    r.map(|b| b.inits.len()).map_err(|e| e.error.rc)
                });
                while !is_loaded(&l, "USER") { std::thread::yield_now(); }
                // Long enough for a load that does not wait to return.
                std::thread::sleep(std::time::Duration::from_millis(30));
                let ApiResult::CallChain(mut c) = l.init_chain(1, &begun.inits, vec![], ChainThen::LoadLibrary { hmod: dep }) else { panic!() };
                c.steps.clear();
                c.returned(result, false);
                finished.store(true, std::sync::atomic::Ordering::SeqCst);
                assert_eq!(l.finish_chain(&c), ChainEnd::Return(if result == 1 { dep } else { 0 }));
                assert_eq!(other.join().unwrap(), if result == 1 { Ok(0) } else { Err(ERROR_INIT_ROUTINE_FAILED) });
            });
            assert_eq!((is_loaded(&l, "DEP"), is_loaded(&l, "USER")), (result == 1, result == 1));
            assert_eq!(l.shared.dll_mgr.lock_or_recover().find_by_handle(dep).is_some(), result == 1);
        }
    }

    /// A thread told to stop while it waits gives its load back.
    #[test]
    fn a_stopped_wait_ends() {
        let l = Loader::new_mock();
        let (h, _) = module(&l, "SLOW", true, &[]);
        assert!(l.begin_load(1, || Ok(h)).is_ok());
        assert!(!l.wait_for_inits(2, h, || true));
        l.end_thread_loads(1);
        assert!(l.wait_for_inits(2, h, || true), "nothing to wait for");
        assert!(l.shared.dll_mgr.lock_or_recover().uses_failed(h), "its thread ended in the middle");
    }

    /// Loads of a module another load is initializing, which have no call
    /// of their own to make, leave that load's alone: one that is
    /// interrupted, and one made inside the initialization that ends
    /// (`SOMLoadModule` of the DLL's own class).
    #[test]
    fn a_load_ends_only_its_own_initializations() {
        let l = Loader::new_mock();
        let (h, _) = module(&l, "SLOW", true, &[]);
        let chain = loaded(&l, h, &[]);
        let again = || { l.shared.dll_mgr.lock_or_recover().increment_refcount(h); Ok(h) };
        // Thread 1 inside the initialization: at once, with no calls.
        let nested = l.begin_load(1, again).expect("its own thread's");
        assert!(nested.inits.is_empty() && l.finish_inits(h, 0, 0));
        // Thread 2 waits, and is given up.
        l.shared.exit_requested.store(true, std::sync::atomic::Ordering::Release);
        assert_eq!(l.begin_load(2, again).map(|b| b.hmod).map_err(|e| e.error.rc), Err(ERROR_INTERRUPT));
        l.shared.exit_requested.store(false, std::sync::atomic::Ordering::Release);
        assert!(l.shared.dll_mgr.lock_or_recover().must_wait(2, h), "still being initialized");
        let mut chain = chain;
        chain.steps.clear();
        chain.returned(1, false);
        assert_eq!(l.finish_chain(&chain), ChainEnd::Return(NO_ERROR));
        assert!(is_loaded(&l, "SLOW"));
    }

    /// Two loads of TOP, whose import GOOD was initialized and BAD failed:
    /// the load that drops the last use terminates GOOD.
    #[test]
    fn the_last_load_to_fail_terminates_what_was_initialized() {
        let l = Loader::new_mock();
        let (good, good_at) = module(&l, "GOOD", true, &[]);
        let (bad, _) = module(&l, "BAD", true, &[]);
        let (top, _) = module(&l, "TOP", true, &[good, bad]);
        let chain = loaded(&l, top, &[1, 0]);
        l.shared.dll_mgr.lock_or_recover().increment_refcount(top);
        assert_eq!(l.finish_chain(&chain), ChainEnd::Return(ERROR_INIT_ROUTINE_FAILED), "the other load holds them");
        let refused = l.begin_load(2, || Ok(top)).expect_err("failed");
        assert_eq!(refused.error.rc, ERROR_INIT_ROUTINE_FAILED);
        let ApiResult::CallChain(c) = l.end_refused(2, refused.gone, 7) else { panic!("GOOD's termination") };
        assert_eq!(calls(&c), [(good_at, good, 1)]);
        assert_eq!(l.finish_chain(&c), ChainEnd::Return(7));
        assert!(!is_loaded(&l, "GOOD"));
    }
}
